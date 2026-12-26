//! What each menu item does to the config.
//!
//! ORIGIN: the menu template in `src/menu.ts` (Plugins, Options, View,
//! Navigation). The menu itself (src/menu.rs in the binary) only shows
//! items and reports clicks as [`MenuAction`]s. This module decides what an
//! action changes and whether that needs a restart, so it can be tested
//! without a window.

use crate::config::{
    AdblockConfig, BLOCKER_IN_PLAYER, BLOCKER_WITH_BLOCKLISTS, Config, CrossfadeConfig,
    EqualizerConfig, NotificationsConfig, PlaybackSpeedConfig, SkipSilencesConfig,
    TaskbarMediaControlConfig, VisualizerConfig,
};
use crate::downloader::Quality;
use crate::tabs::Tab;
use crate::themes::ColorTheme;
use serde_json::{Map, Value};

/// A plugin that can be switched on and off from the Plugins menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginSwitch {
    /// Key under `plugins` in config.json.
    pub id: &'static str,
    /// Menu label.
    pub label: &'static str,
    /// The flag that switches it (`enabled`, or `mediaKeys` for shortcuts).
    pub flag: &'static str,
    /// Its value when the config does not say (must match the plugin's
    /// typed default in src/config.rs; a test checks this).
    pub default: bool,
}

/// Every plugin in the Plugins menu, alphabetical by label.
pub const PLUGINS: [PluginSwitch; 17] = [
    PluginSwitch {
        id: "do-not-track",
        label: "Ad blocker",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "api-server",
        label: "API server",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "crossfade",
        label: "Crossfade (fade between songs)",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "discord",
        label: "Discord Rich Presence",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "downloader",
        label: "Downloader (yt-dlp)",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "equalizer",
        label: "Equalizer",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "shortcuts",
        label: "Media keys",
        flag: "mediaKeys",
        default: true,
    },
    PluginSwitch {
        id: "notifications",
        label: "Notifications",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "playback-speed",
        label: "Playback speed",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "precise-volume",
        label: "Precise volume",
        flag: "enabled",
        default: true,
    },
    PluginSwitch {
        id: "scrobbler",
        label: "Scrobbler (Last.fm, ListenBrainz)",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "skip-silences",
        label: "Skip silences",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "sponsorblock",
        label: "SponsorBlock",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "synced-lyrics",
        label: "Synced lyrics",
        flag: "enabled",
        default: true,
    },
    PluginSwitch {
        id: "taskbar-mediacontrol",
        label: "Taskbar media controls (Windows)",
        flag: "enabled",
        default: false,
    },
    PluginSwitch {
        id: "video-toggle",
        label: "Video toggle",
        flag: "enabled",
        default: true,
    },
    PluginSwitch {
        id: "visualizer",
        label: "Visualizer",
        flag: "enabled",
        default: false,
    },
];

/// Whether `plugin` is on.
pub fn plugin_flag(cfg: &Config, plugin: &PluginSwitch) -> bool {
    cfg.plugins
        .get(plugin.id)
        .and_then(|p| p.get(plugin.flag))
        .and_then(Value::as_bool)
        .unwrap_or(plugin.default)
}

/// Switch `plugin` on or off, keeping its other settings.
pub fn set_plugin_flag(cfg: &mut Config, plugin: &PluginSwitch, on: bool) {
    let entry = cfg
        .plugins
        .entry(plugin.id)
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Value::Object(map) = entry {
        map.insert(plugin.flag.to_owned(), Value::Bool(on));
    }
}

/// How the tray icon behaves (original: Options > Tray).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayMode {
    /// No tray icon; closing the window quits.
    Disabled,
    /// Tray icon, window shown at start.
    ShowApp,
    /// Tray icon, start hidden in the tray.
    HideApp,
}

