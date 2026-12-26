//! TuneForge's executable: the event loop that ties the window, the web view
//! and the [`TuneForge`] library modules together.
//!
//! Everything runs on **one main thread** driven by the `tao` event loop
//! below. Other threads (HTTP API, single-instance listener, lyrics search)
//! and OS callbacks (tray, menu, hotkeys, web-view IPC) never touch the
//! window directly. They post a [`UserEvent`] to the loop, which hands it to
//! [`App::on_user_event`].

// In release builds, do not open a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api_backend;
mod dialogs;
mod menu;
mod webview;

use anyhow::Context;
use global_hotkey::GlobalHotKeyEvent;
use secrecy::SecretString;
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Fullscreen, ProgressBarState, ProgressState, Window};
use tokio::sync::oneshot;
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use tuneforge::api_server::{
    self, ApiEvent, CoverImage, PageRequest, PageRequests, SharedNowPlaying,
};
use tuneforge::blocklist::{self, HttpFetcher, LoadOptions};
use tuneforge::config::{
    self, AdblockConfig, ApiServerConfig, Config, DiscordConfig, DownloaderConfig,
    NotificationUrgency, NotificationsConfig, PreciseVolumeConfig, ScrobblerConfig,
    ShortcutsConfig, SponsorBlockConfig, SyncedLyricsConfig, TaskbarMediaControlConfig,
};
use tuneforge::cookies;
use tuneforge::covers::{self, Cover, CoverCache, CoverError};
use tuneforge::discord::Presence;
use tuneforge::download_queue::{self, Added, DownloadQueue, Request, Target};
use tuneforge::downloader::{self, Canceller, DownloadError, Quality};
use tuneforge::http::HttpFetch;
use tuneforge::jellyfin;
use tuneforge::lyrics::{self, HttpLrcLib, LyricsError};
use tuneforge::media_keys::{self, GlobalKeys};
use tuneforge::media_session::{self, MediaAction, MediaSession};
use tuneforge::mini_player::{self, MiniCommand, MiniPlayerConfig};
use tuneforge::notifications::{self, Announcer, Notice};
use tuneforge::player::PlayerCommand;
use tuneforge::scrobbler::{self, Scrobbler};
use tuneforge::session::{self, BridgeOutcome, LyricsCache};
use tuneforge::settings::{self, Effect, MenuAction};
use tuneforge::song_info::SongInfo;
use tuneforge::sponsorblock::{self, HttpSegments, Segment, SponsorBlockError};
use tuneforge::tabs::{self, StationMessage, Tab};
use tuneforge::taskbar::{TaskbarButtons, TaskbarEvent};
use tuneforge::themes;
use tuneforge::tray::{Tray, TrayAction};
use tuneforge::updates::{self, GitHubReleases};
use tuneforge::window::{self, GeometrySaver};
use tuneforge::youtube_lyrics::{self, HttpYouTube};
use tuneforge::{instance, logfile, offline, protocol, settings_window, system};
use webview::CookieResult;
use wry::{WebContext, WebView};

/// Command-line flag the app passes to itself when restarting (see [`restart`]).
const RESTARTED_FLAG: &str = "--restarted";

