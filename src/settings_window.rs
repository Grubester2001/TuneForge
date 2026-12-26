//! The settings window: `tuneforge --settings`.
//!
//! NEW IN THIS PORT: the original has no settings window, only its menu.
//! This one shows the same settings as the menu bar (it uses the same
//! [`MenuAction`]s, labels and rules from [`crate::settings`]), plus the
//! ones the menu cannot hold: the proxy, a fixed window title, the custom
//! CSS files, the downloader, which station tabs are shown, and the details
//! of the API server, SponsorBlock, synced lyrics and the scrobbler (under
//! their switches on the Plugins page). Everything else is edited in config.json ("Edit
//! config.json" under Advanced).
//!
//! HOW IT WORKS: the window is a separate process with its own toolkit
//! (`egui` through `eframe`; it needs its own event loop, which cannot share
//! the main window's). It only reads and writes config.json; the running app
//! watches that file (see `settings::compare`) and applies each change, or
//! waits for a restart, which this window then offers with a button
//! ([`crate::instance::RESTART_REQUEST`]). Before every change the file is
//! read again, so edits made elsewhere (the menu, a text editor) are kept.
//!
//! It follows the app's colour theme ([`ColorTheme`]), and Ctrl+scroll or
//! Ctrl+=/Ctrl+- zoom it.
//!
//! TESTING: all file and app access goes through [`SettingsHost`], so the
//! tests (with `egui_kittest`, which clicks through the UI headlessly) use a
//! fake instead of the real config.json.

use crate::config::{
    ApiServerConfig, AudioFormat, AuthStrategy, Config, DownloaderConfig, ScrobblerConfig,
    SponsorBlockConfig, SyncedLyricsConfig,
};
use crate::instance::{self, Lock};
use crate::pickers;
use crate::settings::{self, MenuAction, PLUGINS, PluginSwitch, TrayMode};
use crate::tabs::Direction;
use crate::themes::ColorTheme;
use eframe::egui::{self, Color32, ScrollArea, ViewportCommand};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

/// Command-line switch that opens the settings window instead of the app.
pub const SETTINGS_FLAG: &str = "--settings";

/// Smallest and largest zoom (1.0 = 100 %).
const MIN_ZOOM: f32 = 0.5;
/// See [`MIN_ZOOM`].
const MAX_ZOOM: f32 = 3.0;

/// How often to look for changes made to config.json elsewhere.
const FILE_CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// Options > General.
const GENERAL: [MenuAction; 6] = [
    MenuAction::AutoUpdates,
    MenuAction::ResumeOnStart,
    MenuAction::AlwaysOnTop,
    MenuAction::StartAtLogin,
    MenuAction::RegisterProtocol,
    MenuAction::SystemMediaControls,
];

/// Options > Tray, the three modes (one is always chosen).
const TRAY_MODES: [MenuAction; 3] = [
    MenuAction::Tray(TrayMode::Disabled),
    MenuAction::Tray(TrayMode::ShowApp),
    MenuAction::Tray(TrayMode::HideApp),
];

/// Options > Advanced.
const ADVANCED: [MenuAction; 3] = [
    MenuAction::OverrideUserAgent,
    MenuAction::DisableHardwareAcceleration,
    MenuAction::RestartOnConfigChanges,
];

/// The buttons that move a tab on the Tabs page.
const MOVE_UP_LABEL: &str = "Up";
const MOVE_DOWN_LABEL: &str = "Down";

/// The sign-in switch on the Downloads page.
const SIGN_IN_LABEL: &str = "Download with my YouTube Music sign-in";

/// The downloader plugin's key under `plugins` in config.json.
const DOWNLOADER: &str = "downloader";
/// The API server's key under `plugins`.
const API_SERVER: &str = "api-server";
/// SponsorBlock's key under `plugins`.
const SPONSORBLOCK: &str = "sponsorblock";
/// Synced lyrics' key under `plugins`.
const SYNCED_LYRICS: &str = "synced-lyrics";
/// The scrobbler's key under `plugins`.
const SCROBBLER: &str = "scrobbler";

/// The SponsorBlock categories that can be skipped (name, label), in the
/// order SponsorBlock lists them. Categories in config.json that are not
/// here are kept as they are.
const SPONSORBLOCK_CATEGORIES: [(&str, &str); 8] = [
    ("sponsor", "Sponsor"),
    ("selfpromo", "Unpaid or self promotion"),
    ("interaction", "Interaction reminder (subscribe, like)"),
    ("intro", "Intermission or intro animation"),
    ("outro", "Endcards or credits"),
    ("preview", "Preview or recap"),
    ("filler", "Filler tangent"),
    ("music_offtopic", "Non-music part of a music video"),
];

/// The synced lyrics' line effects (value, label).
const LINE_EFFECTS: [(&str, &str); 4] = [
    ("fancy", "Fancy (large, glowing)"),
    ("scale", "Scale"),
    ("offset", "Offset"),
    ("focus", "Focus"),
];

/// A yes/no scrobbler rule: its label, and a function giving the setting
/// it switches (a plain function pointer, like a Python lambda without
/// captured variables).
type ScrobblerRule = (&'static str, fn(&mut ScrobblerConfig) -> &mut bool);

/// The scrobbler's yes/no rules.
const SCROBBLER_RULES: [ScrobblerRule; 3] = [
    ("Also scrobble podcasts and other videos", |s| {
        &mut s.scrobble_other_media
    }),
    ("Use YouTube's alternative title when there is one", |s| {
        &mut s.alternative_titles
    }),
    ("Use the first tag as the artist when there is one", |s| {
        &mut s.alternative_artist
    }),
];

/// The button that forgets the Last.fm session.
const LASTFM_SIGN_OUT: &str = "Sign out of Last.fm";

/// Plugin sub-options, shown under their plugin (plugin id, option).
const PLUGIN_OPTIONS: [(&str, MenuAction); 5] = [
    ("do-not-track", MenuAction::AdblockBlocklists),
    ("equalizer", MenuAction::BassBooster),
    ("notifications", MenuAction::NotifyOnResume),
    ("skip-silences", MenuAction::SkipSilencesAtStartOnly),
    ("visualizer", MenuAction::VisualizerWave),
];

/// The pages listed on the left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    /// Start-up, updates, links, media controls.
    #[default]
    General,
    /// Colour theme, window title, custom CSS.
    Appearance,
    /// Which station tabs are in the menu bar.
    Tabs,
    /// The tray icon.
    Tray,
    /// Plugin switches.
    Plugins,
    /// The downloader: download folder and yt-dlp program.
    Downloads,
    /// Proxy, user agent, GPU, restarts, config.json.
    Advanced,
}

impl Section {
    /// Every page, in list order.
    pub const ALL: [Section; 7] = [
        Section::General,
        Section::Appearance,
        Section::Tabs,
        Section::Tray,
        Section::Plugins,
        Section::Downloads,
        Section::Advanced,
    ];

