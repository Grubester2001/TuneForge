//! The HTTP client shared by everything that calls out to the internet
//! (LRCLib lyrics search, the GitHub update check, song covers, yt-dlp),
//! and [`Fetch`], the "download this URL" interface tests replace with a fake.

use std::sync::LazyLock;
use std::time::Duration;
use thiserror::Error;

/// User-Agent naming this app and version. LRCLib asks API clients to send
/// one, and GitHub's API rejects requests without one.
pub const USER_AGENT: &str = concat!(
    env!("CARGO_PKG_NAME"),
    "/",
    env!("CARGO_PKG_VERSION"),
    " (desktop YouTube Music client)"
);

/// The usual time limit for a whole request.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// One connection pool for the whole app, with a 10 s overall timeout per
/// request. `LazyLock` builds it on first use.
pub static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(DEFAULT_TIMEOUT))
        .user_agent(USER_AGENT)
        .build()
        .into()
});

/// A download that failed: no connection, an error status, a timeout, or a
/// body larger than allowed.
#[derive(Debug, Error)]
#[error("{0}")]
pub struct FetchError(#[from] ureq::Error);

/// Something that can download a URL. [`HttpFetch`] in the app, a fake in
/// tests. (A trait is Rust's version of an abstract base class / Protocol.)
pub trait Fetch {
    /// The body at `url`, at most `limit` bytes.
    ///
    /// # Errors
    ///
    /// Returns [`FetchError`] if the request fails or the body is larger
    /// than `limit`.
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, FetchError>;
}

/// Downloads through the shared [`AGENT`], with a time limit for the whole
/// request (10 s by default; large files need longer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpFetch {
    timeout: Duration,
}

impl HttpFetch {
    /// Downloads that may take up to `timeout` each.
    pub fn with_timeout(timeout: Duration) -> Self {
        Self { timeout }
    }
}

impl Default for HttpFetch {
    fn default() -> Self {
        Self::with_timeout(DEFAULT_TIMEOUT)
    }
}

impl Fetch for HttpFetch {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, FetchError> {
        Ok(AGENT
            .get(url)
            .config()
            .timeout_global(Some(self.timeout))
            .build()
            .call()?
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()?)
    }
}