/// Everything that can wake up the main event loop besides window events.
#[derive(Debug)]
pub enum UserEvent {
    /// Run a player command (from the HTTP API thread).
    Player(PlayerCommand),
    /// Raw JSON message from bridge.js (via `window.ipc.postMessage`).
    Bridge(String),
    /// Raw JSON message from stations.js, the station tabs' page script.
    StationBridge(String),
    /// Load this page in the stations view (a station's pop-up window).
    StationLoadUrl(String),
    /// A message from the Jellyfin player page (`tuneforge::jellyfin`):
    /// about the sign-in, or what plays, as from a station.
    JellyfinPage(String),
    /// Tray icon clicked.
    TrayIcon(TrayIconEvent),
    /// Tray menu item chosen.
    Menu(MenuEvent),
    /// The mini player's page asked for something (see `tuneforge::mini_player`).
    MiniPlayer(MiniCommand),
    /// A global media key was pressed.
    HotKey(GlobalHotKeyEvent),
    /// Another copy of the app was launched with these arguments.
    SecondInstance(Vec<String>),
    /// Navigate the web view somewhere (used for the Premium redirect).
    LoadUrl(String),
    /// The page title changed.
    TitleChanged(String),
    /// A background lyrics search finished (see [`App::start_lyrics_search`]).
    LyricsReady {
        /// The video the search was for.
        video_id: String,
        /// What the search found.
        result: Result<Option<lyrics::Lyrics>, LyricsError>,
    },
    /// The API server needs the page to answer something (queue, search).
    PageRequest {
        /// What to ask.
        request: PageRequest,
        /// Where the answer goes.
        reply: oneshot::Sender<Value>,
    },
    /// The user approved an API client: save it in `authorizedClients`.
    ApiClientAuthorized(String),
    /// The main page failed to load; show the offline page.
    LoadFailed {
        /// WebView2's error status (0 on Linux).
        status: i32,
        /// The address that failed, when the browser says it (Linux; on
        /// Windows the web view still knows it).
        url: Option<String>,
    },
    /// The page's process crashed or hung.
    PageFailed(webview::PageFailure),
    /// The update's installer is downloaded and checked: run it and quit.
    InstallUpdate(std::path::PathBuf),
    /// "Disable updates" was chosen in the update dialog.
    DisableAutoUpdates,
    /// The ad blocker's filter engine finished loading, with the WebKit
    /// rules on Linux.
    BlocklistReady(Option<blocklist::ContentRules>),
    /// config.json changed on disk (maybe edited by hand).
    ConfigFileChanged,
    /// A button in the OS media controls (see `media_session`).
    MediaControl(souvlaki::MediaControlEvent),
    /// Last.fm approved the app (`Some(session key)`) or rejected the saved
    /// session (`None`): update config.json.
    LastFmSession(Option<String>),
    /// A SponsorBlock lookup finished (see [`App::start_sponsorblock_fetch`]).
    SegmentsReady {
        /// The video the lookup was for.
        video_id: String,
        /// The segments to skip.
        result: Result<Vec<Segment>, SponsorBlockError>,
    },
    /// A download is first fetching or updating TuneForge's copy of a tool
    /// (yt-dlp or ffmpeg).
    FetchingTool(&'static str),
    /// The page's cookies for a download that uses the sign-in (see
    /// [`App::start_download`]).
    CookiesReady {
        /// The download waiting for them.
        request: Request,
        /// The cookies, or why they could not be read.
        cookies: CookieResult,
    },
    /// A download moved on (percent done; see [`App::start_download`]).
    DownloadProgress {
        /// How far the file being downloaded is, 0 to 100.
        percent: f32,
        /// For an album or playlist: which song of how many.
        item: Option<(u32, u32)>,
    },
    /// The download finished: the saved file, or why it failed.
    DownloadFinished(Result<downloader::Saved, DownloadError>),
    /// A song's cover was read from the cache or downloaded (see
    /// [`App::start_cover_fetch`]).
    CoverReady {
        /// The video it is the cover of.
        video_id: String,
        /// The cover.
        result: Result<Cover, CoverError>,
    },
    /// The taskbar's thumbnail buttons (see [`start_taskbar_buttons`]).
    Taskbar(TaskbarEvent),
}

/// Command-line switch that prints the version and exits.
const VERSION_FLAG: &str = "--version";

fn main() {
    // `{e:#}` prints the error with its whole `.context()` chain on one line.
    if let Err(e) = run() {
        eprintln!("[TuneForge] {e:#}");
        // Release builds have no console: say it in a dialog too.
        dialogs::startup_failed(&format!("{e:#}"));
        std::process::exit(1);
    }
}

/// Start everything, then hand control to the event loop (which never
/// returns; it exits the process when the app quits).
///
/// # Errors
///
/// Fails if the window or the web view cannot be created.
fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    // `tuneforge --version`: print it and stop, before anything else starts
    // (for packaging tools, and CI's start-up time measurement).
    if args.iter().skip(1).any(|a| a == VERSION_FLAG) {
        println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let settings_window = args.iter().any(|a| a == settings_window::SETTINGS_FLAG);

    // Release builds have no console: their messages go to a log file (the
    // settings window, a separate process, to its own).
    if !cfg!(debug_assertions) {
        let name = if settings_window {
            "settings.log"
        } else {
            "tuneforge.log"
        };
        if let Ok(path) = logfile::start(name) {
            eprintln!(
                "[TuneForge] {} {} starting; log: {}",
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
                path.display()
            );
        }
    }

    // Cookie files of a download that was cut short by a crash or a forced
    // close (see `tuneforge::cookies`) hold the sign-in: remove them.
    remove_cookie_leftovers();

    // `tuneforge --settings` is the settings window, a process of its own.
    if settings_window {
        // eframe's error is not `Send + Sync`, so it is turned into text.
        return settings_window::run(&args)
            .map_err(|e| anyhow::anyhow!("{e}"))
            .context("cannot open the settings window");
    }

    // ---- 1. Single instance -------------------------------------------------
    // If another copy is running, it receives our args and we exit right away.
    let restarted = args.iter().any(|a| a == RESTARTED_FLAG);
    let instance_listener = match instance::acquire(&args, restarted) {
        instance::Lock::Primary(listener) => listener,
        instance::Lock::Secondary => return Ok(()),
    };

    // Before anything creates the new folders: carry over settings and the
    // login from the folders of earlier names ("perry", "ai_youtube_music"), once.
    config::migrate_legacy_dirs();
    // API keys for the scrobbler (see `scrobbler::load_env_files`).
    scrobbler::load_env_files();
    let mut cfg = Config::load();

    // ---- 2. Event loop + routing of OS callbacks into it ---------------------
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    forward_os_events(&proxy, instance_listener);
    let config_watcher = watch_config_file(&proxy);

    // ---- 3. Window + web view -------------------------------------------------
    let window = window::create(&event_loop, &cfg).context("cannot create the main window")?;

    // WebView2 keeps cookies (your Google login), cache, etc. in this folder.
    let data_dir = dirs::data_local_dir()
        .unwrap_or_else(|| ".".into())
        .join(config::APP_DIR_NAME)
        .join("webview");
    let mut web_context = WebContext::new(Some(data_dir.clone()));
    let webview = match webview::create_with_retry(&window, &cfg, &proxy, &mut web_context) {
        Ok(webview) => webview,
        // Leftover helpers of a killed TuneForge still hold the profile: offer
        // to close them (only TuneForge's own) and try once more.
        Err(e) if webview::is_profile_in_use(&e) => {
            if !dialogs::profile_in_use() {
                return Ok(());
            }
            let closed = tuneforge::profile_lock::close_stale_helpers(&data_dir);
            eprintln!("[webview] closed {closed} leftover WebView2 process(es)");
            webview::create_with_retry(&window, &cfg, &proxy, &mut web_context)
                .context("the web view profile is still in use")?
        }
        Err(e) => {
            return Err(e)
                .context("cannot create the web view. Is the WebView2 Runtime installed?");
        }
    };
    webview::restore_zoom(&webview, &cfg);

    // Menu bar and colour scheme (the window frame follows the scheme).
    let app_menu = menu::AppMenu::build(&cfg);
    let dark = cfg.options.color_theme.is_dark();
    app_menu.attach(&window, dark);
    window.set_theme(Some(if dark {
        tao::window::Theme::Dark
    } else {
        tao::window::Theme::Light
    }));
    let media_session = start_media_session(&cfg, &window, &proxy);
    // After the menu bar, so their clicks reach the buttons first.
    let taskbar = start_taskbar_buttons(&cfg, &window, &proxy);
    if let Err(e) = webview::watch_failures(&webview, &proxy) {
        eprintln!("[webview] cannot watch for load failures and crashes: {e}");
    }
    let blocklist = start_blocklist(&cfg, &webview, &proxy);

    // Original: `win.once("ready-to-show", () => appVisible && win.show())`.
    if cfg.options.app_visible {
        window.set_visible(true);
    }

    // ---- 4. Optional features ---------------------------------------------------
    let tray = if cfg.options.tray {
        Tray::new().map_err(|e| eprintln!("[tray] {e}")).ok()
    } else {
        None
    };

    let global_keys = register_global_keys(&cfg);

    // Shared with the HTTP API thread.
    let now_playing = SharedNowPlaying::default();
    start_api_server(&mut cfg, &now_playing, &proxy);
    apply_system_settings(&cfg);
    if cfg.options.auto_updates && !cfg!(debug_assertions) {
        spawn_update_check(proxy.clone());
    }

    // Covers are only shown by the tray and notifications, and served by the API.
    let notifications_on = cfg.plugin::<NotificationsConfig>("notifications").enabled;
    if notifications_on && let Err(e) = notifications::register_app_identity() {
        eprintln!("[notifications] {e}");
    }
    let covers =
        (tray.is_some() || notifications_on || cfg.plugin::<ApiServerConfig>("api-server").enabled)
            .then(CoverCache::default_dir)
            .flatten()
            .map(|dir| CoverCache::new(dir, covers::MAX_CACHED));

    // ---- 5. Main loop -----------------------------------------------------------
    let mut app = App {
        covers,
        downloads: DownloadQueue::default(),
        canceller: Canceller::default(),
        lyrics_cfg: cfg.plugin("synced-lyrics"),
        sponsorblock_cfg: cfg.plugin("sponsorblock"),
        discord: start_discord(&cfg),
        scrobbler: start_scrobbler(&cfg, &proxy),
        segments: None,
        window,
        webview,
        stations: None,
        mini: None,
        mini_toggle_requested: false,
        web_context,
        tab: Tab::YoutubeMusic,
        stations_have_controls: false,
        notices: Notices::default(),
        page_title: String::new(),
        cfg,
        tray,
        app_menu,
        media_session,
        taskbar,
        global_keys,
        now_playing,
        saver: GeometrySaver::default(),
        quitting: false,
        lyrics_cache: LyricsCache::default(),
        page_requests: PageRequests::default(),
        // So the first file event after start is recognised as "no change".
        last_saved: std::fs::read_to_string(Config::path()).unwrap_or_default(),
        _config_watcher: config_watcher,
        last_failure_prompt: None,
        blocklist,
        proxy,
    };
    // The tab shown when the app last closed (YouTube Music is already there).
    let start_tab = app.cfg.tabs.start_tab();
    if start_tab.is_station() {
        app.open_tab(start_tab);
    }
    // `move` hands `app` to the closure, which the loop calls once per event.
    event_loop.run(move |event, target, control_flow| app.on_event(event, target, control_flow))
}

/// In the ad blocker's "With blocklists" mode: hook request blocking into
/// the web view now (Windows; Linux adds WebKit rules once they are built),
/// and build the filter engine on a background thread (downloading the
/// lists takes a few seconds; the cache makes it instant).
/// Returns the engine slot, or `None` in the other modes.
fn start_blocklist(
    cfg: &Config,
    #[cfg_attr(not(windows), allow(unused_variables))] webview: &WebView,
    proxy: &EventLoopProxy<UserEvent>,
) -> Option<webview::SharedBlocklist> {
    let adblock: AdblockConfig = cfg.plugin("do-not-track");
    if !adblock.uses_blocklists() {
        return None;
    }
    let slot = webview::SharedBlocklist::default();
    // Linux blocks with WebKit rules once they are built (`on_blocklist_ready`).
    #[cfg(windows)]
    if let Err(e) = webview::block_requests(webview, slot.clone()) {
        eprintln!("[adblock] cannot hook request blocking: {e}");
        return None;
    }
    let opts = LoadOptions {
        index_url: blocklist::DEFAULT_LISTS_INDEX.to_owned(),
        additional: adblock.additional_block_lists,
        disable_defaults: adblock.disable_default_lists,
        // Same file name as the original's cache.
        cache_file: adblock.cache.then(|| {
            dirs::data_local_dir()
                .unwrap_or_else(|| ".".into())
                .join(config::APP_DIR_NAME)
                .join("tb-engine.bin")
        }),
        content_rules: cfg!(target_os = "linux"),
    };
    let (filled, proxy) = (slot.clone(), proxy.clone());
    let spawned = std::thread::Builder::new()
        .name("blocklist".into())
        .spawn(move || {
            let started = Instant::now();
            match blocklist::load(&HttpFetcher, &opts) {
                Ok(loaded) => {
                    eprintln!("[adblock] filter lists ready in {:.1?}", started.elapsed());
                    let _ = filled.set(loaded.blocklist);
                    let _ = proxy.send_event(UserEvent::BlocklistReady(loaded.content_rules));
                }
                Err(e) => eprintln!("[adblock] filter lists not loaded, nothing is blocked: {e}"),
            }
        });
    if let Err(e) = spawned {
        eprintln!("[adblock] could not start loading the filter lists: {e}");
    }
    Some(slot)
}

/// Register the system-wide keys: the media keys (`shortcuts.mediaKeys`) and
/// precise-volume's `globalShortcuts`.
///
/// Linux: the media keys are not grabbed. The desktop sends them to MPRIS
/// players, which TuneForge is with `options.systemMediaControls` (see
/// `media_session`); X11 cannot grab them anyway.
fn register_global_keys(cfg: &Config) -> Option<GlobalKeys> {
    let mut wanted = Vec::new();
    if cfg!(windows) && cfg.plugin::<ShortcutsConfig>("shortcuts").media_keys {
        wanted.extend(media_keys::media_key_bindings());
    }
    let precise_volume: PreciseVolumeConfig = cfg.plugin("precise-volume");
    if precise_volume.enabled {
        wanted.extend(media_keys::volume_bindings(
            &precise_volume.global_shortcuts,
        ));
    }
    if wanted.is_empty() {
        return None;
    }
    GlobalKeys::register(wanted)
        .map_err(|e| eprintln!("[global-keys] {e}"))
        .ok()
}

/// Register with the OS media controls (SMTC on Windows, MPRIS on Linux).
fn start_media_session(
    cfg: &Config,
    window: &Window,
    proxy: &EventLoopProxy<UserEvent>,
) -> Option<MediaSession> {
    if !cfg.options.system_media_controls {
        return None;
    }
    #[cfg(windows)]
    let hwnd = {
        use tao::platform::windows::WindowExtWindows;
        Some(window.hwnd() as *mut std::ffi::c_void)
    };
    #[cfg(not(windows))]
    let hwnd = {
        let _ = window;
        None
    };
    let proxy = proxy.clone();
    MediaSession::start(hwnd, move |event| {
        let _ = proxy.send_event(UserEvent::MediaControl(event));
    })
    .map_err(|e| eprintln!("[media-session] cannot register: {e:?}"))
    .ok()
}

/// Put previous, play/pause and next buttons in the taskbar's window
/// preview if the plugin is on (Windows only; `None` elsewhere). Their
/// clicks come back as [`UserEvent::Taskbar`].
fn start_taskbar_buttons(
    cfg: &Config,
    window: &Window,
    proxy: &EventLoopProxy<UserEvent>,
) -> Option<TaskbarButtons> {
    if !cfg
        .plugin::<TaskbarMediaControlConfig>("taskbar-mediacontrol")
        .enabled
    {
        return None;
    }
    let proxy = proxy.clone();
    TaskbarButtons::install(window, move |event| {
        let _ = proxy.send_event(UserEvent::Taskbar(event));
    })
}

/// Start Discord Rich Presence if the plugin is on. Its thread connects
/// (and reconnects) by itself, so a closed Discord is not an error.
fn start_discord(cfg: &Config) -> Option<Presence> {
    let discord: DiscordConfig = cfg.plugin("discord");
    if !discord.enabled {
        return None;
    }
    Presence::start(discord)
        .map_err(|e| eprintln!("[discord] could not start: {e}"))
        .ok()
}

/// Start scrobbling if the plugin is on and at least one service can be used.
fn start_scrobbler(cfg: &Config, proxy: &EventLoopProxy<UserEvent>) -> Option<Scrobbler> {
    let settings: ScrobblerConfig = cfg.plugin("scrobbler");
    if !settings.enabled {
        return None;
    }
    let lastfm = settings
        .scrobblers
        .lastfm
        .enabled
        .then(scrobbler::Credentials::from_env)
        .flatten();
    if settings.scrobblers.lastfm.enabled && lastfm.is_none() {
        eprintln!(
            "[scrobbler] Last.fm is enabled but LASTFM_API_KEY / LASTFM_SECRET are not set \
             (see .env.example); Last.fm is off"
        );
    }
    let listenbrainz = settings
        .scrobblers
        .listenbrainz
        .enabled
        .then(|| {
            scrobbler::listenbrainz_token_from_env().or_else(|| {
                let token = settings.scrobblers.listenbrainz.token.clone()?;
                Some(token.into())
            })
        })
        .flatten();
    if lastfm.is_none() && listenbrainz.is_none() {
        return None;
    }
    let lastfm_session = settings
        .scrobblers
        .lastfm
        .session_key
        .clone()
        .map(Into::into);
    let proxy = proxy.clone();
    let setup = scrobbler::Setup {
        cfg: settings,
        lastfm,
        lastfm_session,
        listenbrainz_token: listenbrainz,
        on_session: Box::new(move |session| {
            let _ = proxy.send_event(UserEvent::LastFmSession(session));
        }),
    };
    Scrobbler::start(setup)
        .map_err(|e| eprintln!("[scrobbler] could not start: {e}"))
        .ok()
}

/// Report changes to config.json as [`UserEvent::ConfigFileChanged`]. The
/// folder is watched rather than the file, because saving replaces the file
/// (write a temp file, then rename).
fn watch_config_file(proxy: &EventLoopProxy<UserEvent>) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    let path = Config::path();
    let (dir, name) = (
        path.parent()?.to_path_buf(),
        path.file_name()?.to_os_string(),
    );
    let proxy = proxy.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let ours = event.is_ok_and(|e| {
            e.paths
                .iter()
                .any(|p| p.file_name() == Some(name.as_os_str()))
        });
        if ours {
            let _ = proxy.send_event(UserEvent::ConfigFileChanged);
        }
    })
    .map_err(|e| eprintln!("[config] cannot watch config.json: {e}"))
    .ok()?;
    if let Err(e) = std::fs::create_dir_all(&dir)
        .map_err(notify::Error::io)
        .and_then(|()| watcher.watch(&dir, notify::RecursiveMode::NonRecursive))
    {
        eprintln!("[config] cannot watch {}: {e}", dir.display());
        return None;
    }
    Some(watcher)
}

