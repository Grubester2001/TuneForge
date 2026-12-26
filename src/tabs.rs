//! The window's tabs: YouTube Music, and the radio and music sites
//! Pandora, iHeartRadio, Seeburg 1000, Amazon Music and Spotify, and the
//! Jellyfin player (`crate::jellyfin`); together, the "stations".
//!
//! NEW IN THIS PORT (from StreamForge, the sister app): YouTube Music keeps
//! its own web view and every plugin. The stations share a second web view,
//! created the first time one of their tabs opens; switching between two
//! stations loads the other site in it. `stations.js` connects their pages
//! to the app: it reads the site's player bar and presses its buttons.
//!
//! The tray, the media keys and the OS media controls follow the tab that
//! played last; starting one tab pauses the other. Discord, the scrobbler,
//! lyrics, SponsorBlock, downloads and the API stay with YouTube Music.
//!
//! Page → Rust messages ([`StationMessage`]) are JSON objects with a
//! `"type"` field, like YouTube Music's (`crate::bridge`); Rust → page
//! commands are calls to `window.__stationBridge.run(name, ...args)`
//! ([`command_js`]).

use crate::config::DEFAULT_URL;
use crate::player::PlayerCommand;
use crate::song_info::SongInfo;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The page script of the station tabs. `__SITE_ID__` is replaced with the
/// station's id by [`bridge_script`].
const BRIDGE: &str = include_str!("stations.js");

/// A tab of the window. Saved in config.json by its id (`"pandora"`).
///
/// `Ord` lets it key a `BTreeMap` (like a sorted Python dict).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum Tab {
    /// music.youtube.com, with all of the app's plugins.
    #[default]
    YoutubeMusic,
    /// pandora.com.
    Pandora,
    /// iheart.com.
    Iheartradio,
    /// seeburg1000.com, a background-music internet radio station.
    Seeburg,
    /// music.amazon.com.
    AmazonMusic,
    /// open.spotify.com, Spotify's web player.
    Spotify,
    /// TuneForge's own player for the user's Jellyfin server
    /// (`crate::jellyfin`).
    Jellyfin,
}

impl Tab {
    /// Every tab, in menu order.
    pub const ALL: [Tab; 7] = [
        Tab::YoutubeMusic,
        Tab::Pandora,
        Tab::Iheartradio,
        Tab::Seeburg,
        Tab::AmazonMusic,
        Tab::Spotify,
        Tab::Jellyfin,
    ];

    /// The station tabs: those in the stations web view.
    pub const STATIONS: [Tab; 6] = [
        Tab::Pandora,
        Tab::Iheartradio,
        Tab::Seeburg,
        Tab::AmazonMusic,
        Tab::Spotify,
        Tab::Jellyfin,
    ];

