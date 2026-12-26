//! Persistent configuration.
//!
//! ORIGIN: `src/config/defaults.ts` + `src/config/store.ts` of the original
//! app (bundled into `dist/main/config-*.js`). The original uses the
//! `electron-store` package, which keeps one JSON file and exposes
//! dot-path getters like `get("options.tray")`.
//!
//! Here we use a plain `serde` struct instead. The JSON *shape* and *key
//! names* are kept identical to the original (`window-size`,
//! `options.trayClickPlayPause`, `plugins.<name>.enabled`, ...) so the file
//! is familiar if you have ever opened the original app's `config.json`.
//!
//! DESIGN CHOICE: we deliberately do **not** read/write the original app's
//! file (`%APPDATA%\YouTube Music\config.json`). That file contains settings
//! for ~45 plugins we do not implement, and writing it back from Rust could
//! corrupt it for the real app. Our file lives at
//! `%APPDATA%\tuneforge\config.json` instead. Unknown keys are still
//! preserved (see the `extra` fields) so hand-edited values survive a save.

use crate::jellyfin::JellyfinConfig;
use crate::tabs::TabsConfig;
use crate::vault::Vault;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Folder name used under the OS config / data directories.
pub const APP_DIR_NAME: &str = "tuneforge";

/// Folder names of the project's earlier names, newest first: `perry`
/// (1.0 to 1.1) and `ai_youtube_music` (before 1.0). The newest one found is
/// moved to [`APP_DIR_NAME`] once, by [`migrate_legacy_dirs`].
const LEGACY_APP_DIR_NAMES: [&str; 2] = ["perry", "ai_youtube_music"];

/// The default page — `url` in the original defaults object (`zn`).
pub const DEFAULT_URL: &str = "https://music.youtube.com";

/// Zoom levels WebView2 accepts: 25% to 500%, the same limits as Edge.
pub const ZOOM_RANGE: std::ops::RangeInclusive<f64> = 0.25..=5.0;

// -----------------------------------------------------------------------------
// Top-level config. Field-for-field port of the `zn` defaults object found in
// dist/main/config-CessDFjh.js:
//
//   {
//     "window-size": { width: 1100, height: 550 },
//     "window-maximized": false,
//     "window-position": { x: -1, y: -1 },
//     url: "https://music.youtube.com",
//     options: { ... },
//     plugins: {}
//   }
// -----------------------------------------------------------------------------
/// The whole config file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Last non-maximized window size, in logical pixels (Electron "DIPs").
    #[serde(rename = "window-size")]
    pub window_size: WindowSize,

    /// Whether the window was maximized when last closed.
    #[serde(rename = "window-maximized")]
    pub window_maximized: bool,

    /// Last window position, in logical pixels. `(-1, -1)` is the original
    /// default; it is still run through the off-screen check on startup.
    #[serde(rename = "window-position")]
    pub window_position: WindowPosition,

    /// The page to load on start when `options.resumeOnStart` is true.
    /// Updated to the canonical URL of each song that starts playing
    /// (see `song-info.ts`: `t("url", o.urlCanonical)`).
    pub url: String,

    /// General app settings.
    pub options: Options,

    /// The window's tabs: the one open, each station's last page, hidden ones.
    pub tabs: TabsConfig,

    /// The Jellyfin player's server and sign-in (its token is kept in the OS
    /// credential store, see `crate::vault`).
    pub jellyfin: JellyfinConfig,

    /// Per-plugin settings, keyed by plugin id (e.g. `"api-server"`).
    /// Kept as raw JSON because each plugin has its own schema; use
    /// [`Config::plugin`] to read one as a typed struct.
    pub plugins: Map<String, Value>,

    /// Any other top-level keys (preserved on save, otherwise ignored).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            window_size: WindowSize::default(),
            window_maximized: false,
            window_position: WindowPosition::default(),
            url: DEFAULT_URL.to_owned(),
            options: Options::default(),
            tabs: TabsConfig::default(),
            jellyfin: JellyfinConfig::default(),
            plugins: Map::new(),
            extra: Map::new(),
        }
    }
}

/// A window size in logical pixels.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct WindowSize {
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

impl Default for WindowSize {
    fn default() -> Self {
        Self {
            width: 1100.0,
            height: 550.0,
        }
    }
}

/// A window's top-left corner in logical pixels.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct WindowPosition {
    /// Distance from the left of the primary screen.
    pub x: f64,
    /// Distance from the top of the primary screen.
    pub y: f64,
}

impl Default for WindowPosition {
    fn default() -> Self {
        Self { x: -1.0, y: -1.0 }
    }
}