/// Something chosen in the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    /// Switch the plugin at this index of [`PLUGINS`].
    Plugin(usize),
    /// Ad blocker mode "With blocklists" (else "In player").
    AdblockBlocklists,
    /// Equalizer's bass-booster preset.
    BassBooster,
    /// Visualizer draws the waveform (else bars).
    VisualizerWave,
    /// Notifications also when a paused song plays again.
    NotifyOnResume,
    /// Skip silences only before a song's first sound.
    SkipSilencesAtStartOnly,
    /// Options: check for updates.
    AutoUpdates,
    /// Options: resume the last song on start.
    ResumeOnStart,
    /// Options: always on top.
    AlwaysOnTop,
    /// Options: start at login.
    StartAtLogin,
    /// Options: handle `youtubemusic://` links.
    RegisterProtocol,
    /// Options: show the song in the OS media controls.
    SystemMediaControls,
    /// Options > Tray: mode.
    Tray(TrayMode),
    /// Options > Tray: left click plays/pauses.
    TrayClickPlayPause,
    /// Advanced: desktop-Chrome User-Agent.
    OverrideUserAgent,
    /// Advanced: no GPU.
    DisableHardwareAcceleration,
    /// Advanced: restart by itself after changes that need it.
    RestartOnConfigChanges,
    /// Visual tweaks > Theme: colour scheme.
    ColorTheme(ColorTheme),
    /// Visual tweaks > Theme: add a CSS file (the app asks which).
    ImportCss,
    /// Visual tweaks > Theme: remove the custom CSS file at this index.
    RemoveCss(usize),
    /// Advanced: open config.json in an editor.
    EditConfig,
    /// Options: open the settings window (`tuneforge --settings`).
    OpenSettings,
    /// Download: the current song, in this quality (see `downloader`).
    Download(Quality),
    /// Download: every song of the album or playlist the song plays from.
    DownloadPlaylist(Quality),
    /// Download: open the download folder.
    OpenDownloadFolder,
    /// Download: stop the running download and empty the queue.
    CancelDownloads,
    /// About: open the folder with the log files (see `logfile`).
    OpenLogFolder,
    /// View: reload the page.
    Reload,
    /// View: zoom in.
    ZoomIn,
    /// View: zoom out.
    ZoomOut,
    /// View: 100 %.
    ZoomReset,
    /// View: full screen on/off.
    ToggleFullscreen,
    /// View: open or close the mini player.
    MiniPlayer,
    /// Navigation: back.
    GoBack,
    /// Navigation: forward.
    GoForward,
    /// Navigation: copy the page address.
    CopyUrl,
    /// Navigation: restart the app.
    Restart,
    /// Navigation: quit.
    Quit,
    /// Menu bar: show this tab.
    OpenTab(Tab),
    /// Settings window: whether this station's tab is in the menu bar.
    ShowTab(Tab),
    /// Settings window: let YouTube Music and a station play at once.
    PlayTogether,
}

impl MenuAction {
    /// The name shown for this action, in the menu bar and the settings
    /// window. [`MenuAction::RemoveCss`] items add the file name to it.
    pub fn label(self) -> &'static str {
        match self {
            MenuAction::Plugin(i) => PLUGINS.get(i).map_or("?", |p| p.label),
            MenuAction::AdblockBlocklists => "Ad blocker: use filter lists",
            MenuAction::BassBooster => "Equalizer: bass booster",
            MenuAction::VisualizerWave => "Visualizer: waveform instead of bars",
            MenuAction::NotifyOnResume => "Notifications: also when playback resumes",
            MenuAction::SkipSilencesAtStartOnly => "Skip silences: only at the start of a song",
            MenuAction::AutoUpdates => "Auto-update",
            MenuAction::ResumeOnStart => "Resume last song when app starts",
            MenuAction::AlwaysOnTop => "Always on top",
            MenuAction::StartAtLogin => "Start at login",
            MenuAction::RegisterProtocol => "Open youtubemusic:// links",
            MenuAction::SystemMediaControls => "Show in system media controls",
            MenuAction::Tray(TrayMode::Disabled) => "Disabled",
            MenuAction::Tray(TrayMode::ShowApp) => "Enabled + app visible",
            MenuAction::Tray(TrayMode::HideApp) => "Enabled + app hidden",
            MenuAction::TrayClickPlayPause => "Play/Pause on click",
            MenuAction::OverrideUserAgent => "Override user agent",
            MenuAction::DisableHardwareAcceleration => "Disable hardware acceleration",
            MenuAction::RestartOnConfigChanges => "Restart on config changes",
            MenuAction::ColorTheme(theme) => theme.label(),
            MenuAction::ImportCss => "Import CSS file...",
            MenuAction::RemoveCss(_) => "Remove",
            MenuAction::EditConfig => "Edit config.json",
            MenuAction::OpenSettings => "Settings...",
            MenuAction::Download(quality) => quality.label(),
            MenuAction::DownloadPlaylist(Quality::Audio) => "Album or playlist: best audio only",
            MenuAction::DownloadPlaylist(Quality::Video) => {
                "Album or playlist: best video and audio"
            }
            MenuAction::OpenDownloadFolder => "Open download folder",
            MenuAction::CancelDownloads => "Cancel downloads",
            MenuAction::OpenLogFolder => "Open log folder",
            MenuAction::Reload => "Reload",
            MenuAction::ZoomIn => "Zoom in (Ctrl+=)",
            MenuAction::ZoomOut => "Zoom out (Ctrl+-)",
            MenuAction::ZoomReset => "Reset zoom (Ctrl+0)",
            MenuAction::ToggleFullscreen => "Toggle full screen",
            MenuAction::MiniPlayer => "Mini player",
            MenuAction::GoBack => "Go back",
            MenuAction::GoForward => "Go forward",
            MenuAction::CopyUrl => "Copy current URL",
            MenuAction::Restart => "Restart app",
            MenuAction::Quit => "Quit",
            MenuAction::OpenTab(tab) => tab.name(),
            MenuAction::ShowTab(Tab::YoutubeMusic) => "Show the YouTube Music tab",
            MenuAction::ShowTab(Tab::Pandora) => "Show the Pandora tab",
            MenuAction::ShowTab(Tab::Iheartradio) => "Show the iHeartRadio tab",
            MenuAction::ShowTab(Tab::Seeburg) => "Show the Seeburg 1000 tab",
            MenuAction::ShowTab(Tab::AmazonMusic) => "Show the Amazon Music tab",
            MenuAction::ShowTab(Tab::Spotify) => "Show the Spotify tab",
            MenuAction::ShowTab(Tab::Jellyfin) => "Show the Jellyfin tab",
            MenuAction::PlayTogether => "Let YouTube Music and a station play at the same time",
        }
    }
}