/// Apply `options.startAtLogin` and `options.registerProtocol` to the OS, as
/// the original does on every start (so they follow a moved exe).
///
/// Skipped in debug builds: `cargo run` would otherwise point Windows at
/// `target\debug\tuneforge.exe`.
fn apply_system_settings(cfg: &Config) {
    if cfg!(debug_assertions) {
        eprintln!("[system] debug build: start-at-login and youtubemusic:// left unchanged");
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return eprintln!("[system] cannot find this program's path: {e}"),
    };
    let settings = [
        (
            "start at login",
            system::set_start_at_login(cfg.options.start_at_login, &exe),
        ),
        (
            "youtubemusic:// handler",
            system::set_protocol_handler(cfg.options.register_protocol, &exe),
        ),
    ];
    for (name, result) in settings {
        match result {
            Ok(system::Change::Unchanged) => {}
            Ok(change) => eprintln!("[system] {name}: {change:?}"),
            Err(e) => eprintln!("[system] {name}: {e}"),
        }
    }
}

/// Check for a newer release in the background, 2 s after start like the
/// original, and show the update dialog if there is one.
fn spawn_update_check(proxy: EventLoopProxy<UserEvent>) {
    let spawned = std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            let found = GitHubReleases::from_repository(env!("CARGO_PKG_REPOSITORY"))
                .and_then(|source| updates::check(&source));
            let release = match found {
                Ok(Some(release)) => release,
                Ok(None) => return eprintln!("[updates] up to date"),
                Err(e) => return eprintln!("[updates] {e}"),
            };
            let installed = std::env::current_exe().is_ok_and(|exe| updates::installed_copy(&exe));
            let installer = release.installer.clone().filter(|_| installed);
            let open_page = || {
                if let Err(e) = open::that_detached(&release.page_url) {
                    eprintln!("[updates] cannot open {}: {e}", release.page_url);
                }
            };
            match dialogs::update_available(&release, installer.is_some()) {
                dialogs::UpdateChoice::Download => open_page(),
                dialogs::UpdateChoice::Install => {
                    let Some(installer) = installer else { return };
                    let fetch = HttpFetch::with_timeout(tuneforge::tools::DOWNLOAD_TIMEOUT);
                    match updates::download_installer(&installer, &fetch, &std::env::temp_dir()) {
                        Ok(path) => {
                            let _ = proxy.send_event(UserEvent::InstallUpdate(path));
                        }
                        Err(e) => {
                            eprintln!("[updates] {e}; opening the release page instead");
                            open_page();
                        }
                    }
                }
                dialogs::UpdateChoice::Disable => {
                    let _ = proxy.send_event(UserEvent::DisableAutoUpdates);
                }
                dialogs::UpdateChoice::Later => {}
            }
        });
    if let Err(e) = spawned {
        eprintln!("[updates] could not start the update check: {e}");
    }
}

/// Start the API server if it is enabled. Creates (and saves) the token
/// secret on first use.
fn start_api_server(
    cfg: &mut Config,
    now_playing: &SharedNowPlaying,
    proxy: &EventLoopProxy<UserEvent>,
) {
    let mut api_cfg: ApiServerConfig = cfg.plugin("api-server");
    if !api_cfg.enabled {
        return;
    }
    match api_cfg.ensure_secret() {
        Ok(true) => {
            cfg.set_plugin("api-server", &api_cfg);
            if let Err(e) = cfg.save() {
                eprintln!("[config] failed to save the new API secret: {e}");
            }
        }
        Ok(false) => {}
        Err(e) => return eprintln!("[api-server] cannot create a token secret: {e}"),
    }
    let backend = Arc::new(api_backend::EventLoopBackend::new(proxy.clone()));
    if let Err(e) = api_server::start(&api_cfg, now_playing.clone(), backend) {
        eprintln!("[api-server] {e}");
    }
}

/// tray-icon, muda, global-hotkey and the single-instance listener report
/// from OS callbacks or other threads. Forward each one to the event loop
/// so all handling happens in one place.
fn forward_os_events(proxy: &EventLoopProxy<UserEvent>, listener: std::net::TcpListener) {
    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(UserEvent::TrayIcon(e));
    }));
    let p = proxy.clone();
    MenuEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(UserEvent::Menu(e));
    }));
    let p = proxy.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(UserEvent::HotKey(e));
    }));
    let p = proxy.clone();
    let listening = instance::listen(listener, move |args| {
        let _ = p.send_event(UserEvent::SecondInstance(args));
    });
    if let Err(e) = listening {
        eprintln!("[instance] cannot listen for other copies: {e}");
    }
}

/// The station tabs' web view (see `tuneforge::tabs`) and what it plays.
struct Stations {
    webview: WebView,
    /// The station loaded in it.
    tab: Tab,
    /// What it plays, as the page last reported.
    song: Option<SongInfo>,
    /// Whether `song` is a song with an artist (not the station's own
    /// name), so it may be scrobbled.
    is_track: bool,
    /// Its zoom (1.0 = 100 %), for Options > View > Zoom; not saved.
    zoom: f64,
}

/// The mini player's window and its web view (dropped first, as declared).
struct MiniPlayer {
    webview: WebView,
    window: Window,
}

/// The song notifications' state.
#[derive(Default)]
struct Notices {
    /// YouTube Music's songs.
    youtube: Announcer,
    /// The station tabs' songs.
    stations: Announcer,
    /// A notice whose cover is still downloading, by the cover's cache key.
    waiting: Option<(String, Notice)>,
}

