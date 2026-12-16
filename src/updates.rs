//! "Is there a newer version?" — the update check.
//!
//! ORIGIN: `electron-updater` in `src/index.ts`. Two seconds after start
//! (release builds, `options.autoUpdates` on) the original asks GitHub for
//! the latest release, and if it is newer shows a dialog: OK, Download (opens
//! the release page) or Disable Updates. `autoDownload` is off, so it never
//! downloads or installs anything itself.
//!
//! NEW IN THIS PORT: a copy installed with TuneForge's installer (in
//! `%LOCALAPPDATA%\Programs\tuneforge`, see [`installed_copy`]) is offered
//! "Install now" instead: [`download_installer`] fetches the release's
//! Windows installer, checks it against the release's `SHA256SUMS.txt`, and
//! main.rs runs it silently ([`INSTALLER_ARGS`]) and quits; the installer
//! replaces TuneForge and starts the new version. Portable copies and Linux keep
//! "Download" (the release page).
//!
//! The releases checked are this project's own, from `repository` in
//! Cargo.toml, via GitHub's REST API (`/repos/{owner}/{repo}/releases/latest`,
//! which skips drafts and pre-releases). A private repository answers 404
//! to anonymous requests, which counts as "no release found".

use crate::http::Fetch;
use crate::tools::{self, VerifyError};
use semver::Version;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// A release newer than the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Its version, from the tag (`v1.2.3` → `1.2.3`).
    pub version: Version,
    /// The release page, for the "Download" button.
    pub page_url: String,
    /// Its installer for this system and checksum list, if it has them
    /// (Windows x86-64 only).
    pub installer: Option<Installer>,
}

/// A release's installer and the checksum list that vouches for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    /// The installer's file name.
    pub name: String,
    /// Where to download it.
    pub url: String,
    /// Where to download `SHA256SUMS.txt`.
    pub sums_url: String,
}

/// The release's checksum list (made by the release workflow).
const SUMS_NAME: &str = "SHA256SUMS.txt";

/// The installer runs without questions, closes the running TuneForge, and
/// starts the new one when done (see packaging/windows/tuneforge.iss).
pub const INSTALLER_ARGS: [&str; 4] = [
    "/SILENT",
    "/SUPPRESSMSGBOXES",
    "/NORESTART",
    "/CLOSEAPPLICATIONS",
];

/// The release workflow's installer name for `version` on this system.
pub fn installer_name(version: &Version) -> Option<String> {
    cfg!(all(windows, target_arch = "x86_64"))
        .then(|| format!("tuneforge-{version}-setup-windows-x86_64.exe"))
}

/// Whether `exe` is the copy TuneForge's installer installed (it installs per
/// user into `%LOCALAPPDATA%\Programs\tuneforge`). Only such a copy may update
/// itself with the installer; a portable copy would get a second one.
pub fn installed_copy(exe: &Path) -> bool {
    let Some(expected) = dirs::data_local_dir().map(|d| d.join("Programs").join("tuneforge"))
    else {
        return false;
    };
    // Letter case is ignored: Windows paths are not case sensitive.
    exe.parent().is_some_and(|dir| {
        dir.to_string_lossy()
            .eq_ignore_ascii_case(&expected.to_string_lossy())
    })
}

/// Download `installer` into `dir` and check it against the release's
/// checksum list.
///
/// # Returns
///
/// The installer's path.
///
/// # Errors
///
/// Returns [`UpdateError::BadData`] if the checksum list does not name it or
/// it does not match, [`UpdateError::Download`] if a download fails.
pub fn download_installer(
    installer: &Installer,
    fetch: &impl Fetch,
    dir: &Path,
) -> Result<PathBuf, UpdateError> {
    let sums = fetch
        .get(&installer.sums_url, 64 * 1024)
        .map_err(|e| UpdateError::Download(e.to_string()))?;
    let expected = tools::listed_hash(&String::from_utf8_lossy(&sums), &installer.name)
        .ok_or_else(|| {
            UpdateError::BadData(format!("{SUMS_NAME} does not list {}", installer.name))
        })?;
    let path = dir.join(&installer.name);
    match tools::download_verified(fetch, &installer.url, 256 * 1024 * 1024, &path, &expected) {
        Ok(()) => Ok(path),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(match e {
                VerifyError::BadChecksum => {
                    UpdateError::BadData("the installer does not match its checksum".into())
                }
                other => UpdateError::Download(other.to_string()),
            })
        }
    }
}

