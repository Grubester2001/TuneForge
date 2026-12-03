//! The settings window: `perry --settings`.
//!
//! NEW IN THIS PORT: the original has no settings window, only its menu.
//! This one shows the same settings as the menu bar (it uses the same
//! [`MenuAction`]s, labels and rules from [`crate::settings`]), plus the
//! ones the menu cannot hold: the proxy, a fixed window title and the
//! custom CSS files. Plugin details (API port, SponsorBlock categories,
//! ...) are still edited in config.json ("Edit config.json" under Advanced).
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

use crate::config::{AudioFormat, Config, DownloaderConfig};
use crate::instance::{self, Lock};
use crate::pickers;
use crate::settings::{self, MenuAction, PLUGINS, TrayMode};
use crate::themes::ColorTheme;
use eframe::egui::{self, Color32, ScrollArea, ViewportCommand};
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

/// The sign-in switch on the Downloads page.
const SIGN_IN_LABEL: &str = "Download with my YouTube Music sign-in";

/// The downloader plugin's key under `plugins` in config.json.
const DOWNLOADER: &str = "downloader";

/// Plugin sub-options, shown under their plugin (plugin id, option).
const PLUGIN_OPTIONS: [(&str, MenuAction); 3] = [
    ("do-not-track", MenuAction::AdblockBlocklists),
    ("equalizer", MenuAction::BassBooster),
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
    pub const ALL: [Section; 6] = [
        Section::General,
        Section::Appearance,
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
    /// A change was saved that only takes effect after a restart.
    restart_needed: bool,
    /// The last problem or note, shown at the bottom.
    status: Option<String>,
    /// The theme the window's colours were last set for.
    shown_theme: Option<ColorTheme>,
    /// Set from another thread when a second `perry --settings` starts:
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
                ui.label("Some changes take effect after perry restarts.");
                if ui.button("Restart perry now").clicked() {
                    self.restart_needed = false;
                    self.status = self.host.restart_app().err().map(|_| {
                        "perry is not running; the changes apply when it starts.".to_owned()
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
            if let Some((_, option)) = PLUGIN_OPTIONS.iter().find(|(id, _)| *id == plugin.id) {
                let on = settings::plugin_flag(&self.cfg, plugin);
                ui.indent(plugin.id, |ui| {
                    ui.add_enabled_ui(on, |ui| self.check(ui, *option));
                });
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
            "yt-dlp program (empty: perry fetches and updates its own copy)",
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
            "Leave the program empty unless you want a yt-dlp of your own: perry gets the \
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
             an MP4. The conversions use ffmpeg, which perry also fetches on the first \
             download (about 90 MB) and keeps up to date.",
        );
    }

    /// Change the downloader's settings with `edit` and save them, if that
    /// changes anything. `edit` runs on the settings as just re-read from
    /// config.json, so other edits made meanwhile are kept.
    fn edit_downloader(&mut self, edit: impl Fn(&mut DownloaderConfig)) {
        let mut wanted: DownloaderConfig = self.cfg.plugin(DOWNLOADER);
        let before = wanted.clone();
        edit(&mut wanted);
        if wanted == before {
            return;
        }
        self.change(|cfg| {
            let mut downloader: DownloaderConfig = cfg.plugin(DOWNLOADER);
            edit(&mut downloader);
            cfg.set_plugin(DOWNLOADER, &downloader);
        });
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
        ui.label("Plugin details (API port, SponsorBlock categories, ...) are in config.json.");
        if ui.button(MenuAction::EditConfig.label()).clicked() {
            self.host.open_config_file();
        }
    }
}

/// A labelled one-line text box. Returns its trimmed text when the user
/// leaves it (Enter, Tab or a click elsewhere), so a setting is saved once
/// rather than on every key.
fn text_setting(ui: &mut egui::Ui, label: &str, text: &mut String) -> Option<String> {
    let label = ui.label(label);
    let edit = ui.text_edit_singleline(text).labelled_by(label.id);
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
        .with_title("perry settings")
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
        "perry settings",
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
        assert!(h.query_by_label("Restart perry now").is_none());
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
        h.get_by_label("Restart perry now").click();
        h.run();

        assert_eq!(h.state().host.restarts.get(), 1);
        assert!(h.query_by_label("Restart perry now").is_none());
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

        h.get_by_label("Restart perry now").click();
        h.run();

        assert!(
            h.query_by_label("perry is not running; the changes apply when it starts.")
                .is_some()
        );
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
        assert!(h.query_by_label("Restart perry now").is_some());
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
        assert!(h.query_by_label("Restart perry now").is_none());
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
