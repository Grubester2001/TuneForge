//! Programs TuneForge fetches and keeps up to date itself: yt-dlp and ffmpeg.
//!
//! NEW IN THIS PORT. The downloader (src/downloader.rs) needs yt-dlp, and
//! ffmpeg for converting and joining files. Rather than asking the user to
//! install them, TuneForge keeps its own copies in its data folder
//! (`%LOCALAPPDATA%\tuneforge\<tool>` on Windows, `~/.local/share/tuneforge/<tool>`
//! on Linux):
//!
//! * [`ManagedTool::ensure`] fetches the official build for this system
//!   from the tool's GitHub releases and checks it against the release's
//!   published SHA-256 checksums before keeping it.
//! * Now and then (yt-dlp daily, ffmpeg monthly; see [`Tool`]) it fetches
//!   the checksum list again and replaces the copy if the release changed.
//!   YouTube changes often and an old yt-dlp soon stops working; ffmpeg
//!   rarely matters, and its builds are large.
//! * Without a network, an existing copy is used as it is.
//! * yt-dlp is a single program. ffmpeg comes as an archive (zip on
//!   Windows, tar.xz on Linux), from which only the `bin` folder is kept
//!   (`ffmpeg`, `ffprobe` and, on Windows, their DLLs).
//!
//! An update is unpacked into a staging folder that replaces the old copy
//! only once it is complete, so a half-finished update is never run.
//!
//! TESTING: downloads go through [`Fetch`], so tests use a fake server and
//! a temporary folder.

use crate::http::{Fetch, FetchError};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use thiserror::Error;

/// Time allowed for downloading a tool on a slow connection.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Largest download accepted (ffmpeg's biggest build is about 210 MB).
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// Largest checksum list accepted (they are a few KB).
const MAX_SUMS_BYTES: u64 = 64 * 1024;

/// File whose modified time records the last check for an update.
const CHECK_MARKER: &str = "last-check";

