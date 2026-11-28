//! "Is there a newer version?" — the update check.
//!
//! ORIGIN: `electron-updater` in `src/index.ts`. Two seconds after start
//! (release builds, `options.autoUpdates` on) the original asks GitHub for
//! the latest release, and if it is newer shows a dialog: OK, Download (opens
//! the release page) or Disable Updates. `autoDownload` is off, so it never
//! downloads or installs anything itself; neither does this port.
//!
//! The releases checked are this project's own, from `repository` in
//! Cargo.toml, via GitHub's REST API (`/repos/{owner}/{repo}/releases/latest`,
//! which skips drafts and pre-releases). A private repository answers 404
//! to anonymous requests, which counts as "no release found".

use semver::Version;
use serde::Deserialize;

/// A release newer than the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Its version, from the tag (`v1.2.3` → `1.2.3`).
    pub version: Version,
    /// The release page, for the "Download" button.
    pub page_url: String,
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
}

/// The fields of GitHub's release JSON that matter here.
#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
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
    /// use perry::updates::GitHubReleases;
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
    Ok((version > *current).then_some(Release {
        version,
        page_url: release.html_url,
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
                page_url: "https://github.com/o/r/releases/tag/v0.2.0".into()
            })
        );
        // Tags without the "v" work too.
        assert!(
            newer_release(&release_json("1.0.0"), &v("0.9.9"))
                .expect("parses")
                .is_some()
        );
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
        let expected = "https://api.github.com/repos/BrandonG2001/perry-desktop/releases/latest";
        assert_eq!(
            api("https://github.com/BrandonG2001/perry-desktop")
                .ok()
                .as_deref(),
            Some(expected)
        );
        assert_eq!(
            api("https://github.com/BrandonG2001/perry-desktop/")
                .ok()
                .as_deref(),
            Some(expected)
        );
        assert_eq!(
            api("https://github.com/BrandonG2001/perry-desktop.git")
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
