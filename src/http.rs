//! The HTTP client shared by everything that calls out to the internet
//! (LRCLib lyrics search, the GitHub update check).

use std::sync::LazyLock;
use std::time::Duration;

/// User-Agent naming this app and version. LRCLib asks API clients to send
/// one, and GitHub's API rejects requests without one.
pub const USER_AGENT: &str = concat!(
    env!("CARGO_PKG_NAME"),
    "/",
    env!("CARGO_PKG_VERSION"),
    " (desktop YouTube Music client)"
);

/// One connection pool for the whole app, with a 10 s overall timeout per
/// request. `LazyLock` builds it on first use.
pub static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .user_agent(USER_AGENT)
        .build()
        .into()
});