/// File holding the SHA-256 of the release file the copy was made from.
const INSTALLED_RECORD: &str = "installed.sha256";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Why a tool could not be made ready.
#[derive(Debug, Error)]
pub enum InstallError {
    /// The tool publishes no build for this system.
    #[error("{0} has no ready-made build for this system; install it yourself")]
    Unsupported(&'static str),
    /// There is no folder for TuneForge's data.
    #[error("no folder to keep {0} in")]
    NoDataFolder(&'static str),
    /// A download failed.
    #[error("could not download {tool}: {source}")]
    Fetch {
        /// The tool.
        tool: &'static str,
        /// What went wrong.
        #[source]
        source: FetchError,
    },
    /// The checksum list does not mention this system's build.
    #[error("the checksum list has no entry for {0}")]
    NotListed(&'static str),
    /// The download is not the file the release published.
    #[error("the downloaded {0} does not match its published checksum, so it was not used")]
    BadChecksum(&'static str),
    /// The archive does not contain the program.
    #[error("the {0} download does not contain the program")]
    NoProgram(&'static str),
    /// The copy could not be saved or unpacked.
    #[error("could not save {tool}: {source}")]
    Io {
        /// The tool.
        tool: &'static str,
        /// What went wrong.
        #[source]
        source: io::Error,
    },
}

/// How a tool's release file is packaged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Package {
    /// The file is the program itself.
    Program,
    /// A zip archive; its `bin` folder is kept.
    Zip,
    /// A tar.xz archive; its `bin` folder is kept.
    TarXz,
}

/// A tool TuneForge can fetch: where from, and what to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tool {
    /// Its name, also the name of its folder.
    pub name: &'static str,
    /// The release folder URL (holding the file and the checksum list).
    pub releases: &'static str,
    /// The checksum list's file name.
    pub sums: &'static str,
    /// The release file for this system.
    pub asset: &'static str,
    /// How the release file is packaged.
    pub package: Package,
    /// The program's file name in the copy.
    pub program: &'static str,
    /// How often to look for a newer release.
    pub check_every: Duration,
}

impl Tool {
    /// yt-dlp, from its latest release, checked daily. `None` where it
    /// publishes no build.
    pub fn yt_dlp() -> Option<Tool> {
        let asset = if cfg!(all(windows, target_arch = "x86_64")) {
            "yt-dlp.exe"
        } else if cfg!(all(windows, target_arch = "aarch64")) {
            "yt-dlp_arm64.exe"
        } else if cfg!(all(windows, target_arch = "x86")) {
            "yt-dlp_x86.exe"
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            "yt-dlp_linux"
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            "yt-dlp_linux_aarch64"
        } else if cfg!(target_os = "macos") {
            "yt-dlp_macos"
        } else {
            return None;
        };
        Some(Tool {
            name: "yt-dlp",
            releases: "https://github.com/yt-dlp/yt-dlp/releases/latest/download",
            sums: "SHA2-256SUMS",
            asset,
            package: Package::Program,
            program: asset,
            check_every: DAY,
        })
    }

    /// ffmpeg (with ffprobe), from yt-dlp's FFmpeg builds, which yt-dlp
    /// recommends; checked monthly. Windows gets the "shared" build (92 MB
    /// instead of 206 MB). `None` where there is no build.
    pub fn ffmpeg() -> Option<Tool> {
        let (asset, package) = if cfg!(all(windows, target_arch = "x86_64")) {
            ("ffmpeg-master-latest-win64-gpl-shared.zip", Package::Zip)
        } else if cfg!(all(windows, target_arch = "aarch64")) {
            ("ffmpeg-master-latest-winarm64-gpl-shared.zip", Package::Zip)
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            ("ffmpeg-master-latest-linux64-gpl.tar.xz", Package::TarXz)
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            ("ffmpeg-master-latest-linuxarm64-gpl.tar.xz", Package::TarXz)
        } else {
            return None;
        };
        Some(Tool {
            name: "ffmpeg",
            releases: "https://github.com/yt-dlp/FFmpeg-Builds/releases/latest/download",
            sums: "checksums.sha256",
            asset,
            package,
            program: if cfg!(windows) {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            },
            check_every: 30 * DAY,
        })
    }
}

/// The SHA-256 a checksum list (`<hex>  <file name>` per line) gives for
/// `asset`, in lowercase hex.
pub fn listed_hash(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.trim().split_once(char::is_whitespace)?;
        // A leading `*` marks binary mode in some checksum tools.
        (name.trim().trim_start_matches('*') == asset).then(|| hash.to_ascii_lowercase())
    })
}

/// Lowercase hex of a SHA-256 digest.
fn to_hex(digest: &[u8]) -> String {
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        // Writing to a String cannot fail.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// The file name to keep for an archive entry at `path`: the last part, if
/// the entry sits directly in a `bin` folder. Anything else (documentation,
/// headers, odd paths such as `..`) is skipped.
pub fn bin_file_name(path: &str) -> Option<&str> {
    let mut parts = path.rsplit(['/', '\\']);
    let name = parts.next()?;
    let in_bin = parts.next() == Some("bin");
    (in_bin && !name.is_empty() && name != "." && name != "..").then_some(name)
}

/// A tool's copy in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedTool {
    tool: Tool,
    dir: PathBuf,
}

impl ManagedTool {
    /// `tool`'s copy in TuneForge's data folder.
    ///
    /// # Errors
    ///
    /// [`InstallError::NoDataFolder`] if there is no data folder.
    pub fn in_data_folder(tool: Tool) -> Result<Self, InstallError> {
        let base = dirs::data_local_dir().ok_or(InstallError::NoDataFolder(tool.name))?;
        Ok(Self::new(
            tool,
            base.join(crate::config::APP_DIR_NAME).join(tool.name),
        ))
    }

