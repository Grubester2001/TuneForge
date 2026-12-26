//! The window's menu bar (port of `src/menu.ts`).
//!
//! The bar holds only the tabs (**YouTube Music**, **Pandora**, **iHeartRadio**,
//! **Seeburg 1000**, **Amazon Music**, **Spotify**; see `tuneforge::tabs`) and
//! **Options**, so the sites are not crowded out. The original's other menus
//! are submenus of Options:
//! **Plugins** (a switch per plugin, plus the most-used sub-options), **View**,
//! **Navigation**, **Download** (greyed out on station tabs) and **About**,
//! next to Options' own items. Clicks arrive as `UserEvent::Menu` (shared
//! with the tray menu) and are turned into [`MenuAction`]s here; what they
//! change is decided by `tuneforge::settings`, and main.rs does the rest.
//!
//! Every check mark is refreshed from the config after each click
//! ([`AppMenu::refresh`]), so groups that act like radio buttons (tray
//! mode, colour theme) always show the real state.

use tao::window::Window;
use tray_icon::menu::{
    AboutMetadata, CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuId, MenuItem,
    PredefinedMenuItem, Submenu,
};
use tuneforge::config::{Config, DownloaderConfig};
use tuneforge::downloader::Quality;
use tuneforge::settings::{self, MenuAction, PLUGINS, TrayMode};
use tuneforge::tabs::Tab;
use tuneforge::themes::ColorTheme;

/// The label of the bar's one menu, which holds all the others.
const OPTIONS_LABEL: &str = "Options";

/// The menu bar and which item means what.
pub struct AppMenu {
    bar: Menu,
    /// Every clickable item's id and action.
    actions: Vec<(MenuId, MenuAction)>,
    /// Check items, to refresh their ticks.
    checks: Vec<(CheckMenuItem, MenuAction)>,
    /// Options > Visual tweaks > Theme > Custom CSS, rebuilt when files change.
    css_menu: Submenu,
    /// Ids of the current "remove this CSS file" items.
    css_actions: Vec<(MenuId, MenuAction)>,
    /// The Download menu, when the downloader plugin is on.
    download: Option<Submenu>,
}

/// Collects items while building, so ids map back to actions.
#[derive(Default)]
struct Builder {
    actions: Vec<(MenuId, MenuAction)>,
    checks: Vec<(CheckMenuItem, MenuAction)>,
}

impl Builder {
    fn item(&mut self, action: MenuAction) -> MenuItem {
        let item = MenuItem::new(action.label(), true, None);
        self.actions.push((item.id().clone(), action));
        item
    }

    fn check(&mut self, action: MenuAction, cfg: &Config) -> CheckMenuItem {
        let checked = settings::is_checked(action, cfg).unwrap_or(false);
        let item = CheckMenuItem::new(action.label(), true, checked, None);
        self.actions.push((item.id().clone(), action));
        self.checks.push((item.clone(), action));
        item
    }
}

/// A submenu from items; a failed append only loses that item.
fn submenu(label: &str, items: &[&dyn IsMenuItem]) -> Submenu {
    let menu = Submenu::new(label, true);
    for item in items {
        if let Err(e) = menu.append(*item) {
            eprintln!("[menu] cannot add an item to {label}: {e}");
        }
    }
    menu
}

fn separator() -> PredefinedMenuItem {
    PredefinedMenuItem::separator()
}