/// What a setting change needs from the app afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Only save the config.
    Save,
    /// Save; it takes effect after a restart.
    Restart,
    /// Save and update the window's always-on-top state now.
    AlwaysOnTop(bool),
    /// Save and re-apply the theme CSS now.
    Theme,
    /// Save and update start-at-login / the link handler now.
    System,
    /// Update the window title now (`options.customWindowTitle`).
    WindowTitle,
}

fn toggle(flag: &mut bool) -> bool {
    *flag = !*flag;
    *flag
}

/// Apply a settings action to `cfg`.
///
/// # Returns
///
/// What else the app must do, or `None` for actions that are not settings
/// (reload, zoom, navigation, import, edit, ...), which the app handles.
pub fn apply(action: MenuAction, cfg: &mut Config) -> Option<Effect> {
    let o = &mut cfg.options;
    Some(match action {
        MenuAction::Plugin(i) => {
            let plugin = PLUGINS.get(i)?;
            let on = !plugin_flag(cfg, plugin);
            set_plugin_flag(cfg, plugin, on);
            Effect::Restart
        }
        MenuAction::AdblockBlocklists => {
            let mut adblock: AdblockConfig = cfg.plugin("do-not-track");
            adblock.blocker = if adblock.blocker == BLOCKER_WITH_BLOCKLISTS {
                BLOCKER_IN_PLAYER
            } else {
                BLOCKER_WITH_BLOCKLISTS
            }
            .to_owned();
            cfg.set_plugin("do-not-track", &adblock);
            Effect::Restart
        }
        MenuAction::BassBooster => {
            let mut eq: EqualizerConfig = cfg.plugin("equalizer");
            let on = eq.presets.get("bass-booster").and_then(Value::as_bool) != Some(true);
            eq.presets.insert("bass-booster".into(), Value::Bool(on));
            cfg.set_plugin("equalizer", &eq);
            Effect::Restart
        }
        MenuAction::VisualizerWave => {
            let mut vis: VisualizerConfig = cfg.plugin("visualizer");
            vis.kind = if vis.kind == "wave" { "vudio" } else { "wave" }.to_owned();
            cfg.set_plugin("visualizer", &vis);
            Effect::Restart
        }
        MenuAction::SkipSilencesAtStartOnly => {
            let mut silences: SkipSilencesConfig = cfg.plugin("skip-silences");
            toggle(&mut silences.only_skip_beginning);
            cfg.set_plugin("skip-silences", &silences);
            Effect::Restart
        }
        MenuAction::NotifyOnResume => {
            let mut notifications: NotificationsConfig = cfg.plugin("notifications");
            toggle(&mut notifications.unpause_notification);
            cfg.set_plugin("notifications", &notifications);
            Effect::Save
        }
        MenuAction::AutoUpdates => {
            toggle(&mut o.auto_updates);
            Effect::Save
        }
        MenuAction::ResumeOnStart => {
            toggle(&mut o.resume_on_start);
            Effect::Save
        }
        MenuAction::TrayClickPlayPause => {
            toggle(&mut o.tray_click_play_pause);
            Effect::Save
        }
        MenuAction::RestartOnConfigChanges => {
            toggle(&mut o.restart_on_config_changes);
            Effect::Save
        }
        MenuAction::AlwaysOnTop => Effect::AlwaysOnTop(toggle(&mut o.always_on_top)),
        // The menu bar is built at start, so a tab shows or goes after a restart.
        MenuAction::ShowTab(tab) if tab.is_station() => {
            let hidden = &mut cfg.tabs.hidden;
            if let Some(at) = hidden.iter().position(|t| *t == tab) {
                hidden.remove(at);
            } else {
                hidden.push(tab);
            }
            Effect::Restart
        }
        // YouTube Music's tab is always shown.
        MenuAction::ShowTab(_) => return None,
        MenuAction::PlayTogether => {
            toggle(&mut cfg.tabs.play_together);
            Effect::Save
        }
        MenuAction::StartAtLogin => {
            toggle(&mut o.start_at_login);
            Effect::System
        }
        MenuAction::RegisterProtocol => {
            toggle(&mut o.register_protocol);
            Effect::System
        }
        MenuAction::Tray(mode) => {
            o.tray = mode != TrayMode::Disabled;
            o.app_visible = mode != TrayMode::HideApp;
            Effect::Restart
        }
        MenuAction::OverrideUserAgent => {
            toggle(&mut o.override_user_agent);
            Effect::Restart
        }
        MenuAction::SystemMediaControls => {
            toggle(&mut o.system_media_controls);
            Effect::Restart
        }
        MenuAction::DisableHardwareAcceleration => {
            toggle(&mut o.disable_hardware_acceleration);
            Effect::Restart
        }
        MenuAction::ColorTheme(theme) => {
            o.color_theme = theme;
            Effect::Theme
        }
        MenuAction::RemoveCss(i) => {
            if i >= o.themes.len() {
                return None;
            }
            o.themes.remove(i);
            Effect::Theme
        }
        MenuAction::ImportCss
        | MenuAction::EditConfig
        | MenuAction::OpenSettings
        | MenuAction::Download(_)
        | MenuAction::DownloadPlaylist(_)
        | MenuAction::OpenDownloadFolder
        | MenuAction::CancelDownloads
        | MenuAction::OpenLogFolder
        | MenuAction::Reload
        | MenuAction::ZoomIn
        | MenuAction::ZoomOut
        | MenuAction::ZoomReset
        | MenuAction::ToggleFullscreen
        | MenuAction::MiniPlayer
        | MenuAction::GoBack
        | MenuAction::GoForward
        | MenuAction::CopyUrl
        | MenuAction::Restart
        | MenuAction::OpenTab(_)
        | MenuAction::Quit => return None,
    })
}