    /// The id in config.json and in `stations.js`.
    pub fn id(self) -> &'static str {
        match self {
            Tab::YoutubeMusic => "youtube-music",
            Tab::Pandora => "pandora",
            Tab::Iheartradio => "iheartradio",
            Tab::Seeburg => "seeburg",
            Tab::AmazonMusic => "amazon-music",
            Tab::Spotify => "spotify",
            Tab::Jellyfin => "jellyfin",
        }
    }

    /// The name shown in the menu bar and the window title.
    pub fn name(self) -> &'static str {
        match self {
            Tab::YoutubeMusic => "YouTube Music",
            Tab::Pandora => "Pandora",
            Tab::Iheartradio => "iHeartRadio",
            Tab::Seeburg => "Seeburg 1000",
            Tab::AmazonMusic => "Amazon Music",
            Tab::Spotify => "Spotify",
            Tab::Jellyfin => "Jellyfin",
        }
    }

    /// The page the tab opens when it has no page of its own to return to.
    pub fn home(self) -> &'static str {
        match self {
            Tab::YoutubeMusic => DEFAULT_URL,
            Tab::Pandora => "https://www.pandora.com/",
            Tab::Iheartradio => "https://www.iheart.com/",
            Tab::Seeburg => "https://seeburg1000.com/player/",
            Tab::AmazonMusic => "https://music.amazon.com/",
            Tab::Spotify => "https://open.spotify.com/",
            Tab::Jellyfin => crate::jellyfin::PAGE_URL,
        }
    }

    /// The site's registrable domain: its pages are on it or a subdomain.
    pub fn domain(self) -> &'static str {
        match self {
            Tab::YoutubeMusic => "music.youtube.com",
            Tab::Pandora => "pandora.com",
            Tab::Iheartradio => "iheart.com",
            Tab::Seeburg => "seeburg1000.com",
            // Its sign-in is on www.amazon.com, so the whole domain stays.
            Tab::AmazonMusic => "amazon.com",
            // The player is on open.spotify.com, the sign-in on accounts.spotify.com.
            Tab::Spotify => "spotify.com",
            // The app's own page; on Linux its address has no host of its
            // own (`tuneforge://localhost/`), see `jellyfin::is_page`.
            Tab::Jellyfin => crate::jellyfin::WINDOWS_HOST,
        }
    }

    /// The tab with this config.json id.
    pub fn from_id(id: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|tab| tab.id() == id)
    }

    /// Whether the tab is shown in the stations web view (not YouTube Music).
    pub fn is_station(self) -> bool {
        self != Tab::YoutubeMusic
    }

    /// The station whose site `host` belongs to (the domain or a subdomain).
    ///
    /// # Examples
    ///
    /// ```
    /// use tuneforge::tabs::Tab;
    /// assert_eq!(Tab::station_for_host("www.pandora.com"), Some(Tab::Pandora));
    /// assert_eq!(Tab::station_for_host("notpandora.com"), None);
    /// ```
    pub fn station_for_host(host: &str) -> Option<Tab> {
        Tab::STATIONS.into_iter().find(|tab| {
            let domain = tab.domain();
            // "www.pandora.com" ends with ".pandora.com"; "notpandora.com" does not.
            host == domain
                || host
                    .strip_suffix(domain)
                    .is_some_and(|rest| rest.ends_with('.'))
        })
    }
}

/// The station page script with `tab`'s id filled in. Every copy returns
/// early on other sites, so all of them are registered in the stations web
/// view at once and switching station is only a navigation.
pub fn bridge_script(tab: Tab) -> String {
    BRIDGE.replace("__SITE_ID__", tab.id())
}

/// The `tabs` section of config.json.
///
/// Read leniently (through a private all-strings copy): an unknown tab id, say from
/// a newer version, is skipped instead of making the whole file invalid.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "RawTabsConfig", rename_all = "camelCase")]
pub struct TabsConfig {
    /// The tab shown when the app last closed; opened again at start.
    pub open: Tab,
    /// The page each station last played, opened again with its tab.
    pub last_urls: BTreeMap<Tab, String>,
    /// Tabs left out of the menu bar. YouTube Music is always shown.
    pub hidden: Vec<Tab>,
    /// The tabs' order in the menu bar, as set in *Settings > Tabs*; tabs not
    /// listed (all of them by default, or ones added in a later version)
    /// follow in [`Tab::ALL`]'s order. See [`TabsConfig::ordered`].
    pub order: Vec<Tab>,
    /// Let YouTube Music and a station play at once. Off (the default): starting
    /// one pauses the other.
    pub play_together: bool,
}

/// The `tabs` section as written, before unknown ids are dropped.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawTabsConfig {
    open: String,
    last_urls: BTreeMap<String, String>,
    hidden: Vec<String>,
    order: Vec<String>,
    play_together: bool,
}

impl From<RawTabsConfig> for TabsConfig {
    fn from(raw: RawTabsConfig) -> Self {
        Self {
            open: Tab::from_id(&raw.open).unwrap_or_default(),
            last_urls: raw
                .last_urls
                .into_iter()
                .filter_map(|(id, url)| Some((Tab::from_id(&id)?, url)))
                .collect(),
            hidden: raw
                .hidden
                .iter()
                .filter_map(|id| Tab::from_id(id))
                .collect(),
            // Unknown ids are dropped and repeats kept only once.
            order: raw.order.iter().filter_map(|id| Tab::from_id(id)).fold(
                Vec::with_capacity(Tab::ALL.len()),
                |mut order, tab| {
                    if !order.contains(&tab) {
                        order.push(tab);
                    }
                    order
                },
            ),
            play_together: raw.play_together,
        }
    }
}