impl AppMenu {
    /// Build the menu bar for the current settings.
    pub fn build(cfg: &Config) -> Self {
        let mut b = Builder::default();

        // ---- Plugins ---------------------------------------------------------
        let plugin_checks: Vec<CheckMenuItem> = (0..PLUGINS.len())
            .map(|i| b.check(MenuAction::Plugin(i), cfg))
            .collect();
        let blocklists = b.check(MenuAction::AdblockBlocklists, cfg);
        let bass = b.check(MenuAction::BassBooster, cfg);
        let wave = b.check(MenuAction::VisualizerWave, cfg);
        let notify_on_resume = b.check(MenuAction::NotifyOnResume, cfg);
        let silences_at_start = b.check(MenuAction::SkipSilencesAtStartOnly, cfg);
        let mut plugin_items: Vec<&dyn IsMenuItem> =
            plugin_checks.iter().map(|c| c as &dyn IsMenuItem).collect();
        let sep1 = separator();
        plugin_items.extend([
            &sep1 as &dyn IsMenuItem,
            &blocklists,
            &bass,
            &wave,
            &notify_on_resume,
            &silences_at_start,
        ]);
        let plugins = submenu("Plugins", &plugin_items);

        // ---- Options -----------------------------------------------------------
        let open_settings = b.item(MenuAction::OpenSettings);
        let auto_update = b.check(MenuAction::AutoUpdates, cfg);
        let resume = b.check(MenuAction::ResumeOnStart, cfg);
        let theme_items: Vec<CheckMenuItem> = ColorTheme::ALL
            .iter()
            .map(|t| b.check(MenuAction::ColorTheme(*t), cfg))
            .collect();
        let css_menu = Submenu::new("Custom CSS", true);
        let import = b.item(MenuAction::ImportCss);
        let mut theme_menu_items: Vec<&dyn IsMenuItem> =
            theme_items.iter().map(|c| c as &dyn IsMenuItem).collect();
        let sep2 = separator();
        theme_menu_items.extend([&sep2 as &dyn IsMenuItem, &css_menu, &import]);
        let theme = submenu("Theme", &theme_menu_items);
        let visual = submenu("Visual tweaks", &[&theme]);
        let on_top = b.check(MenuAction::AlwaysOnTop, cfg);
        let login = b.check(MenuAction::StartAtLogin, cfg);
        let links = b.check(MenuAction::RegisterProtocol, cfg);
        let system_controls = b.check(MenuAction::SystemMediaControls, cfg);
        let tray_off = b.check(MenuAction::Tray(TrayMode::Disabled), cfg);
        let tray_show = b.check(MenuAction::Tray(TrayMode::ShowApp), cfg);
        let tray_hide = b.check(MenuAction::Tray(TrayMode::HideApp), cfg);
        let tray_click = b.check(MenuAction::TrayClickPlayPause, cfg);
        let sep3 = separator();
        let tray = submenu(
            "Tray",
            &[&tray_off, &tray_show, &tray_hide, &sep3, &tray_click],
        );
        let user_agent = b.check(MenuAction::OverrideUserAgent, cfg);
        let no_gpu = b.check(MenuAction::DisableHardwareAcceleration, cfg);
        let auto_restart = b.check(MenuAction::RestartOnConfigChanges, cfg);
        let edit = b.item(MenuAction::EditConfig);
        let sep4 = separator();
        let advanced = submenu(
            "Advanced options",
            &[&user_agent, &no_gpu, &auto_restart, &sep4, &edit],
        );
        // ---- View --------------------------------------------------------------
        let reload = b.item(MenuAction::Reload);
        let zoom_in = b.item(MenuAction::ZoomIn);
        let zoom_out = b.item(MenuAction::ZoomOut);
        let zoom_reset = b.item(MenuAction::ZoomReset);
        let fullscreen = b.item(MenuAction::ToggleFullscreen);
        let mini_player = b.item(MenuAction::MiniPlayer);
        let (sep6, sep7) = (separator(), separator());
        let view = submenu(
            "View",
            &[
                &reload,
                &sep6,
                &zoom_in,
                &zoom_out,
                &zoom_reset,
                &sep7,
                &fullscreen,
                &mini_player,
            ],
        );

        // ---- Navigation --------------------------------------------------------
        let back = b.item(MenuAction::GoBack);
        let forward = b.item(MenuAction::GoForward);
        let copy = b.item(MenuAction::CopyUrl);
        let restart = b.item(MenuAction::Restart);
        let quit = b.item(MenuAction::Quit);
        let (sep8, sep9) = (separator(), separator());
        let navigation = submenu(
            "Navigation",
            &[&back, &forward, &copy, &sep8, &restart, &sep9, &quit],
        );

        // ---- About -------------------------------------------------------------
        let about_item = PredefinedMenuItem::about(
            Some("About TuneForge"),
            Some(AboutMetadata {
                name: Some("TuneForge".into()),
                version: Some(env!("CARGO_PKG_VERSION").into()),
                comments: Some(
                    "Your music services in one window. It began as a Rust port of \
                     pear-desktop, the YouTube Music desktop app."
                        .into(),
                ),
                ..AboutMetadata::default()
            }),
        );
        let log = b.item(MenuAction::OpenLogFolder);
        let about = submenu("About", &[&about_item, &separator(), &log]);

        // ---- Download (only with the downloader plugin) -------------------------
        let download = cfg
            .plugin::<DownloaderConfig>("downloader")
            .enabled
            .then(|| {
                let audio = b.item(MenuAction::Download(Quality::Audio));
                let video = b.item(MenuAction::Download(Quality::Video));
                let album_audio = b.item(MenuAction::DownloadPlaylist(Quality::Audio));
                let album_video = b.item(MenuAction::DownloadPlaylist(Quality::Video));
                let cancel = b.item(MenuAction::CancelDownloads);
                let folder = b.item(MenuAction::OpenDownloadFolder);
                submenu(
                    "Download",
                    &[
                        &audio,
                        &video,
                        &separator(),
                        &album_audio,
                        &album_video,
                        &separator(),
                        &cancel,
                        &separator(),
                        &folder,
                    ],
                )
            });

        // ---- Options: its own items, with the other menus as submenus ----------
        let (sep_settings, sep_menus, sep_advanced, sep_about) =
            (separator(), separator(), separator(), separator());
        let mut option_items: Vec<&dyn IsMenuItem> =
            vec![&open_settings, &sep_settings, &plugins, &view, &navigation];
        // `Option::iter` yields the Download menu once when it exists, nothing
        // otherwise; `map` turns each `&Submenu` into a `&dyn IsMenuItem`.
        option_items.extend(download.iter().map(|menu| menu as &dyn IsMenuItem));
        option_items.extend([
            &sep_menus as &dyn IsMenuItem,
            &auto_update,
            &resume,
            &visual,
            &on_top,
            &login,
            &links,
            &system_controls,
            &tray,
            &sep_advanced,
            &advanced,
            &sep_about,
            &about,
        ]);
        let options = submenu(OPTIONS_LABEL, &option_items);

        // ---- Tabs (first, as in StreamForge; none if every station is hidden) --
        let tabs: Vec<MenuItem> = if Tab::STATIONS.iter().any(|t| cfg.tabs.is_visible(*t)) {
            cfg.tabs
                .ordered()
                .into_iter()
                .filter(|tab| cfg.tabs.is_visible(*tab))
                .map(|tab| b.item(MenuAction::OpenTab(tab)))
                .collect()
        } else {
            Vec::new()
        };

        let bar = Menu::new();
        let tops = tabs
            .iter()
            .map(|tab| tab as &dyn IsMenuItem)
            .chain([&options as &dyn IsMenuItem]);
        for top in tops {
            if let Err(e) = bar.append(top) {
                eprintln!("[menu] cannot add a menu: {e}");
            }
        }

        let mut menu = Self {
            bar,
            actions: b.actions,
            checks: b.checks,
            css_menu,
            css_actions: Vec::new(),
            download,
        };
        menu.set_css_files(&cfg.options.themes);
        menu
    }