/// Add a custom CSS file (after the file dialog). Duplicates are ignored.
///
/// # Returns
///
/// `true` if it was added.
pub fn add_css(cfg: &mut Config, path: &str) -> bool {
    if cfg.options.themes.iter().any(|t| t == path) {
        return false;
    }
    cfg.options.themes.push(path.to_owned());
    true
}

/// The tick for a check item, or `None` for items without one.
pub fn is_checked(action: MenuAction, cfg: &Config) -> Option<bool> {
    let o = &cfg.options;
    Some(match action {
        MenuAction::Plugin(i) => plugin_flag(cfg, PLUGINS.get(i)?),
        MenuAction::AdblockBlocklists => {
            cfg.plugin::<AdblockConfig>("do-not-track").blocker == BLOCKER_WITH_BLOCKLISTS
        }
        MenuAction::BassBooster => {
            cfg.plugin::<EqualizerConfig>("equalizer")
                .presets
                .get("bass-booster")
                .and_then(Value::as_bool)
                == Some(true)
        }
        MenuAction::VisualizerWave => cfg.plugin::<VisualizerConfig>("visualizer").kind == "wave",
        MenuAction::SkipSilencesAtStartOnly => {
            cfg.plugin::<SkipSilencesConfig>("skip-silences")
                .only_skip_beginning
        }
        MenuAction::NotifyOnResume => {
            cfg.plugin::<NotificationsConfig>("notifications")
                .unpause_notification
        }
        MenuAction::AutoUpdates => o.auto_updates,
        MenuAction::ResumeOnStart => o.resume_on_start,
        MenuAction::AlwaysOnTop => o.always_on_top,
        MenuAction::StartAtLogin => o.start_at_login,
        MenuAction::RegisterProtocol => o.register_protocol,
        MenuAction::SystemMediaControls => o.system_media_controls,
        MenuAction::Tray(mode) => {
            mode == match (o.tray, o.app_visible) {
                (false, _) => TrayMode::Disabled,
                (true, true) => TrayMode::ShowApp,
                (true, false) => TrayMode::HideApp,
            }
        }
        MenuAction::TrayClickPlayPause => o.tray_click_play_pause,
        MenuAction::OverrideUserAgent => o.override_user_agent,
        MenuAction::DisableHardwareAcceleration => o.disable_hardware_acceleration,
        MenuAction::RestartOnConfigChanges => o.restart_on_config_changes,
        MenuAction::ColorTheme(theme) => o.color_theme == theme,
        MenuAction::ShowTab(tab) => cfg.tabs.is_visible(tab),
        MenuAction::PlayTogether => cfg.tabs.play_together,
        MenuAction::RemoveCss(_)
        | MenuAction::ImportCss
        | MenuAction::EditConfig
        | MenuAction::OpenSettings
        | MenuAction::Download(_)
        | MenuAction::DownloadPlaylist(_)
        | MenuAction::OpenDownloadFolder
        | MenuAction::CancelDownloads
        | MenuAction::OpenLogFolder
        | MenuAction::Reload
        | MenuAction::ZoomIn
        | MenuAction::ZoomOut
        | MenuAction::ZoomReset
        | MenuAction::ToggleFullscreen
        | MenuAction::MiniPlayer
        | MenuAction::GoBack
        | MenuAction::GoForward
        | MenuAction::CopyUrl
        | MenuAction::Restart
        | MenuAction::OpenTab(_)
        | MenuAction::Quit => return None,
    })
}