// -----------------------------------------------------------------------------
// `options.*` — general app settings.
//
// Only the options this port actually honours are typed fields. Every other
// original option (autoUpdates, startAtLogin, themes, likeButtons, ...) is
// kept in `extra` untouched. Each typed field notes where the original reads it.
// -----------------------------------------------------------------------------
/// `options.*`: general app settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    /// Show a tray icon; closing the window then hides it instead of quitting.
    /// (tray.ts `n("options.tray")`, index.ts close handler)
    pub tray: bool,

    /// Show the window at startup. When false the app starts hidden
    /// (only useful together with `tray`). (index.ts `ready-to-show`)
    pub app_visible: bool,

    /// Keep the window above all others. (index.ts `setAlwaysOnTop`)
    pub always_on_top: bool,

    /// Pass `--disable-gpu` to the browser engine.
    /// (index.ts reads it before `app.disableHardwareAcceleration()`)
    pub disable_hardware_acceleration: bool,

    /// Left-clicking the tray icon toggles play/pause instead of showing or
    /// hiding the window. (tray.ts click handler)
    pub tray_click_play_pause: bool,

    /// Re-open the last song's URL on start instead of the home page.
    /// (index.ts `m("options.resumeOnStart") ? m("url") : g.url`)
    pub resume_on_start: bool,

    /// Proxy server, e.g. `socks5://127.0.0.1:1080`. Empty = no proxy.
    /// (index.ts `appendSwitch("proxy-server", ...)`)
    pub proxy: String,

    /// Send a fixed desktop-Chrome User-Agent. The original added this to
    /// get past Google's "this browser may not be secure" sign-in block.
    pub override_user_agent: bool,

    /// For podcasts / "other" videos, keep the uploader as the artist instead
    /// of replacing it with the channel name. (song-info.ts)
    pub use_podcast_participant_as_artist: bool,

    /// If set, the window title is fixed to this string instead of tracking
    /// the page title. (index.ts `page-title-updated` handler)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_window_title: Option<String>,

    /// Page zoom (1.0 = 100%), changed with Ctrl+scroll, Ctrl+= / Ctrl+- and
    /// reset with Ctrl+0.
    ///
    /// NEW IN THIS PORT: the original has no such option. Electron's
    /// Chromium remembers zoom per site on its own, but WebView2 forgets it
    /// on restart, so we store it here. Clamped to [`ZOOM_RANGE`] on load.
    pub zoom_factor: f64,

    /// Check GitHub for a newer release on start (release builds only).
    /// (index.ts `options.autoUpdates`)
    pub auto_updates: bool,

    /// Start the app when you sign in to your computer.
    /// (index.ts `app.setLoginItemSettings({ openAtLogin })`)
    pub start_at_login: bool,

    /// Make this app the handler for `youtubemusic://` links.
    ///
    /// NEW IN THIS PORT: the original always registers itself
    /// (`app.setAsDefaultProtocolClient`). Here it is opt-in, so installing
    /// this port next to the original does not take its links away.
    /// Turning it off removes the registration, if it points to this app.
    pub register_protocol: bool,

    /// NEW IN THIS PORT: show the song in the OS media controls (Windows
    /// volume flyout and lock screen, Linux MPRIS), see `media_session`.
    pub system_media_controls: bool,

    /// Restart by itself after a menu change that needs one, instead of
    /// asking. (menu.ts `options.restartOnConfigChanges`)
    pub restart_on_config_changes: bool,

    /// CSS files layered over YouTube Music, in order. (index.ts `options.themes`)
    pub themes: Vec<String>,

    /// NEW IN THIS PORT: the colour scheme, see `themes::ColorTheme`.
    pub color_theme: crate::themes::ColorTheme,

    /// Every other original option, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Options {
    fn default() -> Self {
        // Values copied from the original defaults object.
        Self {
            tray: false,
            app_visible: true,
            always_on_top: false,
            disable_hardware_acceleration: false,
            tray_click_play_pause: false,
            resume_on_start: true,
            proxy: String::new(),
            override_user_agent: false,
            use_podcast_participant_as_artist: false,
            custom_window_title: None,
            zoom_factor: 1.0,
            auto_updates: true,
            start_at_login: false,
            register_protocol: false,
            restart_on_config_changes: false,
            system_media_controls: true,
            themes: Vec::new(),
            color_theme: crate::themes::ColorTheme::default(),
            extra: Map::new(),
        }
    }
}

// -----------------------------------------------------------------------------
// Typed views of the two plugins this port implements.
// -----------------------------------------------------------------------------

/// `plugins.api-server` — see src/api_server.rs.
///
/// ORIGINAL DEFAULTS (src/plugins/api-server/config.ts):
/// `{ enabled: false, hostname: "0.0.0.0", port: 26538, authStrategy: "AUTH_AT_FIRST",
///    secret: Date.now().toString(36), authorizedClients: [], useHttps: false, ... }`
///
/// DIFFERENCES:
/// * Listens on `127.0.0.1` (this PC only) by default instead of `0.0.0.0`.
/// * With `AUTH_AT_FIRST`, programs on this PC need no token (see
///   `api_server::auth`); only network clients must be approved.
/// * `secret` is 32 random bytes instead of the current time in base 36,
///   which anyone could guess.
/// * `useHttps`, `certPath` and `keyPath` are kept in `extra` but unused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ApiServerConfig {
    /// Start the server.
    pub enabled: bool,
    /// Address to listen on (`127.0.0.1` = this PC only).
    pub hostname: String,
    /// Port to listen on.
    pub port: u16,
    /// Who must present a token.
    pub auth_strategy: AuthStrategy,
    /// Key that signs access tokens. Generated on first start (see
    /// [`ApiServerConfig::ensure_secret`]); changing it revokes every token.
    pub secret: String,
    /// Client ids the user has approved. Removing one revokes its token.
    pub authorized_clients: Vec<String>,
    /// Other original keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `plugins.api-server.authStrategy`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthStrategy {
    /// A client must be approved once (a dialog asks), then use its token.
    /// Programs on this PC are exempt in this port.
    #[default]
    #[serde(rename = "AUTH_AT_FIRST")]
    AuthAtFirst,
    /// No tokens at all: anyone who can reach the port has full control.
    #[serde(rename = "NONE")]
    Disabled,
}

impl Default for ApiServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            hostname: "127.0.0.1".into(),
            port: 26538,
            auth_strategy: AuthStrategy::default(),
            secret: String::new(),
            authorized_clients: Vec::new(),
            extra: Map::new(),
        }
    }
}

impl ApiServerConfig {
    /// Fill in a random `secret` if there is none yet.
    ///
    /// # Returns
    ///
    /// `true` if a secret was created, so the config should be saved.
    ///
    /// # Errors
    ///
    /// Returns the OS error if no random bytes are available.
    pub fn ensure_secret(&mut self) -> Result<bool, getrandom::Error> {
        if !self.secret.is_empty() {
            return Ok(false);
        }
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes)?;
        // Hex: `{:02x}` prints each byte as two lowercase hex digits.
        self.secret = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(true)
    }
}

/// `plugins.shortcuts` — see src/media_keys.rs.
///
/// ORIGINAL DEFAULTS (dist/main/shortcuts-*.js):
/// `{ enabled: false, overrideMediaKeys: false, global: {...}, local: {...} }`
///
/// DIFFERENCE: in Electron the hardware media keys work out of the box
/// through Chromium's Media Session support, and `overrideMediaKeys` only
/// replaced that. A WebView2 window does not reliably get the keys, so here
/// media keys are registered by default (`media_keys: true`). Set it to
/// `false` if another player should own the keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShortcutsConfig {
    /// Register Play/Pause, Next and Previous system-wide.
    pub media_keys: bool,
}

impl Default for ShortcutsConfig {
    fn default() -> Self {
        Self { media_keys: true }
    }
}