    /// Show the menu bar on `window`, dark or light.
    pub fn attach(&self, window: &Window, dark: bool) {
        #[cfg(windows)]
        {
            use tao::platform::windows::WindowExtWindows;
            use tray_icon::menu::MenuTheme;
            let theme = if dark {
                MenuTheme::Dark
            } else {
                MenuTheme::Light
            };
            // SAFETY: `hwnd` is the live top-level window tao created on this
            // thread; the menu is only used from this (the UI) thread.
            if let Err(e) = unsafe { self.bar.init_for_hwnd_with_theme(window.hwnd(), theme) } {
                eprintln!("[menu] cannot show the menu bar: {e}");
            }
        }
        // Linux: a GTK menu bar at the top of the window's container. GTK
        // follows the desktop's theme, so `dark` is not needed.
        #[cfg(not(windows))]
        {
            use tao::platform::unix::WindowExtUnix;
            let _ = dark;
            let added = window.default_vbox().map(|container| {
                self.bar
                    .init_for_gtk_window(window.gtk_window(), Some(container))
            });
            if let Some(Err(e)) = added {
                eprintln!("[menu] cannot show the menu bar: {e}");
            }
        }
    }

    /// Switch the menu bar between dark and light.
    pub fn set_dark(&self, window: &Window, dark: bool) {
        #[cfg(windows)]
        {
            use tao::platform::windows::WindowExtWindows;
            use tray_icon::menu::MenuTheme;
            let theme = if dark {
                MenuTheme::Dark
            } else {
                MenuTheme::Light
            };
            // SAFETY: as in `attach`.
            if let Err(e) = unsafe { self.bar.set_theme_for_hwnd(window.hwnd(), theme) } {
                eprintln!("[menu] cannot change the menu theme: {e}");
            }
        }
        #[cfg(not(windows))]
        let _ = (window, dark);
    }

