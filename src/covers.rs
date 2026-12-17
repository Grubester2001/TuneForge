//! Song covers (thumbnails), downloaded once and kept on disk.
//!
//! NEW IN THIS PORT, in place of the original's `image` field: pear-desktop
//! downloads each song's cover into an Electron `NativeImage` for the tray
//! and notifications. Here [`CoverCache::get`] downloads it once into the
//! user's cache folder (`%LOCALAPPDATA%\tuneforge\covers` on Windows,
//! `~/.cache/tuneforge/covers` on Linux), so a song played again needs no
//! network. The tray menu shows it next to the song's name
//! ([`Cover::menu_icon`]), and the API serves the bytes at
//! `GET /api/v1/song/cover`.
//!
//! The folder holds at most [`MAX_CACHED`] covers; the ones used least
//! recently are removed first (each use refreshes the file's modified time).
//!
//! TESTING: downloads go through the [`Fetch`] trait, so tests use a fake
//! instead of the network, and a temporary folder instead of the real cache.

use crate::http::{Fetch, FetchError};
use image::imageops::FilterType;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;
use thiserror::Error;

/// How many covers the cache folder keeps (about 10 MB at ~50 KB each).
pub const MAX_CACHED: usize = 200;

/// Width and height of the tray menu's picture, in pixels: 16 logical
/// pixels at 200 % display scaling. Windows scales it down when needed.
pub const MENU_ICON_SIZE: u32 = 32;

/// Larger downloads are refused: YouTube's biggest thumbnails are ~200 KB.
const MAX_DOWNLOAD_BYTES: u64 = 4 * 1024 * 1024;

/// File extension of cached covers (the real format is read from the bytes).
const EXTENSION: &str = "img";

/// Why a cover could not be had.
#[derive(Debug, Error)]
pub enum CoverError {
    /// The video id has characters a YouTube id never has, so it cannot be
    /// used as a file name safely.
    #[error("not a YouTube video id: {0:?}")]
    BadVideoId(String),
    /// Only `https://` covers are downloaded.
    #[error("cover URL is not https: {0:?}")]
    NotHttps(String),
    /// The download failed.
    #[error("cover download failed: {0}")]
    Download(#[from] FetchError),
    /// The cache folder could not be read or written.
    #[error("cover cache: {0}")]
    Io(#[from] io::Error),
    /// The bytes are not an image this build can read (JPEG or PNG).
    #[error("cover is not a readable image: {0}")]
    Decode(#[from] image::ImageError),
}

/// A song's cover: the image file's bytes, plus a small picture for menus.
#[derive(Debug, Clone, PartialEq)]
pub struct Cover {
    video_id: String,
    bytes: Vec<u8>,
    mime_type: &'static str,
    /// [`MENU_ICON_SIZE`] square, RGBA, 4 bytes per pixel, rows top to bottom.
    menu_rgba: Vec<u8>,
}

impl Cover {
    /// Check that `bytes` is an image and make the menu picture.
    ///
    /// # Errors
    ///
    /// Returns [`CoverError::Decode`] if `bytes` is not a JPEG or PNG.
    fn decode(video_id: &str, bytes: Vec<u8>) -> Result<Self, CoverError> {
        let format = image::guess_format(&bytes)?;
        let picture = image::load_from_memory_with_format(&bytes, format)?;
        // `resize_to_fill` crops to a square first, so a 16:9 video
        // thumbnail is not squashed. Triangle (bilinear) filtering is plenty
        // for a picture this small.
        let menu_rgba = picture
            .resize_to_fill(MENU_ICON_SIZE, MENU_ICON_SIZE, FilterType::Triangle)
            .into_rgba8()
            .into_raw();
        Ok(Self {
            video_id: video_id.to_owned(),
            bytes,
            mime_type: format.to_mime_type(),
            menu_rgba,
        })
    }

    /// The video this is the cover of.
    pub fn video_id(&self) -> &str {
        &self.video_id
    }

    /// The image file's bytes, as downloaded.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The image's MIME type, e.g. `"image/jpeg"`.
    pub fn mime_type(&self) -> &'static str {
        self.mime_type
    }

    /// Split into the parts the app hands out: the file's bytes, its MIME
    /// type, and the menu picture. Moves the data instead of copying it.
    pub fn into_parts(self) -> (Vec<u8>, &'static str, Vec<u8>) {
        (self.bytes, self.mime_type, self.menu_rgba)
    }

    /// The menu picture: [`MENU_ICON_SIZE`] square RGBA pixels.
    pub fn menu_icon(&self) -> &[u8] {
        &self.menu_rgba
    }
}

/// The folder of downloaded covers.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverCache {
    dir: PathBuf,
    max_files: usize,
}

impl CoverCache {
    /// A cache in `dir` that keeps at most `max_files` covers. The folder is
    /// created on first use.
    pub fn new(dir: PathBuf, max_files: usize) -> Self {
        Self { dir, max_files }
    }

