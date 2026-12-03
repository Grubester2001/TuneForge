//! The HTTP client shared by everything that calls out to the internet
//! (LRCLib lyrics search, the GitHub update check, song covers, yt-dlp),
//! and [`Fetch`], the "download this URL" interface tests replace with a fake.

use std::io::{self, Write};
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

/// A download that failed: no connection, an error status, a timeout, a
/// body larger than allowed, or the body could not be written.
#[derive(Debug, Error)]
#[error("{0}")]
pub struct FetchError(#[from] ureq::Error);

impl From<io::Error> for FetchError {
    fn from(e: io::Error) -> Self {
        Self(ureq::Error::Io(e))
    }
}

/// Something that can download a URL. [`HttpFetch`] in the app, a fake in
/// tests. (A trait is Rust's version of an abstract base class / Protocol.)
pub trait Fetch {
    /// Write the body at `url`, at most `limit` bytes, into `sink` as it
    /// arrives, so a large file never has to fit in memory.
    ///
    /// # Returns
    ///
    /// How many bytes were written.
    ///
    /// # Errors
    ///
    /// Returns [`FetchError`] if the request fails, the body is larger than
    /// `limit`, or `sink` refuses it.
    fn get_into(&self, url: &str, limit: u64, sink: &mut dyn Write) -> Result<u64, FetchError>;

    /// The whole body at `url`, at most `limit` bytes, in memory (for small
    /// files such as covers and checksum lists).
    ///
    /// # Errors
    ///
    /// As [`Fetch::get_into`].
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, FetchError> {
        let mut body = Vec::new();
        self.get_into(url, limit, &mut body)?;
        Ok(body)
    }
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
    fn get_into(&self, url: &str, limit: u64, sink: &mut dyn Write) -> Result<u64, FetchError> {
        let mut response = AGENT
            .get(url)
            .config()
            .timeout_global(Some(self.timeout))
            .build()
            .call()?;
        let mut body = response.body_mut().with_config().limit(limit).reader();
        Ok(io::copy(&mut body, sink)?)
    }
}
