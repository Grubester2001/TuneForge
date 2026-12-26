//! The Jellyfin tab: a music player of TuneForge's own for the user's
//! Jellyfin server, in the spirit of Finamp.
//!
//! NEW IN THIS PORT. Unlike the other station tabs, the page is TuneForge's
//! own (`jellyfin.html`, `jellyfin.css`, `jellyfin.js`), served by the app
//! under its own URL scheme ([`PAGE_URL`], [`serve`]) in the stations web
//! view. The page talks to the server's API itself: it signs in, browses the
//! music library and plays the audio. It reports what plays with the same
//! messages as the station pages (`crate::tabs::StationMessage`), so the
//! tray, the media keys, the OS media controls, Discord and the scrobbler
//! follow it like any station.
//!
//! What Rust keeps is the sign-in ([`JellyfinConfig`], the `jellyfin`
//! section of config.json): the access token goes to the OS credential
//! store (`crate::vault`), never into the file, and the password is never
//! seen by Rust at all. When the page loads it asks for the sign-in
//! ([`PageMessage::Hello`]) and Rust answers with [`start_script`].
//!
//! Messages are only taken from the app's own page ([`is_page`]): station
//! sites share the web view and could otherwise sign the app in elsewhere.

use crate::themes::{self, ColorTheme};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// The URL scheme the app serves its own pages under.
pub const SCHEME: &str = "tuneforge";

/// The player page, as the web view sees it. WebView2 serves custom schemes
/// as `http://<scheme>.localhost/`; WebKitGTK uses the scheme itself.
#[cfg(windows)]
pub const PAGE_URL: &str = "http://tuneforge.localhost/jellyfin/";
/// The player page, as the web view sees it. WebView2 serves custom schemes
/// as `http://<scheme>.localhost/`; WebKitGTK uses the scheme itself.
#[cfg(not(windows))]
pub const PAGE_URL: &str = "tuneforge://localhost/jellyfin/";

/// The page's host on Windows, where it is an ordinary `http` address.
pub const WINDOWS_HOST: &str = "tuneforge.localhost";

/// The `jellyfin` section of config.json: the server and the signed-in user.
///
/// The page sends it whole when it signs in ([`PageMessage::SignedIn`]) and
/// when its server addresses change ([`PageMessage::Session`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct JellyfinConfig {
    /// The server's address, e.g. `http://192.168.1.20:8096`: the one signed
    /// in with.
    pub server: String,
    /// The server's own id (`/System/Info/Public`). The page only uses one of
    /// [`Self::addresses`] that answers with this id, so the token never goes
    /// to another server.
    pub server_id: String,
    /// All of the server's addresses, in the order the page tries them (for
    /// example the home network address, then a Tailscale address). Empty:
    /// only [`Self::server`].
    pub addresses: Vec<String>,
    /// The signed-in user's id on the server; empty when signed out.
    pub user_id: String,
    /// The user name, shown on the page and offered at the next sign-in.
    pub user_name: String,
    /// The access token from signing in; empty when signed out. Kept in the
    /// OS credential store (`crate::vault`), not in config.json.
    pub access_token: String,
    /// This app's device id, which the server keeps its session under.
    pub device_id: String,
}

impl JellyfinConfig {
    /// Whether a user is signed in.
    pub fn is_signed_in(&self) -> bool {
        !self.access_token.is_empty() && !self.user_id.is_empty()
    }

    /// Take a sign-in from the page. The page sends no addresses with it, so
    /// signing in to the same server again keeps the ones entered before.
    ///
    /// # Arguments
    ///
    /// * `session` - The new sign-in ([`PageMessage::SignedIn`])
    pub fn sign_in(&mut self, mut session: JellyfinConfig) {
        if session.addresses.is_empty() && session.server_id == self.server_id {
            // `mem::take` moves the list out and leaves an empty one behind,
            // so nothing is copied.
            session.addresses = std::mem::take(&mut self.addresses);
        }
        *self = session;
    }

    /// Sign out: forget the user's id and token, but keep the server, its
    /// addresses and the user name for the next sign-in.
    pub fn sign_out(&mut self) {
        self.user_id.clear();
        self.access_token.clear();
    }
}