    /// `tool`'s copy in `dir`.
    pub fn new(tool: Tool, dir: PathBuf) -> Self {
        Self { tool, dir }
    }

    /// The folder holding the copy.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The program's path (it may not exist yet).
    pub fn program(&self) -> PathBuf {
        self.dir.join(self.tool.program)
    }

    /// The program, ready to run: fetched if missing, replaced if the
    /// release changed (checked at most every [`Tool::check_every`]).
    /// `on_fetch` is called just before the release file itself is
    /// downloaded, which takes a while.
    ///
    /// If the check or the update fails but a copy exists, the copy is used.
    ///
    /// # Errors
    ///
    /// Returns [`InstallError`] if there is no usable copy afterwards.
    pub fn ensure(
        &self,
        fetch: &impl Fetch,
        now: SystemTime,
        on_fetch: impl FnOnce(),
    ) -> Result<PathBuf, InstallError> {
        let program = self.program();
        let installed = program.is_file();
        if installed && self.checked_since(now - self.tool.check_every) {
            return Ok(program);
        }
        match self.refresh(fetch, installed, on_fetch) {
            Ok(()) => Ok(program),
            Err(e) if installed => {
                eprintln!("[tools] keeping the current {}: {e}", self.tool.name);
                Ok(program)
            }
            Err(e) => Err(e),
        }
    }

    /// Whether the last check was after `time`.
    fn checked_since(&self, time: SystemTime) -> bool {
        fs::metadata(self.dir.join(CHECK_MARKER))
            .and_then(|m| m.modified())
            .is_ok_and(|checked| checked > time)
    }

    /// Compare the copy with the release, replace it if they differ, and
    /// record the check.
    fn refresh(
        &self,
        fetch: &impl Fetch,
        installed: bool,
        on_fetch: impl FnOnce(),
    ) -> Result<(), InstallError> {
        let tool = self.tool;
        let sums = fetch
            .get(&self.url(tool.sums), MAX_SUMS_BYTES)
            .map_err(|source| self.fetch_error(source))?;
        let expected = listed_hash(&String::from_utf8_lossy(&sums), tool.asset)
            .ok_or(InstallError::NotListed(tool.asset))?;
        let recorded = fs::read_to_string(self.dir.join(INSTALLED_RECORD)).ok();
        if !(installed && recorded.as_deref().map(str::trim) == Some(expected.as_str())) {
            on_fetch();
            // Downloaded next to the copy, so it can be renamed into place.
            let download = self.dir.with_extension("download");
            let result = self
                .download_checked(fetch, &download, &expected)
                .and_then(|()| self.install(&download, &expected));
            let _ = fs::remove_file(&download);
            result?;
            eprintln!(
                "[tools] installed the latest {} in {}",
                tool.name,
                self.dir.display()
            );
        }
        fs::write(self.dir.join(CHECK_MARKER), b"").map_err(|source| self.io(source))
    }

    /// The URL of a file in the tool's release.
    fn url(&self, file: &str) -> String {
        format!("{}/{file}", self.tool.releases)
    }

    fn fetch_error(&self, source: FetchError) -> InstallError {
        InstallError::Fetch {
            tool: self.tool.name,
            source,
        }
    }

    /// Download the release file into `path`, hashing it as it arrives (it
    /// is never held in memory whole), and check it is the file the
    /// checksum list names.
    fn download_checked(
        &self,
        fetch: &impl Fetch,
        path: &Path,
        expected: &str,
    ) -> Result<(), InstallError> {
        let url = self.url(self.tool.asset);
        download_verified(fetch, &url, MAX_DOWNLOAD_BYTES, path, expected).map_err(|e| match e {
            VerifyError::Fetch(source) => self.fetch_error(source),
            VerifyError::Io(source) => self.io(source),
            VerifyError::BadChecksum => InstallError::BadChecksum(self.tool.name),
        })
    }

    fn io(&self, source: io::Error) -> InstallError {
        InstallError::Io {
            tool: self.tool.name,
            source,
        }
    }