    /// The user's cache folder for covers, or `None` if the OS has none.
    pub fn default_dir() -> Option<PathBuf> {
        dirs::cache_dir().map(|d| d.join(crate::config::APP_DIR_NAME).join("covers"))
    }

    /// The file `video_id`'s cover is kept in, if it is cached (for a
    /// notification's picture, which the system reads from a file).
    ///
    /// # Arguments
    ///
    /// * `video_id` - The cover's key, as given to [`CoverCache::get`]
    ///
    /// # Returns
    ///
    /// The path, or `None` if the id is not a safe file name or the cover
    /// is not cached.
    pub fn cached_path(&self, video_id: &str) -> Option<PathBuf> {
        let path = self.dir.join(format!("{video_id}.{EXTENSION}"));
        (is_video_id(video_id) && path.is_file()).then_some(path)
    }

    /// The cover of `video_id`: from the cache folder if it is there,
    /// otherwise downloaded from `url` and saved.
    ///
    /// Blocking (disk and network): call it from a background thread.
    ///
    /// # Errors
    ///
    /// * [`CoverError::BadVideoId`] for an id that is not safe as a file name.
    /// * [`CoverError::NotHttps`] if the cover must be downloaded and `url`
    ///   is not `https://`.
    /// * [`CoverError::Download`], [`CoverError::Decode`] if the download
    ///   fails or is not an image.
    /// * [`CoverError::Io`] if a downloaded cover cannot be saved.
    pub fn get(
        &self,
        video_id: &str,
        url: &str,
        download: &impl Fetch,
    ) -> Result<Cover, CoverError> {
        if !is_video_id(video_id) {
            return Err(CoverError::BadVideoId(video_id.to_owned()));
        }
        let path = self.dir.join(format!("{video_id}.{EXTENSION}"));
        if let Some(cover) = self.cached(video_id, &path) {
            return Ok(cover);
        }
        if !url.starts_with("https://") {
            return Err(CoverError::NotHttps(url.to_owned()));
        }
        let cover = Cover::decode(video_id, download.get(url, MAX_DOWNLOAD_BYTES)?)?;
        self.store(&path, cover.bytes())?;
        Ok(cover)
    }

    /// The cached cover at `path`, if there is a readable one. A damaged
    /// file is deleted so it is downloaded again.
    fn cached(&self, video_id: &str, path: &Path) -> Option<Cover> {
        let bytes = fs::read(path).ok()?;
        match Cover::decode(video_id, bytes) {
            Ok(cover) => {
                // Mark it as just used, for the least-recently-used cleanup.
                // Failing only makes it a little more likely to be removed.
                let _ = fs::File::options()
                    .write(true)
                    .open(path)
                    .and_then(|f| f.set_modified(SystemTime::now()));
                Some(cover)
            }
            Err(_) => {
                let _ = fs::remove_file(path);
                None
            }
        }
    }

    /// Save `bytes` at `path`, then remove the oldest covers over the limit.
    fn store(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        // Written to a unique temporary name and then renamed, so a reader
        // (or a second download of the same song) never sees half a file.
        static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(&self.dir)?;
        let temp =
            path.with_extension(format!("{}.tmp", NEXT_TEMP.fetch_add(1, Ordering::Relaxed)));
        fs::write(&temp, bytes)?;
        if let Err(e) = fs::rename(&temp, path) {
            let _ = fs::remove_file(&temp);
            return Err(e);
        }
        self.prune()
    }

    /// Remove the least recently used covers until at most `max_files` remain.
    fn prune(&self) -> io::Result<()> {
        let mut files: Vec<(SystemTime, PathBuf)> = fs::read_dir(&self.dir)?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                if path.extension()? != EXTENSION {
                    return None;
                }
                Some((entry.metadata().ok()?.modified().ok()?, path))
            })
            .collect();
        let excess = files.len().saturating_sub(self.max_files);
        if excess == 0 {
            return Ok(());
        }
        // Only the `excess` oldest need to be found, not a full sort:
        // `select_nth_unstable` puts the oldest `excess` in front in O(n).
        files.select_nth_unstable(excess - 1);
        for (_, path) in &files[..excess] {
            let _ = fs::remove_file(path);
        }
        Ok(())
    }
}