/// `plugins.do-not-track` — the ad blocker (see src/adblock.js).
///
/// ORIGINAL DEFAULTS (dist/main/do-not-track-*.js):
/// `{ enabled: false, cache: true, blocker: "In player", additionalBlockLists: [], disableDefaultLists: false }`
///
/// Two modes, same strings as the original:
/// * [`BLOCKER_IN_PLAYER`]: remove ads from YouTube's player data (src/adblock.js).
/// * [`BLOCKER_WITH_BLOCKLISTS`]: also block ad and tracker requests with
///   uBlock Origin-style filter lists (src/blocklist.rs). `cache`,
///   `additionalBlockLists` and `disableDefaultLists` apply to this mode.
///   An unknown value logs a warning and means "In player".
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AdblockConfig {
    /// Turn ad blocking on.
    pub enabled: bool,
    /// Blocking mode: [`BLOCKER_IN_PLAYER`] or [`BLOCKER_WITH_BLOCKLISTS`].
    pub blocker: String,
    /// Keep the built filter engine on disk so the next start is instant.
    pub cache: bool,
    /// Extra filter list URLs, on top of (or instead of) the default lists.
    pub additional_block_lists: Vec<String>,
    /// Use only `additionalBlockLists`.
    pub disable_default_lists: bool,
    /// Other original keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The value of `blocker` for the player-data mode (string from the original).
pub const BLOCKER_IN_PLAYER: &str = "In player";

/// The value of `blocker` for the filter-list mode (string from the original).
pub const BLOCKER_WITH_BLOCKLISTS: &str = "With blocklists";

impl Default for AdblockConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            blocker: BLOCKER_IN_PLAYER.into(),
            cache: true,
            additional_block_lists: Vec::new(),
            disable_default_lists: false,
            extra: Map::new(),
        }
    }
}

impl AdblockConfig {
    /// Whether filter lists are in use (the mode is "With blocklists").
    pub fn uses_blocklists(&self) -> bool {
        self.enabled && self.blocker == BLOCKER_WITH_BLOCKLISTS
    }
}

/// `plugins.precise-volume` — exact volume steps (see src/scroll_volume.js).
///
/// ORIGINAL DEFAULTS (src/plugins/precise-volume/index.ts):
/// `{ enabled: false, steps: 1, arrowsShortcut: true,
///    globalShortcuts: { volumeUp: "", volumeDown: "" }, savedVolume: undefined }`
///
/// DIFFERENCE: enabled by default here (it was asked for as standard
/// behaviour of this port).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PreciseVolumeConfig {
    /// Turn the plugin on.
    pub enabled: bool,
    /// Volume change per wheel notch or key press, in percent. Read it with
    /// [`PreciseVolumeConfig::steps`], which clamps it.
    pub steps: u32,
    /// Arrow Up / Arrow Down change the volume while the window has focus.
    pub arrows_shortcut: bool,
    /// System-wide volume keys, as Electron accelerators (e.g.
    /// `"CommandOrControl+Shift+Up"`); empty = none.
    pub global_shortcuts: VolumeShortcuts,
    /// The volume you last set, restored on start. Written by the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_volume: Option<f64>,
    /// Other original keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `plugins.precise-volume.globalShortcuts`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VolumeShortcuts {
    /// Louder.
    pub volume_up: String,
    /// Quieter.
    pub volume_down: String,
}

impl Default for PreciseVolumeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            steps: 1,
            arrows_shortcut: true,
            global_shortcuts: VolumeShortcuts::default(),
            saved_volume: None,
            extra: Map::new(),
        }
    }
}

impl PreciseVolumeConfig {
    /// `steps` limited to a sensible 1–100.
    pub fn steps(&self) -> u32 {
        self.steps.clamp(1, 100)
    }
}

/// `plugins.synced-lyrics` — see src/lyrics.rs and src/synced_lyrics.js.
///
/// ORIGINAL DEFAULTS (dist/main/synced-lyrics-*.js):
/// `{ enabled: false, preciseTiming: true, showLyricsEvenIfInexact: true,
///    showTimeCodes: false, defaultTextString: "♪", lineEffect: "fancy", romanization: true }`
///
/// DIFFERENCE: enabled by default here. `preciseTiming`, `romanization`,
/// `preferredProvider` and `convertChineseCharacter` are kept in `extra`
/// but unused (timing is always precise; the rest are not ported).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncedLyricsConfig {
    /// Search for and show synced lyrics.
    pub enabled: bool,
    /// Also accept lyrics from a looser free-text search when the exact
    /// artist + title search finds nothing.
    pub show_lyrics_even_if_inexact: bool,
    /// Show `[01:23.45]` before each line.
    pub show_time_codes: bool,
    /// Placeholder for instrumental gaps: a string (`"♪"`), or a list
    /// (`[".", "..", "..."]`) that is animated frame by frame.
    pub default_text_string: Value,
    /// `"fancy"` (big, glowing), `"scale"`, `"offset"` or `"focus"`.
    pub line_effect: String,
    /// Other original keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for SyncedLyricsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_lyrics_even_if_inexact: true,
            show_time_codes: false,
            default_text_string: Value::String("♪".into()),
            line_effect: "fancy".into(),
            extra: Map::new(),
        }
    }
}

/// `plugins.downloader` — see src/downloader.rs.
///
/// Keeps the original's `downloadFolder` key; its other keys (presets,
/// playlist options) are preserved but unused. `ytDlpPath` is new: this
/// port downloads with yt-dlp.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DownloaderConfig {
    /// Show the Download menu.
    pub enabled: bool,
    /// Where downloads go; empty: the user's Downloads folder.
    pub download_folder: String,
    /// The yt-dlp program; empty: TuneForge's own copy (src/tools.rs).
    pub yt_dlp_path: String,
    /// The file type of "best audio only" downloads.
    pub audio_format: AudioFormat,
    /// Download with the YouTube Music account signed in to TuneForge (see
    /// `cookies`). Off by default: YouTube may flag accounts used this way.
    pub use_sign_in: bool,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The file type audio downloads are saved as (`plugins.downloader.audioFormat`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    /// `.opus`: YouTube's own audio codec, so only the container changes and
    /// nothing is lost.
    #[default]
    Opus,
    /// `.mp3`: re-encoded at the best variable bit rate; plays everywhere.
    Mp3,
}