    /// Unpack the downloaded `file` into a staging folder, then swap it in
    /// for the copy.
    fn install(&self, file: &Path, hash: &str) -> Result<(), InstallError> {
        let staging = self.dir.with_extension("new");
        let old = self.dir.with_extension("old");
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).map_err(|e| self.io(e))?;
        let unpacked = self.unpack(file, &staging).and_then(|()| {
            if staging.join(self.tool.program).is_file() {
                Ok(())
            } else {
                Err(InstallError::NoProgram(self.tool.name))
            }
        });
        if let Err(e) = unpacked {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
        fs::write(staging.join(INSTALLED_RECORD), hash).map_err(|e| self.io(e))?;
        let _ = fs::remove_dir_all(&old);
        if self.dir.exists() {
            fs::rename(&self.dir, &old).map_err(|e| self.io(e))?;
        }
        fs::rename(&staging, &self.dir).map_err(|e| self.io(e))?;
        let _ = fs::remove_dir_all(&old);
        Ok(())
    }

    /// Put the release `file`'s program(s) into `into`.
    fn unpack(&self, file: &Path, into: &Path) -> Result<(), InstallError> {
        match self.tool.package {
            Package::Program => {
                let program = into.join(self.tool.program);
                fs::rename(file, &program)
                    .and_then(|()| make_runnable(&program))
                    .map_err(|e| self.io(e))
            }
            #[cfg(windows)]
            Package::Zip => unzip_bin(file, into).map_err(|e| self.io(e)),
            #[cfg(not(windows))]
            Package::TarXz => untar_xz_bin(file, into).map_err(|e| self.io(e)),
            // The other system's archive type is never fetched here.
            #[cfg(windows)]
            Package::TarXz => Err(InstallError::Unsupported(self.tool.name)),
            #[cfg(not(windows))]
            Package::Zip => Err(InstallError::Unsupported(self.tool.name)),
        }
    }
}

/// Why [`download_verified`] failed.
#[derive(Debug, Error)]
pub enum VerifyError {
    /// The download failed.
    #[error("download failed: {0}")]
    Fetch(#[from] FetchError),
    /// The file could not be written.
    #[error("cannot save the download: {0}")]
    Io(#[from] io::Error),
    /// The file is not the one the checksum list names.
    #[error("the download does not match its published checksum")]
    BadChecksum,
}

/// Download `url` (at most `limit` bytes) into the file `path`, hashing it
/// as it arrives (it is never held in memory whole), and check that its
/// SHA-256 is `expected` (lowercase hex). Shared by TuneForge's tools and its
/// own updates.
///
/// # Errors
///
/// Returns [`VerifyError`]; the file is left for the caller to remove.
pub fn download_verified(
    fetch: &impl Fetch,
    url: &str,
    limit: u64,
    path: &Path,
    expected: &str,
) -> Result<(), VerifyError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut sink = HashingWriter {
        inner: io::BufWriter::new(fs::File::create(path)?),
        hasher: Sha256::new(),
    };
    fetch.get_into(url, limit, &mut sink)?;
    sink.inner.flush()?;
    if to_hex(&sink.hasher.finalize()) == expected {
        Ok(())
    } else {
        Err(VerifyError::BadChecksum)
    }
}

/// A writer that also hashes everything written through it.
struct HashingWriter<W> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hasher.update(&buf[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Make a program file runnable (on Linux, mode 755; Windows needs nothing).
fn make_runnable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Copy the files in a zip archive's `bin` folder into `into`.
#[cfg(windows)]
fn unzip_bin(archive: &Path, into: &Path) -> io::Result<()> {
    let mut archive = zip::ZipArchive::new(fs::File::open(archive)?).map_err(io::Error::other)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(io::Error::other)?;
        if !entry.is_file() {
            continue;
        }
        let path = entry.name().map_err(io::Error::other)?.into_owned();
        if let Some(name) = bin_file_name(&path) {
            let mut file = fs::File::create(into.join(name))?;
            io::copy(&mut entry, &mut file)?;
        }
    }
    Ok(())
}

/// Copy the files in a tar.xz archive's `bin` folder into `into`. The
/// archive is decompressed while it is read, never held in memory.
#[cfg(not(windows))]
fn untar_xz_bin(archive: &Path, into: &Path) -> io::Result<()> {
    let compressed = io::BufReader::new(fs::File::open(archive)?);
    let mut archive = tar::Archive::new(liblzma::read::XzDecoder::new(compressed));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?.to_string_lossy().into_owned();
        if let Some(name) = bin_file_name(&path) {
            let target = into.join(name);
            io::copy(&mut entry, &mut fs::File::create(&target)?)?;
            make_runnable(&target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const RELEASES: &str = "https://releases.example";

    fn test_tool(package: Package, asset: &'static str, program: &'static str) -> Tool {
        Tool {
            name: "tool",
            releases: RELEASES,
            sums: "SUMS",
            asset,
            package,
            program,
            check_every: DAY,
        }
    }

    /// A release server in memory: file name to contents. Records requests.
    #[derive(Default)]
    struct FakeRelease {
        files: RefCell<Vec<(String, Vec<u8>)>>,
        requests: RefCell<Vec<String>>,
    }

    impl FakeRelease {
        /// A release of `asset` with a matching (or, with `listed`, a
        /// different) checksum.
        fn with(asset: &str, contents: &[u8], listed: Option<&[u8]>) -> Self {
            let release = Self::default();
            release.publish(asset, contents, listed);
            release
        }

        fn publish(&self, asset: &str, contents: &[u8], listed: Option<&[u8]>) {
            let hash = to_hex(&Sha256::digest(listed.unwrap_or(contents)));
            *self.files.borrow_mut() = vec![
                (
                    "SUMS".into(),
                    format!("0000  other.zip\n{hash}  {asset}\n").into_bytes(),
                ),
                (asset.into(), contents.to_vec()),
            ];
        }

        fn downloads_of(&self, name: &str) -> usize {
            let url = format!("{RELEASES}/{name}");
            self.requests.borrow().iter().filter(|r| **r == url).count()
        }
    }

    impl Fetch for FakeRelease {
        fn get_into(
            &self,
            url: &str,
            _limit: u64,
            sink: &mut dyn Write,
        ) -> Result<u64, FetchError> {
            self.requests.borrow_mut().push(url.to_owned());
            let files = self.files.borrow();
            let (_, bytes) = files
                .iter()
                .find(|(name, _)| url == format!("{RELEASES}/{name}"))
                .ok_or_else(|| FetchError::from(ureq::Error::StatusCode(404)))?;
            sink.write_all(bytes)?;
            Ok(bytes.len() as u64)
        }
    }

    /// A tool copy in a fresh, empty folder.
    fn managed(name: &str, tool: Tool) -> ManagedTool {
        let dir =
            std::env::temp_dir().join(format!("tuneforge-tools-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(dir.with_extension("new"));
        ManagedTool::new(tool, dir)
    }

    fn later(days: u32) -> SystemTime {
        SystemTime::now() + DAY * days
    }

    #[test]
    fn checksum_lists_are_read_by_file_name() {
        let sums = "ABC123  yt-dlp.exe\nfff *yt-dlp_linux\n\n";
        assert_eq!(listed_hash(sums, "yt-dlp.exe").as_deref(), Some("abc123"));
        assert_eq!(listed_hash(sums, "yt-dlp_linux").as_deref(), Some("fff"));
        assert_eq!(listed_hash(sums, "yt-dlp"), None);
        assert_eq!(
            to_hex(&Sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn only_files_directly_in_bin_are_kept() {
        assert_eq!(
            bin_file_name("ffmpeg-x-win64/bin/ffmpeg.exe"),
            Some("ffmpeg.exe")
        );
        assert_eq!(
            bin_file_name("ffmpeg-x/bin/avcodec-62.dll"),
            Some("avcodec-62.dll")
        );
        assert_eq!(
            bin_file_name(r"ffmpeg-x\bin\ffprobe.exe"),
            Some("ffprobe.exe")
        );
        assert_eq!(bin_file_name("ffmpeg-x/bin/"), None);
        assert_eq!(bin_file_name("ffmpeg-x/doc/ffmpeg.html"), None);
        assert_eq!(bin_file_name("ffmpeg-x/LICENSE.txt"), None);
        assert_eq!(bin_file_name("bin/.."), None);
        assert_eq!(bin_file_name("ffmpeg"), None);
    }

    #[test]
    fn the_first_use_downloads_and_then_checks_only_now_and_then() {
        let copy = managed("first", test_tool(Package::Program, "tool.bin", "tool.bin"));
        let release = FakeRelease::with("tool.bin", b"v1", None);
        let mut fetched = 0;

        let program = copy
            .ensure(&release, SystemTime::now(), || fetched += 1)
            .expect("installed");
        assert_eq!(program, copy.program());
        assert_eq!(fs::read(&program).expect("program"), b"v1");
        assert_eq!(fetched, 1);

        // Within the interval: no request at all.
        copy.ensure(&release, SystemTime::now(), || fetched += 1)
            .expect("ready");
        assert_eq!(release.requests.borrow().len(), 2);

        // Later, unchanged release: only the checksum list is fetched.
        copy.ensure(&release, later(2), || fetched += 1)
            .expect("ready");
        assert_eq!(release.downloads_of("tool.bin"), 1);
        assert_eq!(release.downloads_of("SUMS"), 2);

        // A new release replaces the copy.
        release.publish("tool.bin", b"v2", None);
        copy.ensure(&release, later(4), || fetched += 1)
            .expect("updated");
        assert_eq!(fs::read(copy.program()).expect("program"), b"v2");
        assert_eq!(fetched, 2);
        assert!(!copy.dir().with_extension("old").exists());
        let _ = fs::remove_dir_all(copy.dir());
    }

    #[test]
    fn the_hashing_writer_hashes_what_it_writes() {
        let mut sink = HashingWriter {
            inner: Vec::new(),
            hasher: Sha256::new(),
        };
        sink.write_all(b"ab").expect("write");
        sink.write_all(b"c").expect("write");
        assert_eq!(sink.inner, b"abc");
        assert_eq!(
            to_hex(&sink.hasher.finalize()),
            to_hex(&Sha256::digest(b"abc"))
        );
    }

    #[test]
    fn a_download_that_does_not_match_its_checksum_is_refused() {
        let copy = managed("bad", test_tool(Package::Program, "tool.bin", "tool.bin"));
        let release = FakeRelease::with("tool.bin", b"tampered", Some(b"original"));

        let error = copy
            .ensure(&release, SystemTime::now(), || {})
            .expect_err("refused");

        assert!(matches!(error, InstallError::BadChecksum(_)), "{error}");
        assert!(!copy.program().exists());
        // The refused download is not left behind.
        assert!(!copy.dir().with_extension("download").exists());
    }

    #[test]
    fn without_a_network_an_existing_copy_is_kept() {
        let tool = test_tool(Package::Program, "tool.bin", "tool.bin");
        let copy = managed("offline", tool);
        copy.ensure(
            &FakeRelease::with("tool.bin", b"v1", None),
            SystemTime::now(),
            || {},
        )
        .expect("installed");
        let offline = FakeRelease::default();

        let program = copy.ensure(&offline, later(3), || {}).expect("old copy");

        assert_eq!(fs::read(program).expect("program"), b"v1");
        // With no copy at all, the error comes through.
        let empty = managed("offline-empty", tool);
        assert!(matches!(
            empty.ensure(&offline, SystemTime::now(), || {}),
            Err(InstallError::Fetch { .. })
        ));
        let _ = fs::remove_dir_all(copy.dir());
    }

    /// A zip archive with the layout of an ffmpeg build.
    #[cfg(windows)]
    fn ffmpeg_zip() -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (path, contents) in [
            ("ffmpeg-x/bin/ffmpeg.exe", "ffmpeg"),
            ("ffmpeg-x/bin/ffprobe.exe", "ffprobe"),
            ("ffmpeg-x/bin/avcodec.dll", "dll"),
            ("ffmpeg-x/doc/ffmpeg.html", "doc"),
        ] {
            zip.start_file(path, options).expect("entry");
            zip.write_all(contents.as_bytes()).expect("write");
        }
        zip.finish().expect("zip").into_inner()
    }

    /// A tar.xz archive with the layout of an ffmpeg build.
    #[cfg(not(windows))]
    fn ffmpeg_tar_xz() -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (path, contents) in [
            ("ffmpeg-x/bin/ffmpeg", "ffmpeg"),
            ("ffmpeg-x/bin/ffprobe", "ffprobe"),
            ("ffmpeg-x/doc/ffmpeg.html", "doc"),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, path, contents.as_bytes())
                .expect("entry");
        }
        let tar = tar.into_inner().expect("tar");
        let mut xz = Vec::new();
        io::copy(
            &mut liblzma::read::XzEncoder::new(tar.as_slice(), 6),
            &mut xz,
        )
        .expect("xz");
        xz
    }

    #[test]
    fn archives_keep_only_their_bin_folder() {
        #[cfg(windows)]
        let (package, asset, program, archive, kept) = (
            Package::Zip,
            "ffmpeg.zip",
            "ffmpeg.exe",
            ffmpeg_zip(),
            vec!["avcodec.dll", "ffmpeg.exe", "ffprobe.exe"],
        );
        #[cfg(not(windows))]
        let (package, asset, program, archive, kept) = (
            Package::TarXz,
            "ffmpeg.tar.xz",
            "ffmpeg",
            ffmpeg_tar_xz(),
            vec!["ffmpeg", "ffprobe"],
        );
        let copy = managed("archive", test_tool(package, asset, program));
        let release = FakeRelease::with(asset, &archive, None);

        let ffmpeg = copy
            .ensure(&release, SystemTime::now(), || {})
            .expect("unpacked");

        assert_eq!(fs::read(ffmpeg).expect("ffmpeg"), b"ffmpeg");
        let mut files: Vec<String> = fs::read_dir(copy.dir())
            .expect("dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .filter(|name| name != CHECK_MARKER && name != INSTALLED_RECORD)
            .collect();
        files.sort();
        assert_eq!(files, kept);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(copy.dir().join("ffprobe"))
                .expect("ffprobe")
                .permissions();
            assert_eq!(mode.mode() & 0o777, 0o755);
        }
        let _ = fs::remove_dir_all(copy.dir());
    }

    #[test]
    fn an_archive_without_the_program_is_refused() {
        #[cfg(windows)]
        let (package, archive) = (Package::Zip, ffmpeg_zip());
        #[cfg(not(windows))]
        let (package, archive) = (Package::TarXz, ffmpeg_tar_xz());
        let copy = managed("noprogram", test_tool(package, "a", "missing-program"));
        let release = FakeRelease::with("a", &archive, None);

        let error = copy
            .ensure(&release, SystemTime::now(), || {})
            .expect_err("refused");

        assert!(matches!(error, InstallError::NoProgram(_)), "{error}");
        assert!(!copy.dir().exists());
        assert!(!copy.dir().with_extension("new").exists());
    }

    #[test]
    fn this_system_has_both_tools() {
        // CI runs on Windows x86-64 and Linux x86-64 / ARM64, which all do.
        assert!(Tool::yt_dlp().is_some());
        assert!(Tool::ffmpeg().is_some());
    }
}