/// What changed between two configs, after config.json was edited by hand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reload {
    /// Changes the app can apply at once (each at most once).
    pub effects: Vec<Effect>,
    /// Some change only takes effect after a restart.
    pub restart: bool,
}

/// `options.*` keys that take effect at once, and how.
fn live_option(key: &str, new: &Config) -> Option<Effect> {
    Some(match key {
        "colorTheme" | "themes" => Effect::Theme,
        "alwaysOnTop" => Effect::AlwaysOnTop(new.options.always_on_top),
        "startAtLogin" | "registerProtocol" => Effect::System,
        "customWindowTitle" => Effect::WindowTitle,
        _ => return None,
    })
}

/// `options.*` keys that are read whenever they are needed, so the new
/// value just works.
const READ_WHEN_NEEDED: [&str; 6] = [
    "trayClickPlayPause",
    "autoUpdates",
    "resumeOnStart",
    "restartOnConfigChanges",
    "usePodcastParticipantAsArtist",
    "zoomFactor",
];

/// Values the app itself keeps writing while it runs (window geometry, the
/// resume URL, the remembered volume, ...). A difference there is the app's
/// own, not-yet-saved state, never a reason to restart.
const WRITTEN_BY_APP_TOP: [&str; 4] = ["window-size", "window-position", "window-maximized", "url"];
/// The same, inside plugins (JSON pointers).
const WRITTEN_BY_APP_PLUGINS: [&str; 5] = [
    "/plugins/precise-volume/savedVolume",
    "/plugins/picture-in-picture/pip-position",
    "/plugins/picture-in-picture/pip-size",
    "/plugins/video-toggle/hideVideo",
    "/plugins/scrobbler/scrobblers/lastfm/sessionKey",
];
/// Plugin settings read when they are used (a download reads its folder
/// and program when it starts; a notification reads its options when it is
/// shown, and the mini player its own when it opens), so a change needs no
/// restart.
const READ_WHEN_NEEDED_PLUGINS: [&str; 9] = [
    "/plugins/downloader/downloadFolder",
    "/plugins/downloader/ytDlpPath",
    "/plugins/downloader/audioFormat",
    "/plugins/downloader/useSignIn",
    "/plugins/notifications/unpauseNotification",
    "/plugins/notifications/urgency",
    "/plugins/picture-in-picture/alwaysOnTop",
    "/plugins/picture-in-picture/savePosition",
    "/plugins/picture-in-picture/saveSize",
];

/// A plugin's settings with defaults filled in (through its typed config);
/// a plugin this port does not know is compared as written.
fn effective_plugin(cfg: &Config, id: &str) -> Value {
    use crate::config::{
        ApiServerConfig, DiscordConfig, DownloaderConfig, PreciseVolumeConfig, ScrobblerConfig,
        ShortcutsConfig, SponsorBlockConfig, SyncedLyricsConfig, VideoToggleConfig,
    };
    fn typed<T: serde::de::DeserializeOwned + serde::Serialize + Default>(
        cfg: &Config,
        id: &str,
    ) -> Value {
        serde_json::to_value(cfg.plugin::<T>(id)).unwrap_or(Value::Null)
    }
    match id {
        "do-not-track" => typed::<AdblockConfig>(cfg, id),
        "api-server" => typed::<ApiServerConfig>(cfg, id),
        "discord" => typed::<DiscordConfig>(cfg, id),
        "downloader" => typed::<DownloaderConfig>(cfg, id),
        "equalizer" => typed::<EqualizerConfig>(cfg, id),
        "notifications" => typed::<NotificationsConfig>(cfg, id),
        "crossfade" => typed::<CrossfadeConfig>(cfg, id),
        "skip-silences" => typed::<SkipSilencesConfig>(cfg, id),
        "playback-speed" => typed::<PlaybackSpeedConfig>(cfg, id),
        crate::mini_player::PLUGIN_ID => typed::<crate::mini_player::MiniPlayerConfig>(cfg, id),
        "shortcuts" => typed::<ShortcutsConfig>(cfg, id),
        "precise-volume" => typed::<PreciseVolumeConfig>(cfg, id),
        "scrobbler" => typed::<ScrobblerConfig>(cfg, id),
        "sponsorblock" => typed::<SponsorBlockConfig>(cfg, id),
        "synced-lyrics" => typed::<SyncedLyricsConfig>(cfg, id),
        "taskbar-mediacontrol" => typed::<TaskbarMediaControlConfig>(cfg, id),
        "video-toggle" => typed::<VideoToggleConfig>(cfg, id),
        "visualizer" => typed::<VisualizerConfig>(cfg, id),
        _ => cfg.plugins.get(id).cloned().unwrap_or(Value::Null),
    }
}