impl AudioFormat {
    /// Every choice, in the order shown.
    pub const ALL: [AudioFormat; 2] = [AudioFormat::Opus, AudioFormat::Mp3];

    /// The name yt-dlp uses for it (`--audio-format`), also the file extension.
    pub fn extension(self) -> &'static str {
        match self {
            AudioFormat::Opus => "opus",
            AudioFormat::Mp3 => "mp3",
        }
    }

    /// The name shown in the settings window.
    pub fn label(self) -> &'static str {
        match self {
            AudioFormat::Opus => "Opus (best quality, nothing re-encoded)",
            AudioFormat::Mp3 => "MP3 (re-encoded; plays everywhere)",
        }
    }
}

/// `plugins.sponsorblock` — see src/sponsorblock.rs and src/sponsorblock.js.
///
/// ORIGINAL DEFAULTS (src/plugins/sponsorblock/index.ts):
/// `{ enabled: false, apiURL: "https://sponsor.ajay.app",
///    categories: ["sponsor", "intro", "outro", "interaction", "selfpromo", "music_offtopic"] }`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SponsorBlockConfig {
    /// Skip segments.
    pub enabled: bool,
    /// SponsorBlock server. The key is spelled `apiURL` in the original.
    #[serde(rename = "apiURL")]
    pub api_url: String,
    /// Which kinds of segment to skip (SponsorBlock category names).
    pub categories: Vec<String>,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for SponsorBlockConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            api_url: "https://sponsor.ajay.app".into(),
            categories: [
                "sponsor",
                "intro",
                "outro",
                "interaction",
                "selfpromo",
                "music_offtopic",
            ]
            .map(String::from)
            .into(),
            extra: Map::new(),
        }
    }
}

/// `plugins.discord` — Discord Rich Presence, see src/discord.rs.
///
/// ORIGINAL DEFAULTS (src/plugins/discord/index.ts):
/// `{ enabled: false, autoReconnect: true, activityTimeoutEnabled: true,
///    activityTimeoutTime: 600000, playOnYouTubeMusic: true, hideGitHubButton: false,
///    hideDurationLeft: false, statusDisplayType: 2 }`
///
/// DIFFERENCES: `hideGitHubButton` defaults to `true` (this project's
/// repository is private, so the button would lead to a 404), and
/// `clientId` is new: the Discord application shown as "Listening to ...".
/// It defaults to the original app's.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiscordConfig {
    /// Show what is playing in Discord.
    pub enabled: bool,
    /// Keep retrying every 5 s while Discord is not running.
    pub auto_reconnect: bool,
    /// Clear the status after `activityTimeoutTime` of being paused.
    pub activity_timeout_enabled: bool,
    /// How long (ms) to stay paused before the status is cleared.
    pub activity_timeout_time: u64,
    /// Add a "Play on YouTube Music" button.
    #[serde(rename = "playOnYouTubeMusic")]
    pub play_on_youtube_music: bool,
    /// Leave out the "View App On GitHub" button.
    #[serde(rename = "hideGitHubButton")]
    pub hide_github_button: bool,
    /// Leave out the progress bar / time left.
    pub hide_duration_left: bool,
    /// Which text Discord shows in the member list: 0 = app name,
    /// 1 = artist (`state`), 2 = song title (`details`).
    pub status_display_type: u8,
    /// Discord application id.
    pub client_id: String,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The Discord application id the original registered.
pub const DISCORD_CLIENT_ID: &str = "1177081335727267940";

impl Default for DiscordConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_reconnect: true,
            activity_timeout_enabled: true,
            activity_timeout_time: 10 * 60 * 1000,
            play_on_youtube_music: true,
            hide_github_button: true,
            hide_duration_left: false,
            status_display_type: 2,
            client_id: DISCORD_CLIENT_ID.into(),
            extra: Map::new(),
        }
    }
}

/// `plugins.notifications` — a desktop notification when a song starts, see
/// src/notifications.rs.
///
/// ORIGINAL DEFAULTS (src/plugins/notifications/index.ts):
/// `{ enabled: false, unpauseNotification: false, urgency: 'normal',
///    interactive: true, toastStyle: 1, refreshOnPlayPause: false,
///    trayControls: true, hideButtonText: false }`
///
/// DIFFERENCES: the buttons on the notification (`interactive`,
/// `toastStyle`, `trayControls`, `hideButtonText`) are not ported; those
/// keys are kept but unused.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationsConfig {
    /// Show a notification when a song starts.
    pub enabled: bool,
    /// Also when a paused song plays again.
    pub unpause_notification: bool,
    /// How insistent it is: `low`, `normal` or `critical` (stays until
    /// dismissed).
    pub urgency: NotificationUrgency,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `plugins.crossfade` — fade songs in and out, see src/crossfade.js.
///
/// DIFFERENCES: the original overlapped the next song with the current one.
/// YouTube Music plays one song at a time, so here the current song fades
/// out over its last `fadeOutDuration` ms and the next fades in over its
/// first `fadeInDuration` ms. The original's `secondsBeforeEnd` is kept but
/// unused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CrossfadeConfig {
    /// Fade songs in and out.
    pub enabled: bool,
    /// How long a song fades in, in milliseconds.
    pub fade_in_duration: u32,
    /// How long a song fades out before its end, in milliseconds.
    pub fade_out_duration: u32,
    /// `"linear"` (default) or `"logarithmic"` (even-sounding steps). Any
    /// JSON value is accepted, so an unexpected one cannot reset the plugin;
    /// anything but `"logarithmic"` fades linearly.
    pub fade_scaling: Value,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for CrossfadeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            fade_in_duration: 1500,
            fade_out_duration: 5000,
            fade_scaling: Value::from("linear"),
            extra: Map::new(),
        }
    }
}

/// `plugins.skip-silences` — jump over silent parts of songs, see
/// src/skip_silences.js.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SkipSilencesConfig {
    /// Skip silences.
    pub enabled: bool,
    /// Only the silence before a song's first sound.
    pub only_skip_beginning: bool,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `plugins.playback-speed` — a speed button in the player bar, see
