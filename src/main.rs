//! # perry
//!
//! A Rust re-implementation of the **core** of "YouTube Music" for desktop,
//! reverse-engineered from `YouTube-Music.exe` (pear-desktop v3.12.0, the
//! project formerly known as th-ch/youtube-music).
//!
//! ## What the original is
//! The .exe is an NSIS installer. Inside it (`$PLUGINSDIR/app-64.7z`) is an
//! Electron app: `YouTube Music.exe` is the stock Electron/Chromium runtime,
//! and all app logic is JavaScript in `resources/app.asar`:
//!
//! * `dist/main/index.js`: main process (window, lifecycle, IPC, plugins)
//! * `dist/preload/preload.cjs`: bridge between the page and main
//! * `dist/renderer/youtube-music.iife.js`: code injected into music.youtube.com
//!
//! ## How this port maps onto it
//!
//! | Original (Electron / JS)                       | This port (Rust)              |
//! |------------------------------------------------|-------------------------------|
//! | `BrowserWindow` + bundled Chromium             | `tao` window + `wry` (WebView2) — [`window`] |
//! | `electron-store` config + defaults             | [`config`]                    |
//! | renderer `peard:*` IPC handlers                | `bridge.js` + [`bridge`]      |
//! | `providers/song-controls.ts`                   | [`player`]                    |
//! | `providers/song-info.ts`                       | [`song_info`]                 |
//! | `tray.ts`                                      | [`tray`]                      |
//! | "shortcuts" plugin (media keys)                | [`media_keys`]                |
//! | "api-server" plugin (REST API)                 | [`api_server`]                |
//! | "do-not-track" (ad blocker), "In player" mode  | `adblock.js`                  |
//! | "precise-volume" (wheel volume)                | `scroll_volume.js`            |
//! | "synced-lyrics" plugin                         | [`lyrics`] + `synced_lyrics.js` |
//! | "video-toggle" plugin                          | `video_toggle.js`             |
//! | `requestSingleInstanceLock` / `second-instance`| [`instance`]                  |
//! | `providers/protocol-handler.ts`                | [`protocol`]                  |
//!
//! Everything runs on **one main thread** driven by the `tao` event loop
//! below. Other threads (HTTP API, single-instance listener) and OS
//! callbacks (tray, menu, hotkeys, web-view IPC) never touch the window
//! directly. They post a [`UserEvent`] to the loop, which handles it here.

// In release builds, do not open a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api_server;
mod bridge;
mod config;
mod instance;
mod lyrics;
mod media_keys;
mod player;
mod protocol;
mod song_info;
mod tray;
mod window;

use api_server::{NowPlaying, SharedNowPlaying};
use bridge::BridgeMessage;
use config::{
    AdblockConfig, ApiServerConfig, Config, PreciseVolumeConfig, ShortcutsConfig,
    SyncedLyricsConfig, VideoToggleConfig,
};
use global_hotkey::GlobalHotKeyEvent;
use media_keys::MediaKeys;
use player::PlayerCommand;
use serde_json::{Value, json};
use song_info::SongInfo;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Fullscreen, Window};
use tray::{Tray, TrayAction};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use wry::{WebContext, WebView, WebViewBuilder};

/// Command-line flag the app passes to itself when restarting (see [`restart`]).
const RESTARTED_FLAG: &str = "--restarted";

/// Where the original sends you instead of the YouTube Premium upsell page
/// (index.ts `will-redirect` handler). Copied verbatim from the bundle.
const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26next%3Dhttps%253A%252F%252Fmusic.youtube.com%252F";

/// User-Agent used when `options.overrideUserAgent` is on. This is the
/// original's Windows string. It makes Google treat the window as normal
/// desktop Chrome, which avoids "this browser may not be secure" on sign-in.
const OVERRIDE_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.6723.152 Safari/537.36";