    /// The page's name.
    pub fn label(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Appearance => "Appearance",
            Section::Tabs => "Tabs",
            Section::Tray => "Tray",
            Section::Plugins => "Plugins",
            Section::Downloads => "Downloads",
            Section::Advanced => "Advanced",
        }
    }
}

/// Where the window reads and writes settings, and how it reaches the app.
/// [`FileHost`] in the app, a fake in tests. (A trait is Rust's version of
/// an abstract base class / Protocol.)
pub trait SettingsHost {
    /// The text of config.json, or `Ok(None)` if there is none yet.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if it exists but cannot be read.
    fn read(&self) -> io::Result<Option<String>>;

    /// Save `cfg` as config.json.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if it cannot be written.
    fn write(&self, cfg: &Config) -> io::Result<()>;

    /// When config.json was last changed, to notice edits made elsewhere.
    fn modified(&self) -> Option<SystemTime>;

    /// Ask the running app to restart.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the app is not running.
    fn restart_app(&self) -> io::Result<()>;

    /// Ask for a file (see `pickers::pick_file`); `None` if cancelled.
    fn pick_file(&self, title: &str, filter: &str, extensions: &[&str]) -> Option<String>;

    /// Ask for a folder; `None` if cancelled.
    fn pick_folder(&self, title: &str) -> Option<String>;

    /// Open config.json in the user's editor.
    fn open_config_file(&self);
}

/// The real config.json and the running app.
#[derive(Debug, Clone, Copy, Default)]
pub struct FileHost;

impl SettingsHost for FileHost {
    fn read(&self) -> io::Result<Option<String>> {
        match fs::read_to_string(Config::path()) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn write(&self, cfg: &Config) -> io::Result<()> {
        // `drop` throws away the saved text, which only the app needs.
        cfg.save().map(drop)
    }

    fn modified(&self) -> Option<SystemTime> {
        fs::metadata(Config::path()).ok()?.modified().ok()
    }

    fn restart_app(&self) -> io::Result<()> {
        instance::send_to_app(&[instance::RESTART_REQUEST.to_owned()])
    }

    fn pick_file(&self, title: &str, filter: &str, extensions: &[&str]) -> Option<String> {
        path_text(pickers::pick_file(title, filter, extensions)?)
    }

    fn pick_folder(&self, title: &str) -> Option<String> {
        path_text(pickers::pick_folder(title)?)
    }

    fn open_config_file(&self) {
        if let Err(e) = open::that_detached(Config::path()) {
            eprintln!("[settings] cannot open config.json: {e}");
        }
    }
}

/// A picked path as text. `into_string` fails for paths that are not valid
/// Unicode; config.json cannot hold those anyway.
fn path_text(path: PathBuf) -> Option<String> {
    path.into_os_string().into_string().ok()
}

/// The settings window's state.
pub struct SettingsApp<H: SettingsHost> {
    host: H,
    cfg: Config,
    /// config.json's modified time when it was last read or written here.
    seen: Option<SystemTime>,
    section: Section,
    /// The proxy text box, saved when it loses focus.
    proxy: String,
    /// The window-title text box, saved when it loses focus.
    window_title: String,
    /// The download-folder text box, saved when it loses focus.
    download_folder: String,
    /// The yt-dlp program text box, saved when it loses focus.
    yt_dlp_path: String,
    /// The API server's address text box, saved when it loses focus.
    api_hostname: String,
    /// The API server's port text box, saved when it loses focus.
    api_port: String,
    /// The lyrics placeholder text box, saved when it loses focus.
    lyrics_placeholder: String,
    /// The ListenBrainz token text box (shown hidden), saved when it loses focus.
    listenbrainz_token: String,
    /// A change was saved that only takes effect after a restart.
    restart_needed: bool,
    /// The last problem or note, shown at the bottom.
    status: Option<String>,
    /// The theme the window's colours were last set for.
    shown_theme: Option<ColorTheme>,
    /// Set from another thread when a second `tuneforge --settings` starts:
    /// bring this window to the front.
    focus_requested: Arc<AtomicBool>,
}

impl<H: SettingsHost> SettingsApp<H> {
    /// Open with the settings in `host`.
    pub fn new(host: H) -> Self {
        let mut app = Self {
            host,
            cfg: Config::default(),
            seen: None,
            section: Section::default(),
            proxy: String::new(),
            window_title: String::new(),
            download_folder: String::new(),
            yt_dlp_path: String::new(),
            api_hostname: String::new(),
            api_port: String::new(),
            lyrics_placeholder: String::new(),
            listenbrainz_token: String::new(),
            restart_needed: false,
            status: None,
            shown_theme: None,
            focus_requested: Arc::default(),
        };
        app.reload();
        app
    }