/// Which way [`TabsConfig::move_tab`] moves a tab in the menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// One place to the left (up in *Settings > Tabs*).
    Earlier,
    /// One place to the right (down in *Settings > Tabs*).
    Later,
}

impl TabsConfig {
    /// Whether `tab` is in the menu bar.
    pub fn is_visible(&self, tab: Tab) -> bool {
        !tab.is_station() || !self.hidden.contains(&tab)
    }

    /// Every tab, in the menu bar's order: those in `order` first, then the
    /// rest in [`Tab::ALL`]'s order. Hidden tabs are included.
    ///
    /// # Examples
    ///
    /// ```
    /// use tuneforge::tabs::{Tab, TabsConfig};
    /// let tabs = TabsConfig { order: vec![Tab::Spotify], ..TabsConfig::default() };
    /// assert_eq!(tabs.ordered()[..2], [Tab::Spotify, Tab::YoutubeMusic]);
    /// ```
    pub fn ordered(&self) -> Vec<Tab> {
        let mut tabs = Vec::with_capacity(Tab::ALL.len());
        tabs.extend(self.order.iter().copied());
        tabs.extend(Tab::ALL.into_iter().filter(|tab| !self.order.contains(tab)));
        tabs
    }

    /// Move `tab` one place in the menu bar, saving the whole order.
    ///
    /// # Arguments
    ///
    /// * `tab` - The tab to move.
    /// * `direction` - Which way.
    ///
    /// # Returns
    ///
    /// Whether it moved: the first tab cannot move earlier, nor the last later.
    pub fn move_tab(&mut self, tab: Tab, direction: Direction) -> bool {
        let mut tabs = self.ordered();
        let Some(at) = tabs.iter().position(|t| *t == tab) else {
            return false;
        };
        let to = match direction {
            // `checked_sub` gives `None` instead of going below zero.
            Direction::Earlier => at.checked_sub(1),
            Direction::Later => Some(at + 1).filter(|to| *to < tabs.len()),
        };
        let Some(to) = to else {
            return false;
        };
        tabs.swap(at, to);
        self.order = tabs;
        true
    }

    /// The tab to show at start: the last one, unless it was hidden since.
    pub fn start_tab(&self) -> Tab {
        if self.is_visible(self.open) {
            self.open
        } else {
            Tab::YoutubeMusic
        }
    }

    /// The page `tab` opens: the last one it played, if that is still on
    /// its site, else its home page.
    pub fn start_url(&self, tab: Tab) -> &str {
        self.last_urls
            .get(&tab)
            .filter(|url| host_of(url).and_then(Tab::station_for_host) == Some(tab))
            .map_or(tab.home(), String::as_str)
    }
}

/// The host of an `https://` or `http://` address.
fn host_of(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    // The host ends at the first "/", "?", "#" or ":" (port).
    rest.split(['/', '?', '#', ':']).next()
}

/// Where a link opened on a station page goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StationRoute {
    /// Load it in the stations view: a page of one of the stations, or a
    /// blank or inline page the site makes itself.
    Stay,
    /// Open it in the default browser (or mail app): any other site.
    Browser,
    /// Drop it: an address the app should neither show nor hand to the
    /// system (`file:`, `javascript:`, an unparsable link, ...).
    Ignore,
}