/// src/playback_speed.js.
///
/// ORIGINAL DEFAULTS (src/plugins/playback-speed/index.ts):
/// `{ enabled: false }`
///
/// DIFFERENCES: a button in the player bar instead of a slider in the
/// song's menu (click for the next speed, scroll to fine-tune).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlaybackSpeedConfig {
    /// Show the speed button.
    pub enabled: bool,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `plugins.taskbar-mediacontrol` — previous, play/pause and next buttons in
/// the taskbar's window preview (Windows), see src/taskbar.rs.
///
/// ORIGINAL DEFAULTS (src/plugins/taskbar-mediacontrol/index.ts):
/// `{ enabled: false }`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TaskbarMediaControlConfig {
    /// Show the buttons.
    pub enabled: bool,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `plugins.notifications.urgency`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationUrgency {
    /// Shown quietly (Linux: may skip the pop-up).
    Low,
    /// The usual pop-up.
    #[default]
    Normal,
    /// Stays on screen until dismissed.
    Critical,
}

/// `plugins.scrobbler` — Last.fm and ListenBrainz, see src/scrobbler.rs.
///
/// ORIGINAL DEFAULTS (src/plugins/scrobbler/index.ts):
/// `{ enabled: false, scrobbleOtherMedia: true, alternativeTitles: true,
///    alternativeArtist: true, scrobblers: { lastfm: { enabled: false, token, sessionKey,
///    apiRoot, apiKey, secret }, listenbrainz: { enabled: false, token, apiRoot } } }`
///
/// DIFFERENCE: the Last.fm API key and secret are **not** stored here (the
/// original ships its author's). They come from `LASTFM_API_KEY` and
/// `LASTFM_SECRET` in a `.env` file; see `scrobbler::Credentials`. Any
/// `apiKey`/`secret` left in the file are ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScrobblerConfig {
    /// Scrobble at all.
    pub enabled: bool,
    /// Also scrobble podcasts and other videos, not only songs and music videos.
    pub scrobble_other_media: bool,
    /// Use YouTube's alternative title when it has one (e.g. the original script).
    pub alternative_titles: bool,
    /// Use the first YouTube tag as the artist when there is one.
    pub alternative_artist: bool,
    /// The services.
    pub scrobblers: Scrobblers,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for ScrobblerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            scrobble_other_media: true,
            alternative_titles: true,
            alternative_artist: true,
            scrobblers: Scrobblers::default(),
            extra: Map::new(),
        }
    }
}

/// `plugins.scrobbler.scrobblers`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Scrobblers {
    /// Last.fm.
    pub lastfm: LastFmConfig,
    /// ListenBrainz.
    pub listenbrainz: ListenBrainzConfig,
}

/// `plugins.scrobbler.scrobblers.lastfm`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LastFmConfig {
    /// Scrobble to Last.fm.
    pub enabled: bool,
    /// The session key Last.fm gives after you approve the app. Written by
    /// the app; delete it to sign in again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_key: Option<String>,
    /// Last.fm API address.
    pub api_root: String,
    /// Other keys (the original's `token`, `apiKey`, `secret`), preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for LastFmConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            session_key: None,
            api_root: "https://ws.audioscrobbler.com/2.0/".into(),
            extra: Map::new(),
        }
    }
}

/// `plugins.scrobbler.scrobblers.listenbrainz`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ListenBrainzConfig {
    /// Submit listens to ListenBrainz.
    pub enabled: bool,
    /// Your ListenBrainz user token (as in the original). `LISTENBRAINZ_TOKEN`
    /// in `.env` takes precedence and keeps it out of this file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// ListenBrainz API address.
    pub api_root: String,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for ListenBrainzConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            token: None,
            api_root: "https://api.listenbrainz.org/1/".into(),
            extra: Map::new(),
        }
    }
}

/// `plugins.equalizer` — see src/audio.js.
///
/// ORIGINAL DEFAULTS (src/plugins/equalizer/index.ts):
/// `{ enabled: false, filters: [], presets: { "bass-booster": false } }`
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EqualizerConfig {
    /// Apply the filters.
    pub enabled: bool,
    /// Your own filters, applied in order.
    pub filters: Vec<FilterConfig>,
    /// Built-in presets by name, `true` = on. Known: `"bass-booster"`.
    pub presets: Map<String, Value>,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One Web Audio `BiquadFilterNode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterConfig {
    /// `"lowshelf"`, `"highshelf"`, `"peaking"`, `"lowpass"`, `"highpass"`,
    /// `"bandpass"`, `"notch"` or `"allpass"`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Frequency in Hz.
    pub frequency: f64,
    /// Quality factor (how narrow the band is).
    #[serde(rename = "Q")]
    pub q: f64,
    /// Boost (positive) or cut (negative) in dB.
    pub gain: f64,
}

impl Default for EqualizerConfig {
    fn default() -> Self {
        let mut presets = Map::new();
        presets.insert("bass-booster".into(), Value::Bool(false));
        Self {
            enabled: false,
            filters: Vec::new(),
            presets,
            extra: Map::new(),
        }
    }
}

impl EqualizerConfig {
    /// `filters` followed by the filters of every preset that is on (port
    /// of the original's `filtersToApply`). Unknown presets are ignored.
    pub fn active_filters(&self) -> Vec<FilterConfig> {
        let presets = self
            .presets
            .iter()
            .filter(|(_, on)| on.as_bool() == Some(true))
            .filter_map(|(name, _)| match name.as_str() {
                "bass-booster" => Some(FilterConfig {
                    kind: "lowshelf".into(),
                    frequency: 80.0,
                    q: 100.0,
                    gain: 12.0,
                }),
                _ => None,
            });
        self.filters.iter().cloned().chain(presets).collect()
    }
}

/// `plugins.visualizer` — see src/visualizer.js.
///
/// ORIGINAL DEFAULTS (src/plugins/visualizer/index.ts): `{ enabled: false,
/// type: "butterchurn", butterchurn: {...}, vudio: {...}, wave: {...} }`
///
/// DIFFERENCE: `type` defaults to `"vudio"` (bars), because the Butterchurn
/// library is not included. The per-type sub-settings are kept but unused.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualizerConfig {
    /// Draw the visualizer over the player.
    pub enabled: bool,
    /// `"vudio"` (bars) or `"wave"`; `"butterchurn"` draws bars.
    #[serde(rename = "type")]
    pub kind: String,
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for VisualizerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: "vudio".into(),
            extra: Map::new(),
        }
    }
}

