//! The mini player: a small window with the cover, the title and artist, a
//! progress bar and previous / play-pause / next, for the tab that has the
//! controls (YouTube Music or a station). *Options > View > Mini player* opens and
//! closes it.
//!
//! ORIGIN: the "picture-in-picture" plugin, which shrank the main window
//! into a small always-on-top player. Here it is a window of its own, so
//! the main window keeps its size and page, and the mini player works for
//! the station tabs too. Its settings keep the original's keys
//! (`plugins.picture-in-picture`: `alwaysOnTop`, `savePosition`, `saveSize`,
//! `pip-position`, `pip-size`).
//!
//! HOW IT WORKS: the window holds a small web view showing [`page`] (the
//! HTML below plus src/mini_player.js). main.rs pushes the song with
//! [`update_script`] whenever the tray or the OS media controls change, and
//! the page's buttons come back as [`MiniCommand`]s through the web view's
//! IPC channel, handled like the media keys.

use crate::config::Config;
use crate::player::PlayerCommand;
use crate::song_info::SongInfo;
use crate::themes::ColorTheme;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The config key of the mini player's settings (the original plugin's id).
pub const PLUGIN_ID: &str = "picture-in-picture";

/// The window's title.
pub const TITLE: &str = "TuneForge mini player";

/// The smallest size the window can be dragged to (logical pixels).
pub const MIN_SIZE: [f64; 2] = [200.0, 240.0];

/// `plugins.picture-in-picture`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MiniPlayerConfig {
    /// Keep the mini player above other windows.
    pub always_on_top: bool,
    /// Reopen it where it was.
    pub save_position: bool,
    /// Reopen it at the size it had.
    pub save_size: bool,
    /// Where it was (logical pixels, top-left corner), once moved.
    #[serde(rename = "pip-position")]
    pub position: Option<[f64; 2]>,
    /// Its size (logical pixels).
    #[serde(rename = "pip-size")]
    pub size: [f64; 2],
    /// Other keys, preserved but unused.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for MiniPlayerConfig {
    fn default() -> Self {
        Self {
            always_on_top: true,
            save_position: true,
            save_size: true,
            position: None,
            size: [300.0, 400.0],
            extra: Map::new(),
        }
    }
}

impl MiniPlayerConfig {
    /// Remember where the window is and how big, as far as the settings
    /// ask for it.
    ///
    /// # Arguments
    ///
    /// * `position` - The window's top-left corner, in logical pixels
    /// * `size` - Its inner size, in logical pixels
    ///
    /// # Returns
    ///
    /// Whether anything changed (and the config needs saving).
    pub fn remember(&mut self, position: [f64; 2], size: [f64; 2]) -> bool {
        let before = (self.position, self.size);
        if self.save_position {
            self.position = Some(position.map(f64::round));
        }
        if self.save_size {
            self.size = [size[0].max(MIN_SIZE[0]), size[1].max(MIN_SIZE[1])].map(f64::round);
        }
        before != (self.position, self.size)
    }
}

/// What the mini player's page asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniCommand {
    /// The page loaded: send it the song.
    Ready,
    /// Previous song.
    Previous,
    /// Play or pause.
    PlayPause,
    /// Next song.
    Next,
    /// Bring the main window to the front (a click on the cover).
    ShowApp,
}

impl MiniCommand {
    /// Read a message from the page: `{"command": "next"}` and so on.
    ///
    /// # Returns
    ///
    /// The command, or `None` for anything else.
    ///
    /// # Examples
    ///
    /// ```
    /// use tuneforge::mini_player::MiniCommand;
    /// assert_eq!(MiniCommand::parse(r#"{"command":"next"}"#), Some(MiniCommand::Next));
    /// assert_eq!(MiniCommand::parse(r#"{"command":"eject"}"#), None);
    /// ```
    pub fn parse(raw: &str) -> Option<Self> {
        let message: Value = serde_json::from_str(raw).ok()?;
        Some(match message.get("command")?.as_str()? {
            "ready" => Self::Ready,
            "previous" => Self::Previous,
            "playPause" => Self::PlayPause,
            "next" => Self::Next,
            "show" => Self::ShowApp,
            _ => return None,
        })
    }

    /// The player command for a button, `None` for the others.
    pub fn player_command(self) -> Option<PlayerCommand> {
        match self {
            Self::Previous => Some(PlayerCommand::Previous),
            Self::PlayPause => Some(PlayerCommand::PlayPause),
            Self::Next => Some(PlayerCommand::Next),
            Self::Ready | Self::ShowApp => None,
        }
    }
}

/// The script that shows `song` in the mini player (`None`: nothing
/// playing). Harmless if the page is not loaded yet.
///
/// # Examples
///
/// ```
/// use tuneforge::mini_player::update_script;
/// assert_eq!(update_script(None), "window.__mini&&window.__mini.update(null)");
/// ```
pub fn update_script(song: Option<&SongInfo>) -> String {
    let payload = song.map_or(Value::Null, |song| {
        json!({
            "title": song.title,
            "artist": song.artist,
            "cover": song.image_src,
            // Unknown (`None`) counts as paused: nothing is heard.
            "paused": song.is_paused != Some(false),
            "position": song.elapsed_seconds,
            "duration": song.song_duration,
        })
    });
    format!("window.__mini&&window.__mini.update({payload})")
}