/// Decide where a link opened on a station page goes ([`StationRoute`]).
///
/// The stations stay on their own sites, as in StreamForge: sign-ins happen
/// on the stations' own domains, so nothing else needs to show in the app.
///
/// # Arguments
///
/// * `url` - The address being opened, as the web view reports it.
///
/// # Returns
///
/// The route to take.
///
/// # Examples
///
/// ```
/// use tuneforge::tabs::{station_route, StationRoute};
/// assert_eq!(station_route("https://www.iheart.com/live/"), StationRoute::Stay);
/// assert_eq!(station_route("https://www.facebook.com/iheartradio"), StationRoute::Browser);
/// assert_eq!(station_route("file:///C:/Windows/"), StationRoute::Ignore);
/// ```
pub fn station_route(url: &str) -> StationRoute {
    if crate::jellyfin::is_page(url) {
        return StationRoute::Stay;
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return StationRoute::Ignore;
    };
    match parsed.scheme() {
        "https" | "http" => match parsed.host_str().and_then(Tab::station_for_host) {
            Some(_) => StationRoute::Stay,
            None => StationRoute::Browser,
        },
        // Pages a site builds itself (players, sign-in frames).
        "about" | "data" | "blob" => StationRoute::Stay,
        "mailto" | "tel" => StationRoute::Browser,
        _ => StationRoute::Ignore,
    }
}

/// The cover cache's key for a station picture at `artwork_url`:
/// `station-` and a hash of the address. YouTube Music's covers are kept
/// under their 11-character video ids, so the two never meet.
///
/// The hash is FNV-1a, written out because Rust's own hasher may change
/// between versions, which would orphan the cached files.
///
/// # Examples
///
/// ```
/// let key = tuneforge::tabs::cover_key("https://i.iheart.com/v3/catalog/track/1");
/// assert!(key.starts_with("station-") && key.len() == 24);
/// assert_eq!(key, tuneforge::tabs::cover_key("https://i.iheart.com/v3/catalog/track/1"));
/// ```
pub fn cover_key(artwork_url: &str) -> String {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let hash = artwork_url.bytes().fold(OFFSET_BASIS, |hash, byte| {
        // `wrapping_mul` lets the product overflow and wrap, as the
        // algorithm expects (a plain `*` panics on overflow in debug builds).
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    });
    format!("station-{hash:016x}")
}

/// One message from `stations.js`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum StationMessage {
    /// The page script is installed.
    Ready,
    /// A different track or station plays, or none (`media: null`).
    MediaChanged {
        /// What plays now.
        media: Option<StationMedia>,
    },
    /// Playback started or paused.
    PlayState {
        /// `true` once paused.
        paused: bool,
    },
}

impl StationMessage {
    /// Parse the raw string from wry's IPC handler.
    ///
    /// # Errors
    ///
    /// Returns the `serde_json` error for invalid JSON or an unknown `type`.
    pub fn parse(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }
}

/// What a station plays, as `stations.js` reads it from the player bar.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StationMedia {
    /// Tells tracks apart (artist and title).
    pub id: String,
    /// The track title, or the station's fixed one.
    pub title: String,
    /// The artist, or the station's name when no artist is shown.
    pub channel: String,
    /// The page that plays it again (the station, not one song).
    pub url: String,
    /// Length in seconds, when the site shows it.
    pub duration_seconds: Option<f64>,
    /// A live stream (radio): no length, no seeking.
    pub is_live: bool,
    /// The cover picture's address, from the page's media session.
    pub artwork: Option<String>,
    /// A song with a named artist, not a station's own name or fixed title:
    /// only these are scrobbled.
    pub is_track: bool,
}

impl StationMedia {
    /// The track as a [`SongInfo`], for the tray and the OS media controls.
    ///
    /// # Arguments
    ///
    /// * `is_paused` - the play state last reported for this station
    pub fn to_song(&self, is_paused: Option<bool>) -> SongInfo {
        SongInfo {
            title: self.title.clone(),
            artist: self.channel.clone(),
            url: self.url.clone(),
            video_id: self.id.clone(),
            song_duration: self.duration_seconds.unwrap_or(0.0),
            image_src: self.artwork.clone(),
            is_paused,
            ..SongInfo::default()
        }
    }
}