/// `plugins.video-toggle` — see src/video_toggle.js.
///
/// ORIGINAL DEFAULTS (dist/main/video-toggle-*.js):
/// `{ enabled: false, hideVideo: false, mode: "custom", forceHide: false, align: "left" }`
///
/// DIFFERENCE: enabled by default here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VideoToggleConfig {
    /// Inject the Song/Video switch script.
    pub enabled: bool,
    /// Remembered switch position: `true` = show album art instead of video.
    /// Updated by the page when you flip the switch.
    pub hide_video: bool,
    /// `"custom"` (our Song/Video switch), `"native"` (YouTube Music's own
    /// toggle, forced on) or `"disabled"` (YouTube Music's toggle forced off).
    pub mode: String,
    /// Remove the video/art panel completely; the queue/lyrics panel takes
    /// the full width. Overrides `mode`.
    pub force_hide: bool,
    /// Position of the custom switch: `"left"`, `"middle"` or `"right"`.
    pub align: String,
    /// Other original keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for VideoToggleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hide_video: false,
            mode: "custom".into(),
            force_hide: false,
            align: "left".into(),
            extra: Map::new(),
        }
    }
}

// -----------------------------------------------------------------------------
// Loading / saving
// -----------------------------------------------------------------------------

impl Config {
    /// `%APPDATA%\tuneforge\config.json` on Windows
    /// (`~/.config/tuneforge/config.json` on Linux).
    pub fn path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_DIR_NAME)
            .join("config.json")
    }

    /// Load the config, falling back to defaults when the file is missing.
    ///
    /// Like the original (`clearInvalidConfig: false`), a corrupt file is
    /// **not** overwritten: we log the error and run with defaults, and the
    /// broken file is renamed to `config.json.bak` so it is not lost.
    pub fn load() -> Self {
        let path = Self::path();
        match fs::read_to_string(&path) {
            Ok(text) => match Self::from_json(&text) {
                Ok(cfg) => cfg,
                Err(err) => {
                    eprintln!(
                        "[config] {} is invalid ({err}); using defaults",
                        path.display()
                    );
                    let _ = fs::rename(&path, path.with_extension("json.bak"));
                    Self::default()
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(err) => {
                eprintln!(
                    "[config] cannot read {}: {err}; using defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// Write the config to disk. Written to a temp file and then renamed so
    /// a crash mid-write can never leave a half-written config.json.
    ///
    /// # Returns
    ///
    /// The text written, so the app can tell its own saves from edits made
    /// by hand (see `settings::compare`).
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the folder or file cannot be written.
    pub fn save(&self) -> io::Result<String> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // One temp file per process: the settings window (`tuneforge --settings`)
        // saves too, and two writers must not share a half-written file.
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let json = self.to_saved_json(Vault::os()).map_err(io::Error::other)?;
        fs::write(&tmp, &json)?;
        fs::rename(&tmp, &path)?;
        Ok(json)
    }

    /// Parse config.json text (used when the file changes while the app
    /// runs), with the secrets it references read from the OS credential
    /// store ([`Vault::os`]). Unlike [`Config::load`], a bad file is only
    /// reported, never renamed: it may just be half-saved by an editor.
    ///
    /// # Errors
    ///
    /// Returns the `serde_json` error for invalid JSON or wrong types.
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        Self::from_json_with(text, Vault::os())
    }

    /// [`Config::from_json`] with the secrets read from `vault`.
    ///
    /// # Arguments
    ///
    /// * `text` - config.json's text
    /// * `vault` - Where the referenced secrets are kept
    ///
    /// # Errors
    ///
    /// Returns the `serde_json` error for invalid JSON or wrong types.
    pub fn from_json_with(text: &str, vault: &Vault) -> Result<Self, serde_json::Error> {
        let mut json: Value = serde_json::from_str(text)?;
        vault.unseal(&mut json);
        serde_json::from_value(json)
    }

    /// The text config.json is written with: pretty JSON with the secrets
    /// put in `vault` and only their references left in the text.
    ///
    /// # Arguments
    ///
    /// * `vault` - Where the secrets are put
    ///
    /// # Errors
    ///
    /// Returns the `serde_json` error if the config cannot be serialised.
    pub fn to_saved_json(&self, vault: &Vault) -> Result<String, serde_json::Error> {
        let mut json = serde_json::to_value(self)?;
        vault.seal(&mut json);
        serde_json::to_string_pretty(&json)
    }

    /// Read `plugins.<name>` as a typed struct, using the struct's defaults
    /// for anything missing — equivalent to the original's
    /// `deepmerge(plugin.config, store.get("plugins.<name>"))`.
    pub fn plugin<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        self.plugins
            .get(name)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }

    /// Write a typed plugin config back into `plugins.<name>` (the
    /// counterpart of [`Config::plugin`]). Unknown keys survive because each
    /// plugin struct keeps them in its `extra` field.
    pub fn set_plugin<T: Serialize>(&mut self, name: &str, value: &T) {
        match serde_json::to_value(value) {
            Ok(v) => {
                self.plugins.insert(name.to_owned(), v);
            }
            Err(e) => eprintln!("[config] could not store plugins.{name}: {e}"),
        }
    }

    /// The saved zoom, made safe to apply: hand-edited nonsense (NaN, 0,
    /// 50, ...) is clamped into [`ZOOM_RANGE`] or reset to 100%.
    pub fn zoom(&self) -> f64 {
        let z = self.options.zoom_factor;
        if z.is_finite() {
            z.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end())
        } else {
            1.0
        }
    }

    /// The URL to open at startup (index.ts, inside `hc()`).
    pub fn start_url(&self) -> &str {
        if self.options.resume_on_start && !self.url.is_empty() {
            &self.url
        } else {
            DEFAULT_URL
        }
    }
}

// -----------------------------------------------------------------------------
// One-time migration from the old project name
// -----------------------------------------------------------------------------

/// Move the folders of an earlier name (`perry`, `ai_youtube_music`) to the
/// current one (`tuneforge`), so settings and the Google login survive the
/// rename.
///
/// Both the config folder (`%APPDATA%`, `~/.config`) and the WebView2 data
/// folder (`%LOCALAPPDATA%`, `~/.local/share`) are checked. Must run before
/// anything creates the new folders, i.e. before [`Config::load`] and the
/// web view. Failures are logged, not fatal: the app then starts with fresh
/// settings, and the old folder is left untouched.
pub fn migrate_legacy_dirs() {
    // `into_iter().flatten()` skips the `None`s, much like
    // `[d for d in dirs if d is not None]` in Python.
    for base in [dirs::config_dir(), dirs::data_local_dir()]
        .into_iter()
        .flatten()
    {
        let current = base.join(APP_DIR_NAME);
        match migrate_dir(&base) {
            Ok(Some(legacy)) => eprintln!(
                "[config] moved old data folder {} to {}",
                legacy.display(),
                current.display()
            ),
            Ok(None) => {}
            Err(err) => eprintln!(
                "[config] could not move the old data folder in {} (close any old copy of the \
                 app and delete {} to retry): {err}",
                base.display(),
                current.display(),
            ),
        }
    }
}

/// Rename the newest earlier folder in `base` (see [`LEGACY_APP_DIR_NAMES`])
/// to `base/tuneforge` when such a folder exists and the new one does not.
///
/// # Returns
///
/// `Ok(Some(old_folder))` if a folder was moved, `Ok(None)` if there was
/// nothing to do (no old folder, or the new one already exists and is never
/// overwritten).
///
/// # Errors
///
/// Returns the I/O error from the rename, for example when a running copy of
/// the old build still holds files in the folder open.
fn migrate_dir(base: &Path) -> io::Result<Option<PathBuf>> {
    let current = base.join(APP_DIR_NAME);
    if current.exists() {
        return Ok(None);
    }
    let Some(legacy) = LEGACY_APP_DIR_NAMES
        .iter()
        .map(|name| base.join(name))
        .find(|dir| dir.is_dir())
    else {
        return Ok(None);
    };
    // A rename within one parent folder is a single, atomic metadata update:
    // nothing is copied, so even a large WebView2 cache moves instantly.
    fs::rename(&legacy, &current)?;
    Ok(Some(legacy))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty folder under the OS temp dir for one test.
    fn scratch_dir(test_name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tuneforge-test-{test_name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    #[test]
    fn migrate_moves_each_legacy_folder() {
        for name in LEGACY_APP_DIR_NAMES {
            let base = scratch_dir(&format!("migrate-moves-{name}"));
            fs::create_dir_all(base.join(name)).unwrap();
            fs::write(base.join(name).join("config.json"), "{}").unwrap();

            assert_eq!(migrate_dir(&base).unwrap(), Some(base.join(name)));

            assert!(!base.join(name).exists());
            assert_eq!(
                fs::read_to_string(base.join(APP_DIR_NAME).join("config.json")).unwrap(),
                "{}"
            );
            fs::remove_dir_all(&base).unwrap();
        }
    }

    #[test]
    fn migrate_prefers_the_newest_legacy_folder() {
        let base = scratch_dir("migrate-newest");
        for name in LEGACY_APP_DIR_NAMES {
            fs::create_dir_all(base.join(name)).unwrap();
        }

        assert_eq!(
            migrate_dir(&base).unwrap(),
            Some(base.join(LEGACY_APP_DIR_NAMES[0]))
        );

        assert!(base.join(LEGACY_APP_DIR_NAMES[1]).exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn migrate_never_overwrites_new_folder() {
        let base = scratch_dir("migrate-keeps");
        fs::create_dir_all(base.join(LEGACY_APP_DIR_NAMES[0])).unwrap();
        fs::create_dir_all(base.join(APP_DIR_NAME)).unwrap();

        assert_eq!(migrate_dir(&base).unwrap(), None);

        assert!(base.join(LEGACY_APP_DIR_NAMES[0]).exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn migrate_without_legacy_folder_is_a_no_op() {
        let base = scratch_dir("migrate-none");

        assert_eq!(migrate_dir(&base).unwrap(), None);

        assert!(!base.join(APP_DIR_NAME).exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn defaults_match_original_shape() {
        let json = serde_json::to_value(Config::default()).unwrap();
        assert_eq!(json["window-size"]["width"], 1100.0);
        assert_eq!(json["window-position"]["x"], -1.0);
        assert_eq!(json["url"], DEFAULT_URL);
        assert_eq!(json["options"]["resumeOnStart"], true);
        assert_eq!(json["options"]["trayClickPlayPause"], false);
    }

    #[test]
    fn unknown_keys_survive_round_trip() {
        let src = r#"{ "options": { "tray": true, "themes": ["a.css"] }, "somethingElse": 1 }"#;
        let cfg: Config = serde_json::from_str(src).unwrap();
        assert!(cfg.options.tray);
        let back = serde_json::to_value(&cfg).unwrap();
        assert_eq!(back["options"]["themes"][0], "a.css");
        assert_eq!(back["somethingElse"], 1);
    }

    #[test]
    fn zoom_is_sanitised() {
        let mut cfg = Config::default();
        assert_eq!(cfg.zoom(), 1.0);
        cfg.options.zoom_factor = 1.25;
        assert_eq!(cfg.zoom(), 1.25);
        cfg.options.zoom_factor = 50.0;
        assert_eq!(cfg.zoom(), 5.0);
        cfg.options.zoom_factor = 0.0;
        assert_eq!(cfg.zoom(), 0.25);
        cfg.options.zoom_factor = f64::NAN;
        assert_eq!(cfg.zoom(), 1.0);
    }

    #[test]
    fn precise_volume_defaults_and_clamping() {
        let cfg = Config::default();
        let pv: PreciseVolumeConfig = cfg.plugin("precise-volume");
        assert!(pv.enabled);
        assert_eq!(pv.steps(), 1);

        let src = r#"{ "plugins": { "precise-volume": { "steps": 500, "arrowsShortcut": false, "x": 1 } } }"#;
        let cfg: Config = serde_json::from_str(src).unwrap();
        let pv: PreciseVolumeConfig = cfg.plugin("precise-volume");
        assert!(pv.enabled); // missing key -> default
        assert_eq!(pv.steps(), 100);
        assert!(!pv.arrows_shortcut);
        assert_eq!(pv.extra["x"], 1); // unknown keys kept
    }

    #[test]
    fn set_plugin_round_trips_and_keeps_unknown_keys() {
        let src = r#"{ "plugins": { "video-toggle": { "mode": "native", "custom": 7 } } }"#;
        let mut cfg: Config = serde_json::from_str(src).unwrap();
        let mut vt: VideoToggleConfig = cfg.plugin("video-toggle");
        assert_eq!(vt.mode, "native");
        vt.hide_video = true;
        cfg.set_plugin("video-toggle", &vt);
        let back = serde_json::to_value(&cfg).unwrap();
        assert_eq!(back["plugins"]["video-toggle"]["hideVideo"], true);
        assert_eq!(back["plugins"]["video-toggle"]["mode"], "native");
        assert_eq!(back["plugins"]["video-toggle"]["custom"], 7);
    }

    #[test]
    fn plugin_config_falls_back_to_defaults() {
        let src = r#"{ "plugins": { "api-server": { "enabled": true } } }"#;
        let cfg: Config = serde_json::from_str(src).unwrap();
        let api: ApiServerConfig = cfg.plugin("api-server");
        assert!(api.enabled);
        assert_eq!(api.port, 26538);
        assert_eq!(api.auth_strategy, AuthStrategy::AuthAtFirst);
    }

    #[test]
    fn api_server_auth_keys_use_the_original_names() {
        let src = r#"{ "plugins": { "api-server": { "authStrategy": "NONE",
            "authorizedClients": ["deck"], "secret": "s", "useHttps": false } } }"#;
        let cfg: Config = serde_json::from_str(src).unwrap();
        let api: ApiServerConfig = cfg.plugin("api-server");
        assert_eq!(api.auth_strategy, AuthStrategy::Disabled);
        assert_eq!(api.authorized_clients, ["deck"]);
        let back = serde_json::to_value(&api).unwrap();
        assert_eq!(back["authStrategy"], "NONE");
        assert_eq!(back["useHttps"], false);
    }

    #[test]
    fn saved_config_keeps_secrets_in_the_vault() {
        let vault = crate::vault::memory_vault();
        let mut cfg = Config::default();
        let mut api: ApiServerConfig = cfg.plugin("api-server");
        api.secret = "signing-key".into();
        cfg.set_plugin("api-server", &api);
        let mut scrobbler: ScrobblerConfig = cfg.plugin("scrobbler");
        scrobbler.scrobblers.lastfm.session_key = Some("lastfm-session".into());
        scrobbler.scrobblers.listenbrainz.token = Some("lb-token".into());
        cfg.set_plugin("scrobbler", &scrobbler);

        let text = cfg.to_saved_json(&vault).expect("serialise");

        for secret in ["signing-key", "lastfm-session", "lb-token"] {
            assert!(!text.contains(secret), "{secret} is in config.json");
        }
        let back = Config::from_json_with(&text, &vault).expect("parse");
        assert_eq!(
            back.plugin::<ApiServerConfig>("api-server").secret,
            "signing-key"
        );
        let scrobbler: ScrobblerConfig = back.plugin("scrobbler");
        assert_eq!(
            scrobbler.scrobblers.lastfm.session_key.as_deref(),
            Some("lastfm-session")
        );
        assert_eq!(
            scrobbler.scrobblers.listenbrainz.token.as_deref(),
            Some("lb-token")
        );
    }

    #[test]
    fn crossfade_and_skip_silences_read_their_keys() {
        let src = r#"{ "plugins": {
            "crossfade": { "enabled": true, "fadeInDuration": 0, "fadeScaling": 2,
                           "secondsBeforeEnd": 10 },
            "skip-silences": { "enabled": true, "onlySkipBeginning": true } } }"#;
        let cfg: Config = serde_json::from_str(src).expect("config");
        let crossfade: CrossfadeConfig = cfg.plugin("crossfade");
        assert!(
            crossfade.enabled,
            "an unexpected fadeScaling keeps the plugin on"
        );
        assert_eq!(crossfade.fade_in_duration, 0);
        assert_eq!(crossfade.fade_out_duration, 5000, "default");
        assert_eq!(crossfade.extra["secondsBeforeEnd"], 10);
        let silences: SkipSilencesConfig = cfg.plugin("skip-silences");
        assert!(silences.enabled && silences.only_skip_beginning);
    }

    #[test]
    fn notifications_read_the_original_keys() {
        let src = r#"{ "plugins": { "notifications": { "enabled": true,
            "unpauseNotification": true, "urgency": "critical", "interactive": true } } }"#;
        let cfg: Config = serde_json::from_str(src).expect("config");
        let notifications: NotificationsConfig = cfg.plugin("notifications");
        assert!(notifications.enabled && notifications.unpause_notification);
        assert_eq!(notifications.urgency, NotificationUrgency::Critical);
        assert_eq!(
            notifications.extra["interactive"], true,
            "unported keys are kept"
        );
        assert_eq!(
            NotificationsConfig::default().urgency,
            NotificationUrgency::Normal
        );
    }

    #[test]
    fn secret_is_generated_once() {
        let mut api = ApiServerConfig::default();
        assert!(api.ensure_secret().unwrap());
        assert_eq!(api.secret.len(), 64);
        assert!(api.secret.chars().all(|c| c.is_ascii_hexdigit()));
        let first = api.secret.clone();
        assert!(!api.ensure_secret().unwrap());
        assert_eq!(api.secret, first);
    }

    #[test]
    fn equalizer_presets_expand_after_own_filters() {
        let src = r#"{ "plugins": { "equalizer": { "enabled": true,
            "filters": [ { "type": "peaking", "frequency": 1000, "Q": 1, "gain": -3 } ],
            "presets": { "bass-booster": true, "unknown": true } } } }"#;
        let cfg: Config = serde_json::from_str(src).unwrap();
        let eq: EqualizerConfig = cfg.plugin("equalizer");
        let active = eq.active_filters();
        let kinds: Vec<&str> = active.iter().map(|f| f.kind.as_str()).collect();
        assert_eq!(kinds, ["peaking", "lowshelf"]);
        assert!(EqualizerConfig::default().active_filters().is_empty());
        let back = serde_json::to_value(&eq).unwrap();
        assert_eq!(back["filters"][0]["Q"], 1.0);
    }
}