/// YouTube video ids are 11 characters of `A-Z a-z 0-9 - _`; allow a little
/// more in case that grows, but never anything that means something in a path.
fn is_video_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Serves one fixed body and counts the calls.
    struct FakeDownload {
        body: Vec<u8>,
        calls: Cell<u32>,
    }

    impl FakeDownload {
        fn new(body: Vec<u8>) -> Self {
            Self {
                body,
                calls: Cell::new(0),
            }
        }
    }

    impl Fetch for FakeDownload {
        fn get_into(
            &self,
            _url: &str,
            limit: u64,
            sink: &mut dyn io::Write,
        ) -> Result<u64, FetchError> {
            self.calls.set(self.calls.get() + 1);
            assert_eq!(limit, MAX_DOWNLOAD_BYTES);
            sink.write_all(&self.body)?;
            Ok(self.body.len() as u64)
        }
    }

    /// A small PNG, 64x36 (16:9), all one colour.
    fn png() -> Vec<u8> {
        let picture = image::RgbaImage::from_pixel(64, 36, image::Rgba([200, 10, 20, 255]));
        let mut out = io::Cursor::new(Vec::new());
        picture
            .write_to(&mut out, image::ImageFormat::Png)
            .expect("encode test PNG");
        out.into_inner()
    }

    /// A fresh, empty folder for one test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tuneforge-covers-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    const URL: &str = "https://img.example/x.png";

    #[test]
    fn downloads_once_then_reads_the_cache() {
        let dir = temp_dir("once");
        let cache = CoverCache::new(dir.clone(), 10);
        let fake = FakeDownload::new(png());

        let first = cache.get("abcDEF12_-x", URL, &fake).expect("downloaded");
        let second = cache.get("abcDEF12_-x", URL, &fake).expect("cached");

        assert_eq!(fake.calls.get(), 1);
        assert_eq!(first, second);
        assert_eq!(first.video_id(), "abcDEF12_-x");
        assert_eq!(first.mime_type(), "image/png");
        assert_eq!(first.bytes(), png().as_slice());
        let size = MENU_ICON_SIZE as usize;
        assert_eq!(first.menu_icon().len(), size * size * 4);
        assert_eq!(&first.menu_icon()[..4], &[200, 10, 20, 255]);
        assert!(dir.join("abcDEF12_-x.img").is_file());
        assert_eq!(
            cache.cached_path("abcDEF12_-x"),
            Some(dir.join("abcDEF12_-x.img"))
        );
        assert_eq!(cache.cached_path("notCached01"), None);
        assert_eq!(cache.cached_path("../escape"), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn keeps_only_the_most_recently_used() {
        let dir = temp_dir("prune");
        let cache = CoverCache::new(dir.clone(), 2);
        let fake = FakeDownload::new(png());
        let ago = |secs| SystemTime::now() - std::time::Duration::from_secs(secs);

        cache.get("a", URL, &fake).expect("a");
        cache.get("b", URL, &fake).expect("b");
        // Make "a" the older one, then use it again so "b" is the oldest.
        for (id, secs) in [("a", 200), ("b", 100)] {
            fs::File::options()
                .write(true)
                .open(dir.join(format!("{id}.img")))
                .and_then(|f| f.set_modified(ago(secs)))
                .expect("set time");
        }
        cache.get("a", URL, &fake).expect("a again");
        cache.get("c", URL, &fake).expect("c");

        let mut left: Vec<String> = fs::read_dir(&dir)
            .expect("dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["a.img", "c.img"]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn refuses_unsafe_ids_urls_and_non_images() {
        let dir = temp_dir("refuse");
        let cache = CoverCache::new(dir.clone(), 10);
        let fake = FakeDownload::new(png());

        for id in ["", "../evil", "a/b", "a.b", "c:"] {
            assert!(matches!(
                cache.get(id, URL, &fake),
                Err(CoverError::BadVideoId(_))
            ));
        }
        assert!(matches!(
            cache.get("abc", "http://img.example/x.png", &fake),
            Err(CoverError::NotHttps(_))
        ));
        assert_eq!(fake.calls.get(), 0);

        let not_image = FakeDownload::new(b"<html>".to_vec());
        assert!(matches!(
            cache.get("abc", URL, &not_image),
            Err(CoverError::Decode(_))
        ));
        assert!(!dir.join("abc.img").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_damaged_cache_file_is_downloaded_again() {
        let dir = temp_dir("damaged");
        fs::create_dir_all(&dir).expect("dir");
        fs::write(dir.join("abc.img"), b"half a file").expect("write");
        let cache = CoverCache::new(dir.clone(), 10);
        let fake = FakeDownload::new(png());

        let cover = cache.get("abc", URL, &fake).expect("downloaded again");

        assert_eq!(fake.calls.get(), 1);
        assert_eq!(cover.bytes(), png().as_slice());
        let _ = fs::remove_dir_all(dir);
    }
}
