//! perry's own copy of yt-dlp, fetched and kept up to date by perry.
//!
//! NEW IN THIS PORT. Unless a yt-dlp program is set in Settings > Downloads,
//! the downloader (src/downloader.rs) uses a copy perry manages itself:
//!
//! * On the first download, [`ManagedYtDlp::ensure`] fetches the official
//!   build for this system from yt-dlp's latest GitHub release and checks it
//!   against the release's `SHA2-256SUMS` before keeping it, in
//!   `%LOCALAPPDATA%\perry\yt-dlp` (Linux: `~/.local/share/perry/yt-dlp`).
//! * At most once a day, before a download, it fetches the checksum list
//!   again; if the latest release differs from the copy, the new build
//!   replaces it. YouTube changes often, and an old yt-dlp soon stops
//!   working, which is why perry does not ship a fixed copy inside itself.
//! * Without a network, an existing copy is used as it is.
//!
//! TESTING: downloads go through [`Fetch`], so tests use a fake server and
//! a temporary folder.

use crate::http::{Fetch, FetchError};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use thiserror::Error;

/// Where the latest release's files are downloaded from.
pub const LATEST_RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";

/// The release's checksum list.
const SUMS_FILE: &str = "SHA2-256SUMS";

/// How often to look for a newer yt-dlp.
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// File whose modified time records the last check.
const CHECK_MARKER: &str = "last-check";

/// Largest program accepted (the builds are 20 to 45 MB).
const MAX_PROGRAM_BYTES: u64 = 128 * 1024 * 1024;

/// Largest checksum list accepted (it is about 2 KB).
const MAX_SUMS_BYTES: u64 = 64 * 1024;