/// Everything that can wake up the main event loop besides window events.
#[derive(Debug)]
enum UserEvent {
    /// Run a player command (from the HTTP API thread).
    Player(PlayerCommand),
    /// Raw JSON message from bridge.js (via `window.ipc.postMessage`).
    Bridge(String),
    /// Tray icon clicked.
    TrayIcon(TrayIconEvent),
    /// Tray menu item chosen.
    Menu(MenuEvent),
    /// A global media key was pressed.
    HotKey(GlobalHotKeyEvent),
    /// Another copy of the app was launched with these arguments.
    SecondInstance(Vec<String>),
    /// Navigate the web view somewhere (used for the Premium redirect).
    LoadUrl(String),
    /// The page title changed.
    TitleChanged(String),
    /// A background lyrics search finished (see [`start_lyrics_search`]).
    LyricsReady {
        video_id: String,
        result: Result<Option<lyrics::Lyrics>, String>,
    },
}

/// What [`on_bridge_message`] tells the event loop to do next.
enum BridgeOutcome {
    Nothing,
    /// A new track started: look up its lyrics.
    NewSong(Box<SongInfo>),
    /// The page (re)loaded and bridge.js is ready: send it the lyrics we
    /// already have, because a reload wipes the page's copy.
    PageReady,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // ---- 1. Single instance -------------------------------------------------
    // If another copy is running, it receives our args and we exit right away.
    let restarted = args.iter().any(|a| a == RESTARTED_FLAG);
    let instance_listener = match instance::acquire(&args, restarted) {
        instance::Lock::Primary(listener) => listener,
        instance::Lock::Secondary => return,
    };

    // Before anything creates the new folders: carry over settings and the
    // login from the old "ai_youtube_music" folders, once.
    config::migrate_legacy_dirs();
    let mut cfg = Config::load();

    // ---- 2. Event loop + routing of OS callbacks into it ---------------------
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // tray-icon / muda / global-hotkey invoke these from OS callbacks; we just
    // forward each one to the event loop so all handling happens in one place.
    {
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
        instance::listen(instance_listener, move |args| {
            let _ = p.send_event(UserEvent::SecondInstance(args));
        });
    }

    // ---- 3. Window + web view -------------------------------------------------
    let window = window::create(&event_loop, &cfg);

    // WebView2 keeps cookies (your Google login), cache, etc. in this folder.
    let data_dir = dirs::data_local_dir()
        .unwrap_or_else(|| ".".into())
        .join(config::APP_DIR_NAME)
        .join("webview");
    let mut web_context = WebContext::new(Some(data_dir));
    let webview = create_webview_with_retry(&window, &cfg, &proxy, &mut web_context);
    restore_zoom(&webview, &cfg);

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

    let media_keys = if cfg.plugin::<ShortcutsConfig>("shortcuts").media_keys {
        MediaKeys::register()
            .map_err(|e| eprintln!("[media-keys] {e}"))
            .ok()
    } else {
        None
    };

    // Shared with the HTTP API thread.
    let now_playing: SharedNowPlaying = Arc::new(Mutex::new(NowPlaying::default()));

    let api_cfg: ApiServerConfig = cfg.plugin("api-server");
    if api_cfg.enabled {
        let p = proxy.clone();
        let started = api_server::start(&api_cfg, now_playing.clone(), move |cmd| {
            let _ = p.send_event(UserEvent::Player(cmd));
        });
        if let Err(e) = started {
            eprintln!("[api-server] {e}");
        }
    }

    // ---- 5. Main loop -----------------------------------------------------------
    let mut saver = window::GeometrySaver::default();
    // Set when the user really wants to quit (tray "Quit"), so the close
    // handler does not just hide the window.
    let mut quitting = false;

    // Synced lyrics: settings, plus finished/in-progress searches by video id,
    // so replaying a song (or reloading the page) does not search again.
    let lyrics_cfg: SyncedLyricsConfig = cfg.plugin("synced-lyrics");
    let mut lyrics_cache: HashMap<String, Value> = HashMap::new();

