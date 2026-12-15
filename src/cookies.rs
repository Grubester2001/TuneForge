//! The signed-in YouTube Music session, handed to yt-dlp (opt-in).
//!
//! NEW IN THIS PORT. With `plugins.downloader.useSignIn`, a download uses
//! the account signed in to TuneForge's YouTube Music page, so age-restricted
//! songs download (and Premium audio may be offered). main.rs reads the
//! page's cookies for `music.youtube.com` from the web view (WebView2 or
//! WebKitGTK) at the moment of the download; this module turns them into
//! the Netscape "cookies.txt" format yt-dlp reads (`--cookies`) and writes
//! them to a [`CookieFile`] that only the user can read and that is deleted
//! as soon as the download ends.
//!
//! The cookies are the login itself, so they are kept as secrets
//! ([`SecretString`]: never printed, not even in debug output) and never
//! logged. yt-dlp's documentation warns that YouTube may flag accounts used
//! with download tools, which is why the setting is off by default.

use secrecy::{ExposeSecret, SecretString};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The page whose cookies yt-dlp needs.
pub const YOUTUBE_MUSIC_URL: &str = "https://music.youtube.com";

/// The folder a download's cookie file is kept in meanwhile: TuneForge's
/// per-user data folder.
pub fn cookie_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join(crate::config::APP_DIR_NAME))
}

/// One browser cookie.
#[derive(Debug, Clone)]
pub struct Cookie {
    /// The domain, e.g. `.youtube.com` (a leading dot: subdomains too).
    pub domain: String,
    /// The path, e.g. `/`.
    pub path: String,
    /// The cookie's name.
    pub name: String,
    /// The cookie's value: part of the login, so kept secret.
    pub value: SecretString,
    /// Sent over HTTPS only.
    pub secure: bool,
    /// Hidden from page scripts.
    pub http_only: bool,
    /// When it expires (seconds since 1970), or `None` for a session cookie.
    pub expires: Option<i64>,
}

/// A field that would break the tab-separated format.
fn unsafe_field(text: &str) -> bool {
    text.contains(['\t', '\n', '\r'])
}

/// The cookies in the Netscape cookies.txt format that yt-dlp reads. Cookies
/// whose fields contain tabs or line breaks (never valid) are left out.
pub fn netscape(cookies: &[Cookie]) -> SecretString {
    let mut text = String::from("# Netscape HTTP Cookie File\n");
    for cookie in cookies {
        let value = cookie.value.expose_secret();
        if [&cookie.domain, &cookie.path, &cookie.name, value]
            .iter()
            .any(|field| unsafe_field(field))
        {
            continue;
        }
        let bool_field = |on: bool| if on { "TRUE" } else { "FALSE" };
        text.push_str(&format!(
            "{}{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            if cookie.http_only { "#HttpOnly_" } else { "" },
            cookie.domain,
            bool_field(cookie.domain.starts_with('.')),
            cookie.path,
            bool_field(cookie.secure),
            cookie.expires.unwrap_or(0).max(0),
            cookie.name,
            value,
        ));
    }
    SecretString::from(text)
}

/// A cookies.txt file for one download, readable only by the user, and
/// deleted when this value is dropped (also when the download fails).
#[derive(Debug)]
pub struct CookieFile {
    path: PathBuf,
}

impl CookieFile {
    /// Write `text` to a new file in `dir`.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the folder or file cannot be made.
    pub fn write(dir: &Path, text: &SecretString) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(dir)?;
        let path = dir.join(format!(
            "cookies-{}-{}.txt",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        // Linux: only the user may read it (Windows: the per-user data
        // folder is already private to the user).
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        // Created first, so the value owns the file and removes it even if
        // writing fails.
        let file = Self { path };
        options
            .open(&file.path)?
            .write_all(text.expose_secret().as_bytes())?;
        Ok(file)
    }

    /// The file's path, for yt-dlp's `--cookies`.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for CookieFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Delete cookie files left in `dir` by a TuneForge that was closed or crashed
/// during a download (when [`CookieFile`]'s clean-up never ran). main.rs
/// calls this when TuneForge starts and when it quits.
///
/// # Returns
///
/// How many files were removed.
pub fn remove_leftovers(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("cookies-") && name.ends_with(".txt")
        })
        .filter(|entry| fs::remove_file(entry.path()).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(domain: &str, name: &str, value: &str) -> Cookie {
        Cookie {
            domain: domain.into(),
            path: "/".into(),
            name: name.into(),
            value: SecretString::from(value),
            secure: true,
            http_only: false,
            expires: Some(1_900_000_000),
        }
    }

    #[test]
    fn cookies_are_written_in_the_netscape_format() {
        let session = Cookie {
            http_only: true,
            secure: false,
            expires: None,
            ..cookie("music.youtube.com", "VISITOR", "v1")
        };
        let text = netscape(&[cookie(".youtube.com", "SID", "abc"), session]);
        assert_eq!(
            text.expose_secret(),
            "# Netscape HTTP Cookie File\n\
             .youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tabc\n\
             #HttpOnly_music.youtube.com\tFALSE\t/\tFALSE\t0\tVISITOR\tv1\n"
        );
    }

    #[test]
    fn broken_cookies_are_left_out_and_values_are_never_printed() {
        let bad = cookie(".youtube.com", "BAD", "line\nbreak");
        let text = netscape(&[bad.clone(), cookie(".youtube.com", "OK", "1")]);
        assert!(!text.expose_secret().contains("BAD"));
        assert!(text.expose_secret().contains("\tOK\t1\n"));
        // Debug output hides the value.
        assert!(!format!("{bad:?}").contains("break"));
        assert!(!format!("{text:?}").contains("OK"));
    }

    #[test]
    fn the_cookie_file_is_private_and_removed_when_dropped() {
        let dir = std::env::temp_dir().join(format!("tuneforge-cookies-{}", std::process::id()));
        let file = CookieFile::write(&dir, &SecretString::from("secret")).expect("written");
        let path = file.path().to_path_buf();
        assert_eq!(fs::read_to_string(&path).expect("file"), "secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).expect("file").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        drop(file);

        assert!(!path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn leftovers_from_a_crash_are_removed_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("tuneforge-leftovers-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        // As if TuneForge was killed mid-download: the file is never dropped.
        let left = CookieFile::write(&dir, &SecretString::from("secret")).expect("written");
        std::mem::forget(left);
        fs::write(dir.join("config.json"), "{}").expect("other file");

        assert_eq!(remove_leftovers(&dir), 1);

        let names: Vec<_> = fs::read_dir(&dir)
            .expect("dir")
            .map(|e| e.expect("entry").file_name())
            .collect();
        assert_eq!(names, ["config.json"]);
        let _ = fs::remove_dir_all(dir);
    }
}