    /// The settings as last read or saved.
    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// Set by another thread to bring the window to the front. `Arc` is a
    /// thread-safe shared pointer; the clone shares the same flag.
    pub fn focus_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.focus_requested)
    }

    /// Read config.json again. A file that cannot be read or parsed (often
    /// just half-written) keeps the settings already shown.
    fn reload(&mut self) {
        let modified = self.host.modified();
        let text = match self.host.read() {
            Ok(text) => text,
            Err(e) => {
                self.status = Some(format!("Cannot read config.json: {e}"));
                return;
            }
        };
        let cfg = match text.as_deref().map(Config::from_json) {
            None => Config::default(),
            Some(Ok(cfg)) => cfg,
            Some(Err(e)) => {
                self.status = Some(format!("config.json is not valid right now: {e}"));
                return;
            }
        };
        self.proxy.clone_from(&cfg.options.proxy);
        self.window_title = cfg.options.custom_window_title.clone().unwrap_or_default();
        let downloader: DownloaderConfig = cfg.plugin(DOWNLOADER);
        self.download_folder = downloader.download_folder;
        self.yt_dlp_path = downloader.yt_dlp_path;
        let api: ApiServerConfig = cfg.plugin(API_SERVER);
        self.api_hostname = api.hostname;
        self.api_port = api.port.to_string();
        // Only a plain-text placeholder is editable here (not an animation).
        let lyrics: SyncedLyricsConfig = cfg.plugin(SYNCED_LYRICS);
        if let Value::String(text) = lyrics.default_text_string {
            self.lyrics_placeholder = text;
        }
        let scrobbler: ScrobblerConfig = cfg.plugin(SCROBBLER);
        self.listenbrainz_token = scrobbler.scrobblers.listenbrainz.token.unwrap_or_default();
        self.cfg = cfg;
        self.seen = modified;
    }

    /// Re-read config.json if it changed since this window last saw it.
    fn reload_if_changed(&mut self) {
        if self.host.modified() != self.seen {
            self.reload();
        }
    }

    /// Change the settings with `edit` and save them.
    fn change(&mut self, edit: impl FnOnce(&mut Config)) {
        self.reload_if_changed();
        let before = self.cfg.clone();
        edit(&mut self.cfg);
        if settings::compare(&before, &self.cfg).restart {
            self.restart_needed = true;
        }
        self.status = self
            .host
            .write(&self.cfg)
            .err()
            .map(|e| format!("Cannot save config.json: {e}"));
        self.seen = self.host.modified();
    }

    /// Apply a menu action (switch, radio choice or removal).
    fn act(&mut self, action: MenuAction) {
        self.change(|cfg| {
            // The returned effect is for the app, which sees the file change.
            let _ = settings::apply(action, cfg);
        });
    }

    /// A check box for `action`.
    fn check(&mut self, ui: &mut egui::Ui, action: MenuAction) {
        let mut on = settings::is_checked(action, &self.cfg).unwrap_or(false);
        if ui.checkbox(&mut on, action.label()).changed() {
            self.act(action);
        }
    }

    /// A radio button for `action` (one of a group).
    fn radio(&mut self, ui: &mut egui::Ui, action: MenuAction) {
        let on = settings::is_checked(action, &self.cfg).unwrap_or(false);
        if ui.radio(on, action.label()).clicked() && !on {
            self.act(action);
        }
    }

    /// Draw the whole window. Called for every frame.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.reload_if_changed();
        let ctx = ui.ctx().clone();
        self.follow_theme(&ctx);
        zoom_with_ctrl_scroll(&ctx);
        if self.focus_requested.swap(false, Ordering::Relaxed) {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        // Wake up now and then to notice edits made elsewhere.
        ctx.request_repaint_after(FILE_CHECK_INTERVAL);

        egui::Panel::left("sections")
            .resizable(false)
            .show(ui, |ui| {
                ui.add_space(8.0);
                for section in Section::ALL {
                    ui.selectable_value(&mut self.section, section, section.label());
                }
            });
        if self.restart_needed || self.status.is_some() {
            egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ScrollArea::vertical().show(ui, |ui| {
                ui.heading(self.section.label());
                ui.add_space(4.0);
                match self.section {
                    Section::General => self.general(ui),
                    Section::Appearance => self.appearance(ui),
                    Section::Tabs => self.tabs(ui),
                    Section::Tray => self.tray(ui),
                    Section::Plugins => self.plugins(ui),
                    Section::Downloads => self.downloads(ui),
                    Section::Advanced => self.advanced(ui),
                }
            });
        });
    }

    /// Use the colours of the app's theme, when it changes.
    fn follow_theme(&mut self, ctx: &egui::Context) {
        let theme = self.cfg.options.color_theme;
        if self.shown_theme != Some(theme) {
            ctx.set_visuals(visuals(theme));
            self.shown_theme = Some(theme);
        }
    }

    /// The bottom bar: the restart offer and the last message.
    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        if let Some(status) = &self.status {
            ui.label(status);
        }
        if self.restart_needed {
            ui.horizontal(|ui| {
                ui.label("Some changes take effect after TuneForge restarts.");
                if ui.button("Restart TuneForge now").clicked() {
                    self.restart_needed = false;
                    self.status = self.host.restart_app().err().map(|_| {
                        "TuneForge is not running; the changes apply when it starts.".to_owned()
                    });
                }
            });
        }
        ui.add_space(4.0);
    }

    fn general(&mut self, ui: &mut egui::Ui) {
        for action in GENERAL {
            self.check(ui, action);
        }
    }

    fn appearance(&mut self, ui: &mut egui::Ui) {
        ui.label("Colour theme");
        for theme in ColorTheme::ALL {
            self.radio(ui, MenuAction::ColorTheme(theme));
        }

        ui.separator();
        let edited = text_setting(
            ui,
            "Window title (empty: follow the page)",
            &mut self.window_title,
        );
        if let Some(title) = edited {
            let title = (!title.is_empty()).then_some(title);
            if title != self.cfg.options.custom_window_title {
                self.change(|cfg| cfg.options.custom_window_title = title);
            }
        }

        ui.separator();
        ui.label("Custom CSS files (applied in this order)");
        let mut remove = None;
        for (i, file) in self.cfg.options.themes.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.button(MenuAction::RemoveCss(i).label()).clicked() {
                    remove = Some(i);
                }
                ui.label(file);
            });
        }
        if self.cfg.options.themes.is_empty() {
            ui.weak("(none)");
        }
        if let Some(i) = remove {
            self.act(MenuAction::RemoveCss(i));
        }
        // (`&& let` chains a pattern match onto the condition.)
        if ui.button(MenuAction::ImportCss.label()).clicked()
            && let Some(path) = self.host.pick_file("Import a CSS theme", "CSS", &["css"])
        {
            self.change(|cfg| {
                settings::add_css(cfg, &path);
            });
        }
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.label(
            "The tabs in the menu bar, in order: Up and Down move one. Untick a site to \
             hide it.",
        );
        let order = self.cfg.tabs.ordered();
        let last = order.len().saturating_sub(1);
        let mut moved = None;
        egui::Grid::new("tab-order").show(ui, |ui| {
            for (at, tab) in order.iter().copied().enumerate() {
                let name = tab.name();
                let up = ui.add_enabled(at > 0, egui::Button::new(MOVE_UP_LABEL));
                if up.on_hover_text(format!("Move {name} left")).clicked() {
                    moved = Some((tab, Direction::Earlier));
                }
                let down = ui.add_enabled(at < last, egui::Button::new(MOVE_DOWN_LABEL));
                if down.on_hover_text(format!("Move {name} right")).clicked() {
                    moved = Some((tab, Direction::Later));
                }
                // YouTube Music is always shown, so it has no switch.
                if tab.is_station() {
                    self.check(ui, MenuAction::ShowTab(tab));
                } else {
                    ui.label(name);
                }
                ui.end_row();
            }
        });
        if let Some((tab, direction)) = moved {
            self.change(|cfg| {
                cfg.tabs.move_tab(tab, direction);
            });
        }
        ui.separator();
        self.check(ui, MenuAction::PlayTogether);
    }

    fn tray(&mut self, ui: &mut egui::Ui) {
        for action in TRAY_MODES {
            self.radio(ui, action);
        }
        ui.separator();
        self.check(ui, MenuAction::TrayClickPlayPause);
    }

    fn plugins(&mut self, ui: &mut egui::Ui) {
        for (i, plugin) in PLUGINS.iter().enumerate() {
            self.check(ui, MenuAction::Plugin(i));
            let on = settings::plugin_flag(&self.cfg, plugin);
            if let Some((_, option)) = PLUGIN_OPTIONS.iter().find(|(id, _)| *id == plugin.id) {
                ui.indent(plugin.id, |ui| {
                    ui.add_enabled_ui(on, |ui| self.check(ui, *option));
                });
            }
            if let Some(details) = Self::details_of(plugin) {
                ui.indent(plugin.id, |ui| {
                    ui.add_enabled_ui(on, |ui| {
                        egui::CollapsingHeader::new(format!("{} settings", plugin.label))
                            .id_salt(plugin.id)
                            .show(ui, |ui| details(self, ui));
                    });
                });
            }
        }
    }

    /// The panel with `plugin`'s details, for the plugins that have one.
    /// (`fn(&mut Self, ...)` is a plain function pointer to one of the
    /// methods below.)
    fn details_of(plugin: &PluginSwitch) -> Option<fn(&mut Self, &mut egui::Ui)> {
        match plugin.id {
            API_SERVER => Some(Self::api_server),
            SPONSORBLOCK => Some(Self::sponsorblock),
            SYNCED_LYRICS => Some(Self::synced_lyrics),
            SCROBBLER => Some(Self::scrobbler),
            _ => None,
        }
    }

    /// API server: address, port, approval, approved programs.
    fn api_server(&mut self, ui: &mut egui::Ui) {
        let api: ApiServerConfig = self.cfg.plugin(API_SERVER);
        let edited = text_setting(
            ui,
            "Address (127.0.0.1: this computer only; 0.0.0.0: other devices too)",
            &mut self.api_hostname,
        );
        if let Some(hostname) = edited {
            if hostname.is_empty() {
                self.api_hostname.clone_from(&api.hostname);
            } else {
                self.edit_plugin(API_SERVER, |a: &mut ApiServerConfig| {
                    a.hostname.clone_from(&hostname);
                });
            }
        }
        if let Some(port) = text_setting(ui, "Port", &mut self.api_port) {
            // `parse::<u16>` accepts 0-65535; port 0 would pick a random one.
            match port.parse::<u16>() {
                Ok(port) if port > 0 => {
                    self.edit_plugin(API_SERVER, |a: &mut ApiServerConfig| a.port = port);
                }
                _ => {
                    self.api_port = api.port.to_string();
                    self.status = Some("The port must be a number from 1 to 65535.".into());
                }
            }
        }

        ui.label("Programs on other devices");
        for (strategy, label) in [
            (
                AuthStrategy::AuthAtFirst,
                "must be approved once (TuneForge asks)",
            ),
            (
                AuthStrategy::Disabled,
                "need no approval (anyone who can reach the port has control)",
            ),
        ] {
            if ui.radio(api.auth_strategy == strategy, label).clicked() {
                self.edit_plugin(API_SERVER, |a: &mut ApiServerConfig| {
                    a.auth_strategy = strategy;
                });
            }
        }

        ui.label("Approved programs");
        if api.authorized_clients.is_empty() {
            ui.weak("(none)");
        }
        let mut revoke = None;
        for client in &api.authorized_clients {
            ui.horizontal(|ui| {
                if ui.button("Revoke").clicked() {
                    revoke = Some(client.clone());
                }
                ui.label(client);
            });
        }
        if let Some(client) = revoke {
            self.edit_plugin(API_SERVER, |a: &mut ApiServerConfig| {
                a.authorized_clients.retain(|c| *c != client);
            });
        }
    }

    /// SponsorBlock: which segments to skip.
    fn sponsorblock(&mut self, ui: &mut egui::Ui) {
        ui.label("Skip these parts");
        let categories = self
            .cfg
            .plugin::<SponsorBlockConfig>(SPONSORBLOCK)
            .categories;
        for (name, label) in SPONSORBLOCK_CATEGORIES {
            let mut on = categories.iter().any(|c| c == name);
            if ui.checkbox(&mut on, label).changed() {
                self.edit_plugin(SPONSORBLOCK, |s: &mut SponsorBlockConfig| {
                    s.categories.retain(|c| c != name);
                    if on {
                        s.categories.push(name.to_owned());
                    }
                });
            }
        }
    }

    /// Synced lyrics: search, time codes, placeholder, line effect.
    fn synced_lyrics(&mut self, ui: &mut egui::Ui) {
        let lyrics: SyncedLyricsConfig = self.cfg.plugin(SYNCED_LYRICS);
        let mut inexact = lyrics.show_lyrics_even_if_inexact;
        if ui
            .checkbox(&mut inexact, "Also show lyrics from a looser search")
            .changed()
        {
            self.edit_plugin(SYNCED_LYRICS, |l: &mut SyncedLyricsConfig| {
                l.show_lyrics_even_if_inexact = inexact;
            });
        }
        let mut time_codes = lyrics.show_time_codes;
        if ui
            .checkbox(&mut time_codes, "Show time codes before each line")
            .changed()
        {
            self.edit_plugin(SYNCED_LYRICS, |l: &mut SyncedLyricsConfig| {
                l.show_time_codes = time_codes;
            });
        }

        if lyrics.default_text_string.is_string() {
            let edited = text_setting(
                ui,
                "Shown during instrumental parts",
                &mut self.lyrics_placeholder,
            );
            if let Some(text) = edited {
                self.edit_plugin(SYNCED_LYRICS, |l: &mut SyncedLyricsConfig| {
                    l.default_text_string = Value::String(text.clone());
                });
            }
        } else {
            ui.weak("Instrumental parts show an animation (set in config.json).");
        }

        ui.label("Line effect");
        for (effect, label) in LINE_EFFECTS {
            if ui.radio(lyrics.line_effect == effect, label).clicked() {
                self.edit_plugin(SYNCED_LYRICS, |l: &mut SyncedLyricsConfig| {
                    effect.clone_into(&mut l.line_effect);
                });
            }
        }
    }

    /// Scrobbler: the services, Last.fm sign-in, ListenBrainz token, rules.
    fn scrobbler(&mut self, ui: &mut egui::Ui) {
        let mut scrobbler: ScrobblerConfig = self.cfg.plugin(SCROBBLER);
        let lastfm = &scrobbler.scrobblers.lastfm;
        let mut on = lastfm.enabled;
        if ui.checkbox(&mut on, "Last.fm").changed() {
            self.edit_plugin(SCROBBLER, |s: &mut ScrobblerConfig| {
                s.scrobblers.lastfm.enabled = on;
            });
        }
        ui.indent("lastfm", |ui| {
            if lastfm.session_key.is_some() {
                ui.horizontal(|ui| {
                    ui.label("Signed in.");
                    if ui.button(LASTFM_SIGN_OUT).clicked() {
                        self.edit_plugin(SCROBBLER, |s: &mut ScrobblerConfig| {
                            s.scrobblers.lastfm.session_key = None;
                        });
                        // The app only reads the session when it starts.
                        self.restart_needed = true;
                    }
                });
            } else {
                ui.weak(
                    "Not signed in. When TuneForge starts, it opens last.fm in your browser to \
                     approve it. Needs LASTFM_API_KEY and LASTFM_SECRET in TuneForge's .env file.",
                );
            }
        });

        let mut on = scrobbler.scrobblers.listenbrainz.enabled;
        if ui.checkbox(&mut on, "ListenBrainz").changed() {
            self.edit_plugin(SCROBBLER, |s: &mut ScrobblerConfig| {
                s.scrobblers.listenbrainz.enabled = on;
            });
        }
        ui.indent("listenbrainz", |ui| {
            let edited = text_field(
                ui,
                "User token (LISTENBRAINZ_TOKEN in .env, if set, is used instead)",
                &mut self.listenbrainz_token,
                true,
            );
            if let Some(token) = edited {
                self.edit_plugin(SCROBBLER, |s: &mut ScrobblerConfig| {
                    s.scrobblers.listenbrainz.token = (!token.is_empty()).then(|| token.clone());
                });
            }
        });

        for (label, field) in SCROBBLER_RULES {
            let mut on = *field(&mut scrobbler);
            if ui.checkbox(&mut on, label).changed() {
                self.edit_plugin(SCROBBLER, |s: &mut ScrobblerConfig| *field(s) = on);
            }
        }
    }

    fn downloads(&mut self, ui: &mut egui::Ui) {
        let enabled = self.cfg.plugin::<DownloaderConfig>(DOWNLOADER).enabled;
        if !enabled {
            ui.label("Turn on \"Downloader (yt-dlp)\" under Plugins to get the Download menu.");
            ui.separator();
        }

        let edited = text_setting(
            ui,
            "Download folder (empty: your Downloads folder)",
            &mut self.download_folder,
        );
        if let Some(folder) = edited {
            self.edit_downloader(|d| d.download_folder.clone_from(&folder));
        }
        if ui.button("Choose folder...").clicked()
            && let Some(folder) = self.host.pick_folder("Download folder")
        {
            self.download_folder.clone_from(&folder);
            self.edit_downloader(|d| d.download_folder.clone_from(&folder));
        }

        ui.separator();
        let edited = text_setting(
            ui,
            "yt-dlp program (empty: TuneForge fetches and updates its own copy)",
            &mut self.yt_dlp_path,
        );
        if let Some(program) = edited {
            self.edit_downloader(|d| d.yt_dlp_path.clone_from(&program));
        }
        let programs: &[&str] = if cfg!(windows) { &["exe"] } else { &[] };
        if ui.button("Choose program...").clicked()
            && let Some(program) = self.host.pick_file("yt-dlp program", "Programs", programs)
        {
            self.yt_dlp_path.clone_from(&program);
            self.edit_downloader(|d| d.yt_dlp_path.clone_from(&program));
        }

        ui.label(
            "Leave the program empty unless you want a yt-dlp of your own: TuneForge gets the \
             official one on the first download and checks for a newer one once a day.",
        );

        ui.separator();
        let mut sign_in = self.cfg.plugin::<DownloaderConfig>(DOWNLOADER).use_sign_in;
        if ui.checkbox(&mut sign_in, SIGN_IN_LABEL).changed() {
            self.edit_downloader(|d| d.use_sign_in = sign_in);
        }
        ui.indent("sign-in", |ui| {
            ui.weak(
                "Lets age-restricted songs download, and may offer Premium audio. yt-dlp's \
                 authors warn that YouTube may flag or block accounts used with download \
                 tools, so only use it with an account you are willing to risk.",
            );
        });

        ui.separator();
        ui.label("\"Best audio only\" is saved as");
        let current = self.cfg.plugin::<DownloaderConfig>(DOWNLOADER).audio_format;
        for format in AudioFormat::ALL {
            if ui.radio(current == format, format.label()).clicked() {
                self.edit_downloader(|d| d.audio_format = format);
            }
        }
        ui.label(
            "\"Best video and audio\" is saved as .mp4, or .mkv when the codecs do not fit in \
             an MP4. The conversions use ffmpeg, which TuneForge also fetches on the first \
             download (about 90 MB) and keeps up to date.",
        );
    }

    /// Change plugin `id`'s settings (typed as `T`) with `edit` and save
    /// them, if that changes anything. `edit` runs again on the settings as
    /// just re-read from config.json, so other edits made meanwhile are kept.
    fn edit_plugin<T>(&mut self, id: &str, edit: impl Fn(&mut T))
    where
        T: DeserializeOwned + Serialize + Default + Clone + PartialEq,
    {
        let before: T = self.cfg.plugin(id);
        let mut wanted = before.clone();
        edit(&mut wanted);
        if wanted == before {
            return;
        }
        self.change(|cfg| {
            let mut plugin: T = cfg.plugin(id);
            edit(&mut plugin);
            cfg.set_plugin(id, &plugin);
        });
    }

    /// [`Self::edit_plugin`] for the downloader.
    fn edit_downloader(&mut self, edit: impl Fn(&mut DownloaderConfig)) {
        self.edit_plugin(DOWNLOADER, edit);
    }

    fn advanced(&mut self, ui: &mut egui::Ui) {
        for action in ADVANCED {
            self.check(ui, action);
        }
        ui.separator();
        let edited = text_setting(
            ui,
            "Proxy server (e.g. socks5://127.0.0.1:1080; empty: none)",
            &mut self.proxy,
        );
        if let Some(proxy) = edited
            && proxy != self.cfg.options.proxy
        {
            self.change(|cfg| cfg.options.proxy = proxy);
        }
        ui.separator();
        ui.label("Other details (Discord, the equalizer's filters, ...) are in config.json.");
        if ui.button(MenuAction::EditConfig.label()).clicked() {
            self.host.open_config_file();
        }
    }
}