    event_loop.run(move |event, _target, control_flow| {
        match event {
            Event::NewEvents(StartCause::Init) => {}

            // ---------------- window events ----------------
            Event::WindowEvent { event, window_id, .. } if window_id == window.id() => match event {
                WindowEvent::CloseRequested => {
                    // Original: with a tray, closing only hides the window
                    // (`win.on("close", e => { e.preventDefault(); win.hide(); })`).
                    if tray.is_some() && !quitting {
                        window.set_visible(false);
                    } else {
                        save_now(&mut saver, &window, &webview, &mut cfg);
                        *control_flow = ControlFlow::Exit;
                    }
                }
                WindowEvent::Moved(_) => saver.on_moved(&window),
                // The guard always runs `on_resized` (it records the new size);
                // it is `true` when that size should be saved right away.
                WindowEvent::Resized(_) if saver.on_resized(&window, &mut cfg) => {
                    save_now(&mut saver, &window, &webview, &mut cfg);
                }
                _ => {}
            },

            // ---------------- our own events ----------------
            Event::UserEvent(user_event) => match user_event {
                UserEvent::Player(cmd) => run_command(&cmd, &window, &webview),

                UserEvent::Bridge(raw) => {
                    match on_bridge_message(&raw, &mut cfg, &now_playing, tray.as_ref(), &mut saver) {
                        BridgeOutcome::NewSong(song) if lyrics_cfg.enabled => {
                            start_lyrics_search(&song, &lyrics_cfg, &mut lyrics_cache, &proxy, &webview);
                        }
                        BridgeOutcome::PageReady => {
                            let video_id = now_playing.lock().unwrap().song.as_ref().map(|s| s.video_id.clone());
                            if let Some(payload) = video_id.and_then(|id| lyrics_cache.get(&id)) {
                                push_lyrics(&webview, payload);
                            }
                        }
                        _ => {}
                    }
                }

                UserEvent::LyricsReady { video_id, result } => {
                    let failed = result.is_err();
                    let payload = match result {
                        Ok(found) => {
                            eprintln!("[lyrics] {video_id}: {}", if found.is_some() { "found" } else { "none" });
                            json!({ "videoId": video_id, "state": "done", "lyrics": found, "error": null })
                        }
                        Err(e) => {
                            eprintln!("[lyrics] {video_id}: {e}");
                            json!({ "videoId": video_id, "state": "error", "lyrics": null, "error": e })
                        }
                    };
                    // Only show it if that song is still the one playing.
                    let is_current = now_playing.lock().unwrap().song.as_ref().is_some_and(|s| s.video_id == video_id);
                    if is_current {
                        push_lyrics(&webview, &payload);
                    }
                    // Remember results, but not failures: those are usually
                    // temporary, so the next play of this song searches again.
                    if failed {
                        lyrics_cache.remove(&video_id);
                    } else {
                        lyrics_cache.insert(video_id, payload);
                    }
                }

                UserEvent::TrayIcon(TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }) => {
                    // Original tray.ts click handler.
                    if cfg.options.tray_click_play_pause {
                        run_command(&PlayerCommand::PlayPause, &window, &webview);
                    } else if window.is_visible() {
                        window.set_visible(false);
                    } else {
                        show_window(&window);
                    }
                }
                UserEvent::TrayIcon(_) => {}

                UserEvent::Menu(event) => match tray.as_ref().and_then(|t| t.action_for_menu(&event)) {
                    Some(TrayAction::PlayPause) => run_command(&PlayerCommand::PlayPause, &window, &webview),
                    Some(TrayAction::Next) => run_command(&PlayerCommand::Next, &window, &webview),
                    Some(TrayAction::Previous) => run_command(&PlayerCommand::Previous, &window, &webview),
                    Some(TrayAction::Show) => show_window(&window),
                    Some(TrayAction::Restart) => {
                        save_now(&mut saver, &window, &webview, &mut cfg);
                        restart();
                        *control_flow = ControlFlow::Exit;
                    }
                    Some(TrayAction::Quit) => {
                        quitting = true;
                        save_now(&mut saver, &window, &webview, &mut cfg);
                        *control_flow = ControlFlow::Exit;
                    }
                    None => {}
                },

                UserEvent::HotKey(event) => {
                    if let Some(cmd) = media_keys.as_ref().and_then(|m| m.command_for(&event)) {
                        run_command(&cmd, &window, &webview);
                    }
                }

                UserEvent::SecondInstance(args) => {
                    // Original `second-instance` handler: run a youtubemusic://
                    // command if there is one, otherwise bring the window forward.
                    match protocol::command_from_args(&args) {
                        Some(cmd) => run_command(&cmd, &window, &webview),
                        None => show_window(&window),
                    }
                }

                UserEvent::LoadUrl(url) => {
                    if let Err(e) = webview.load_url(&url) {
                        eprintln!("[webview] load_url failed: {e}");
                    }
                }

                // Original: the window follows the page title unless
                // `options.customWindowTitle` is set.
                UserEvent::TitleChanged(title) if cfg.options.custom_window_title.is_none() => {
                    window.set_title(&title);
                }
                UserEvent::TitleChanged(_) => {}
            },

            Event::LoopDestroyed => save_now(&mut saver, &window, &webview, &mut cfg),
            _ => {}
        }

        // Flush a pending (debounced) config save if its time has come, then
        // sleep until the next deadline, or until something happens.
        if saver.take_due() {
            save_now(&mut saver, &window, &webview, &mut cfg);
        }
        if *control_flow != ControlFlow::Exit {
            *control_flow = match saver.deadline() {
                Some(deadline) => ControlFlow::WaitUntil(deadline),
                None => ControlFlow::Wait,
            };
        }
    });
}