    /// The action of a clicked item, if it is one of this menu's.
    pub fn action_for(&self, event: &MenuEvent) -> Option<MenuAction> {
        self.actions
            .iter()
            .chain(&self.css_actions)
            .find(|(id, _)| *id == event.id)
            .map(|(_, action)| *action)
    }

    /// Grey out the Download menu while a station tab is shown: its items
    /// act on YouTube Music's song, which is not the one on screen then.
    /// Settings stay enabled on every tab, since they apply to YouTube Music.
    ///
    /// # Arguments
    ///
    /// * `tab` - The tab now shown.
    pub fn set_tab(&self, tab: Tab) {
        if let Some(download) = &self.download {
            download.set_enabled(!tab.is_station());
        }
    }

    /// Re-read every tick from the config.
    pub fn refresh(&self, cfg: &Config) {
        for (item, action) in &self.checks {
            item.set_checked(settings::is_checked(*action, cfg).unwrap_or(false));
        }
    }

    /// Rebuild the "Custom CSS" list: one item per file; clicking removes it.
    pub fn set_css_files(&mut self, files: &[String]) {
        // This submenu only ever holds plain items.
        for item in self.css_menu.items() {
            if let Some(item) = item.as_menuitem() {
                let _ = self.css_menu.remove(item);
            }
        }
        self.css_actions.clear();
        if files.is_empty() {
            let none = MenuItem::new("(none)", false, None);
            let _ = self.css_menu.append(&none);
            return;
        }
        for (i, file) in files.iter().enumerate() {
            let item = MenuItem::new(format!("Remove {file}"), true, None);
            self.css_actions
                .push((item.id().clone(), MenuAction::RemoveCss(i)));
            let _ = self.css_menu.append(&item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The labels of the bar's entries, in order.
    fn top_labels(menu: &AppMenu) -> Vec<String> {
        menu.bar
            .items()
            .iter()
            .map(|item| match (item.as_menuitem(), item.as_submenu()) {
                (Some(tab), _) => tab.text(),
                (_, Some(submenu)) => submenu.text(),
                (None, None) => String::new(),
            })
            .collect()
    }

    /// The labels of the submenus inside Options, in order.
    fn options_submenus(menu: &AppMenu) -> Vec<String> {
        let items = menu.bar.items();
        let options = items
            .iter()
            .find_map(|item| item.as_submenu().filter(|m| m.text() == OPTIONS_LABEL))
            .expect("an Options menu");
        options
            .items()
            .iter()
            .filter_map(|item| item.as_submenu().map(Submenu::text))
            .collect()
    }

    #[test]
    fn the_bar_holds_only_the_tabs_and_options() {
        // Arrange
        let mut cfg = Config::default();
        cfg.plugins
            .insert("downloader".into(), serde_json::json!({ "enabled": true }));

        // Act
        let menu = AppMenu::build(&cfg);

        // Assert
        let tabs = Tab::ALL.map(|tab| MenuAction::OpenTab(tab).label().to_owned());
        let mut expected = tabs.to_vec();
        expected.push(OPTIONS_LABEL.to_owned());
        assert_eq!(top_labels(&menu), expected);
        assert_eq!(
            options_submenus(&menu),
            [
                "Plugins",
                "View",
                "Navigation",
                "Download",
                "Visual tweaks",
                "Tray",
                "Advanced options",
                "About"
            ]
        );
    }

    #[test]
    fn the_tabs_follow_the_chosen_order_without_the_hidden_ones() {
        // Arrange
        let mut cfg = Config::default();
        cfg.tabs.order = vec![Tab::Spotify, Tab::Seeburg];
        cfg.tabs.hidden = vec![Tab::Seeburg, Tab::Pandora];

        // Act
        let menu = AppMenu::build(&cfg);

        // Assert
        assert_eq!(
            top_labels(&menu),
            [
                "Spotify",
                "YouTube Music",
                "iHeartRadio",
                "Amazon Music",
                "Jellyfin",
                OPTIONS_LABEL
            ]
        );
    }

    #[test]
    fn without_the_downloader_or_stations_options_is_the_whole_bar() {
        // Arrange: every station tab hidden, the downloader off (the default).
        let mut cfg = Config::default();
        cfg.tabs.hidden = Tab::STATIONS.to_vec();

        // Act
        let menu = AppMenu::build(&cfg);

        // Assert
        assert_eq!(top_labels(&menu), [OPTIONS_LABEL]);
        assert!(!options_submenus(&menu).contains(&"Download".to_owned()));
    }
}