/// Why the check could not tell.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// `repository` is not a `https://github.com/{owner}/{repo}` URL.
    #[error("the repository URL {0:?} is not a GitHub repository")]
    NotGitHub(String),
    /// No published release, or the repository is private.
    #[error("no published release found")]
    NoRelease,
    /// The request failed (network, timeout, rate limit, ...).
    #[error("GitHub request failed: {0}")]
    Request(#[source] ureq::Error),
    /// GitHub answered with something unexpected.
    #[error("GitHub returned unexpected data: {0}")]
    BadData(String),
    /// Downloading the installer failed.
    #[error("cannot download the update: {0}")]
    Download(String),
}

/// The fields of GitHub's release JSON that matter here.
#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

/// One file attached to a release.
#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

/// Where the latest-release JSON comes from. [`GitHubReleases`] in the app,
/// a fake in the tests.
pub trait ReleaseSource {
    /// The latest release's JSON.
    ///
    /// # Errors
    ///
    /// Returns an [`UpdateError`] when there is no release or the request fails.
    fn latest_release_json(&self) -> Result<String, UpdateError>;
}

/// GitHub's API for one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubReleases {
    api_url: String,
}

impl GitHubReleases {
    /// Build from a repository URL such as Cargo.toml's `repository`.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::NotGitHub`] for anything but
    /// `https://github.com/{owner}/{repo}` (a trailing `/` or `.git` is fine).
    ///
    /// # Examples
    ///
    /// ```
    /// use tuneforge::updates::GitHubReleases;
    /// assert!(GitHubReleases::from_repository("https://github.com/owner/repo.git").is_ok());
    /// assert!(GitHubReleases::from_repository("https://example.com/owner/repo").is_err());
    /// ```
    pub fn from_repository(repository: &str) -> Result<Self, UpdateError> {
        let not_github = || UpdateError::NotGitHub(repository.to_owned());
        let path = repository
            .strip_prefix("https://github.com/")
            .ok_or_else(not_github)?
            .trim_end_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let (owner, repo) = path.split_once('/').ok_or_else(not_github)?;
        let valid = |part: &str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        if !valid(owner) || !valid(repo) {
            return Err(not_github());
        }
        Ok(Self {
            api_url: format!("https://api.github.com/repos/{owner}/{repo}/releases/latest"),
        })
    }
}

impl ReleaseSource for GitHubReleases {
    fn latest_release_json(&self) -> Result<String, UpdateError> {
        let response = crate::http::AGENT
            .get(&self.api_url)
            .header("Accept", "application/vnd.github+json")
            .call();
        match response {
            Ok(mut response) => response
                .body_mut()
                .read_to_string()
                .map_err(|e| UpdateError::BadData(e.to_string())),
            Err(ureq::Error::StatusCode(404)) => Err(UpdateError::NoRelease),
            Err(e) => Err(UpdateError::Request(e)),
        }
    }
}