/// Create the web view, retrying for a while if WebView2's data folder is
/// still locked.
///
/// WHY: WebView2 runs helper processes (`msedgewebview2.exe`) that keep the
/// data folder locked for a moment after the previous copy of the app exits.
/// Right after "Restart App", or after a crash, building the web view can
/// fail with `0x800700AA` ("The requested resource is in use"). Waiting a
/// few seconds lets those helpers finish shutting down.
fn create_webview_with_retry(
    window: &Window,
    cfg: &Config,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: &mut WebContext,
) -> WebView {
    const ATTEMPTS: u32 = 20;
    const DELAY: std::time::Duration = std::time::Duration::from_millis(500);
    let mut attempt = 1;
    loop {
        match build_webview(window, cfg, proxy, web_context) {
            Ok(webview) => return webview,
            Err(e) if attempt < ATTEMPTS => {
                eprintln!(
                    "[webview] creation failed (attempt {attempt}/{ATTEMPTS}): {e}; retrying"
                );
                attempt += 1;
                std::thread::sleep(DELAY);
            }
            Err(e) => {
                // Without a web view there is nothing to show. Release builds
                // have no console, so this message only appears in debug runs.
                eprintln!("[webview] giving up: {e}. Is WebView2 Runtime installed?");
                std::process::exit(1);
            }
        }
    }
}