/// Time allowed for downloading the program on a slow connection.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Why perry's copy of yt-dlp could not be made ready.
#[derive(Debug, Error)]
pub enum InstallError {
    /// yt-dlp publishes no build for this system.
    #[error(
        "yt-dlp has no ready-made build for this system; install it and set its path in Settings > Downloads"
    )]
    Unsupported,
    /// There is no folder for perry's data.
    #[error("no folder to keep yt-dlp in")]
    NoDataFolder,
    /// A download failed.
    #[error("could not download yt-dlp: {0}")]
    Fetch(#[from] FetchError),
    /// The checksum list does not mention this system's build.
    #[error("yt-dlp's checksum list has no entry for {0}")]
    NotListed(&'static str),
    /// The download is not the file the release published.
    #[error("the downloaded yt-dlp does not match its published checksum, so it was not used")]
    BadChecksum,
    /// The copy could not be saved.
    #[error("could not save yt-dlp: {0}")]
    Io(#[from] io::Error),
}

/// The name of yt-dlp's build for this system in its releases, if there is one.
pub const fn asset_name() -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("yt-dlp.exe")
    } else if cfg!(all(windows, target_arch = "aarch64")) {
        Some("yt-dlp_arm64.exe")
    } else if cfg!(all(windows, target_arch = "x86")) {
        Some("yt-dlp_x86.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("yt-dlp_linux")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("yt-dlp_linux_aarch64")
    } else if cfg!(target_os = "macos") {
        Some("yt-dlp_macos")
    } else {
        None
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

/// SHA-256 of a file, read in pieces so a large file is not held in memory.
fn file_hash(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(to_hex(&hasher.finalize()))
}

/// perry's copy of yt-dlp: where it lives and where updates come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedYtDlp {
    dir: PathBuf,
    asset: &'static str,
    releases: String,
}

impl ManagedYtDlp {
    /// The copy for this system, in perry's data folder.
    ///
    /// # Errors
    ///
    /// [`InstallError::Unsupported`] if yt-dlp has no build for this system,
    /// [`InstallError::NoDataFolder`] if there is no data folder.
    pub fn for_this_system() -> Result<Self, InstallError> {
        let asset = asset_name().ok_or(InstallError::Unsupported)?;
        let dir = dirs::data_local_dir()
            .ok_or(InstallError::NoDataFolder)?
            .join("perry")
            .join("yt-dlp");
        Ok(Self::new(dir, asset, LATEST_RELEASE))
    }

    /// A copy of the build `asset` kept in `dir`, updated from `releases`
    /// (a folder URL holding the build and `SHA2-256SUMS`).
    pub fn new(dir: PathBuf, asset: &'static str, releases: &str) -> Self {
        Self {
            dir,
            asset,
            releases: releases.trim_end_matches('/').to_owned(),
        }
    }

    /// The program's path (it may not exist yet).
    pub fn program(&self) -> PathBuf {
        self.dir.join(self.asset)
    }

    /// The program, ready to run: fetched if missing, replaced if a newer
    /// release exists (checked at most once a day). `on_fetch` is called
    /// just before the program itself is downloaded, which takes a while.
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
        if installed && self.checked_since(now - CHECK_INTERVAL) {
            return Ok(program);
        }
        match self.refresh(fetch, installed, on_fetch) {
            Ok(()) => Ok(program),
            Err(e) if installed => {
                eprintln!("[yt-dlp] keeping the current copy: {e}");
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

    /// Compare the copy with the latest release, download that if it
    /// differs, and record the check.
    fn refresh(
        &self,
        fetch: &impl Fetch,
        installed: bool,
        on_fetch: impl FnOnce(),
    ) -> Result<(), InstallError> {
        let sums = fetch.get(&format!("{}/{SUMS_FILE}", self.releases), MAX_SUMS_BYTES)?;
        let expected = listed_hash(&String::from_utf8_lossy(&sums), self.asset)
            .ok_or(InstallError::NotListed(self.asset))?;
        let program = self.program();
        if !(installed && file_hash(&program)? == expected) {
            on_fetch();
            let bytes = fetch.get(
                &format!("{}/{}", self.releases, self.asset),
                MAX_PROGRAM_BYTES,
            )?;
            if to_hex(&Sha256::digest(&bytes)) != expected {
                return Err(InstallError::BadChecksum);
            }
            self.install(&bytes)?;
            eprintln!(
                "[yt-dlp] installed the latest yt-dlp in {}",
                self.dir.display()
            );
        }
        fs::write(self.dir.join(CHECK_MARKER), b"")?;
        Ok(())
    }

    /// Save the program: written under a temporary name, marked runnable
    /// (Linux), then renamed over the old copy, so a half-written file is
    /// never run.
    fn install(&self, bytes: &[u8]) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let temp = self.dir.join(format!("{}.download", self.asset));
        fs::write(&temp, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temp, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(&temp, self.program()).inspect_err(|_| {
            let _ = fs::remove_file(&temp);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const ASSET: &str = "yt-dlp-test.bin";
    const RELEASES: &str = "https://releases.example";

    /// A release server in memory: file name to contents. Records requests.
    #[derive(Default)]
    struct FakeRelease {
        files: RefCell<Vec<(String, Vec<u8>)>>,
        requests: RefCell<Vec<String>>,
    }

    impl FakeRelease {
        /// A release with `program` as the build and a matching (or, with
        /// `listed`, a different) checksum.
        fn with(program: &[u8], listed: Option<&[u8]>) -> Self {
            let release = Self::default();
            release.publish(program, listed);
            release
        }

        fn publish(&self, program: &[u8], listed: Option<&[u8]>) {
            let hash = to_hex(&Sha256::digest(listed.unwrap_or(program)));
            *self.files.borrow_mut() = vec![
                (
                    SUMS_FILE.into(),
                    format!("0000  other.exe\n{hash}  {ASSET}\n").into_bytes(),
                ),
                (ASSET.into(), program.to_vec()),
            ];
        }

        fn downloads_of(&self, name: &str) -> usize {
            let url = format!("{RELEASES}/{name}");
            self.requests.borrow().iter().filter(|r| **r == url).count()
        }
    }

    impl Fetch for FakeRelease {
        fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>, FetchError> {
            self.requests.borrow_mut().push(url.to_owned());
            self.files
                .borrow()
                .iter()
                .find(|(name, _)| url == format!("{RELEASES}/{name}"))
                .map(|(_, bytes)| bytes.clone())
                .ok_or_else(|| FetchError::from(ureq::Error::StatusCode(404)))
        }
    }

    /// A fresh, empty folder for one test.
    fn managed(name: &str) -> ManagedYtDlp {
        let dir = std::env::temp_dir().join(format!("perry-ytdlp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        ManagedYtDlp::new(dir, ASSET, RELEASES)
    }

    fn later(days: u64) -> SystemTime {
        SystemTime::now() + Duration::from_secs(days * 24 * 60 * 60)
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
    fn the_first_use_downloads_and_checks_once_a_day() {
        let copy = managed("first");
        let release = FakeRelease::with(b"v1", None);
        let mut fetched = 0;

        let program = copy
            .ensure(&release, SystemTime::now(), || fetched += 1)
            .expect("installed");
        assert_eq!(program, copy.program());
        assert_eq!(fs::read(&program).expect("program"), b"v1");
        assert_eq!(fetched, 1);

        // Within a day: no request at all.
        copy.ensure(&release, SystemTime::now(), || fetched += 1)
            .expect("ready");
        assert_eq!(release.requests.borrow().len(), 2);

        // A day later, unchanged release: only the checksum list is fetched.
        copy.ensure(&release, later(2), || fetched += 1)
            .expect("ready");
        assert_eq!(release.downloads_of(ASSET), 1);
        assert_eq!(release.downloads_of(SUMS_FILE), 2);

        // A new release replaces the copy.
        release.publish(b"v2", None);
        copy.ensure(&release, later(4), || fetched += 1)
            .expect("updated");
        assert_eq!(fs::read(copy.program()).expect("program"), b"v2");
        assert_eq!(fetched, 2);
        let _ = fs::remove_dir_all(&copy.dir);
    }

    #[test]
    fn a_download_that_does_not_match_its_checksum_is_refused() {
        let copy = managed("bad");
        let release = FakeRelease::with(b"tampered", Some(b"original"));

        let error = copy
            .ensure(&release, SystemTime::now(), || {})
            .expect_err("refused");

        assert!(matches!(error, InstallError::BadChecksum), "{error}");
        assert!(!copy.program().exists());
        let _ = fs::remove_dir_all(&copy.dir);
    }

    #[test]
    fn without_a_network_an_existing_copy_is_kept() {
        let copy = managed("offline");
        copy.ensure(&FakeRelease::with(b"v1", None), SystemTime::now(), || {})
            .expect("installed");
        let offline = FakeRelease::default();

        let program = copy.ensure(&offline, later(3), || {}).expect("old copy");

        assert_eq!(fs::read(program).expect("program"), b"v1");
        // With no copy at all, the error comes through.
        let empty = managed("offline-empty");
        assert!(matches!(
            empty.ensure(&offline, SystemTime::now(), || {}),
            Err(InstallError::Fetch(_))
        ));
        let _ = fs::remove_dir_all(&copy.dir);
    }

    #[test]
    fn this_system_has_a_build() {
        // CI runs on Windows x86-64 and Linux x86-64 / ARM64, which all do.
        assert!(asset_name().is_some());
    }
}