/// A message from the player page about the sign-in. What plays arrives as
/// a `crate::tabs::StationMessage` instead.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type")]
pub enum PageMessage {
    /// The page loaded and asks for the saved sign-in ([`start_script`]).
    #[serde(rename = "jellyfin-hello")]
    Hello,
    /// The user signed in on the page: save it.
    #[serde(rename = "jellyfin-signed-in")]
    SignedIn(JellyfinConfig),
    /// The user signed out on the page (the page has told the server).
    #[serde(rename = "jellyfin-sign-out")]
    SignOut,
    /// The page changed the signed-in session (the server's addresses, or
    /// the server's id it learnt): save it, without signing in anew.
    #[serde(rename = "jellyfin-session")]
    Session(JellyfinConfig),
}

impl PageMessage {
    /// Parse the raw string from wry's IPC handler.
    ///
    /// # Errors
    ///
    /// Returns the `serde_json` error for invalid JSON or a `type` that is
    /// not a sign-in message (such as the station messages).
    pub fn parse(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }
}

/// What [`start_script`] gives the page.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Start<'a> {
    /// The sign-in, or `None` to show the sign-in form.
    session: Option<&'a JellyfinConfig>,
    /// The last server and user name, to fill in the form.
    server: &'a str,
    user_name: &'a str,
    /// The colour theme ([`themes::page_colors`]).
    colors: String,
    /// TuneForge's version, which the page names itself with to the server.
    version: &'static str,
}

/// JavaScript that starts the player page with the saved sign-in.
///
/// The call only runs on the app's own page: the stations web view may have
/// moved to a station site since the page asked, and that site must not
/// receive the token.
///
/// # Arguments
///
/// * `cfg` - The saved sign-in
/// * `theme` - The app's colour theme
///
/// # Returns
///
/// A script for the stations web view.
pub fn start_script(cfg: &JellyfinConfig, theme: ColorTheme) -> String {
    let start = Start {
        session: cfg.is_signed_in().then_some(cfg),
        server: &cfg.server,
        user_name: &cfg.user_name,
        colors: themes::page_colors(theme),
        version: env!("CARGO_PKG_VERSION"),
    };
    // serde_json's output is valid JavaScript, strings escaped.
    let payload = serde_json::to_string(&start).unwrap_or_else(|_| "null".to_owned());
    let page = serde_json::to_string(PAGE_URL).unwrap_or_default();
    format!("if (location.href.startsWith({page})) window.__jellyfin?.start({payload});")
}

/// Whether `url` is the app's own player page, whose messages may change
/// the sign-in.
///
/// # Examples
///
/// ```
/// use tuneforge::jellyfin::{is_page, PAGE_URL};
/// assert!(is_page(PAGE_URL));
/// assert!(!is_page("https://www.pandora.com/"));
/// ```
pub fn is_page(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    // Compared as parsed, so `http://tuneforge.localhost@evil.example/` (a
    // user name, not the host) does not pass.
    if cfg!(windows) {
        parsed.scheme() == "http" && parsed.host_str() == Some(WINDOWS_HOST)
    } else {
        parsed.scheme() == SCHEME
    }
}

/// A file of the player page: its content type and bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageFile {
    /// The `Content-Type` header.
    pub content_type: &'static str,
    /// The file.
    pub body: Cow<'static, [u8]>,
}