/// Create the web view that shows music.youtube.com inside `window`.
fn build_webview(
    window: &Window,
    cfg: &Config,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: &mut WebContext,
) -> wry::Result<WebView> {
    let ipc_proxy = proxy.clone();
    let nav_proxy = proxy.clone();
    let title_proxy = proxy.clone();

    let mut builder = WebViewBuilder::new_with_web_context(web_context).with_url(cfg.start_url());

    // Ad blocking ("do-not-track" plugin). Registered first so it is in
    // place before YouTube's scripts parse any player data.
    let adblock: AdblockConfig = cfg.plugin("do-not-track");
    if adblock.enabled {
        if adblock.blocker != config::BLOCKER_IN_PLAYER {
            eprintln!(
                "[adblock] blocker mode {:?} is not implemented; using {:?}",
                adblock.blocker,
                config::BLOCKER_IN_PLAYER
            );
        }
        builder = builder.with_initialization_script(include_str!("adblock.js"));
    }

    // Mouse-wheel volume ("precise-volume" plugin). The step size is passed
    // to the script as a global set just before it. `steps()` is a clamped
    // integer, so the generated JS is always a plain number literal.
    let precise_volume: PreciseVolumeConfig = cfg.plugin("precise-volume");
    if precise_volume.enabled {
        let script = format!(
            "window.__ytmScrollVolumeSteps = {};\n{}",
            precise_volume.steps(),
            include_str!("scroll_volume.js")
        );
        builder = builder.with_initialization_script(script);
    }

    // Synced lyrics: settings go to the page as a JSON global (serde_json
    // output is always a safe JS literal), followed by the display script.
    // The search itself happens in Rust (see `start_lyrics_search`).
    let lyrics_cfg: SyncedLyricsConfig = cfg.plugin("synced-lyrics");
    if lyrics_cfg.enabled {
        let settings = json!({
            "showTimeCodes": lyrics_cfg.show_time_codes,
            "defaultTextString": lyrics_cfg.default_text_string,
            "lineEffect": lyrics_cfg.line_effect,
        });
        let script = format!(
            "window.__ytmLyricsConfig = {settings};\n{}",
            include_str!("synced_lyrics.js")
        );
        builder = builder.with_initialization_script(script);
    }

    // Video toggle: same pattern.
    let video_toggle: VideoToggleConfig = cfg.plugin("video-toggle");
    if video_toggle.enabled {
        let settings = json!({
            "hideVideo": video_toggle.hide_video,
            "mode": video_toggle.mode,
            "forceHide": video_toggle.force_hide,
            "align": video_toggle.align,
        });
        let script = format!(
            "window.__ytmVideoToggleConfig = {settings};\n{}",
            include_str!("video_toggle.js")
        );
        builder = builder.with_initialization_script(script);
    }

    builder = builder
        // Our replacement for the original renderer bundle. Runs on every
        // page load before the page's own scripts.
        .with_initialization_script(include_str!("bridge.js"))
        // `backgroundColor: "#000"` in the original, so there is no white flash.
        .with_background_color((0, 0, 0, 255))
        // Let music start without a click (needed for resume-on-start).
        .with_autoplay(true)
        // Right-click > Inspect only in debug builds.
        .with_devtools(cfg!(debug_assertions))
        // Ctrl+scroll, Ctrl+= / Ctrl+- / Ctrl+0 and pinch-to-zoom. wry turns
        // these off by default; the original offered the same shortcuts
        // through its View menu ("zoomIn" / "zoomOut" / "resetZoom" roles).
        .with_hotkeys_zoom(true)
        // JS -> Rust messages from bridge.js.
        .with_ipc_handler(move |req| {
            // Only trust messages from YouTube Music itself, not from
            // Google sign-in pages, ads or other frames.
            if req.uri().host() == Some("music.youtube.com") {
                let _ = ipc_proxy.send_event(UserEvent::Bridge(req.into_body()));
            }
        })
        // Original `will-redirect` handler: YouTube sometimes redirects
        // signed-out users to the Premium sales page; go to sign-in instead.
        .with_navigation_handler(move |url| {
            if is_premium_page(&url) {
                let _ = nav_proxy.send_event(UserEvent::LoadUrl(LOGIN_URL.to_owned()));
                return false; // cancel this navigation
            }
            true
        })
        .with_document_title_changed_handler(move |title| {
            let _ = title_proxy.send_event(UserEvent::TitleChanged(title));
        });

    if cfg.options.override_user_agent {
        // SIMPLIFICATION: the original also restored the real User-Agent for
        // requests to accounts.google.com; wry cannot rewrite headers per request.
        builder = builder.with_user_agent(OVERRIDE_USER_AGENT);
    }

    #[cfg(windows)]
    {
        use wry::WebViewBuilderExtWindows;
        if let Some(args) = browser_args(cfg) {
            builder = builder.with_additional_browser_args(args);
        }
    }

    builder.build(window)
}

/// Extra Chromium switches for WebView2 (Windows only).
///
/// The original passes these to Electron's Chromium with
/// `app.commandLine.appendSwitch(...)`. Setting any additional args replaces
/// wry's defaults, so those defaults are repeated here.
#[cfg(windows)]
fn browser_args(cfg: &Config) -> Option<String> {
    let mut extra = Vec::new();
    if cfg.options.disable_hardware_acceleration {
        extra.push("--disable-gpu".to_owned());
    }
    let proxy = cfg.options.proxy.trim();
    if !proxy.is_empty() {
        // Refuse values with whitespace or quotes: they could sneak extra
        // switches into the browser command line.
        if proxy.chars().any(|c| c.is_whitespace() || c == '"') {
            eprintln!("[config] ignoring invalid options.proxy value");
        } else {
            extra.push(format!("--proxy-server={proxy}"));
        }
    }
    if extra.is_empty() {
        return None;
    }
    // wry's own default switches (see wry's WebViewBuilderExtWindows docs).
    let mut args =
        vec!["--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection".to_owned()];
    args.extend(extra);
    Some(args.join(" "))
}