/// The release in `json` if it is newer than `current`.
///
/// # Errors
///
/// Returns [`UpdateError::BadData`] if the JSON or the tag's version cannot
/// be read.
pub fn newer_release(json: &str, current: &Version) -> Result<Option<Release>, UpdateError> {
    let release: GitHubRelease =
        serde_json::from_str(json).map_err(|e| UpdateError::BadData(e.to_string()))?;
    let tag = release.tag_name.trim();
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag))
        .map_err(|e| UpdateError::BadData(format!("tag {tag:?}: {e}")))?;
    let url_of = |name: &str| {
        release
            .assets
            .iter()
            .find(|asset| asset.name == name)
            .map(|asset| asset.browser_download_url.clone())
    };
    let installer = installer_name(&version).and_then(|name| {
        Some(Installer {
            url: url_of(&name)?,
            sums_url: url_of(SUMS_NAME)?,
            name,
        })
    });
    Ok((version > *current).then_some(Release {
        version,
        page_url: release.html_url,
        installer,
    }))
}

/// Ask `source` for the latest release and compare it with this build.
///
/// # Errors
///
/// Returns the source's error, or [`UpdateError::BadData`].
pub fn check(source: &impl ReleaseSource) -> Result<Option<Release>, UpdateError> {
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .expect("Cargo.toml's version is valid semver (cargo enforces it)");
    newer_release(&source.latest_release_json()?, &current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release_json(tag: &str) -> String {
        format!(r#"{{"tag_name":"{tag}","html_url":"https://github.com/o/r/releases/tag/{tag}"}}"#)
    }

    fn v(s: &str) -> Version {
        Version::parse(s).expect("test version")
    }

    #[test]
    fn newer_tags_are_offered() {
        let found = newer_release(&release_json("v0.2.0"), &v("0.1.0")).expect("parses");
        assert_eq!(
            found,
            Some(Release {
                version: v("0.2.0"),
                page_url: "https://github.com/o/r/releases/tag/v0.2.0".into(),
                installer: None,
            })
        );
        // Tags without the "v" work too.
        assert!(
            newer_release(&release_json("1.0.0"), &v("0.9.9"))
                .expect("parses")
                .is_some()
        );
    }

    /// A release with an installer and checksum list attached.
    fn release_with_assets() -> String {
        r#"{"tag_name":"v2.0.0","html_url":"https://x/r/v2.0.0","assets":[
            {"name":"tuneforge-2.0.0-setup-windows-x86_64.exe","browser_download_url":"https://x/setup.exe"},
            {"name":"tuneforge-2.0.0-linux-x86_64.tar.gz","browser_download_url":"https://x/linux.tar.gz"},
            {"name":"SHA256SUMS.txt","browser_download_url":"https://x/sums"}]}"#
            .to_owned()
    }

    #[test]
    fn the_installer_is_found_where_there_is_one_for_this_system() {
        let release = newer_release(&release_with_assets(), &v("1.0.0"))
            .expect("parses")
            .expect("newer");
        if cfg!(all(windows, target_arch = "x86_64")) {
            assert_eq!(
                release.installer,
                Some(Installer {
                    name: "tuneforge-2.0.0-setup-windows-x86_64.exe".into(),
                    url: "https://x/setup.exe".into(),
                    sums_url: "https://x/sums".into(),
                })
            );
        } else {
            assert_eq!(release.installer, None);
        }
    }

    /// A release server in memory: URL to body.
    struct FakeServer(Vec<(&'static str, Vec<u8>)>);

    impl Fetch for FakeServer {
        fn get_into(
            &self,
            url: &str,
            _limit: u64,
            sink: &mut dyn std::io::Write,
        ) -> Result<u64, crate::http::FetchError> {
            let (_, body) = self
                .0
                .iter()
                .find(|(u, _)| *u == url)
                .ok_or_else(|| crate::http::FetchError::from(ureq::Error::StatusCode(404)))?;
            sink.write_all(body)?;
            Ok(body.len() as u64)
        }
    }

    #[test]
    fn the_installer_is_downloaded_only_if_it_matches_its_checksum() {
        use sha2::{Digest, Sha256};
        let installer = Installer {
            name: "tuneforge-setup.exe".into(),
            url: "https://x/setup.exe".into(),
            sums_url: "https://x/sums".into(),
        };
        let hash: String = Sha256::digest(b"installer")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let dir = std::env::temp_dir().join(format!("tuneforge-update-{}", std::process::id()));
        let server = |body: &[u8]| {
            FakeServer(vec![
                (
                    "https://x/sums",
                    format!("{hash}  tuneforge-setup.exe\n").into_bytes(),
                ),
                ("https://x/setup.exe", body.to_vec()),
            ])
        };

        let path = download_installer(&installer, &server(b"installer"), &dir).expect("good");
        assert_eq!(std::fs::read(&path).expect("file"), b"installer");

        let error = download_installer(&installer, &server(b"tampered"), &dir).expect_err("bad");
        assert!(matches!(error, UpdateError::BadData(_)), "{error}");
        assert!(!path.exists(), "a refused installer is deleted");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_installed_copy_installs_updates() {
        let programs = dirs::data_local_dir()
            .expect("data folder")
            .join("Programs");
        assert!(installed_copy(
            &programs.join("tuneforge").join("tuneforge.exe")
        ));
        assert!(!installed_copy(Path::new(
            "/downloads/tuneforge/tuneforge.exe"
        )));
    }

    #[test]
    fn same_or_older_is_not_an_update() {
        assert_eq!(
            newer_release(&release_json("v0.1.0"), &v("0.1.0")).expect("ok"),
            None
        );
        assert_eq!(
            newer_release(&release_json("v0.0.9"), &v("0.1.0")).expect("ok"),
            None
        );
        // A pre-release of the current version is older than it.
        assert_eq!(
            newer_release(&release_json("v0.1.0-rc.1"), &v("0.1.0")).expect("ok"),
            None
        );
    }

    #[test]
    fn bad_data_is_an_error() {
        assert!(matches!(
            newer_release("{}", &v("0.1.0")),
            Err(UpdateError::BadData(_))
        ));
        assert!(matches!(
            newer_release(&release_json("nightly"), &v("0.1.0")),
            Err(UpdateError::BadData(_))
        ));
    }

    #[test]
    fn repository_urls() {
        let api = |url: &str| GitHubReleases::from_repository(url).map(|g| g.api_url);
        let expected = "https://api.github.com/repos/Grubester2001/TuneForge/releases/latest";
        assert_eq!(
            api("https://github.com/Grubester2001/TuneForge")
                .ok()
                .as_deref(),
            Some(expected)
        );
        assert_eq!(
            api("https://github.com/Grubester2001/TuneForge/")
                .ok()
                .as_deref(),
            Some(expected)
        );
        assert_eq!(
            api("https://github.com/Grubester2001/TuneForge.git")
                .ok()
                .as_deref(),
            Some(expected)
        );
        for bad in [
            "",
            "https://gitlab.com/o/r",
            "https://github.com/onlyowner",
            "https://github.com/o/r/../../x",
            "http://github.com/o/r",
        ] {
            assert!(api(bad).is_err(), "{bad}");
        }
        // The real setting is valid.
        assert!(GitHubReleases::from_repository(env!("CARGO_PKG_REPOSITORY")).is_ok());
    }

    struct Fake(Result<String, UpdateError>);
    impl ReleaseSource for Fake {
        fn latest_release_json(&self) -> Result<String, UpdateError> {
            match &self.0 {
                Ok(json) => Ok(json.clone()),
                Err(_) => Err(UpdateError::NoRelease),
            }
        }
    }

    #[test]
    fn check_compares_with_this_build() {
        assert!(
            check(&Fake(Ok(release_json("v999.0.0"))))
                .expect("ok")
                .is_some()
        );
        assert_eq!(check(&Fake(Ok(release_json("v0.0.1")))).expect("ok"), None);
        assert!(matches!(
            check(&Fake(Err(UpdateError::NoRelease))),
            Err(UpdateError::NoRelease)
        ));
    }
}