/// The page file at `path` (the URL's path), or `None` for any other path.
///
/// # Examples
///
/// ```
/// use tuneforge::jellyfin::serve;
/// assert!(serve("/jellyfin/").is_some());
/// assert!(serve("/secret.txt").is_none());
/// ```
pub fn serve(path: &str) -> Option<PageFile> {
    let (content_type, body): (_, &'static str) = match path {
        "/jellyfin" | "/jellyfin/" => ("text/html; charset=utf-8", include_str!("jellyfin.html")),
        "/jellyfin/jellyfin.css" => ("text/css; charset=utf-8", include_str!("jellyfin.css")),
        "/jellyfin/jellyfin.js" => (
            "text/javascript; charset=utf-8",
            include_str!("jellyfin.js"),
        ),
        _ => return None,
    };
    Some(PageFile {
        content_type,
        body: Cow::Borrowed(body.as_bytes()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed_in() -> JellyfinConfig {
        JellyfinConfig {
            server: "http://192.168.1.20:8096".into(),
            server_id: "server-1".into(),
            addresses: vec![
                "http://192.168.1.20:8096".into(),
                "http://100.64.0.7:8096".into(),
            ],
            user_id: "user-1".into(),
            user_name: "me".into(),
            access_token: "token-1".into(),
            device_id: "device-1".into(),
        }
    }

    #[test]
    fn sign_in_messages_parse_and_station_messages_do_not() {
        let raw = r#"{"type":"jellyfin-signed-in","server":"http://s","userId":"u",
            "userName":"me","accessToken":"t","deviceId":"d"}"#;
        let Ok(PageMessage::SignedIn(cfg)) = PageMessage::parse(raw) else {
            panic!("a sign-in");
        };
        assert!(cfg.is_signed_in());
        assert_eq!(cfg.server, "http://s");
        assert_eq!(
            PageMessage::parse(r#"{"type":"jellyfin-hello"}"#).ok(),
            Some(PageMessage::Hello)
        );
        assert_eq!(
            PageMessage::parse(r#"{"type":"jellyfin-sign-out"}"#).ok(),
            Some(PageMessage::SignOut)
        );
        let raw = r#"{"type":"jellyfin-session","server":"http://s","serverId":"id-1",
            "addresses":["http://s","http://t"],"userId":"u","accessToken":"t"}"#;
        let Ok(PageMessage::Session(cfg)) = PageMessage::parse(raw) else {
            panic!("a session change");
        };
        assert_eq!(cfg.server_id, "id-1");
        assert_eq!(cfg.addresses, ["http://s", "http://t"]);
        assert!(PageMessage::parse(r#"{"type":"play-state","paused":true}"#).is_err());
    }

    #[test]
    fn the_start_script_runs_only_on_the_page_and_carries_the_sign_in() {
        // Arrange
        let mut cfg = signed_in();

        // Act
        let script = start_script(&cfg, ColorTheme::Dark);
        cfg.sign_out();
        let signed_out = start_script(&cfg, ColorTheme::Light);

        // Assert
        assert!(script.starts_with(&format!("if (location.href.startsWith(\"{PAGE_URL}\"))")));
        assert!(script.contains(r#""accessToken":"token-1""#));
        assert!(script.contains(r#""serverId":"server-1""#));
        assert!(
            script.contains(r#""addresses":["http://192.168.1.20:8096","http://100.64.0.7:8096"]"#)
        );
        assert!(script.contains("--bg:"));
        assert!(signed_out.contains(r#""session":null"#));
        assert!(!signed_out.contains("token-1"));
        assert!(signed_out.contains(r#""server":"http://192.168.1.20:8096","userName":"me""#));
    }

    #[test]
    fn only_the_app_page_counts_as_the_page() {
        assert!(is_page(PAGE_URL));
        assert!(is_page(&format!("{PAGE_URL}#/album/1")));
        assert!(!is_page(
            "http://tuneforge.localhost@evil.example/jellyfin/"
        ));
        assert!(!is_page(
            "http://tuneforge.localhost.evil.example/jellyfin/"
        ));
        assert!(!is_page("https://open.spotify.com/"));
        assert!(!is_page("not a url"));
    }

    #[test]
    fn the_page_files_are_served_and_nothing_else() {
        let page = serve("/jellyfin/").expect("the page");
        assert!(page.content_type.starts_with("text/html"));
        assert!(std::str::from_utf8(&page.body).is_ok_and(|html| html.contains("jellyfin.js")));
        assert!(serve("/jellyfin/jellyfin.js").is_some());
        assert!(serve("/jellyfin/jellyfin.css").is_some());
        assert!(serve("/jellyfin/../Cargo.toml").is_none());
    }

    #[test]
    fn signing_in_again_to_the_same_server_keeps_its_addresses() {
        // Arrange
        let mut cfg = signed_in();
        cfg.sign_out();
        let again = JellyfinConfig {
            addresses: Vec::new(),
            access_token: "token-2".into(),
            ..signed_in()
        };
        let elsewhere = JellyfinConfig {
            server_id: "server-2".into(),
            addresses: Vec::new(),
            ..signed_in()
        };

        // Act
        cfg.sign_in(again);
        let after_again = (cfg.addresses.len(), cfg.access_token.clone());
        cfg.sign_in(elsewhere);

        // Assert
        assert_eq!(
            after_again,
            (2, "token-2".to_owned()),
            "the new token, the old addresses"
        );
        assert!(
            cfg.addresses.is_empty(),
            "another server's addresses are not kept"
        );
    }

    #[test]
    fn signing_out_keeps_the_server_its_addresses_and_name() {
        let mut cfg = signed_in();
        cfg.sign_out();
        assert!(!cfg.is_signed_in());
        assert_eq!(cfg.addresses.len(), 2);
        assert_eq!(
            (cfg.server.as_str(), cfg.user_name.as_str()),
            ("http://192.168.1.20:8096", "me")
        );
    }
}