/// Compare the running config with an edited one.
pub fn compare(old: &Config, new: &Config) -> Reload {
    let as_json = |cfg: &Config| {
        let mut value = serde_json::to_value(cfg).unwrap_or(Value::Null);
        for pointer in WRITTEN_BY_APP_PLUGINS {
            if let Some((parent, key)) = pointer.rsplit_once('/')
                && let Some(Value::Object(map)) = value.pointer_mut(parent)
            {
                map.remove(key);
            }
        }
        if let Value::Object(map) = &mut value {
            for key in WRITTEN_BY_APP_TOP {
                map.remove(key);
            }
        }
        value
    };
    let (old_json, new_json) = (as_json(old), as_json(new));
    let mut reload = Reload::default();

    let options = |v: &Value| {
        v.get("options")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    let (old_options, new_options) = (options(&old_json), options(&new_json));
    let keys: std::collections::BTreeSet<&String> =
        old_options.keys().chain(new_options.keys()).collect();
    for key in keys {
        if old_options.get(key) == new_options.get(key) {
            continue;
        }
        match live_option(key, new) {
            Some(effect) if !reload.effects.contains(&effect) => reload.effects.push(effect),
            Some(_) => {}
            None if READ_WHEN_NEEDED.contains(&key.as_str()) => {}
            None => reload.restart = true,
        }
    }

    // Tabs: the menu bar is built at start. The open tab and the stations'
    // last pages are the app's own state, like `url`. The order is compared
    // as shown, so an unsaved default and the same order written out match.
    if old.tabs.hidden != new.tabs.hidden || old.tabs.ordered() != new.tabs.ordered() {
        reload.restart = true;
    }

    // Plugins: compare each one's settings *with defaults filled in*, so
    // "no entry" and "an entry with the default values" count as the same.
    let ids: std::collections::BTreeSet<&String> =
        old.plugins.keys().chain(new.plugins.keys()).collect();
    let strip = |id: &str, mut value: Value| {
        for pointer in WRITTEN_BY_APP_PLUGINS
            .iter()
            .chain(&READ_WHEN_NEEDED_PLUGINS)
        {
            if let Some(rest) = pointer.strip_prefix(&format!("/plugins/{id}"))
                && let Some((parent, key)) = rest.rsplit_once('/')
                && let Some(Value::Object(map)) = value.pointer_mut(parent)
            {
                map.remove(key);
            }
        }
        value
    };
    if ids
        .into_iter()
        .any(|id| strip(id, effective_plugin(old, id)) != strip(id, effective_plugin(new, id)))
    {
        reload.restart = true;
    }
    reload
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        ApiServerConfig, DiscordConfig, DownloaderConfig, PreciseVolumeConfig, ScrobblerConfig,
        ShortcutsConfig, SponsorBlockConfig, SyncedLyricsConfig, VideoToggleConfig,
    };
    use serde::Serialize;

    /// The flag's value in the typed default config of a plugin.
    fn typed_default<T: Serialize + Default>(flag: &str) -> bool {
        serde_json::to_value(T::default()).expect("json")[flag]
            .as_bool()
            .expect("flag is a bool")
    }

    #[test]
    fn labels_come_from_plugins_and_themes() {
        assert_eq!(MenuAction::Plugin(7).label(), PLUGINS[7].label);
        assert_eq!(MenuAction::Plugin(PLUGINS.len()).label(), "?");
        assert_eq!(MenuAction::ColorTheme(ColorTheme::Gray).label(), "Gray");
        assert_eq!(MenuAction::OpenSettings.label(), "Settings...");
        assert_eq!(
            MenuAction::Download(Quality::Audio).label(),
            "Best audio only"
        );
        assert_eq!(
            apply(MenuAction::OpenSettings, &mut Config::default()),
            None
        );
    }

    #[test]
    fn menu_defaults_match_the_typed_plugin_defaults() {
        for plugin in PLUGINS {
            let typed = match plugin.id {
                "do-not-track" => typed_default::<AdblockConfig>(plugin.flag),
                "api-server" => typed_default::<ApiServerConfig>(plugin.flag),
                "discord" => typed_default::<DiscordConfig>(plugin.flag),
                "downloader" => typed_default::<DownloaderConfig>(plugin.flag),
                "equalizer" => typed_default::<EqualizerConfig>(plugin.flag),
                "notifications" => typed_default::<NotificationsConfig>(plugin.flag),
                "crossfade" => typed_default::<CrossfadeConfig>(plugin.flag),
                "skip-silences" => typed_default::<SkipSilencesConfig>(plugin.flag),
                "playback-speed" => typed_default::<PlaybackSpeedConfig>(plugin.flag),
                "shortcuts" => typed_default::<ShortcutsConfig>(plugin.flag),
                "precise-volume" => typed_default::<PreciseVolumeConfig>(plugin.flag),
                "scrobbler" => typed_default::<ScrobblerConfig>(plugin.flag),
                "sponsorblock" => typed_default::<SponsorBlockConfig>(plugin.flag),
                "synced-lyrics" => typed_default::<SyncedLyricsConfig>(plugin.flag),
                "taskbar-mediacontrol" => typed_default::<TaskbarMediaControlConfig>(plugin.flag),
                "video-toggle" => typed_default::<VideoToggleConfig>(plugin.flag),
                "visualizer" => typed_default::<VisualizerConfig>(plugin.flag),
                other => panic!("plugin {other} has no typed config in this test"),
            };
            assert_eq!(typed, plugin.default, "{}", plugin.id);
        }
    }

    #[test]
    fn plugin_switches_keep_other_settings() {
        let src = r#"{ "plugins": { "sponsorblock": { "apiURL": "https://x" } } }"#;
        let mut cfg: Config = serde_json::from_str(src).expect("config");
        let i = PLUGINS
            .iter()
            .position(|p| p.id == "sponsorblock")
            .expect("listed");

        assert_eq!(is_checked(MenuAction::Plugin(i), &cfg), Some(false));
        assert_eq!(
            apply(MenuAction::Plugin(i), &mut cfg),
            Some(Effect::Restart)
        );
        assert_eq!(is_checked(MenuAction::Plugin(i), &cfg), Some(true));
        assert_eq!(cfg.plugins["sponsorblock"]["apiURL"], "https://x");

        // A default-on plugin turns off on the first click.
        let lyrics = PLUGINS
            .iter()
            .position(|p| p.id == "synced-lyrics")
            .expect("listed");
        apply(MenuAction::Plugin(lyrics), &mut cfg);
        assert_eq!(cfg.plugins["synced-lyrics"]["enabled"], false);
        assert_eq!(apply(MenuAction::Plugin(99), &mut cfg), None);
    }

    #[test]
    fn plugin_sub_options() {
        let mut cfg = Config::default();
        apply(MenuAction::AdblockBlocklists, &mut cfg);
        assert_eq!(cfg.plugins["do-not-track"]["blocker"], "With blocklists");
        assert_eq!(is_checked(MenuAction::AdblockBlocklists, &cfg), Some(true));
        apply(MenuAction::AdblockBlocklists, &mut cfg);
        assert_eq!(cfg.plugins["do-not-track"]["blocker"], "In player");

        apply(MenuAction::BassBooster, &mut cfg);
        assert_eq!(is_checked(MenuAction::BassBooster, &cfg), Some(true));
        apply(MenuAction::VisualizerWave, &mut cfg);
        assert_eq!(cfg.plugins["visualizer"]["type"], "wave");

        assert_eq!(
            apply(MenuAction::SkipSilencesAtStartOnly, &mut cfg),
            Some(Effect::Restart)
        );
        assert_eq!(cfg.plugins["skip-silences"]["onlySkipBeginning"], true);
        assert_eq!(
            is_checked(MenuAction::SkipSilencesAtStartOnly, &cfg),
            Some(true)
        );

        assert_eq!(is_checked(MenuAction::NotifyOnResume, &cfg), Some(false));
        assert_eq!(
            apply(MenuAction::NotifyOnResume, &mut cfg),
            Some(Effect::Save)
        );
        assert_eq!(cfg.plugins["notifications"]["unpauseNotification"], true);
        assert_eq!(is_checked(MenuAction::NotifyOnResume, &cfg), Some(true));
    }

    #[test]
    fn options_report_what_they_need() {
        let mut cfg = Config::default();
        assert_eq!(
            apply(MenuAction::AlwaysOnTop, &mut cfg),
            Some(Effect::AlwaysOnTop(true))
        );
        assert_eq!(apply(MenuAction::AutoUpdates, &mut cfg), Some(Effect::Save));
        assert!(!cfg.options.auto_updates);
        assert_eq!(
            apply(MenuAction::StartAtLogin, &mut cfg),
            Some(Effect::System)
        );
        assert_eq!(
            apply(MenuAction::OverrideUserAgent, &mut cfg),
            Some(Effect::Restart)
        );
        assert_eq!(
            apply(MenuAction::ColorTheme(ColorTheme::Gray), &mut cfg),
            Some(Effect::Theme)
        );
        assert_eq!(
            is_checked(MenuAction::ColorTheme(ColorTheme::Gray), &cfg),
            Some(true)
        );
        assert_eq!(
            is_checked(MenuAction::ColorTheme(ColorTheme::Dark), &cfg),
            Some(false)
        );
        assert_eq!(apply(MenuAction::Reload, &mut cfg), None);
        assert_eq!(is_checked(MenuAction::Reload, &cfg), None);
    }

    #[test]
    fn tray_modes() {
        let mut cfg = Config::default();
        assert_eq!(
            is_checked(MenuAction::Tray(TrayMode::Disabled), &cfg),
            Some(true)
        );
        apply(MenuAction::Tray(TrayMode::HideApp), &mut cfg);
        assert!(cfg.options.tray && !cfg.options.app_visible);
        assert_eq!(
            is_checked(MenuAction::Tray(TrayMode::HideApp), &cfg),
            Some(true)
        );
        assert_eq!(
            is_checked(MenuAction::Tray(TrayMode::ShowApp), &cfg),
            Some(false)
        );
    }

    fn edited(change: impl FnOnce(&mut Config)) -> Reload {
        let old = Config::default();
        let mut new = old.clone();
        change(&mut new);
        compare(&old, &new)
    }

    #[test]
    fn nothing_changed_means_nothing_to_do() {
        assert_eq!(edited(|_| {}), Reload::default());
    }

    #[test]
    fn hiding_a_tab_needs_a_restart_but_the_open_tab_does_not() {
        assert!(edited(|c| c.tabs.hidden.push(Tab::Seeburg)).restart);
        assert!(edited(|c| c.tabs.order = vec![Tab::Spotify]).restart);
        assert!(
            !edited(|c| c.tabs.order = Tab::ALL.to_vec()).restart,
            "the default order"
        );
        assert_eq!(edited(|c| c.tabs.open = Tab::Pandora), Reload::default());
    }

    #[test]
    fn show_tab_switches_stations_only() {
        let mut cfg = Config::default();
        assert_eq!(
            is_checked(MenuAction::ShowTab(Tab::Pandora), &cfg),
            Some(true)
        );
        assert_eq!(
            apply(MenuAction::ShowTab(Tab::Pandora), &mut cfg),
            Some(Effect::Restart)
        );
        assert_eq!(cfg.tabs.hidden, vec![Tab::Pandora]);
        assert_eq!(
            is_checked(MenuAction::ShowTab(Tab::Pandora), &cfg),
            Some(false)
        );
        assert_eq!(
            apply(MenuAction::ShowTab(Tab::Pandora), &mut cfg),
            Some(Effect::Restart)
        );
        assert!(cfg.tabs.hidden.is_empty());

        assert_eq!(
            apply(MenuAction::ShowTab(Tab::YoutubeMusic), &mut cfg),
            None
        );
        assert_eq!(apply(MenuAction::OpenTab(Tab::Pandora), &mut cfg), None);
        assert_eq!(MenuAction::OpenTab(Tab::Iheartradio).label(), "iHeartRadio");
    }

    #[test]
    fn play_together_is_a_plain_switch() {
        let mut cfg = Config::default();
        assert_eq!(is_checked(MenuAction::PlayTogether, &cfg), Some(false));
        assert_eq!(
            apply(MenuAction::PlayTogether, &mut cfg),
            Some(Effect::Save)
        );
        assert_eq!(is_checked(MenuAction::PlayTogether, &cfg), Some(true));
        assert_eq!(edited(|c| c.tabs.play_together = true), Reload::default());
    }

    #[test]
    fn download_folder_and_program_need_no_restart_but_the_switch_does() {
        let with = |enabled: bool, folder: &'static str| {
            move |c: &mut Config| {
                let downloader = DownloaderConfig {
                    enabled,
                    download_folder: folder.into(),
                    yt_dlp_path: "/usr/bin/yt-dlp".into(),
                    ..DownloaderConfig::default()
                };
                c.set_plugin("downloader", &downloader);
            }
        };
        assert_eq!(edited(with(false, "/music")), Reload::default());
        assert!(edited(with(true, "")).restart);
    }

    #[test]
    fn live_options_apply_without_restart() {
        let r = edited(|c| {
            c.options.color_theme = ColorTheme::Gray;
            c.options.themes = vec!["a.css".into()];
            c.options.always_on_top = true;
            c.options.custom_window_title = Some("Mine".into());
            c.options.auto_updates = false;
        });
        assert!(!r.restart);
        assert_eq!(
            r.effects,
            [
                Effect::AlwaysOnTop(true),
                Effect::Theme,
                Effect::WindowTitle
            ]
        );
    }

    #[test]
    fn other_options_and_plugins_need_a_restart() {
        assert!(edited(|c| c.options.proxy = "socks5://x".into()).restart);
        assert!(edited(|c| c.options.tray = true).restart);
        assert!(
            edited(|c| set_plugin_flag(c, &PLUGINS[0], true)).restart,
            "plugin switch"
        );
    }

    #[test]
    fn values_the_app_writes_are_ignored() {
        let r = edited(|c| {
            c.url = "https://music.youtube.com/watch?v=x".into();
            c.window_size.width = 900.0;
            c.window_maximized = true;
            c.options.zoom_factor = 1.5;
            let mut pv: crate::config::PreciseVolumeConfig = c.plugin("precise-volume");
            pv.saved_volume = Some(40.0);
            c.set_plugin("precise-volume", &pv);
        });
        assert_eq!(r, Reload::default());
    }

    #[test]
    fn custom_css_files() {
        let mut cfg = Config::default();
        assert!(add_css(&mut cfg, "C:/a.css"));
        assert!(!add_css(&mut cfg, "C:/a.css"));
        assert!(add_css(&mut cfg, "C:/b.css"));
        assert_eq!(
            apply(MenuAction::RemoveCss(0), &mut cfg),
            Some(Effect::Theme)
        );
        assert_eq!(cfg.options.themes, ["C:/b.css"]);
        assert_eq!(apply(MenuAction::RemoveCss(5), &mut cfg), None);
    }
}