/// Show `notice` on a background thread (talking to the system can block).
fn show_notice(notice: Notice, urgency: NotificationUrgency) {
    let spawned = std::thread::Builder::new()
        .name("notification".into())
        .spawn(move || {
            if let Err(e) = notifications::show(&notice, urgency) {
                eprintln!("[notifications] {e}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("[notifications] could not start: {e}");
    }
}

/// Everything the event loop works with.
struct App {
    window: Window,
    /// YouTube Music.
    webview: WebView,
    /// The station tabs, once one has been opened.
    stations: Option<Stations>,
    /// The mini player, while it is open.
    mini: Option<MiniPlayer>,
    /// *Options > View > Mini player* was chosen: open or close it once the event loop
    /// can create windows (see [`App::on_event`]).
    mini_toggle_requested: bool,
    /// WebView2's profile; must outlive the web views (fields are dropped
    /// in the order they are declared).
    web_context: WebContext,
    /// The tab shown in the window.
    tab: Tab,
    /// The tray, the media keys and the OS media controls follow the station
    /// tabs (set when a station starts playing, cleared when YouTube Music does).
    stations_have_controls: bool,
    /// Song notifications: who was announced, and a notice waiting for its cover.
    notices: Notices,
    /// YouTube Music's page title, shown again when its tab is.
    page_title: String,
    cfg: Config,
    tray: Option<Tray>,
    /// The window's menu bar.
    app_menu: menu::AppMenu,
    /// The OS media controls, when `options.systemMediaControls` is on.
    media_session: Option<MediaSession>,
    /// The taskbar preview's buttons, when the plugin is on (Windows).
    taskbar: Option<TaskbarButtons>,
    /// Media keys and volume shortcuts, while registered.
    global_keys: Option<GlobalKeys>,
    /// Shared with the API thread.
    now_playing: SharedNowPlaying,
    saver: GeometrySaver,
    /// Set when the user really wants to quit (tray "Quit"), so the close
    /// handler does not just hide the window.
    quitting: bool,
    lyrics_cfg: SyncedLyricsConfig,
    sponsorblock_cfg: SponsorBlockConfig,
    /// Discord Rich Presence, when the plugin is on.
    discord: Option<Presence>,
    /// Last.fm / ListenBrainz scrobbling, when the plugin is on.
    scrobbler: Option<Scrobbler>,
    /// The running download and the waiting ones.
    downloads: DownloadQueue,
    /// Stops the running download (a new one for each download).
    canceller: Canceller,
    /// Where song covers are kept; `None` when nothing shows them.
    covers: Option<CoverCache>,
    /// The current song's SponsorBlock segments, once looked up, so a page
    /// reload can get them again.
    segments: Option<(String, Vec<Segment>)>,
    lyrics_cache: LyricsCache,
    /// API requests waiting for the page to answer.
    page_requests: PageRequests,
    /// The text of the last config.json this app wrote or read, to tell
    /// its own saves from edits made by hand.
    last_saved: String,
    /// Watches config.json; dropping it stops watching.
    _config_watcher: Option<notify::RecommendedWatcher>,
    /// When the crash/hang dialog was last closed (see [`App::on_page_failed`]).
    last_failure_prompt: Option<Instant>,
    /// The ad blocker's filter engine ("With blocklists" mode only).
    blocklist: Option<webview::SharedBlocklist>,
    proxy: EventLoopProxy<UserEvent>,
}

impl App {
    /// Handle one event, then schedule the next wake-up. `target` creates
    /// windows (the mini player).
    fn on_event(
        &mut self,
        event: Event<'_, UserEvent>,
        target: &EventLoopWindowTarget<UserEvent>,
        control_flow: &mut ControlFlow,
    ) {
        match event {
            Event::WindowEvent {
                event, window_id, ..
            } if self
                .mini
                .as_ref()
                .is_some_and(|m| m.window.id() == window_id) =>
            {
                self.on_mini_window_event(&event);
            }
            Event::WindowEvent {
                event, window_id, ..
            } if window_id == self.window.id() => self.on_window_event(&event, control_flow),
            Event::UserEvent(user_event) => self.on_user_event(user_event, control_flow),
            Event::LoopDestroyed => self.save_now(),
            _ => {}
        }
        if std::mem::take(&mut self.mini_toggle_requested) {
            self.toggle_mini_player(target);
        }

        // Flush a pending (debounced) config save if its time has come, then
        // sleep until the next deadline, or until something happens.
        if self.saver.take_due() {
            self.save_now();
        }
        if *control_flow != ControlFlow::Exit {
            *control_flow = match self.saver.deadline() {
                Some(deadline) => ControlFlow::WaitUntil(deadline),
                None => ControlFlow::Wait,
            };
        }
    }

    fn on_window_event(&mut self, event: &WindowEvent<'_>, control_flow: &mut ControlFlow) {
        match event {
            WindowEvent::CloseRequested => {
                // Original: with a tray, closing only hides the window
                // (`win.on("close", e => { e.preventDefault(); win.hide(); })`).
                if self.tray.is_some() && !self.quitting {
                    self.window.set_visible(false);
                } else {
                    self.announce_stop();
                    self.save_now();
                    *control_flow = ControlFlow::Exit;
                }
            }
            WindowEvent::Moved(_) => self.saver.on_moved(&self.window),
            WindowEvent::Resized(_) => {
                if let Some(stations) = &self.stations {
                    webview::fill_window(&stations.webview, &self.window);
                }
                // `on_resized` records the new size; it is `true` when that
                // size should be saved right away.
                if self.saver.on_resized(&self.window, &mut self.cfg) {
                    self.save_now();
                }
            }
            _ => {}
        }
    }

    fn on_user_event(&mut self, event: UserEvent, control_flow: &mut ControlFlow) {
        match event {
            // The API serves YouTube Music, whichever tab plays.
            UserEvent::Player(cmd) => self.run_youtube_command(&cmd),
            UserEvent::Bridge(raw) => self.on_bridge(&raw),
            UserEvent::StationBridge(raw) => self.on_station_message(&raw),
            UserEvent::JellyfinPage(raw) => match jellyfin::PageMessage::parse(&raw) {
                Ok(message) => self.on_jellyfin_message(message),
                // What plays, in the station pages' messages.
                Err(_) => self.on_station_message(&raw),
            },
            UserEvent::StationLoadUrl(url) => {
                if let Some(stations) = &self.stations
                    && let Err(e) = stations.webview.load_url(&url)
                {
                    eprintln!("[webview] load_url failed: {e}");
                }
            }
            UserEvent::LyricsReady { video_id, result } => self.on_lyrics(video_id, result),
            UserEvent::PageRequest { request, reply } => self.ask_page(&request, reply),
            UserEvent::ApiClientAuthorized(id) => self.remember_api_client(id),
            UserEvent::LoadFailed { status, url } => self.show_offline_page(status, url),
            UserEvent::PageFailed(failure) => self.on_page_failed(failure, control_flow),
            UserEvent::BlocklistReady(rules) => self.on_blocklist_ready(rules),
            UserEvent::ConfigFileChanged => self.on_config_file_changed(control_flow),
            UserEvent::MediaControl(event) => match media_session::action_for(&event) {
                Some(MediaAction::Command(cmd)) => self.run_command(&cmd),
                Some(MediaAction::Raise) => self.show_window(),
                Some(MediaAction::Quit) => self.quit(control_flow),
                None => {}
            },
            UserEvent::MiniPlayer(command) => match command.player_command() {
                Some(cmd) => self.run_command(&cmd),
                None if command == MiniCommand::ShowApp => self.show_window(),
                None => self.update_mini_player(),
            },
            UserEvent::Taskbar(TaskbarEvent::Created) => {
                if let Some(taskbar) = self.taskbar.as_mut() {
                    taskbar.add();
                }
            }
            UserEvent::Taskbar(TaskbarEvent::Clicked(button)) => {
                self.run_command(&button.command());
            }
            UserEvent::LastFmSession(session) => {
                let mut settings: ScrobblerConfig = self.cfg.plugin("scrobbler");
                settings.scrobblers.lastfm.session_key = session;
                self.cfg.set_plugin("scrobbler", &settings);
                self.saver.request_save();
            }
            UserEvent::SegmentsReady { video_id, result } => self.on_segments(video_id, result),
            UserEvent::CoverReady { video_id, result } => self.on_cover(&video_id, result),
            UserEvent::CookiesReady { request, cookies } => self.on_cookies(request, cookies),
            UserEvent::FetchingTool(tool) => {
                self.show_notice(&downloader::fetching_message(tool), true);
            }
            UserEvent::DownloadProgress { percent, item } => {
                self.show_download_progress(percent, item);
            }
            UserEvent::DownloadFinished(result) => self.on_download_finished(result),
            UserEvent::InstallUpdate(installer) => self.install_update(&installer, control_flow),
            UserEvent::DisableAutoUpdates => {
                self.cfg.options.auto_updates = false;
                self.saver.request_save();
            }

            UserEvent::TrayIcon(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }) => {
                // Original tray.ts click handler.
                if self.cfg.options.tray_click_play_pause {
                    self.run_command(&PlayerCommand::PlayPause);
                } else if self.window.is_visible() {
                    self.window.set_visible(false);
                } else {
                    self.show_window();
                }
            }
            UserEvent::TrayIcon(_) => {}

            // The tray menu and the menu bar share this event.
            UserEvent::Menu(event) => {
                if let Some(action) = self.tray.as_ref().and_then(|t| t.action_for_menu(&event)) {
                    self.on_tray_action(action, control_flow);
                } else if let Some(action) = self.app_menu.action_for(&event) {
                    self.on_menu_action(action, control_flow);
                }
            }

            UserEvent::HotKey(event) => {
                let cmd = self
                    .global_keys
                    .as_ref()
                    .and_then(|k| k.command_for(&event));
                if let Some(cmd) = cmd {
                    self.run_command(&cmd);
                }
            }

            // Original `second-instance` handler: run a youtubemusic://
            // command if there is one, otherwise bring the window forward.
            // NEW IN THIS PORT: the settings window's "Restart TuneForge now".
            UserEvent::SecondInstance(args) if args == [instance::RESTART_REQUEST] => {
                self.relaunch(control_flow);
            }
            UserEvent::SecondInstance(args) => match protocol::command_from_args(&args) {
                Some(cmd) => self.run_youtube_command(&cmd),
                None => self.show_window(),
            },

            UserEvent::LoadUrl(url) => {
                if let Err(e) = self.webview.load_url(&url) {
                    eprintln!("[webview] load_url failed: {e}");
                }
            }

            // Original: the window follows the page title unless
            // `options.customWindowTitle` is set.
            UserEvent::TitleChanged(title) => {
                self.page_title = title;
                self.show_title();
            }
        }
    }

    fn on_tray_action(&mut self, action: TrayAction, control_flow: &mut ControlFlow) {
        match action {
            TrayAction::PlayPause => self.run_command(&PlayerCommand::PlayPause),
            TrayAction::Next => self.run_command(&PlayerCommand::Next),
            TrayAction::Previous => self.run_command(&PlayerCommand::Previous),
            TrayAction::Show => self.show_window(),
            TrayAction::Restart => self.relaunch(control_flow),
            TrayAction::Quit => self.quit(control_flow),
        }
    }

    /// Get a new song's cover on a background thread (disk, else network);
    /// it comes back as [`UserEvent::CoverReady`]. Until then the tray shows
    /// no cover, rather than the last song's.
    /// Download the current song with yt-dlp, or queue it if a download is
    /// running (one at a time, see `tuneforge::download_queue`). Progress and
    /// the result come back as [`UserEvent::DownloadProgress`] /
    /// [`UserEvent::DownloadFinished`] and are shown in the page notice, the
    /// taskbar button and the tray tooltip.
    fn start_download(&mut self, quality: Quality) {
        let Some(song) = self.now_playing.read().song.clone() else {
            self.show_notice("Nothing to download: play a song first.", false);
            return;
        };
        let title = song.title.clone();
        let request = Request {
            title: song.title,
            target: Target::Song(song.video_id),
            quality,
        };
        self.queue_download(request, &title);
    }

    /// Download every song of the album or playlist the current song plays
    /// from (the `list=` of the page's address as it is now; the saved
    /// resume address leaves it out), after asking.
    fn start_playlist_download(&mut self, quality: Quality) {
        let page = self.webview.url().unwrap_or_default();
        let Some(list) = download_queue::playlist_of(&page) else {
            self.show_notice(
                "This song is not playing from an album or playlist (radios and mixes cannot \
                 be downloaded whole).",
                false,
            );
            return;
        };
        let album = self
            .now_playing
            .read()
            .song
            .as_ref()
            .and_then(|s| s.album.clone());
        // Album lists start with OLAK5uy_; for those the song knows the name.
        let title = album
            .filter(|_| list.starts_with("OLAK5uy_"))
            .unwrap_or_else(|| "this playlist".to_owned());
        if !dialogs::confirm_playlist_download(&title, quality.label()) {
            return;
        }
        let request = Request {
            title: title.clone(),
            target: Target::Playlist(list),
            quality,
        };
        self.queue_download(request, &title);
    }

    /// Start `request`, or queue it behind the running download.
    fn queue_download(&mut self, request: Request, title: &str) {
        match self.downloads.add(request) {
            Added::Start(request) => self.begin_download(request),
            Added::Queued(place) => {
                self.show_notice(&downloader::queued_message(title, place), false);
            }
            Added::Duplicate => {
                self.show_notice(&format!("\"{title}\" is already being downloaded."), false);
            }
        }
    }

    /// Start the download the queue just made current.
    fn begin_download(&mut self, request: Request) {
        self.canceller = Canceller::default();
        self.show_download_progress(0.0, None);
        if self
            .cfg
            .plugin::<DownloaderConfig>("downloader")
            .use_sign_in
        {
            // The page's cookies are read first (the browser answers later,
            // on this thread); the download starts when they arrive.
            let proxy = self.proxy.clone();
            webview::youtube_cookies(&self.webview, move |cookies| {
                let _ = proxy.send_event(UserEvent::CookiesReady { request, cookies });
            });
        } else {
            self.spawn_download(request, None);
        }
    }

    /// The page's cookies arrived for a download: pass them on as the
    /// sign-in, or download without one if there are none.
    fn on_cookies(&mut self, request: Request, cookies: CookieResult) {
        if self.canceller.is_cancelled() {
            self.on_download_finished(Err(DownloadError::Cancelled));
            return;
        }
        let sign_in = match cookies {
            Ok(list) if !list.is_empty() => Some(cookies::netscape(&list)),
            Ok(_) => {
                eprintln!("[downloader] not signed in; downloading without an account");
                None
            }
            Err(e) => {
                eprintln!("[downloader] cannot read the sign-in ({e}); downloading without it");
                None
            }
        };
        self.spawn_download(request, sign_in);
    }

    /// Run the download on a background thread.
    fn spawn_download(&mut self, request: Request, sign_in: Option<SecretString>) {
        let cfg: DownloaderConfig = self.cfg.plugin("downloader");
        let proxy = self.proxy.clone();
        let cancel = self.canceller.clone();
        let spawned = std::thread::Builder::new()
            .name("download".into())
            .spawn(move || {
                // Only whole-percent changes are passed on, so the notice is
                // not redrawn for every progress line.
                let mut shown = None;
                let cookies = sign_in.as_ref();
                let result =
                    downloader::download(&cfg, &request, cookies, &cancel, |event| match event {
                        downloader::Event::Fetching(tool) => {
                            let _ = proxy.send_event(UserEvent::FetchingTool(tool));
                        }
                        downloader::Event::Progress { percent, item } => {
                            let whole = (percent.round(), *item);
                            if shown != Some(whole) {
                                shown = Some(whole);
                                let _ = proxy.send_event(UserEvent::DownloadProgress {
                                    percent: *percent,
                                    item: *item,
                                });
                            }
                        }
                        downloader::Event::Done(_) => {}
                    });
                let _ = proxy.send_event(UserEvent::DownloadFinished(result));
            });
        if let Err(e) = spawned {
            self.on_download_finished(Err(DownloadError::Io(e)));
        }
    }

    /// Show how far the running download is: page notice, taskbar button,
    /// tray tooltip.
    fn show_download_progress(&self, percent: f32, item: Option<(u32, u32)>) {
        let Some(request) = self.downloads.current() else {
            return;
        };
        let text = downloader::progress_message(
            &request.title,
            request.quality,
            percent,
            item,
            self.downloads.waiting(),
        );
        self.show_notice(&text, true);
        // Whole percent, 0 to 100, as the taskbar wants it.
        let whole = percent.clamp(0.0, 100.0).round() as u64;
        self.window.set_progress_bar(ProgressBarState {
            state: Some(ProgressState::Normal),
            progress: Some(whole),
            desktop_filename: None,
        });
        if let Some(tray) = &self.tray {
            tray.set_status(Some(&text));
        }
    }

    /// The running download ended: report it and start the next one.
    fn on_download_finished(&mut self, result: Result<downloader::Saved, DownloadError>) {
        let Some(request) = self.downloads.current().cloned() else {
            return;
        };
        match &result {
            Ok(saved) => {
                for file in &saved.files {
                    eprintln!("[downloader] saved {}", file.display());
                }
            }
            Err(e) => eprintln!("[downloader] {}: {e}", request.target.id()),
        }
        self.show_notice(&downloader::result_message(&request.title, &result), false);
        match self.downloads.finish() {
            Some(next) => self.begin_download(next),
            None => {
                self.window.set_progress_bar(ProgressBarState {
                    state: Some(ProgressState::None),
                    progress: None,
                    desktop_filename: None,
                });
                if let Some(tray) = &self.tray {
                    tray.set_status(None);
                }
            }
        }
    }

    /// Run the downloaded installer silently and quit, so it can replace
    /// TuneForge; it starts the new version when done.
    fn install_update(&mut self, installer: &std::path::Path, control_flow: &mut ControlFlow) {
        match std::process::Command::new(installer)
            .args(updates::INSTALLER_ARGS)
            .spawn()
        {
            Ok(_) => {
                eprintln!("[updates] installing {}", installer.display());
                self.quit(control_flow);
            }
            Err(e) => eprintln!("[updates] cannot run the installer: {e}"),
        }
    }

    /// "Cancel downloads": stop the running one and forget the waiting ones.
    fn cancel_downloads(&mut self) {
        if self.downloads.current().is_none() {
            self.show_notice("No downloads are running.", false);
            return;
        }
        let dropped = self.downloads.clear_waiting();
        if dropped > 0 {
            eprintln!("[downloader] dropped {dropped} waiting download(s)");
        }
        self.canceller.cancel();
    }

    /// Open the download folder (made first, so there is something to open).
    fn open_download_folder(&self) {
        let folder = downloader::folder(&self.cfg.plugin("downloader"));
        let opened = std::fs::create_dir_all(&folder).and_then(|()| open::that_detached(&folder));
        if let Err(e) = opened {
            eprintln!("[downloader] cannot open {}: {e}", folder.display());
        }
    }

    /// Show `text` in the page notice (src/toast.js).
    fn show_notice(&self, text: &str, sticky: bool) {
        if let Err(e) = self
            .webview
            .evaluate_script(&downloader::notice_script(text, sticky))
        {
            eprintln!("[webview] evaluate_script failed: {e}");
        }
    }

    fn start_cover_fetch(&self, song: &SongInfo) {
        if self.stations_have_controls {
            // Only the API wants it now; the tray shows the station's.
            if let Some(url) = &song.image_src {
                self.fetch_cover(song.video_id.clone(), url.clone());
            }
            return;
        }
        if let Some(tray) = &self.tray {
            tray.set_cover(None);
        }
        if let Some(url) = &song.image_src {
            self.fetch_cover(song.video_id.clone(), url.clone());
        }
    }

    /// Show the station's cover in the tray: take the old one down and fetch
    /// the station's picture, when the page names one.
    fn start_station_cover_fetch(&self) {
        if let Some(tray) = &self.tray {
            tray.set_cover(None);
        }
        let url = self
            .stations
            .as_ref()
            .and_then(|s| s.song.as_ref()?.image_src.clone());
        if let Some(url) = url {
            self.fetch_cover(tabs::cover_key(&url), url);
        }
    }

    /// Fetch the cover at `url` (or read it from the cache under `key`) on a
    /// background thread; it comes back as [`UserEvent::CoverReady`].
    fn fetch_cover(&self, key: String, url: String) {
        let Some(cache) = &self.covers else {
            return;
        };
        let (cache, video_id) = (cache.clone(), key);
        let proxy = self.proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("cover".into())
            .spawn(move || {
                let result = cache.get(&video_id, &url, &HttpFetch::default());
                let _ = proxy.send_event(UserEvent::CoverReady { video_id, result });
            });
        if let Err(e) = spawned {
            eprintln!("[covers] could not start the download: {e}");
        }
    }

    /// Hand a cover to the tray and the API, if its song is still playing.
    fn on_cover(&mut self, video_id: &str, result: Result<Cover, CoverError>) {
        if self
            .notices
            .waiting
            .as_ref()
            .is_some_and(|(key, _)| key == video_id)
            && let Some((_, mut notice)) = self.notices.waiting.take()
        {
            // Without the cover (a failed download) it is shown all the same.
            notice.image = self.covers.as_ref().and_then(|c| c.cached_path(video_id));
            let urgency = self
                .cfg
                .plugin::<NotificationsConfig>("notifications")
                .urgency;
            show_notice(notice, urgency);
        }
        let cover = match result {
            Ok(cover) => cover,
            Err(e) => {
                eprintln!("[covers] {video_id}: {e}");
                return;
            }
        };
        let for_youtube = self.now_playing.is_current(video_id);
        let for_station = self.stations_have_controls
            && self
                .stations
                .as_ref()
                .and_then(|s| s.song.as_ref()?.image_src.as_deref())
                .is_some_and(|url| tabs::cover_key(url) == video_id);
        if !for_youtube && !for_station {
            return;
        }
        let (bytes, mime_type, menu_icon) = cover.into_parts();
        if for_youtube {
            // The API reports YouTube Music's song only.
            self.now_playing.write().cover = Some(CoverImage {
                video_id: video_id.to_owned(),
                bytes: bytes.into(),
                mime_type,
            });
        }
        if let Some(tray) = &self.tray
            && (for_station || !self.stations_have_controls)
        {
            tray.set_cover(Some(menu_icon));
        }
    }

    /// Show a notification if the song of YouTube Music (or, with
    /// `from_stations`, of the stations) just started or resumed and the
    /// plugin is on. A cover that is not cached yet is waited for: it is
    /// fetched here unless `fetching` says a download already started.
    fn announce(&mut self, from_stations: bool, fetching: bool) {
        let cfg: NotificationsConfig = self.cfg.plugin("notifications");
        if !cfg.enabled {
            return;
        }
        let (song, announcer) = if from_stations {
            let song = self
                .stations
                .as_ref()
                .filter(|s| s.is_track)
                .and_then(|s| s.song.clone());
            (song, &mut self.notices.stations)
        } else {
            let song = self.now_playing.read().song.clone();
            (song, &mut self.notices.youtube)
        };
        let Some(song) = song.filter(|song| announcer.should_announce(song, &cfg)) else {
            return;
        };
        let notice = Notice::for_song(&song, None);
        let (Some(cache), Some(url)) = (&self.covers, song.image_src) else {
            show_notice(notice, cfg.urgency);
            return;
        };
        let key = if from_stations {
            tabs::cover_key(&url)
        } else {
            song.video_id
        };
        if let Some(image) = cache.cached_path(&key) {
            show_notice(
                Notice {
                    image: Some(image),
                    ..notice
                },
                cfg.urgency,
            );
            return;
        }
        if !fetching {
            self.fetch_cover(key.clone(), url);
        }
        self.notices.waiting = Some((key, notice));
    }

    /// Look up SponsorBlock segments for a new song on a background thread;
    /// the result comes back as [`UserEvent::SegmentsReady`].
    fn start_sponsorblock_fetch(&mut self, video_id: &str) {
        self.segments = None;
        if video_id.is_empty() {
            return;
        }
        let (api_url, categories) = (
            self.sponsorblock_cfg.api_url.clone(),
            self.sponsorblock_cfg.categories.clone(),
        );
        let video_id = video_id.to_owned();
        let proxy = self.proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("sponsorblock".into())
            .spawn(move || {
                let result = sponsorblock::fetch(&HttpSegments, &api_url, &categories, &video_id);
                let _ = proxy.send_event(UserEvent::SegmentsReady { video_id, result });
            });
        if let Err(e) = spawned {
            eprintln!("[sponsorblock] could not start the lookup: {e}");
        }
    }

    fn on_segments(&mut self, video_id: String, result: Result<Vec<Segment>, SponsorBlockError>) {
        // A late answer for a song that is no longer playing is dropped.
        if !self.now_playing.is_current(&video_id) {
            return;
        }
        match result {
            Ok(segments) => {
                eprintln!("[sponsorblock] {video_id}: {} segment(s)", segments.len());
                self.segments = Some((video_id, segments));
                self.push_segments();
            }
            Err(e) => eprintln!("[sponsorblock] {video_id}: {e}"),
        }
    }

    /// Hand the current song's segments to sponsorblock.js.
    fn push_segments(&self) {
        let Some((video_id, segments)) = &self.segments else {
            return;
        };
        // serde_json output is always a safe JS literal.
        let js = format!(
            "window.__ytmSponsorBlock?.set({}, {});",
            serde_json::Value::from(video_id.as_str()),
            serde_json::json!(segments)
        );
        if let Err(e) = self.webview.evaluate_script(&js) {
            eprintln!("[sponsorblock] evaluate_script failed: {e}");
        }
    }

    /// Carry out what a settings change needs (from the menu or a hand edit).
    fn apply_effect(&mut self, effect: Effect, control_flow: &mut ControlFlow) {
        match effect {
            Effect::Save => {}
            Effect::Restart => {
                if self.cfg.options.restart_on_config_changes || dialogs::restart_now() {
                    self.relaunch(control_flow);
                }
            }
            Effect::AlwaysOnTop(on) => self.window.set_always_on_top(on),
            Effect::Theme => {
                self.app_menu.set_css_files(&self.cfg.options.themes);
                self.apply_theme();
                // Its page has the colours built in; "ready" refills it.
                if let Some(mini) = &self.mini
                    && let Err(e) = mini.webview.load_html(&mini_player::page(&self.cfg))
                {
                    eprintln!("[mini-player] cannot apply the theme: {e}");
                }
                self.start_jellyfin_page();
            }
            Effect::System => apply_system_settings(&self.cfg),
            Effect::WindowTitle => {
                if let Some(title) = &self.cfg.options.custom_window_title {
                    self.window.set_title(title);
                }
            }
        }
    }

    /// config.json changed on disk: take over hand edits, applying what can
    /// be applied at once and offering a restart for the rest.
    fn on_config_file_changed(&mut self, control_flow: &mut ControlFlow) {
        let Ok(text) = std::fs::read_to_string(Config::path()) else {
            return;
        };
        if text == self.last_saved {
            return; // our own save, or nothing new
        }
        let edited = match Config::from_json(&text) {
            Ok(cfg) => cfg,
            Err(e) => {
                // Often just half-saved by an editor; the next save fixes it.
                eprintln!("[config] ignoring config.json for now: {e}");
                return;
            }
        };
        eprintln!("[config] config.json was edited; applying");
        let reload = settings::compare(&self.cfg, &edited);
        self.cfg = edited;
        self.last_saved = text;
        for effect in reload.effects {
            self.apply_effect(effect, control_flow);
        }
        self.app_menu.refresh(&self.cfg);
        // The settings window offers the restart itself, once, rather than
        // a dialog here after every switch.
        if reload.restart && !instance::settings_window_open() {
            self.apply_effect(Effect::Restart, control_flow);
        }
    }

    /// The filter lists are loaded: hide elements and (Linux) block requests.
    fn on_blocklist_ready(&self, rules: Option<blocklist::ContentRules>) {
        #[cfg(target_os = "linux")]
        if let Some(rules) = rules {
            webview::add_content_rules(&self.webview, rules);
        }
        // Windows asks the engine about each request (`webview::block_requests`).
        #[cfg(not(target_os = "linux"))]
        drop(rules);
        self.apply_hiding_css();
    }

    /// Put the filter lists' element-hiding rules for YouTube Music into the
    /// page (after a page load, and once the lists are ready).
    fn apply_hiding_css(&self) {
        let engine = self.blocklist.as_ref().and_then(|slot| slot.get());
        if let Some(css) = engine.and_then(|b| b.hiding_css(config::DEFAULT_URL)) {
            webview::apply_hiding_css(&self.webview, &css);
        }
    }

    /// A menu bar click (see src/menu.rs and `tuneforge::settings`).
    fn on_menu_action(&mut self, action: MenuAction, control_flow: &mut ControlFlow) {
        if let Some(effect) = settings::apply(action, &mut self.cfg) {
            self.save_now();
            self.apply_effect(effect, control_flow);
            self.app_menu.refresh(&self.cfg);
            return;
        }
        match action {
            MenuAction::ImportCss => {
                let picked = themes::pick_css_file();
                let added = picked
                    .as_deref()
                    .and_then(|p| p.to_str())
                    .is_some_and(|p| settings::add_css(&mut self.cfg, p));
                if added {
                    self.save_now();
                    self.app_menu.set_css_files(&self.cfg.options.themes);
                    self.apply_theme();
                }
            }
            MenuAction::OpenSettings => open_settings_window(),
            MenuAction::Download(quality) => self.start_download(quality),
            MenuAction::DownloadPlaylist(quality) => self.start_playlist_download(quality),
            MenuAction::OpenDownloadFolder => self.open_download_folder(),
            MenuAction::CancelDownloads => self.cancel_downloads(),
            MenuAction::OpenLogFolder => {
                if let Err(e) = logfile::open_folder() {
                    eprintln!("[TuneForge] cannot open the log folder: {e}");
                }
            }
            MenuAction::EditConfig => {
                self.save_now();
                if let Err(e) = open::that_detached(Config::path()) {
                    eprintln!("[menu] cannot open config.json: {e}");
                }
            }
            MenuAction::OpenTab(tab) => self.open_tab(tab),
            MenuAction::Reload => {
                if let Err(e) = self.shown_webview().reload() {
                    eprintln!("[webview] reload failed: {e}");
                }
            }
            MenuAction::ZoomIn => self.zoom_by(Some(1.1)),
            MenuAction::ZoomOut => self.zoom_by(Some(1.0 / 1.1)),
            MenuAction::ZoomReset => self.zoom_by(None),
            MenuAction::MiniPlayer => self.mini_toggle_requested = true,
            MenuAction::ToggleFullscreen => {
                let on = self.window.fullscreen().is_none();
                self.window
                    .set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
            }
            MenuAction::GoBack => self.eval_shown("history.back();"),
            MenuAction::GoForward => self.eval_shown("history.forward();"),
            MenuAction::CopyUrl => {
                let url = self.shown_webview().url().unwrap_or_default();
                let copied = arboard::Clipboard::new().and_then(|mut c| c.set_text(url));
                if let Err(e) = copied {
                    eprintln!("[menu] cannot copy the URL: {e}");
                }
            }
            MenuAction::Restart => self.relaunch(control_flow),
            MenuAction::Quit => self.quit(control_flow),
            // Settings: handled by `settings::apply` above.
            _ => {}
        }
    }

    fn eval(&self, js: &str) {
        if let Err(e) = self.webview.evaluate_script(js) {
            eprintln!("[webview] evaluate_script failed: {e}");
        }
    }

    /// Run `js` in the page of the tab that is shown.
    fn eval_shown(&self, js: &str) {
        if let Err(e) = self.shown_webview().evaluate_script(js) {
            eprintln!("[webview] evaluate_script failed: {e}");
        }
    }

    /// The web view of the tab that is shown.
    fn shown_webview(&self) -> &WebView {
        match &self.stations {
            Some(stations) if self.tab.is_station() => &stations.webview,
            _ => &self.webview,
        }
    }

    /// Multiply the zoom by `factor`, or reset it to 100 % (`None`), within
    /// the range WebView2 accepts. Same steps as Ctrl+= / Ctrl+-.
    fn zoom_by(&mut self, factor: Option<f64>) {
        let clamp = |zoom: f64| zoom.clamp(*config::ZOOM_RANGE.start(), *config::ZOOM_RANGE.end());
        if let Some(stations) = self.stations.as_mut().filter(|_| self.tab.is_station()) {
            stations.zoom = factor.map_or(1.0, |f| clamp(stations.zoom * f));
            if let Err(e) = stations.webview.zoom(stations.zoom) {
                eprintln!("[webview] cannot zoom: {e}");
            }
            return;
        }
        webview::capture_zoom(&self.webview, &mut self.cfg);
        let zoom = factor.map_or(1.0, |f| clamp(self.cfg.zoom() * f));
        self.cfg.options.zoom_factor = zoom;
        if let Err(e) = self.webview.zoom(zoom) {
            eprintln!("[webview] cannot zoom: {e}");
        }
        self.saver.request_save();
    }

    /// Put the current colour scheme and custom CSS into the page, and
    /// match the window frame and menu bar to it.
    fn apply_theme(&self) {
        let theme = self.cfg.options.color_theme;
        let css = themes::page_css(theme, &self.cfg.options.themes);
        self.eval(&themes::style_script(&css));
        let dark = theme.is_dark();
        self.window.set_theme(Some(if dark {
            tao::window::Theme::Dark
        } else {
            tao::window::Theme::Light
        }));
        self.app_menu.set_dark(&self.window, dark);
    }

    /// Save, start a fresh copy, and exit this one.
    fn relaunch(&mut self, control_flow: &mut ControlFlow) {
        self.save_now();
        restart();
        *control_flow = ControlFlow::Exit;
    }

    /// Save and exit (even with a tray, where closing the window only hides it).
    fn quit(&mut self, control_flow: &mut ControlFlow) {
        self.quitting = true;
        self.announce_stop();
        self.save_now();
        // A download still running is cut off at exit, before it can clean up.
        remove_cookie_leftovers();
        *control_flow = ControlFlow::Exit;
    }

    /// Replace a page that failed to load with the "Cannot load" page, whose
    /// Retry goes back to the page that failed.
    fn show_offline_page(&self, status: i32, url: Option<String>) {
        let failed = url.unwrap_or_else(|| self.webview.url().unwrap_or_default());
        eprintln!("[webview] loading {failed} failed (error {status})");
        let html = offline::page(&failed, self.cfg.start_url());
        if let Err(e) = self.webview.load_html(&html) {
            eprintln!("[webview] cannot show the offline page: {e}");
        }
    }

    /// Ask what to do about a crashed or hung page.
    ///
    /// The dialog is modal and blocks the event loop, so WebView2 may report
    /// the same failure again meanwhile; reports arriving within 5 s of the
    /// dialog closing are ignored, so it does not pop straight back up.
    fn on_page_failed(&mut self, failure: webview::PageFailure, control_flow: &mut ControlFlow) {
        const QUIET: Duration = Duration::from_secs(5);
        if self
            .last_failure_prompt
            .is_some_and(|at| at.elapsed() < QUIET)
        {
            return;
        }
        eprintln!("[webview] page failure: {failure:?}");
        self.show_window();
        let choice = dialogs::page_failed(failure);
        self.last_failure_prompt = Some(Instant::now());
        match choice {
            dialogs::FailureChoice::Wait => {}
            dialogs::FailureChoice::Reload => {
                if let Err(e) = self.webview.reload() {
                    eprintln!("[webview] reload failed: {e}");
                }
            }
            dialogs::FailureChoice::Relaunch => self.relaunch(control_flow),
            dialogs::FailureChoice::Quit => self.quit(control_flow),
        }
    }

    fn on_bridge(&mut self, raw: &str) {
        let outcome =
            session::on_bridge_message(raw, &mut self.cfg, &self.now_playing, &mut self.saver);
        self.follow_youtube_playback();
        match outcome {
            BridgeOutcome::Nothing => {}
            BridgeOutcome::Progress => {
                self.update_presence(false);
                self.update_media_session();
            }
            BridgeOutcome::TrayChanged => {
                self.update_tray();
                self.update_media_session();
                self.update_presence(false);
                self.update_scrobbler(false);
                self.announce(false, false);
            }
            BridgeOutcome::NewSong(song) => {
                self.update_tray();
                self.update_media_session();
                self.update_presence(false);
                self.update_scrobbler(false);
                if self.lyrics_cfg.enabled {
                    self.start_lyrics_search(&song);
                }
                if self.sponsorblock_cfg.enabled {
                    self.start_sponsorblock_fetch(&song.video_id);
                }
                self.start_cover_fetch(&song);
                self.announce(false, true);
            }
            BridgeOutcome::PageResponse { id, data } => {
                self.page_requests.resolve(id, data);
            }
            BridgeOutcome::PageReady => {
                self.apply_hiding_css();
                // A reload runs the start-up theme script; re-apply the current one.
                self.apply_theme();
                self.push_segments();
                // A reloaded page cannot answer what the old one was asked.
                self.page_requests.cancel_all();
                let cached = self
                    .now_playing
                    .current_video_id()
                    .and_then(|id| self.lyrics_cache.get(&id));
                if let Some(payload) = cached {
                    push_lyrics(&self.webview, payload);
                }
            }
        }
    }

    /// Forward an API page request to bridge.js; its answer comes back as a
    /// [`BridgeOutcome::PageResponse`].
    fn ask_page(&mut self, request: &PageRequest, reply: oneshot::Sender<Value>) {
        let id = self.page_requests.insert(reply);
        if let Err(e) = self.webview.evaluate_script(&request.to_js(id)) {
            eprintln!("[webview] evaluate_script failed: {e}");
            // Dropping the sender tells the API caller right away.
            self.page_requests.cancel(id);
        }
    }

    /// Save a newly approved API client in the config.
    fn remember_api_client(&mut self, id: String) {
        let mut api: ApiServerConfig = self.cfg.plugin("api-server");
        if !api.authorized_clients.contains(&id) {
            eprintln!("[api-server] allowed client {id:?}");
            api.authorized_clients.push(id);
            self.cfg.set_plugin("api-server", &api);
            self.saver.request_save();
        }
    }

    /// Tell WebSocket clients that playback stops, as the original does on
    /// `before-quit`. Best effort: the process may exit before it is sent.
    fn announce_stop(&self) {
        let position = self
            .now_playing
            .read()
            .song
            .as_ref()
            .map_or(0.0, |s| s.elapsed_seconds);
        self.now_playing.publish(&ApiEvent::PlayerStateChanged {
            is_playing: false,
            position,
        });
    }

    /// The song of the tab that has the controls.
    fn controls_song(&self) -> Option<SongInfo> {
        match self
            .stations
            .as_ref()
            .filter(|_| self.stations_have_controls)
        {
            Some(stations) => stations.song.clone(),
            None => self.now_playing.read().song.clone(),
        }
    }

    /// Show the song of the tab that has the controls in the mini player.
    fn update_mini_player(&self) {
        if let Some(mini) = &self.mini {
            let script = mini_player::update_script(self.controls_song().as_ref());
            if let Err(e) = mini.webview.evaluate_script(&script) {
                eprintln!("[mini-player] update failed: {e}");
            }
        }
    }

    /// Open the mini player, or close it if it is open.
    fn toggle_mini_player(&mut self, target: &EventLoopWindowTarget<UserEvent>) {
        if self.mini.take().is_some() {
            return; // dropping it closed the window
        }
        let settings: MiniPlayerConfig = self.cfg.plugin(mini_player::PLUGIN_ID);
        let window = match window::create_mini(target, &settings) {
            Ok(window) => window,
            Err(e) => {
                eprintln!("[mini-player] cannot open the window: {e}");
                return;
            }
        };
        match webview::create_mini_player(&window, &self.cfg, &self.proxy, &mut self.web_context) {
            Ok(webview) => {
                window.set_visible(true);
                self.mini = Some(MiniPlayer { webview, window });
            }
            Err(e) => eprintln!("[mini-player] cannot create its view: {e}"),
        }
    }

    /// The mini player's window: closing closes it; moving and resizing are
    /// remembered (`plugins.picture-in-picture`).
    fn on_mini_window_event(&mut self, event: &WindowEvent<'_>) {
        match event {
            WindowEvent::CloseRequested => self.mini = None,
            WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                let Some(mini) = &self.mini else { return };
                let scale = mini.window.scale_factor();
                // A minimized window reports nothing useful.
                if mini.window.is_minimized() {
                    return;
                }
                let Ok(position) = mini.window.outer_position() else {
                    return;
                };
                let position = position.to_logical::<f64>(scale);
                let size = mini.window.inner_size().to_logical::<f64>(scale);
                let mut settings: MiniPlayerConfig = self.cfg.plugin(mini_player::PLUGIN_ID);
                if settings.remember([position.x, position.y], [size.width, size.height]) {
                    self.cfg.set_plugin(mini_player::PLUGIN_ID, &settings);
                    self.saver.request_save();
                }
            }
            _ => {}
        }
    }

    /// Show the song and play state of the tab that has the controls in the
    /// OS media controls, on the taskbar's play/pause button and in the mini
    /// player.
    fn update_media_session(&mut self) {
        self.update_mini_player();
        if let Some(taskbar) = self.taskbar.as_mut() {
            let playing = match self
                .stations
                .as_ref()
                .filter(|_| self.stations_have_controls)
            {
                Some(stations) => stations.song.as_ref().and_then(|s| s.is_paused),
                None => self
                    .now_playing
                    .read()
                    .song
                    .as_ref()
                    .and_then(|s| s.is_paused),
            } == Some(false);
            taskbar.set_paused(!playing);
        }
        let Some(session) = self.media_session.as_mut() else {
            return;
        };
        match self
            .stations
            .as_ref()
            .filter(|_| self.stations_have_controls)
        {
            Some(stations) => {
                if let Some(song) = &stations.song {
                    session.update(song);
                }
            }
            None => {
                if let Some(song) = &self.now_playing.read().song {
                    session.update(song);
                }
            }
        }
    }

    /// Tell the scrobbler about a song change or play/pause of YouTube
    /// Music (`from_stations` false) or the stations (true). Only the tab
    /// with the controls is passed on, and of a station only songs with an
    /// artist, never its own name.
    fn update_scrobbler(&self, from_stations: bool) {
        let Some(scrobbler) = &self.scrobbler else {
            return;
        };
        if from_stations != self.stations_have_controls {
            return;
        }
        match self.stations.as_ref().filter(|_| from_stations) {
            Some(stations) => {
                if let Some(song) = stations.song.as_ref().filter(|_| stations.is_track) {
                    scrobbler.update(song);
                }
            }
            None => {
                if let Some(song) = &self.now_playing.read().song {
                    scrobbler.update(song);
                }
            }
        }
    }

    /// Tell Discord what YouTube Music (`from_stations` false) or the
    /// stations (true) play, if that tab has the controls. Discord decides
    /// itself how often to update.
    fn update_presence(&self, from_stations: bool) {
        let Some(discord) = &self.discord else {
            return;
        };
        if from_stations != self.stations_have_controls {
            return;
        }
        match self.stations.as_ref().filter(|_| from_stations) {
            Some(stations) => {
                if let Some(song) = &stations.song {
                    discord.update(song);
                }
            }
            None => {
                if let Some(song) = &self.now_playing.read().song {
                    discord.update(song);
                }
            }
        }
    }

    /// Show the song of the tab that has the controls in the tray.
    fn update_tray(&self) {
        let Some(tray) = &self.tray else { return };
        match self
            .stations
            .as_ref()
            .filter(|_| self.stations_have_controls)
        {
            Some(stations) => tray.update(stations.song.as_ref()),
            None => tray.update(self.now_playing.read().song.as_ref()),
        }
    }

    /// Look up lyrics for a new song.
    ///
    /// If this video was already searched (or a search is running), resend
    /// that result. Otherwise show "loading" and start a search on a
    /// background thread. The thread posts [`UserEvent::LyricsReady`] when
    /// done, because only the main thread may touch the web view.
    fn start_lyrics_search(&mut self, song: &SongInfo) {
        if song.video_id.is_empty() {
            return;
        }
        if let Some(payload) = self.lyrics_cache.get(&song.video_id) {
            push_lyrics(&self.webview, payload);
            return;
        }
        let loading = session::loading_payload(&song.video_id);
        push_lyrics(&self.webview, &loading);
        self.lyrics_cache.insert(song.video_id.clone(), loading);

        let query = session::lyrics_query(song);
        let show_inexact = self.lyrics_cfg.show_lyrics_even_if_inexact;
        let video_id = song.video_id.clone();
        let proxy = self.proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("lyrics".into())
            .spawn(move || {
                let result = youtube_lyrics::search_all(
                    &HttpLrcLib,
                    &HttpYouTube,
                    &query,
                    &video_id,
                    show_inexact,
                );
                let _ = proxy.send_event(UserEvent::LyricsReady { video_id, result });
            });
        if let Err(e) = spawned {
            eprintln!("[lyrics] could not start search thread: {e}");
        }
    }

    fn on_lyrics(&mut self, video_id: String, result: Result<Option<lyrics::Lyrics>, LyricsError>) {
        match &result {
            Ok(found) => {
                let what = if found.is_some() { "found" } else { "none" };
                eprintln!("[lyrics] {video_id}: {what}");
            }
            Err(e) => eprintln!("[lyrics] {video_id}: {e}"),
        }
        let payload = session::lyrics_payload(&video_id, &result);
        // Only show it if that song is still the one playing.
        if self.now_playing.is_current(&video_id) {
            push_lyrics(&self.webview, &payload);
        }
        // Remember results, but not failures: those are usually temporary,
        // so the next play of this song searches again.
        match result {
            Ok(_) => self.lyrics_cache.insert(video_id, payload),
            Err(_) => self.lyrics_cache.remove(&video_id),
        }
    }

    /// Perform a command of the tray, the media keys or the OS media
    /// controls, on the tab that has the controls.
    fn run_command(&self, cmd: &PlayerCommand) {
        match self
            .stations
            .as_ref()
            .filter(|_| self.stations_have_controls)
        {
            Some(stations) => {
                if let Some(js) = tabs::command_js(cmd)
                    && let Err(e) = stations.webview.evaluate_script(&js)
                {
                    eprintln!("[webview] evaluate_script failed: {e}");
                }
            }
            None => self.run_youtube_command(cmd),
        }
    }

    /// Perform a player command on YouTube Music. Fullscreen also needs the
    /// native window to change.
    fn run_youtube_command(&self, cmd: &PlayerCommand) {
        if let PlayerCommand::SetFullscreen(on) = cmd {
            self.window
                .set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
        }
        if let Err(e) = self.webview.evaluate_script(&cmd.to_js()) {
            eprintln!("[webview] evaluate_script failed: {e}");
        }
    }

    /// Show `tab` in the window. A station tab creates the stations web view
    /// the first time, and loads its site when another station was in it.
    fn open_tab(&mut self, tab: Tab) {
        if tab.is_station() {
            if let Err(e) = self.show_station(tab) {
                eprintln!("[tabs] cannot open {}: {e}", tab.name());
                return;
            }
        } else {
            if let Some(stations) = &self.stations
                && let Err(e) = stations.webview.set_visible(false)
            {
                eprintln!("[tabs] cannot hide the stations: {e}");
            }
            if let Err(e) = self.webview.set_visible(true) {
                eprintln!("[tabs] cannot show YouTube Music: {e}");
            }
            let _ = self.webview.focus();
        }
        self.tab = tab;
        self.app_menu.set_tab(tab);
        self.show_title();
        if self.cfg.tabs.open != tab {
            self.cfg.tabs.open = tab;
            self.saver.request_save();
        }
    }

    /// Show the stations web view with `tab`'s site in it.
    ///
    /// # Errors
    ///
    /// Returns wry's error if the web view cannot be created or shown.
    fn show_station(&mut self, tab: Tab) -> wry::Result<()> {
        let url = self.cfg.tabs.start_url(tab);
        let stations = match self.stations.take() {
            Some(mut stations) => {
                if stations.tab != tab {
                    stations.webview.load_url(url)?;
                    stations.tab = tab;
                    stations.song = None;
                    stations.is_track = false;
                }
                stations
            }
            None => Stations {
                webview: webview::create_stations(
                    &self.window,
                    &self.cfg,
                    &self.proxy,
                    &mut self.web_context,
                    url,
                )?,
                tab,
                song: None,
                is_track: false,
                zoom: 1.0,
            },
        };
        let shown = stations.webview.set_visible(true);
        let _ = stations.webview.focus();
        self.stations = Some(stations);
        shown?;
        // Windows: YouTube Music stays shown under the stations view, which
        // covers it. A hidden page there does not load new songs, so with a
        // station tab open (or opened at start) YouTube Music could not start
        // one until its tab was shown. Linux: both views share the GTK box,
        // where only a hidden view gives its space to the shown one.
        #[cfg(not(windows))]
        self.webview.set_visible(false)?;
        // The station that had the controls is gone (its page was replaced):
        // they go back to YouTube Music until the new one plays.
        if self.stations_have_controls && self.stations.as_ref().is_some_and(|s| s.song.is_none()) {
            self.give_controls_to_youtube();
        }
        Ok(())
    }

    /// The window title: YouTube Music's page title, or the station's name,
    /// unless `options.customWindowTitle` sets one.
    fn show_title(&self) {
        if self.cfg.options.custom_window_title.is_some() {
            return;
        }
        if self.tab.is_station() {
            self.window
                .set_title(&format!("{} - TuneForge", self.tab.name()));
        } else {
            self.window.set_title(&self.page_title);
        }
    }

    /// A message from the station tabs' page (stations.js).
    fn on_station_message(&mut self, raw: &str) {
        let message = match StationMessage::parse(raw) {
            Ok(message) => message,
            Err(e) => {
                eprintln!("[stations] bad message ({e}): {raw:.200}");
                return;
            }
        };
        let Some(stations) = self.stations.as_mut() else {
            return;
        };
        let mut cover_changed = false;
        // Taking the controls fetches the station's cover.
        let mut took_controls = false;
        match message {
            StationMessage::Ready => {
                eprintln!("[stations] {}: page script ready", stations.tab.name())
            }
            StationMessage::MediaChanged { media } => {
                let paused = stations.song.as_ref().and_then(|s| s.is_paused);
                let old_cover = stations.song.as_ref().and_then(|s| s.image_src.clone());
                stations.song = media.as_ref().map(|m| m.to_song(paused));
                stations.is_track = media.as_ref().is_some_and(|m| m.is_track);
                cover_changed =
                    stations.song.as_ref().and_then(|s| s.image_src.clone()) != old_cover;
                if let Some(media) = media {
                    eprintln!(
                        "[stations] {}: {} - {}",
                        stations.tab.name(),
                        media.channel,
                        media.title
                    );
                    // Open this page again with the tab next time (the
                    // Jellyfin player has none to give).
                    if !media.url.is_empty()
                        && self.cfg.tabs.last_urls.get(&stations.tab) != Some(&media.url)
                    {
                        self.cfg.tabs.last_urls.insert(stations.tab, media.url);
                        self.saver.request_save();
                    }
                }
            }
            StationMessage::PlayState { paused } => {
                if let Some(song) = stations.song.as_mut() {
                    song.is_paused = Some(paused);
                }
                if !paused && !self.stations_have_controls {
                    self.take_controls_for_stations();
                    took_controls = true;
                }
            }
        }
        if self.stations_have_controls {
            if cover_changed {
                self.start_station_cover_fetch();
            }
            self.update_tray();
            self.update_media_session();
            self.update_presence(true);
            self.update_scrobbler(true);
            self.announce(true, cover_changed || took_controls);
        }
    }

    /// A sign-in message from the Jellyfin player page.
    fn on_jellyfin_message(&mut self, message: jellyfin::PageMessage) {
        match message {
            jellyfin::PageMessage::Hello => {}
            jellyfin::PageMessage::SignedIn(session) => {
                // Logged without the server or user: the log is for problems.
                eprintln!("[jellyfin] signed in");
                self.cfg.jellyfin.sign_in(session);
                self.saver.request_save();
            }
            jellyfin::PageMessage::SignOut => {
                eprintln!("[jellyfin] signed out");
                self.cfg.jellyfin.sign_out();
                self.saver.request_save();
            }
            // The page already uses it; it only needs saving.
            jellyfin::PageMessage::Session(session) => {
                self.cfg.jellyfin = session;
                self.saver.request_save();
                return;
            }
        }
        self.start_jellyfin_page();
    }

    /// Give the Jellyfin player page the saved sign-in and the colours.
    fn start_jellyfin_page(&self) {
        let Some(stations) = self.stations.as_ref().filter(|s| s.tab == Tab::Jellyfin) else {
            return;
        };
        let script = jellyfin::start_script(&self.cfg.jellyfin, self.cfg.options.color_theme);
        if let Err(e) = stations.webview.evaluate_script(&script) {
            eprintln!("[jellyfin] cannot start the page: {e}");
        }
    }

    /// A station started playing: pause YouTube Music (unless
    /// `tabs.playTogether` is on), and let the tray, the media keys and the OS
    /// media controls follow the station.
    fn take_controls_for_stations(&mut self) {
        self.stations_have_controls = true;
        let youtube_playing = self
            .now_playing
            .read()
            .song
            .as_ref()
            .is_some_and(|song| song.is_paused == Some(false));
        if youtube_playing && !self.cfg.tabs.play_together {
            self.run_youtube_command(&PlayerCommand::Pause);
        }
        self.start_station_cover_fetch();
    }

    /// YouTube Music started playing while a station had the controls: give
    /// the controls back to YouTube Music, and pause the station unless
    /// `tabs.playTogether` is on.
    fn follow_youtube_playback(&mut self) {
        if !self.stations_have_controls {
            return;
        }
        let youtube_playing = self
            .now_playing
            .read()
            .song
            .as_ref()
            .is_some_and(|song| song.is_paused == Some(false));
        if !youtube_playing {
            return;
        }
        if !self.cfg.tabs.play_together
            && let Some(stations) = &self.stations
            && let Some(js) = tabs::command_js(&PlayerCommand::Pause)
            && let Err(e) = stations.webview.evaluate_script(&js)
        {
            eprintln!("[webview] evaluate_script failed: {e}");
        }
        self.give_controls_to_youtube();
    }

    /// Let the tray, the media keys, the OS media controls, Discord and the
    /// scrobbler follow YouTube Music again.
    fn give_controls_to_youtube(&mut self) {
        self.stations_have_controls = false;
        self.update_tray();
        self.update_media_session();
        self.update_presence(false);
        self.update_scrobbler(false);
        // The cover was taken down for the station; the cache has it.
        let song = self.now_playing.read().song.clone();
        if let Some(song) = song {
            self.start_cover_fetch(&song);
        }
    }

    /// Show, un-minimize and focus the window (`win.restore(); win.show(); win.focus()`).
    fn show_window(&self) {
        self.window.set_visible(true);
        self.window.set_minimized(false);
        self.window.set_focus();
    }

    /// Save from inside the event loop: first fold the debounced window
    /// position and the current zoom into the config, then write it.
    fn save_now(&mut self) {
        self.saver.commit(&self.window, &mut self.cfg);
        webview::capture_zoom(&self.webview, &mut self.cfg);
        match self.cfg.save() {
            Ok(json) => self.last_saved = json,
            Err(e) => eprintln!("[config] failed to save {}: {e}", Config::path().display()),
        }
    }
}

/// Hand a lyrics payload to synced_lyrics.js. The payload is serialised by
/// serde_json, so it is always a valid JS object literal, and song titles
/// cannot inject code.
fn push_lyrics(webview: &WebView, payload: &Value) {
    let js = format!("window.__ytmLyrics?.set({payload});");
    if let Err(e) = webview.evaluate_script(&js) {
        eprintln!("[lyrics] evaluate_script failed: {e}");
    }
}

/// Delete cookie files a cut-off download left behind (they hold the
/// sign-in; see `tuneforge::cookies`).
fn remove_cookie_leftovers() {
    if let Some(dir) = cookies::cookie_dir() {
        let removed = cookies::remove_leftovers(&dir);
        if removed > 0 {
            eprintln!("[downloader] removed {removed} leftover sign-in cookie file(s)");
        }
    }
}

/// Start `tuneforge --settings`. If a settings window is open already, that
/// process brings it to the front and exits.
fn open_settings_window() {
    let started = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .arg(settings_window::SETTINGS_FLAG)
            .spawn()
    });
    if let Err(e) = started {
        eprintln!("[settings] cannot open the settings window: {e}");
    }
}

/// "Restart App" from the tray. The original calls `app.relaunch(); app.quit()`.
/// We start a fresh copy with [`RESTARTED_FLAG`] so it waits for this one to
/// release the single-instance lock, then the caller exits the loop.
fn restart() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| a != RESTARTED_FLAG)
        .collect();
    args.push(RESTARTED_FLAG.to_owned());
    if let Err(e) = std::process::Command::new(exe).args(args).spawn() {
        eprintln!("[restart] failed to relaunch: {e}");
    }
}