/// True for `https://*.youtube.com/premium`.
fn is_premium_page(raw: &str) -> bool {
    url::Url::parse(raw).is_ok_and(|u| {
        u.host_str()
            .is_some_and(|h| h == "youtube.com" || h.ends_with(".youtube.com"))
            && u.path() == "/premium"
    })
}

/// Perform a player command. Fullscreen also needs the native window to change.
fn run_command(cmd: &PlayerCommand, window: &Window, webview: &WebView) {
    if let PlayerCommand::SetFullscreen(on) = cmd {
        window.set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
    }
    if let Err(e) = webview.evaluate_script(&cmd.to_js()) {
        eprintln!("[webview] evaluate_script failed: {e}");
    }
}

/// Show, un-minimize and focus the window (`win.restore(); win.show(); win.focus()`).
fn show_window(window: &Window) {
    window.set_visible(true);
    window.set_minimized(false);
    window.set_focus();
}

/// Handle one message from bridge.js. This is the Rust side of the original
/// `ipcMain.on("peard:video-src-changed" | "peard:play-or-paused" | "peard:time-changed")`
/// handlers in song-info.ts.
fn on_bridge_message(
    raw: &str,
    cfg: &mut Config,
    now_playing: &SharedNowPlaying,
    tray: Option<&Tray>,
    saver: &mut window::GeometrySaver,
) -> BridgeOutcome {
    let msg = match BridgeMessage::parse(raw) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("[bridge] bad message ({e}): {:.200}", raw);
            return BridgeOutcome::Nothing;
        }
    };
    let mut now = now_playing.lock().unwrap();
    match msg {
        BridgeMessage::Ready => {
            eprintln!("[bridge] player found");
            return BridgeOutcome::PageReady;
        }

        BridgeMessage::VideoSrcChanged { player_response } => {
            let podcast_artist = cfg.options.use_podcast_participant_as_artist;
            if let Some(song) = SongInfo::from_player_response(&player_response, podcast_artist) {
                eprintln!("[song] {} - {}", song.artist, song.title);
                // Remember the song for `resumeOnStart`. The original stores the
                // full canonical URL; ours drops the `&...` part (same as `song.url`).
                if !song.url.is_empty() && cfg.url != song.url {
                    cfg.url = song.url.clone();
                    saver.request_save();
                }
                now.song = Some(song.clone());
                if let Some(t) = tray {
                    t.update(now.song.as_ref());
                }
                return BridgeOutcome::NewSong(Box::new(song));
            }
        }

        BridgeMessage::PlayOrPaused {
            is_paused,
            elapsed_seconds,
        } => {
            if let Some(song) = now.song.as_mut() {
                song.is_paused = Some(is_paused);
                song.elapsed_seconds = elapsed_seconds;
            }
            if let Some(t) = tray {
                t.update(now.song.as_ref());
            }
        }

        // The original tray ignores TimeChanged, so we only update the cache.
        BridgeMessage::TimeChanged { seconds } => {
            if let Some(song) = now.song.as_mut() {
                song.elapsed_seconds = seconds;
            }
        }

        BridgeMessage::State { state } => now.player = state,

        // The video-toggle switch was flipped: remember it in config.json.
        BridgeMessage::VideoToggleHideVideo { hide_video } => {
            let mut vt: VideoToggleConfig = cfg.plugin("video-toggle");
            if vt.hide_video != hide_video {
                vt.hide_video = hide_video;
                cfg.set_plugin("video-toggle", &vt);
                saver.request_save();
            }
        }
    }
    BridgeOutcome::Nothing
}