/// The page call that performs `cmd` on a station, or `None` for commands
/// the stations have no control for (likes, queue, seeking, shuffle).
///
/// # Examples
///
/// ```
/// use tuneforge::player::PlayerCommand;
/// use tuneforge::tabs::command_js;
/// assert_eq!(
///     command_js(&PlayerCommand::Next).as_deref(),
///     Some("window.__stationBridge?.run('next');")
/// );
/// assert_eq!(command_js(&PlayerCommand::Shuffle), None);
/// ```
pub fn command_js(cmd: &PlayerCommand) -> Option<String> {
    let name = match cmd {
        PlayerCommand::Play => "play",
        PlayerCommand::Pause => "pause",
        PlayerCommand::PlayPause => "togglePlay",
        PlayerCommand::Next => "next",
        PlayerCommand::Previous => "previous",
        PlayerCommand::ToggleMute => "toggleMute",
        PlayerCommand::SetVolume(volume) => {
            return Some(format!(
                "window.__stationBridge?.run('setVolume', {});",
                volume.clamp(0.0, 100.0)
            ));
        }
        // Only the Jellyfin player can seek; the station pages ignore these.
        PlayerCommand::SeekTo(seconds) => {
            return Some(format!(
                "window.__stationBridge?.run('seekTo', {});",
                seconds.max(0.0)
            ));
        }
        PlayerCommand::SeekBy(seconds) => {
            return Some(format!("window.__stationBridge?.run('seekBy', {seconds});"));
        }
        PlayerCommand::SetLike(_)
        | PlayerCommand::Shuffle
        | PlayerCommand::SwitchRepeat(_)
        | PlayerCommand::SetFullscreen(_)
        | PlayerCommand::AddToQueue { .. }
        | PlayerCommand::MoveInQueue { .. }
        | PlayerCommand::RemoveFromQueue(_)
        | PlayerCommand::SetQueueIndex(_)
        | PlayerCommand::ClearQueue
        | PlayerCommand::ChangeVolume(_) => return None,
    };
    Some(format!("window.__stationBridge?.run('{name}');"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_names_and_homes_are_set_for_every_tab() {
        for tab in Tab::ALL {
            assert!(!tab.id().is_empty());
            assert!(!tab.name().is_empty());
            // The Jellyfin player is the app's own page, not a website.
            assert!(tab.home().starts_with("https://") || tab == Tab::Jellyfin);
            assert_eq!(
                serde_json::to_value(tab).expect("serialise"),
                serde_json::json!(tab.id())
            );
        }
        assert!(!Tab::YoutubeMusic.is_station());
        assert!(Tab::STATIONS.iter().all(|tab| tab.is_station()));
    }

    #[test]
    fn hosts_map_to_their_station() {
        assert_eq!(Tab::station_for_host("pandora.com"), Some(Tab::Pandora));
        assert_eq!(
            Tab::station_for_host("www.iheart.com"),
            Some(Tab::Iheartradio)
        );
        assert_eq!(Tab::station_for_host("seeburg1000.com"), Some(Tab::Seeburg));
        assert_eq!(
            Tab::station_for_host("open.spotify.com"),
            Some(Tab::Spotify)
        );
        assert_eq!(
            Tab::station_for_host("accounts.spotify.com"),
            Some(Tab::Spotify)
        );
        assert_eq!(
            Tab::station_for_host("music.amazon.com"),
            Some(Tab::AmazonMusic)
        );
        assert_eq!(
            Tab::station_for_host("www.amazon.com"),
            Some(Tab::AmazonMusic)
        );
        assert_eq!(Tab::station_for_host("notspotify.com"), None);
        assert_eq!(Tab::station_for_host("evilpandora.com"), None);
        assert_eq!(Tab::station_for_host("pandora.com.evil.net"), None);
        assert_eq!(Tab::station_for_host("music.youtube.com"), None);
    }

    #[test]
    fn bridge_script_names_its_station() {
        let script = bridge_script(Tab::Seeburg);
        assert!(script.contains("SITES['seeburg']"));
        assert!(!script.contains("__SITE_ID__"));
    }

    #[test]
    fn station_links_stay_and_others_leave() {
        for url in [
            "https://www.pandora.com/station/play/1",
            "https://pandora.com/",
            "http://www.iheart.com/live/kjrn/",
            "https://seeburg1000.com/player/",
            "about:blank",
            "blob:https://www.pandora.com/0b1d",
            "data:text/html,<p>hi</p>",
        ] {
            assert_eq!(station_route(url), StationRoute::Stay, "{url}");
        }
        for url in [
            "https://www.facebook.com/iheartradio",
            "https://notpandora.com/",
            // The host is evil.example; "www.pandora.com" is only a user name.
            "https://www.pandora.com@evil.example/",
            "https://music.youtube.com/",
            "mailto:help@iheart.com",
        ] {
            assert_eq!(station_route(url), StationRoute::Browser, "{url}");
        }
        for url in ["file:///C:/Windows/", "javascript:alert(1)", "not a link"] {
            assert_eq!(station_route(url), StationRoute::Ignore, "{url}");
        }
    }

    #[test]
    fn start_url_returns_to_the_last_page_on_the_same_site() {
        let mut tabs = TabsConfig::default();
        assert_eq!(tabs.start_url(Tab::Pandora), Tab::Pandora.home());
        tabs.last_urls.insert(
            Tab::Pandora,
            "https://www.pandora.com/station/play/1".into(),
        );
        tabs.last_urls.insert(
            Tab::Iheartradio,
            "https://evil.example/www.iheart.com".into(),
        );
        assert_eq!(
            tabs.start_url(Tab::Pandora),
            "https://www.pandora.com/station/play/1"
        );
        assert_eq!(tabs.start_url(Tab::Iheartradio), Tab::Iheartradio.home());
    }

    #[test]
    fn hidden_tabs_are_not_opened_at_start() {
        let mut tabs = TabsConfig {
            open: Tab::Seeburg,
            ..TabsConfig::default()
        };
        assert_eq!(tabs.start_tab(), Tab::Seeburg);
        tabs.hidden = vec![Tab::Seeburg, Tab::YoutubeMusic];
        assert_eq!(tabs.start_tab(), Tab::YoutubeMusic);
        assert!(tabs.is_visible(Tab::YoutubeMusic));
    }

    #[test]
    fn config_section_round_trips_and_tolerates_missing_keys() {
        let tabs: TabsConfig = serde_json::from_value(serde_json::json!({
            "open": "iheartradio",
            "lastUrls": { "pandora": "https://www.pandora.com/" },
        }))
        .expect("parse");
        assert_eq!(tabs.open, Tab::Iheartradio);
        assert!(tabs.hidden.is_empty());
        let again: TabsConfig =
            serde_json::from_value(serde_json::to_value(&tabs).expect("serialise"))
                .expect("parse again");
        assert_eq!(again, tabs);
    }

    #[test]
    fn unknown_ids_are_skipped_not_fatal() {
        let tabs: TabsConfig = serde_json::from_value(serde_json::json!({
            "open": "tidal",
            "lastUrls": { "tidal": "https://listen.tidal.com/", "seeburg": "https://seeburg1000.com/player/" },
            "hidden": ["tidal", "pandora"],
        }))
        .expect("parse");
        assert_eq!(tabs.open, Tab::YoutubeMusic);
        assert_eq!(tabs.last_urls.len(), 1);
        assert_eq!(tabs.hidden, vec![Tab::Pandora]);
        assert!(!tabs.play_together);
        for tab in Tab::ALL {
            assert_eq!(Tab::from_id(tab.id()), Some(tab));
        }
    }

    #[test]
    fn the_order_starts_as_listed_and_moves_one_place_at_a_time() {
        // Arrange: Spotify first; repeats and unknown ids in the file are dropped.
        let mut tabs: TabsConfig = serde_json::from_value(serde_json::json!({
            "order": ["spotify", "tidal", "spotify", "pandora"],
        }))
        .expect("parse");
        assert_eq!(tabs.order, [Tab::Spotify, Tab::Pandora]);
        assert_eq!(
            tabs.ordered(),
            [
                Tab::Spotify,
                Tab::Pandora,
                Tab::YoutubeMusic,
                Tab::Iheartradio,
                Tab::Seeburg,
                Tab::AmazonMusic,
                Tab::Jellyfin,
            ]
        );

        // Act and assert: the ends do not move past the edge.
        assert!(!tabs.move_tab(Tab::Spotify, Direction::Earlier));
        assert!(!tabs.move_tab(Tab::Jellyfin, Direction::Later));
        assert!(tabs.move_tab(Tab::YoutubeMusic, Direction::Earlier));
        assert!(tabs.move_tab(Tab::YoutubeMusic, Direction::Earlier));
        assert!(tabs.move_tab(Tab::Seeburg, Direction::Later));
        assert_eq!(
            tabs.ordered(),
            [
                Tab::YoutubeMusic,
                Tab::Spotify,
                Tab::Pandora,
                Tab::Iheartradio,
                Tab::AmazonMusic,
                Tab::Seeburg,
                Tab::Jellyfin,
            ]
        );
        let saved = serde_json::to_value(&tabs).expect("serialize");
        assert_eq!(saved["order"][0], "youtube-music");
        let again: TabsConfig = serde_json::from_value(saved).expect("parse again");
        assert_eq!(again.ordered(), tabs.ordered());
    }

    #[test]
    fn play_together_round_trips() {
        let tabs = TabsConfig {
            play_together: true,
            ..TabsConfig::default()
        };
        let json = serde_json::to_value(&tabs).expect("serialize");
        assert_eq!(json["playTogether"], true);
        let back: TabsConfig = serde_json::from_value(json).expect("parse");
        assert_eq!(back, tabs);
    }

    #[test]
    fn messages_parse() {
        assert_eq!(
            StationMessage::parse(r#"{"type":"ready"}"#).expect("ready"),
            StationMessage::Ready
        );
        assert_eq!(
            StationMessage::parse(r#"{"type":"play-state","paused":false}"#).expect("state"),
            StationMessage::PlayState { paused: false }
        );
        let changed = StationMessage::parse(
            r#"{"type":"media-changed","media":{"id":"A\nT","title":"T","channel":"A",
                "url":"https://www.iheart.com/live/1/","durationSeconds":null,"isLive":true}}"#,
        )
        .expect("media");
        let StationMessage::MediaChanged { media: Some(media) } = changed else {
            panic!("expected media, got {changed:?}");
        };
        assert!(media.is_live);
        assert_eq!(media.title, "T");
        assert_eq!(
            StationMessage::parse(r#"{"type":"media-changed","media":null}"#).expect("none"),
            StationMessage::MediaChanged { media: None }
        );
        assert!(StationMessage::parse(r#"{"type":"unknown"}"#).is_err());
    }

    #[test]
    fn media_becomes_a_song() {
        let media = StationMedia {
            id: "Artist\nTitle".into(),
            title: "Title".into(),
            channel: "Artist".into(),
            url: "https://www.pandora.com/station/play/1".into(),
            duration_seconds: Some(200.0),
            is_live: false,
            artwork: Some("https://i.iheart.com/cover.jpg".into()),
            is_track: true,
        };
        let song = media.to_song(Some(false));
        assert_eq!(
            song.image_src.as_deref(),
            Some("https://i.iheart.com/cover.jpg")
        );
        assert_eq!(song.title, "Title");
        assert_eq!(song.artist, "Artist");
        assert_eq!(song.video_id, "Artist\nTitle");
        assert_eq!(song.song_duration, 200.0);
        assert_eq!(song.is_paused, Some(false));
    }

    #[test]
    fn commands_map_to_page_calls() {
        assert_eq!(
            command_js(&PlayerCommand::PlayPause).as_deref(),
            Some("window.__stationBridge?.run('togglePlay');")
        );
        assert_eq!(
            command_js(&PlayerCommand::SetVolume(150.0)).as_deref(),
            Some("window.__stationBridge?.run('setVolume', 100);")
        );
        assert_eq!(
            command_js(&PlayerCommand::SeekBy(10.0)).as_deref(),
            Some("window.__stationBridge?.run('seekBy', 10);")
        );
        assert_eq!(
            command_js(&PlayerCommand::SeekTo(-3.0)).as_deref(),
            Some("window.__stationBridge?.run('seekTo', 0);")
        );
        assert_eq!(command_js(&PlayerCommand::ClearQueue), None);
    }
}