/// A labelled one-line text box. Returns its trimmed text when the user
/// leaves it (Enter, Tab or a click elsewhere), so a setting is saved once
/// rather than on every key.
fn text_setting(ui: &mut egui::Ui, label: &str, text: &mut String) -> Option<String> {
    text_field(ui, label, text, false)
}

/// [`text_setting`], with the text shown as dots when `hidden` (a token).
fn text_field(ui: &mut egui::Ui, label: &str, text: &mut String, hidden: bool) -> Option<String> {
    let label = ui.label(label);
    let edit = ui
        .add(egui::TextEdit::singleline(text).password(hidden))
        .labelled_by(label.id);
    edit.lost_focus().then(|| text.trim().to_owned())
}

impl<H: SettingsHost> eframe::App for SettingsApp<H> {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

/// Ctrl+scroll changes the zoom. (Ctrl+= / Ctrl+- / Ctrl+0 are built into
/// eframe.) egui reports Ctrl+scroll as a zoom factor for this frame.
fn zoom_with_ctrl_scroll(ctx: &egui::Context) {
    let delta = ctx.input(|i| i.zoom_delta());
    if delta != 1.0 {
        ctx.set_zoom_factor((ctx.zoom_factor() * delta).clamp(MIN_ZOOM, MAX_ZOOM));
    }
}

/// egui colours for a theme: egui's own dark and light, and for the tinted
/// dark themes the same blend the page gets ([`ColorTheme::tint`]).
pub fn visuals(theme: ColorTheme) -> egui::Visuals {
    if theme == ColorTheme::Light {
        return egui::Visuals::light();
    }
    let mut v = egui::Visuals::dark();
    if let Some((key, share)) = theme.tint() {
        let mix = |c: Color32| blend(c, key, share);
        v.panel_fill = mix(v.panel_fill);
        v.window_fill = mix(v.window_fill);
        v.extreme_bg_color = mix(v.extreme_bg_color);
        v.faint_bg_color = mix(v.faint_bg_color);
        let w = &mut v.widgets;
        for state in [
            &mut w.noninteractive,
            &mut w.inactive,
            &mut w.hovered,
            &mut w.active,
            &mut w.open,
        ] {
            state.bg_fill = mix(state.bg_fill);
            state.weak_bg_fill = mix(state.weak_bg_fill);
        }
    }
    v
}

/// `color` blended `share` percent towards `key` (like CSS `color-mix`).
fn blend(color: Color32, key: [u8; 3], share: u8) -> Color32 {
    let share = u16::from(share.min(100));
    let mix = |from: u8, to: u8| {
        let mixed = (u16::from(from) * (100 - share) + u16::from(to) * share) / 100;
        // A weighted average of two bytes always fits in a byte.
        u8::try_from(mixed).unwrap_or(u8::MAX)
    };
    let [r, g, b] = key;
    Color32::from_rgb(mix(color.r(), r), mix(color.g(), g), mix(color.b(), b))
}

/// Open the settings window and run it until it is closed. If one is open
/// already, bring that one to the front instead.
///
/// # Arguments
///
/// * `args` - This process's command line (sent to an open window).
///
/// # Errors
///
/// Returns eframe's error if the window cannot be created (no display, no
/// OpenGL).
pub fn run(args: &[String]) -> eframe::Result {
    let listener = match instance::acquire_settings(args) {
        Lock::Primary(listener) => listener,
        Lock::Secondary => return Ok(()),
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("TuneForge settings")
        .with_inner_size([620.0, 440.0])
        .with_min_inner_size([420.0, 300.0]);
    match eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(e) => eprintln!("[settings] cannot load the window icon: {e}"),
    }
    let options = eframe::NativeOptions {
        viewport,
        ..eframe::NativeOptions::default()
    };
    eframe::run_native(
        "TuneForge settings",
        options,
        Box::new(move |creation| {
            let app = SettingsApp::new(FileHost);
            let (focus, ctx) = (app.focus_flag(), creation.egui_ctx.clone());
            let listening = instance::listen(listener, move |_args| {
                focus.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            });
            if let Err(e) = listening {
                eprintln!("[settings] cannot listen for a second window: {e}");
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::Tab;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::cell::{Cell, RefCell};

    /// config.json in memory, with counters.
    #[derive(Default)]
    struct FakeHost {
        text: RefCell<Option<String>>,
        /// Bumped on every write, like a file's modified time.
        version: Cell<u64>,
        writes: Cell<u32>,
        restarts: Cell<u32>,
        app_running: bool,
    }

    impl FakeHost {
        fn with(text: &str) -> Self {
            Self {
                text: RefCell::new(Some(text.to_owned())),
                app_running: true,
                ..Self::default()
            }
        }

        /// What was saved last.
        fn saved(&self) -> Config {
            let text = self.text.borrow();
            Config::from_json(text.as_deref().expect("saved")).expect("valid JSON")
        }

        /// An edit made elsewhere.
        fn edit_elsewhere(&self, text: &str) {
            *self.text.borrow_mut() = Some(text.to_owned());
            self.version.set(self.version.get() + 1);
        }
    }

    impl SettingsHost for FakeHost {
        fn read(&self) -> io::Result<Option<String>> {
            Ok(self.text.borrow().clone())
        }

        fn write(&self, cfg: &Config) -> io::Result<()> {
            let json = serde_json::to_string(cfg).map_err(io::Error::other)?;
            self.edit_elsewhere(&json);
            self.writes.set(self.writes.get() + 1);
            Ok(())
        }

        fn modified(&self) -> Option<SystemTime> {
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(self.version.get()))
        }

        fn restart_app(&self) -> io::Result<()> {
            self.restarts.set(self.restarts.get() + 1);
            if self.app_running {
                Ok(())
            } else {
                Err(io::ErrorKind::ConnectionRefused.into())
            }
        }

        fn pick_file(&self, _title: &str, _filter: &str, extensions: &[&str]) -> Option<String> {
            Some(format!(
                "C:\\picked\\file.{}",
                extensions.first().unwrap_or(&"bin")
            ))
        }

        fn pick_folder(&self, _title: &str) -> Option<String> {
            Some("C:\\picked\\folder".into())
        }

        fn open_config_file(&self) {}
    }

    type App = SettingsApp<FakeHost>;

    fn harness(host: FakeHost) -> Harness<'static, App> {
        Harness::builder()
            .with_size([620.0, 600.0])
            .build_ui_state(|ui, app: &mut App| app.show(ui), SettingsApp::new(host))
    }

    #[test]
    fn a_switch_saves_at_once() {
        let mut h = harness(FakeHost::with("{}"));

        h.get_by_label("Always on top").click();
        h.run();

        let host = &h.state().host;
        assert_eq!(host.writes.get(), 1);
        assert!(host.saved().options.always_on_top);
        // Always on top applies at once: no restart offer.
        assert!(h.query_by_label("Restart TuneForge now").is_none());
    }

    #[test]
    fn a_change_that_needs_a_restart_offers_one() {
        let mut h = harness(FakeHost::with("{}"));
        h.get_by_label("Plugins").click();
        h.run();

        h.get_by_label("SponsorBlock").click();
        h.run();
        let sponsorblock = PLUGINS
            .iter()
            .find(|p| p.id == "sponsorblock")
            .expect("listed");
        assert!(settings::plugin_flag(&h.state().host.saved(), sponsorblock));
        h.get_by_label("Restart TuneForge now").click();
        h.run();

        assert_eq!(h.state().host.restarts.get(), 1);
        assert!(h.query_by_label("Restart TuneForge now").is_none());
    }

    #[test]
    fn restart_when_the_app_is_not_running_says_so() {
        let host = FakeHost {
            app_running: false,
            ..FakeHost::with("{}")
        };
        let mut h = harness(host);
        h.get_by_label("Advanced").click();
        h.run();
        h.get_by_label("Disable hardware acceleration").click();
        h.run();

        h.get_by_label("Restart TuneForge now").click();
        h.run();

        assert!(
            h.query_by_label("TuneForge is not running; the changes apply when it starts.")
                .is_some()
        );
    }

    #[test]
    fn station_tabs_can_be_hidden_after_a_restart() {
        let mut h = harness(FakeHost::with("{}"));
        h.get_by_label("Tabs").click();
        h.run();

        h.get_by_label("Show the Pandora tab").click();
        h.run();

        assert_eq!(h.state().host.saved().tabs.hidden, vec![Tab::Pandora]);
        assert!(h.query_by_label("Restart TuneForge now").is_some());
        assert!(h.query_by_label("Show the YouTube Music tab").is_none());
    }

    #[test]
    fn tabs_move_up_and_down_after_a_restart() {
        // Arrange
        let mut h = harness(FakeHost::with("{}"));
        h.get_by_label("Tabs").click();
        h.run();

        // Act: YouTube Music (the first row) one down, then the last tab up.
        h.get_all_by_label(MOVE_DOWN_LABEL)
            .next()
            .expect("a Down button")
            .click();
        h.run();
        h.get_all_by_label(MOVE_UP_LABEL)
            .last()
            .expect("an Up button")
            .click();
        h.run();

        // Assert
        let order = h.state().host.saved().tabs.ordered();
        assert_eq!(order[..2], [Tab::Pandora, Tab::YoutubeMusic]);
        assert_eq!(order[4..], [Tab::Spotify, Tab::AmazonMusic]);
        assert!(h.query_by_label("Restart TuneForge now").is_some());
    }

    #[test]
    fn playing_together_is_saved_without_a_restart() {
        let mut h = harness(FakeHost::with("{}"));
        h.get_by_label("Tabs").click();
        h.run();

        h.get_by_label(MenuAction::PlayTogether.label()).click();
        h.run();

        assert!(h.state().host.saved().tabs.play_together);
        assert!(h.query_by_label("Restart TuneForge now").is_none());
    }

    #[test]
    fn theme_radio_and_tray_mode() {
        let mut h = harness(FakeHost::with("{}"));
        h.get_by_label("Appearance").click();
        h.run();
        h.get_by_label("Dark blue").click();
        h.run();
        assert_eq!(
            h.state().host.saved().options.color_theme,
            ColorTheme::DarkBlue
        );
        // The window takes the theme's colours too.
        assert_eq!(
            h.ctx.global_style().visuals.panel_fill,
            visuals(ColorTheme::DarkBlue).panel_fill
        );

        h.get_by_label("Tray").click();
        h.run();
        h.get_by_label("Enabled + app hidden").click();
        h.run();
        let options = h.state().host.saved().options;
        assert!(options.tray && !options.app_visible);
    }

    #[test]
    fn text_fields_save_when_left() {
        let mut h = harness(FakeHost::with("{}"));
        h.get_by_label("Advanced").click();
        h.run();

        let proxy = h.get_by_label("Proxy server (e.g. socks5://127.0.0.1:1080; empty: none)");
        proxy.focus();
        proxy.type_text(" socks5://127.0.0.1:1080 ");
        h.run();
        assert_eq!(h.state().host.writes.get(), 0, "not saved while typing");
        h.key_press(egui::Key::Enter);
        h.run();

        assert_eq!(
            h.state().host.saved().options.proxy,
            "socks5://127.0.0.1:1080"
        );
        assert!(h.query_by_label("Restart TuneForge now").is_some());
    }

    #[test]
    fn css_files_can_be_added_and_removed() {
        let mut h = harness(FakeHost::with(
            r#"{"options":{"themes":["a.css","b.css"]}}"#,
        ));
        h.get_by_label("Appearance").click();
        h.run();

        h.get_all_by_label("Remove")
            .next()
            .expect("a remove button")
            .click();
        h.run();
        assert_eq!(h.state().host.saved().options.themes, ["b.css"]);

        h.get_by_label("Import CSS file...").click();
        h.run();
        assert_eq!(
            h.state().host.saved().options.themes,
            ["b.css", "C:\\picked\\file.css"]
        );
    }

    /// The downloader settings as saved.
    fn saved_downloader(h: &Harness<'static, App>) -> DownloaderConfig {
        h.state().host.saved().plugin(DOWNLOADER)
    }

    #[test]
    fn downloads_folder_and_program_are_saved_without_a_restart() {
        let mut h = harness(FakeHost::with("{}"));
        h.get_by_label("Downloads").click();
        h.run();
        assert!(h.query_by_label_contains("Turn on").is_some());

        let folder = h.get_by_label("Download folder (empty: your Downloads folder)");
        folder.focus();
        folder.type_text(" D:\\Music ");
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(saved_downloader(&h).download_folder, "D:\\Music");

        h.get_by_label("Choose program...").click();
        h.run();
        let expected = if cfg!(windows) { "exe" } else { "bin" };
        assert_eq!(
            saved_downloader(&h).yt_dlp_path,
            format!("C:\\picked\\file.{expected}")
        );
        h.get_by_label("Choose folder...").click();
        h.run();
        assert_eq!(saved_downloader(&h).download_folder, "C:\\picked\\folder");
        h.get_by_label(AudioFormat::Mp3.label()).click();
        h.run();
        assert_eq!(saved_downloader(&h).audio_format, AudioFormat::Mp3);
        assert!(!saved_downloader(&h).use_sign_in, "off by default");
        h.get_by_label(SIGN_IN_LABEL).click();
        h.run();
        assert!(saved_downloader(&h).use_sign_in);
        // All are read when a download starts: no restart needed.
        assert!(h.query_by_label("Restart TuneForge now").is_none());
        assert_eq!(h.state().host.writes.get(), 5);
    }

    #[test]
    fn plugin_options_follow_their_plugin() {
        let mut h = harness(FakeHost::with(
            r#"{"plugins":{"do-not-track":{"enabled":true}}}"#,
        ));
        h.get_by_label("Plugins").click();
        h.run();

        h.get_by_label("Ad blocker: use filter lists").click();
        h.run();
        assert!(
            settings::is_checked(MenuAction::AdblockBlocklists, &h.state().host.saved())
                .expect("a check item")
        );

        // The equalizer is off, so its option cannot be changed.
        h.get_by_label("Equalizer: bass booster").click();
        h.run();
        assert_eq!(h.state().host.writes.get(), 1);
    }

    /// A harness on the Plugins page with `plugin`'s details opened.
    fn plugin_details(config: &str, plugin: &str) -> Harness<'static, App> {
        // The lyrics placeholder "♪" is not in egui's font; the real window
        // draws it with a system font (eframe's `system_fonts`), the test
        // harness has none. Tall, so every option is on screen to click.
        let mut h = Harness::builder()
            .with_size([620.0, 1600.0])
            .allow_missing_glyphs()
            .build_ui_state(
                |ui, app: &mut App| app.show(ui),
                SettingsApp::new(FakeHost::with(config)),
            );
        h.get_by_label("Plugins").click();
        h.run();
        h.get_by_label(&format!("{plugin} settings")).click();
        h.run();
        h
    }

    /// Type `text` into the box labelled `label` and leave it.
    fn type_into(h: &mut Harness<'static, App>, label: &str, text: &str) {
        let field = h.get_by_label(label);
        field.focus();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run();
        h.get_by_label(label).type_text(text);
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
    }

    #[test]
    fn api_server_details() {
        let mut h = plugin_details(
            r#"{"plugins":{"api-server":{"enabled":true,"authorizedClients":["phone","tv"]}}}"#,
            "API server",
        );
        let saved = |h: &Harness<'static, App>| -> ApiServerConfig {
            h.state().host.saved().plugin(API_SERVER)
        };

        type_into(&mut h, "Port", "8080");
        assert_eq!(saved(&h).port, 8080);
        assert!(h.query_by_label("Restart TuneForge now").is_some());

        type_into(&mut h, "Port", "99999");
        assert_eq!(saved(&h).port, 8080, "an impossible port is not saved");
        assert!(h.query_by_label_contains("from 1 to 65535").is_some());
        assert_eq!(h.state().api_port, "8080");

        h.get_by_label_contains("need no approval").click();
        h.run();
        assert_eq!(saved(&h).auth_strategy, AuthStrategy::Disabled);

        h.get_all_by_label("Revoke")
            .next()
            .expect("a revoke button")
            .click();
        h.run();
        assert_eq!(saved(&h).authorized_clients, ["tv"]);
    }

    #[test]
    fn sponsorblock_categories_keep_unknown_ones() {
        let mut h = plugin_details(
            r#"{"plugins":{"sponsorblock":{"enabled":true,"categories":["sponsor","custom"]}}}"#,
            "SponsorBlock",
        );

        h.get_by_label("Sponsor").click();
        h.run();
        h.get_by_label("Filler tangent").click();
        h.run();

        let saved: SponsorBlockConfig = h.state().host.saved().plugin(SPONSORBLOCK);
        assert_eq!(saved.categories, ["custom", "filler"]);
    }

    #[test]
    fn synced_lyrics_options() {
        // Synced lyrics are on by default.
        let mut h = plugin_details("{}", "Synced lyrics");

        h.get_by_label("Show time codes before each line").click();
        h.run();
        h.get_by_label("Focus").click();
        h.run();
        type_into(&mut h, "Shown during instrumental parts", "...");

        let saved: SyncedLyricsConfig = h.state().host.saved().plugin(SYNCED_LYRICS);
        assert!(saved.show_time_codes);
        assert_eq!(saved.line_effect, "focus");
        assert_eq!(saved.default_text_string, Value::String("...".into()));
    }

    #[test]
    fn scrobbler_sign_out_and_token() {
        let mut h = plugin_details(
            r#"{"plugins":{"scrobbler":{"enabled":true,
                "scrobblers":{"lastfm":{"enabled":true,"sessionKey":"abc"}}}}}"#,
            "Scrobbler (Last.fm, ListenBrainz)",
        );
        let saved = |h: &Harness<'static, App>| -> ScrobblerConfig {
            h.state().host.saved().plugin(SCROBBLER)
        };

        h.get_by_label(LASTFM_SIGN_OUT).click();
        h.run();
        assert_eq!(saved(&h).scrobblers.lastfm.session_key, None);
        // The app ignores session changes, so the window offers the restart.
        assert!(h.query_by_label("Restart TuneForge now").is_some());
        assert!(h.query_by_label_contains("Not signed in").is_some());

        h.get_by_label("ListenBrainz").click();
        h.run();
        let token_label = "User token (LISTENBRAINZ_TOKEN in .env, if set, is used instead)";
        type_into(&mut h, token_label, " secret-token ");
        let listenbrainz = saved(&h).scrobblers.listenbrainz;
        assert!(listenbrainz.enabled);
        assert_eq!(listenbrainz.token.as_deref(), Some("secret-token"));
        assert!(
            h.query_by_label_contains("secret-token").is_none(),
            "the token is not shown"
        );

        h.get_by_label("Also scrobble podcasts and other videos")
            .click();
        h.run();
        assert!(!saved(&h).scrobble_other_media);
    }

    #[test]
    fn details_of_a_plugin_that_is_off_stay_closed() {
        let mut h = harness(FakeHost::with("{}"));
        h.get_by_label("Plugins").click();
        h.run();

        h.get_by_label("API server settings").click();
        h.run();

        assert!(h.query_by_label("Port").is_none());
    }

    #[test]
    fn edits_made_elsewhere_are_kept() {
        let mut h = harness(FakeHost::with("{}"));
        h.state()
            .host
            .edit_elsewhere(r#"{"options":{"resumeOnStart":false}}"#);
        h.run();
        assert!(!h.state().config().options.resume_on_start);

        h.get_by_label("Always on top").click();
        h.run();

        let saved = h.state().host.saved().options;
        assert!(saved.always_on_top && !saved.resume_on_start);
    }

    #[test]
    fn a_half_written_file_is_not_saved_over() {
        let mut h = harness(FakeHost::with(r#"{"options":{"alwaysOnTop":true}}"#));
        h.state().host.edit_elsewhere(r#"{"options":{"al"#);
        h.run();

        assert!(h.state().config().options.always_on_top);
        assert!(
            h.query_by_label_contains("config.json is not valid right now")
                .is_some()
        );
        assert_eq!(h.state().host.writes.get(), 0);
    }

    #[test]
    fn ctrl_scroll_zooms_within_limits() {
        let mut h = harness(FakeHost::with("{}"));
        h.input_mut().events.push(egui::Event::Zoom(1.5));
        h.run();
        assert!((h.ctx.zoom_factor() - 1.5).abs() < 1e-6);

        h.input_mut().events.push(egui::Event::Zoom(100.0));
        h.run();
        assert!((h.ctx.zoom_factor() - MAX_ZOOM).abs() < 1e-6);
    }

    #[test]
    fn blend_matches_css_color_mix() {
        let mixed = blend(Color32::from_rgb(0, 0, 0), [100, 200, 50], 30);
        assert_eq!(mixed, Color32::from_rgb(30, 60, 15));
        assert_eq!(
            visuals(ColorTheme::Dark).panel_fill,
            egui::Visuals::dark().panel_fill
        );
        assert_eq!(
            visuals(ColorTheme::Light).panel_fill,
            egui::Visuals::light().panel_fill
        );
        assert_ne!(
            visuals(ColorTheme::Gray).panel_fill,
            visuals(ColorTheme::DarkBlue).panel_fill
        );
    }
}