/// Most lyrics results kept in memory. Each is a few KB; the cap only
/// matters for very long listening sessions.
const LYRICS_CACHE_LIMIT: usize = 200;

/// Look up lyrics for a new song.
///
/// If this video was already searched (or a search is running), resend that
/// result. Otherwise show "loading" and start a search on a background thread.
/// The thread posts [`UserEvent::LyricsReady`] when done, because only the
/// main thread may touch the web view.
fn start_lyrics_search(
    song: &SongInfo,
    cfg: &SyncedLyricsConfig,
    cache: &mut HashMap<String, Value>,
    proxy: &EventLoopProxy<UserEvent>,
    webview: &WebView,
) {
    if song.video_id.is_empty() {
        return;
    }
    if let Some(payload) = cache.get(&song.video_id) {
        push_lyrics(webview, payload);
        return;
    }
    if cache.len() >= LYRICS_CACHE_LIMIT {
        cache.clear();
    }

    let loading =
        json!({ "videoId": song.video_id, "state": "loading", "lyrics": null, "error": null });
    push_lyrics(webview, &loading);
    cache.insert(song.video_id.clone(), loading);

    let query = lyrics::LyricsQuery {
        title: song.title.clone(),
        alternative_title: song.alternative_title.clone(),
        artist: song.artist.clone(),
        album: song.album.clone(),
        duration_secs: song.song_duration,
        tags: song.tags.clone(),
    };
    let show_inexact = cfg.show_lyrics_even_if_inexact;
    let video_id = song.video_id.clone();
    let proxy = proxy.clone();
    let spawned = std::thread::Builder::new()
        .name("lyrics".into())
        .spawn(move || {
            let result = lyrics::search(&query, show_inexact);
            let _ = proxy.send_event(UserEvent::LyricsReady { video_id, result });
        });
    if let Err(e) = spawned {
        eprintln!("[lyrics] could not start search thread: {e}");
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

/// Save from inside the event loop: first fold the debounced window
/// position into the config (see `GeometrySaver::commit`), then write it.
fn save_now(
    saver: &mut window::GeometrySaver,
    window: &Window,
    webview: &WebView,
    cfg: &mut Config,
) {
    saver.commit(window, cfg);
    capture_zoom(webview, cfg);
    save_config(cfg);
}

/// Copy the web view's current zoom into the config.
///
/// WebView2 changes zoom by itself (Ctrl+scroll etc.) and wry has no "zoom
/// changed" callback, so instead of tracking changes we read the current
/// value whenever the config is about to be saved: on every debounced
/// save, and when quitting.
#[cfg(windows)]
fn capture_zoom(webview: &WebView, cfg: &mut Config) {
    use wry::WebViewExtWindows;
    // The COM getter writes its result through an out-pointer (C style).
    let mut zoom = 1.0_f64;
    // SAFETY: `&mut zoom` is a valid, writable f64 for the duration of the
    // call. The controller is owned by wry, and we are on the UI thread that
    // created it, as WebView2 requires.
    if unsafe { webview.controller().ZoomFactor(&mut zoom) }.is_ok() {
        cfg.options.zoom_factor = zoom;
    }
}

/// Other platforms: wry cannot read the zoom there, so keep the saved value.
#[cfg(not(windows))]
fn capture_zoom(_webview: &WebView, _cfg: &mut Config) {}

/// Apply the saved zoom right after the web view is created.
fn restore_zoom(webview: &WebView, cfg: &Config) {
    let zoom = cfg.zoom();
    if zoom != 1.0
        && let Err(e) = webview.zoom(zoom)
    {
        eprintln!("[webview] could not restore zoom {zoom}: {e}");
    }
}

fn save_config(cfg: &Config) {
    if let Err(e) = cfg.save() {
        eprintln!("[config] failed to save {}: {e}", Config::path().display());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premium_detection() {
        assert!(is_premium_page("https://www.youtube.com/premium"));
        assert!(is_premium_page("https://music.youtube.com/premium?x=1"));
        assert!(!is_premium_page("https://music.youtube.com/"));
        assert!(!is_premium_page("https://evil-youtube.com/premium"));
    }
}