/// The colours of the page for `theme`: background, raised surface, text,
/// dimmed text.
fn colors(theme: ColorTheme) -> [String; 4] {
    // The dark schemes tint the backgrounds like the page CSS does
    // (`ColorTheme::tint`); the browser mixes them.
    let mix = |base: &str| match theme.tint() {
        Some(([r, g, b], share)) => format!(
            "color-mix(in srgb,{base} {}%,#{r:02x}{g:02x}{b:02x} {share}%)",
            100 - share
        ),
        None => base.to_owned(),
    };
    if theme.is_dark() {
        [mix("#030303"), mix("#212121"), "#fff".into(), "#aaa".into()]
    } else {
        [
            "#fff".into(),
            "#f2f2f2".into(),
            "#030303".into(),
            "#606060".into(),
        ]
    }
}

/// The mini player's page for the app's colour theme.
///
/// # Arguments
///
/// * `cfg` - The settings (for `options.colorTheme`)
pub fn page(cfg: &Config) -> String {
    let [background, surface, text, dim] = colors(cfg.options.color_theme);
    let colors = format!("--bg:{background};--surface:{surface};--fg:{text};--dim:{dim};");
    include_str!("mini_player.html")
        .replace("/*COLORS*/", &colors)
        .replace("/*SCRIPT*/", include_str!("mini_player.js"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_original_keys_and_remembers_the_window() {
        let src = r#"{ "plugins": { "picture-in-picture": { "alwaysOnTop": false,
            "saveSize": false, "pip-position": [10, 20], "pip-size": [450, 275],
            "hotkey": "P" } } }"#;
        let cfg: Config = serde_json::from_str(src).expect("config");
        let mut mini: MiniPlayerConfig = cfg.plugin(PLUGIN_ID);
        assert!(!mini.always_on_top && mini.save_position && !mini.save_size);
        assert_eq!(mini.position, Some([10.0, 20.0]));
        assert_eq!(mini.extra["hotkey"], "P", "unported keys are kept");

        assert!(mini.remember([30.4, 40.6], [999.0, 999.0]));
        assert_eq!(mini.position, Some([30.0, 41.0]));
        assert_eq!(mini.size, [450.0, 275.0], "saveSize is off");
        assert!(!mini.remember([30.0, 41.0], [1.0, 1.0]), "nothing changed");

        mini.save_size = true;
        mini.remember([30.0, 41.0], [100.0, 500.0]);
        assert_eq!(mini.size, [200.0, 500.0], "not below the smallest size");
    }

    #[test]
    fn commands_round_trip() {
        for (raw, command) in [
            ("ready", MiniCommand::Ready),
            ("previous", MiniCommand::Previous),
            ("playPause", MiniCommand::PlayPause),
            ("next", MiniCommand::Next),
            ("show", MiniCommand::ShowApp),
        ] {
            let message = format!(r#"{{"command":"{raw}"}}"#);
            assert_eq!(MiniCommand::parse(&message), Some(command));
        }
        assert_eq!(MiniCommand::parse("not json"), None);
        assert_eq!(MiniCommand::parse(r#"{"command":1}"#), None);
        assert_eq!(
            MiniCommand::Next.player_command(),
            Some(PlayerCommand::Next)
        );
        assert_eq!(MiniCommand::ShowApp.player_command(), None);
    }

    #[test]
    fn the_update_carries_the_song() {
        let song = SongInfo {
            title: "Sleigh Ride".into(),
            artist: "Andy Williams".into(),
            image_src: Some("https://img/x.jpg".into()),
            is_paused: Some(false),
            elapsed_seconds: 12.0,
            song_duration: 180.0,
            ..SongInfo::default()
        };
        let script = update_script(Some(&song));
        let payload: Value = serde_json::from_str(
            script
                .strip_prefix("window.__mini&&window.__mini.update(")
                .and_then(|s| s.strip_suffix(')'))
                .expect("wrapped"),
        )
        .expect("JSON");
        assert_eq!(payload["title"], "Sleigh Ride");
        assert_eq!(payload["cover"], "https://img/x.jpg");
        assert_eq!(payload["paused"], false);
        assert_eq!(payload["position"], 12.0);
        assert_eq!(payload["duration"], 180.0);
    }

    #[test]
    fn the_page_follows_the_theme() {
        let mut cfg = Config::default();
        let dark = page(&cfg);
        assert!(dark.contains("--bg:#030303;"));
        assert!(!dark.contains("/*COLORS*/") && !dark.contains("/*SCRIPT*/"));
        assert!(dark.contains("window.__mini"), "the script is inlined");

        cfg.options.color_theme = ColorTheme::DarkBlue;
        assert!(page(&cfg).contains("--bg:color-mix(in srgb,#030303 70%,#1a3a7a 30%);"));
        cfg.options.color_theme = ColorTheme::Light;
        assert!(page(&cfg).contains("--bg:#fff;"));
    }
}
