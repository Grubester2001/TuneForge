//! The web views: music.youtube.com (creation, injected scripts, navigation
//! rules and zoom), and the station tabs' ([`create_stations`]).
//!
//! ORIGIN: the `BrowserWindow` / `webContents` setup in `src/index.ts`.

use crate::UserEvent;
use serde_json::{Value, json};
use std::time::Duration;
use tao::event_loop::EventLoopProxy;
use tao::window::Window;
use tuneforge::config::{
    self, AdblockConfig, Config, CrossfadeConfig, DownloaderConfig, EqualizerConfig,
    PlaybackSpeedConfig, PreciseVolumeConfig, SkipSilencesConfig, SponsorBlockConfig,
    SyncedLyricsConfig, VideoToggleConfig, VisualizerConfig,
};
use tuneforge::jellyfin;
use tuneforge::mini_player::{self, MiniCommand};
use tuneforge::tabs::{self, StationRoute, Tab};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

/// Where the original sends you instead of the YouTube Premium upsell page
/// (index.ts `will-redirect` handler). Copied verbatim from the bundle.
const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26next%3Dhttps%253A%252F%252Fmusic.youtube.com%252F";

/// User-Agent used when `options.overrideUserAgent` is on. This is the
/// original's Windows string. It makes Google treat the window as normal
/// desktop Chrome, which avoids "this browser may not be secure" on sign-in.
const OVERRIDE_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.6723.152 Safari/537.36";

/// Create the web view, retrying for a while if WebView2's data folder is
/// still locked.
///
/// WHY: WebView2 runs helper processes (`msedgewebview2.exe`) that keep the
/// data folder locked for a moment after the previous copy of the app exits.
/// Right after "Restart App", or after a crash, building the web view can
/// fail with `0x800700AA` ("The requested resource is in use"). Waiting a
/// few seconds lets those helpers finish shutting down.
///
/// # Errors
///
/// Returns the last error once every attempt (10 s in total) has failed.
pub fn create_with_retry(
    window: &Window,
    cfg: &Config,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: &mut WebContext,
) -> wry::Result<WebView> {
    const ATTEMPTS: u32 = 20;
    const DELAY: Duration = Duration::from_millis(500);
    let mut attempt = 1;
    loop {
        match build(window, cfg, proxy, web_context) {
            Ok(webview) => return Ok(webview),
            Err(e) if attempt < ATTEMPTS => {
                eprintln!(
                    "[webview] creation failed (attempt {attempt}/{ATTEMPTS}): {e}; retrying"
                );
                attempt += 1;
                std::thread::sleep(DELAY);
            }
            Err(e) => return Err(e),
        }
    }
}

/// Whether `error` means WebView2's profile folder is still in use
/// (`0x800700AA`), see `tuneforge::profile_lock`.
pub fn is_profile_in_use(error: &wry::Error) -> bool {
    #[cfg(windows)]
    {
        if let wry::Error::WebView2Error(webview2_com::Error::WindowsError(e)) = error {
            return tuneforge::profile_lock::is_profile_in_use(e.code().0);
        }
    }
    let _ = error;
    false
}

/// A page script preceded by its settings as a JSON global:
/// `window.<global> = {...};\n<script>`. serde_json output is always a safe
/// JS literal, so settings cannot inject code.
fn with_settings(global: &str, settings: &Value, script: &str) -> String {
    format!("window.{global} = {settings};\n{script}")
}

/// Create the web view that shows music.youtube.com inside `window`.
fn build(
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
    // In "With blocklists" mode it runs as well: it does the job of the
    // lists' YouTube scriptlets (`json-prune`), which the engine cannot run
    // (see src/blocklist.rs).
    let adblock: AdblockConfig = cfg.plugin("do-not-track");
    if adblock.enabled {
        if adblock.blocker != config::BLOCKER_IN_PLAYER
            && adblock.blocker != config::BLOCKER_WITH_BLOCKLISTS
        {
            eprintln!(
                "[adblock] unknown blocker mode {:?}; using {:?}",
                adblock.blocker,
                config::BLOCKER_IN_PLAYER
            );
        }
        builder = builder.with_initialization_script(include_str!("adblock.js"));
    }

    // Exact volume steps ("precise-volume" plugin): settings as a JSON global.
    let precise_volume: PreciseVolumeConfig = cfg.plugin("precise-volume");
    if precise_volume.enabled {
        let settings = json!({
            "steps": precise_volume.steps(),
            "arrowsShortcut": precise_volume.arrows_shortcut,
            "savedVolume": precise_volume.saved_volume,
        });
        builder = builder.with_initialization_script(with_settings(
            "__ytmPreciseVolumeConfig",
            &settings,
            include_str!("scroll_volume.js"),
        ));
    }

    // Synced lyrics: settings, then the display script. The search itself
    // happens in Rust (see `App::start_lyrics_search` in main.rs).
    let lyrics_cfg: SyncedLyricsConfig = cfg.plugin("synced-lyrics");
    if lyrics_cfg.enabled {
        let settings = json!({
            "showTimeCodes": lyrics_cfg.show_time_codes,
            "defaultTextString": lyrics_cfg.default_text_string,
            "lineEffect": lyrics_cfg.line_effect,
        });
        builder = builder.with_initialization_script(with_settings(
            "__ytmLyricsConfig",
            &settings,
            include_str!("synced_lyrics.js"),
        ));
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
        builder = builder.with_initialization_script(with_settings(
            "__ytmVideoToggleConfig",
            &settings,
            include_str!("video_toggle.js"),
        ));
    }

    // The audio graph (equalizer), and the plugins that listen to it or
    // fade it. The graph is only injected when one of them needs it.
    let equalizer: EqualizerConfig = cfg.plugin("equalizer");
    let visualizer: VisualizerConfig = cfg.plugin("visualizer");
    let crossfade: CrossfadeConfig = cfg.plugin("crossfade");
    let silences: SkipSilencesConfig = cfg.plugin("skip-silences");
    if equalizer.enabled || visualizer.enabled || crossfade.enabled || silences.enabled {
        let filters = if equalizer.enabled {
            equalizer.active_filters()
        } else {
            Vec::new()
        };
        builder = builder.with_initialization_script(with_settings(
            "__ytmEqualizerConfig",
            &json!({ "filters": filters }),
            include_str!("audio.js"),
        ));
    }
    if visualizer.enabled {
        builder = builder.with_initialization_script(with_settings(
            "__ytmVisualizerConfig",
            &json!({ "type": visualizer.kind }),
            include_str!("visualizer.js"),
        ));
    }
    if crossfade.enabled {
        let settings = json!({
            "fadeInDuration": crossfade.fade_in_duration,
            "fadeOutDuration": crossfade.fade_out_duration,
            "fadeScaling": crossfade.fade_scaling,
        });
        builder = builder.with_initialization_script(with_settings(
            "__ytmCrossfadeConfig",
            &settings,
            include_str!("crossfade.js"),
        ));
    }
    if silences.enabled {
        builder = builder.with_initialization_script(with_settings(
            "__ytmSkipSilencesConfig",
            &json!({ "onlySkipBeginning": silences.only_skip_beginning }),
            include_str!("skip_silences.js"),
        ));
    }

    // Playback speed: the button in the player bar; no settings.
    if cfg.plugin::<PlaybackSpeedConfig>("playback-speed").enabled {
        builder = builder.with_initialization_script(include_str!("playback_speed.js"));
    }

    // SponsorBlock: the skipping half; Rust looks the segments up.
    if cfg.plugin::<SponsorBlockConfig>("sponsorblock").enabled {
        builder = builder.with_initialization_script(include_str!("sponsorblock.js"));
    }

    // Downloader: the notice that shows download progress and results.
    if cfg.plugin::<DownloaderConfig>("downloader").enabled {
        builder = builder.with_initialization_script(include_str!("toast.js"));
    }

    // Colour scheme and custom CSS themes, from the first paint. Menu changes
    // are applied live by main.rs (`App::apply_theme`).
    let css = tuneforge::themes::page_css(cfg.options.color_theme, &cfg.options.themes);
    if !css.is_empty() {
        builder = builder.with_initialization_script(tuneforge::themes::style_script(&css));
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
        builder.build(window)
    }
    // Linux: WebKitGTK is a GTK widget, so it goes into the window's GTK
    // container (below the menu bar), not onto a raw window handle.
    #[cfg(not(windows))]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let container = window
            .default_vbox()
            .ok_or(wry::Error::UnsupportedWindowHandle)?;
        builder.build_gtk(container)
    }
}

/// The answer to a request for one of the Jellyfin player's files: the file,
/// or 404 Not Found.
fn jellyfin_file(path: &str) -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    let builder = wry::http::Response::builder();
    let response = match jellyfin::serve(path) {
        Some(file) => builder
            .header(wry::http::header::CONTENT_TYPE, file.content_type)
            .body(file.body),
        None => builder
            .status(wry::http::StatusCode::NOT_FOUND)
            .body(std::borrow::Cow::Borrowed(&b"Not found"[..])),
    };
    // Only a header that is not valid HTTP fails, and these are constants.
    response.unwrap_or_default()
}

/// Create the web view of the station tabs (Pandora, iHeartRadio, Seeburg
/// 1000, Amazon Music, Spotify and the Jellyfin player; see `tuneforge::tabs`),
/// showing `url`, in the same browser profile as YouTube Music.
///
/// Every station's page script is registered: each returns early on the
/// other sites, so switching station is only a navigation. Only pages of
/// these sites may send messages, and only they show in the view:
/// other links open in the default browser ([`tabs::station_route`]), and
/// pop-up windows load in the view or the browser instead.
///
/// WebView2 shares one browser among the views of a profile, so its
/// browser switches must be YouTube Music's own ([`browser_args`]): other
/// switches fail with `0x8007139F` ("not in the correct state").
///
/// On Windows it is a child view the app sizes itself ([`fill_window`]):
/// YouTube Music's full-window view already handles the window's resizing.
/// On Linux it goes into the window's GTK box, where a hidden view gives
/// its space to the shown one.
///
/// # Errors
///
/// Returns wry's error if the web view cannot be created.
pub fn create_stations(
    window: &Window,
    cfg: &Config,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: &mut WebContext,
    url: &str,
) -> wry::Result<WebView> {
    let ipc_proxy = proxy.clone();
    let popup_proxy = proxy.clone();
    let mut builder = WebViewBuilder::new_with_web_context(web_context)
        .with_url(url)
        .with_background_color((0, 0, 0, 255))
        // Seeburg 1000 starts its stream without a click.
        .with_autoplay(true)
        .with_devtools(cfg!(debug_assertions))
        // Ctrl+scroll and Ctrl+= / Ctrl+- / Ctrl+0, as on YouTube Music.
        .with_hotkeys_zoom(true)
        // The Jellyfin player's own files (`tuneforge::jellyfin`).
        .with_custom_protocol(jellyfin::SCHEME.into(), |_id, request| {
            jellyfin_file(request.uri().path())
        })
        .with_ipc_handler(move |req| {
            // The Jellyfin page first: on Windows its host is also a station's.
            let event = if jellyfin::is_page(&req.uri().to_string()) {
                UserEvent::JellyfinPage(req.into_body())
            } else if req.uri().host().and_then(Tab::station_for_host).is_some() {
                UserEvent::StationBridge(req.into_body())
            } else {
                return;
            };
            let _ = ipc_proxy.send_event(event);
        })
        // Top-level page loads; `false` cancels one.
        .with_navigation_handler(|url| match tabs::station_route(&url) {
            StationRoute::Stay => true,
            StationRoute::Browser => {
                open_in_browser(&url);
                false
            }
            StationRoute::Ignore => false,
        })
        // `target="_blank"` links and `window.open`: never another window.
        .with_new_window_req_handler(move |url, _features| {
            match tabs::station_route(&url) {
                StationRoute::Stay => {
                    let _ = popup_proxy.send_event(UserEvent::StationLoadUrl(url));
                }
                StationRoute::Browser => open_in_browser(&url),
                StationRoute::Ignore => {}
            }
            NewWindowResponse::Deny
        });
    for tab in Tab::STATIONS {
        builder = builder.with_initialization_script(tabs::bridge_script(tab));
    }

    #[cfg(windows)]
    {
        use wry::WebViewBuilderExtWindows;
        if let Some(args) = browser_args(cfg) {
            builder = builder.with_additional_browser_args(args);
        }
        builder
            .with_bounds(window_bounds(window))
            .build_as_child(window)
    }
    #[cfg(not(windows))]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let _ = cfg;
        let container = window
            .default_vbox()
            .ok_or(wry::Error::UnsupportedWindowHandle)?;
        builder.build_gtk(container)
    }
}

/// Create the mini player's web view in its own `window`, showing
/// [`mini_player::page`]. Its messages (buttons, "ready") come back as
/// [`UserEvent::MiniPlayer`].
///
/// It shares YouTube Music's browser profile and switches ([`browser_args`]),
/// as WebView2 needs for views of one profile, though it only loads the
/// covers.
///
/// # Errors
///
/// Returns wry's error if the web view cannot be created.
pub fn create_mini_player(
    window: &Window,
    cfg: &Config,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: &mut WebContext,
) -> wry::Result<WebView> {
    let ipc_proxy = proxy.clone();
    let background = if cfg.options.color_theme.is_dark() {
        (3, 3, 3, 255)
    } else {
        (255, 255, 255, 255)
    };
    let builder = WebViewBuilder::new_with_web_context(web_context)
        .with_html(mini_player::page(cfg))
        .with_background_color(background)
        .with_devtools(cfg!(debug_assertions))
        .with_ipc_handler(move |req| {
            if let Some(command) = MiniCommand::parse(req.body()) {
                let _ = ipc_proxy.send_event(UserEvent::MiniPlayer(command));
            }
        });

    #[cfg(windows)]
    {
        use wry::WebViewBuilderExtWindows;
        let builder = match browser_args(cfg) {
            Some(args) => builder.with_additional_browser_args(args),
            None => builder,
        };
        builder.build(window)
    }
    #[cfg(not(windows))]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let container = window
            .default_vbox()
            .ok_or(wry::Error::UnsupportedWindowHandle)?;
        builder.build_gtk(container)
    }
}

/// Hand `url` to the system's default browser (or mail app), logging a failure.
fn open_in_browser(url: &str) {
    if let Err(e) = open::that_detached(url) {
        eprintln!("[stations] could not open {url} in the browser: {e}");
    }
}

/// The window's whole client area, in physical pixels.
#[cfg(windows)]
fn window_bounds(window: &Window) -> wry::Rect {
    let size = window.inner_size();
    wry::Rect {
        position: wry::dpi::PhysicalPosition::new(0, 0).into(),
        size: wry::dpi::PhysicalSize::new(size.width, size.height).into(),
    }
}

/// Size a child view (the stations) to the window's client area, after the
/// window was resized. A minimized window reports zero, which is skipped so
/// the page keeps its layout. Linux: GTK sizes the view, nothing to do.
pub fn fill_window(webview: &WebView, window: &Window) {
    #[cfg(windows)]
    {
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        if let Err(e) = webview.set_bounds(window_bounds(window)) {
            eprintln!("[webview] cannot size the stations view: {e}");
        }
    }
    #[cfg(not(windows))]
    let _ = (webview, window);
}

/// Extra Chromium switches for WebView2 (Windows only).
///
/// The original passes these to Electron's Chromium with
/// `app.commandLine.appendSwitch(...)`. Setting any additional args replaces
/// wry's defaults, so those defaults are repeated here.
///
/// With `options.systemMediaControls` on, Chromium's own link between the
/// page's media session and the OS media controls is switched off
/// (`HardwareMediaKeyHandling`), so TuneForge's entry (src/media_session.rs) is
/// the only one instead of the song showing up twice.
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
    let own_media_controls = cfg.options.system_media_controls;
    if extra.is_empty() && !own_media_controls {
        return None;
    }
    // wry's own default switches (see wry's WebViewBuilderExtWindows docs).
    let mut disabled =
        String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection");
    if own_media_controls {
        disabled.push_str(",HardwareMediaKeyHandling");
    }
    let mut args = vec![disabled];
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

/// Copy the web view's current zoom into the config.
///
/// WebView2 changes zoom by itself (Ctrl+scroll etc.) and wry has no "zoom
/// changed" callback, so instead of tracking changes we read the current
/// value whenever the config is about to be saved: on every debounced
/// save, and when quitting.
#[cfg(windows)]
pub fn capture_zoom(webview: &WebView, cfg: &mut Config) {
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

/// Linux: WebKitGTK's zoom level (the same scale, 1.0 = 100 %).
#[cfg(not(windows))]
pub fn capture_zoom(webview: &WebView, cfg: &mut Config) {
    use webkit2gtk::WebViewExt;
    use wry::WebViewExtUnix;
    cfg.options.zoom_factor = webview.webview().zoom_level();
}

/// Why the page stopped working (WebView2's `ProcessFailed` event).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageFailure {
    /// The page's process hangs. It may still recover.
    Unresponsive,
    /// The page's process crashed or was killed. A reload brings it back.
    Crashed,
    /// WebView2's main process exited. The web view is dead; only a
    /// relaunch helps.
    BrowserGone,
}

/// Report failed page loads ([`UserEvent::LoadFailed`]) and crashed or hung
/// page processes ([`UserEvent::PageFailed`]) to the event loop.
///
/// ORIGIN: the original's `did-fail-load` and `render-process-gone`
/// handlers. wry has no callbacks for these, so this subscribes to the
/// WebView2 events directly.
///
/// # Errors
///
/// Returns the COM error if WebView2 refuses the subscription.
#[cfg(windows)]
pub fn watch_failures(
    webview: &WebView,
    proxy: &EventLoopProxy<UserEvent>,
) -> windows_core::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
        COREWEBVIEW2_WEB_ERROR_STATUS, COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED,
    };
    use webview2_com::{NavigationCompletedEventHandler, ProcessFailedEventHandler};
    use wry::WebViewExtWindows;

    let core = webview.webview();
    // WebView2 hands back a token for unsubscribing; we never unsubscribe.
    let mut token = 0_i64;

    let load_proxy = proxy.clone();
    let on_navigation = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut ok = windows_core::BOOL::default();
        let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
        // SAFETY: both are valid, writable locals for the duration of each
        // call, and WebView2 calls this handler on the UI thread that owns
        // `args`.
        unsafe {
            args.IsSuccess(&mut ok)?;
            args.WebErrorStatus(&mut status)?;
        }
        // "Canceled" is not a failure: our own Premium redirect and an
        // interrupted navigation report it (the original skips code -3,
        // ERR_ABORTED, for the same reason).
        if !ok.as_bool() && status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
            let _ = load_proxy.send_event(UserEvent::LoadFailed {
                status: status.0,
                url: None,
            });
        }
        Ok(())
    }));

    let fail_proxy = proxy.clone();
    let on_process_failed = ProcessFailedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        // SAFETY: as above.
        unsafe { args.ProcessFailedKind(&mut kind)? };
        let failure = match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                PageFailure::Unresponsive
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => PageFailure::Crashed,
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => PageFailure::BrowserGone,
            // GPU, utility and frame processes: WebView2 restarts those itself.
            _ => return Ok(()),
        };
        let _ = fail_proxy.send_event(UserEvent::PageFailed(failure));
        Ok(())
    }));

    // SAFETY: `core` is the live ICoreWebView2 owned by wry, we are on its UI
    // thread, and `token` is a valid out-pointer for each call.
    unsafe {
        core.add_NavigationCompleted(&on_navigation, &mut token)?;
        core.add_ProcessFailed(&on_process_failed, &mut token)?;
    }
    Ok(())
}

/// Linux: the same through WebKitGTK's signals: `load-failed` (a page
/// load, skipping cancelled ones such as the Premium redirect),
/// `web-process-terminated` (crashed or killed), and the page process
/// stopping to respond.
#[cfg(not(windows))]
pub fn watch_failures(
    webview: &WebView,
    proxy: &EventLoopProxy<UserEvent>,
) -> Result<(), std::convert::Infallible> {
    use webkit2gtk::{NetworkError, PolicyError, WebViewExt};
    use wry::WebViewExtUnix;

    let view = webview.webview();
    let load_proxy = proxy.clone();
    view.connect_load_failed(move |_, _, failed_url, error| {
        let cancelled = error.matches(NetworkError::Cancelled)
            || error.matches(PolicyError::FrameLoadInterruptedByPolicyChange);
        if cancelled {
            return false;
        }
        // WebKit errors have no number like WebView2's; the message says it.
        eprintln!("[webview] {error}");
        let _ = load_proxy.send_event(UserEvent::LoadFailed {
            status: 0,
            url: Some(failed_url.to_owned()),
        });
        // true: handled, so WebKit does not load its own error page, which
        // would replace TuneForge's offline page.
        true
    });
    let crash_proxy = proxy.clone();
    view.connect_web_process_terminated(move |_, _| {
        let _ = crash_proxy.send_event(UserEvent::PageFailed(PageFailure::Crashed));
    });
    let hang_proxy = proxy.clone();
    view.connect_is_web_process_responsive_notify(move |view| {
        if !view.is_web_process_responsive() {
            let _ = hang_proxy.send_event(UserEvent::PageFailed(PageFailure::Unresponsive));
        }
    });
    Ok(())
}

/// The page's cookies for music.youtube.com, or why they could not be read.
pub type CookieResult = Result<Vec<tuneforge::cookies::Cookie>, String>;

/// Read the page's cookies for music.youtube.com (the signed-in session,
/// see `tuneforge::cookies`) and call `on_ready` with them. The browser answers
/// later, on this (the UI) thread.
#[cfg(windows)]
pub fn youtube_cookies(webview: &WebView, on_ready: impl FnOnce(CookieResult) + 'static) {
    use webview2_com::GetCookiesCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_2;
    use windows_core::{HSTRING, Interface};
    use wry::WebViewExtWindows;

    let handler = GetCookiesCompletedHandler::create(Box::new(move |status, list| {
        let cookies = status
            .and_then(|()| list.map_or(Ok(Vec::new()), |list| read_cookie_list(&list)))
            .map_err(|e| e.message());
        on_ready(cookies);
        Ok(())
    }));
    let url = HSTRING::from(tuneforge::cookies::YOUTUBE_MUSIC_URL);
    // SAFETY: called on the UI thread that owns the web view; `url` and
    // `handler` live until `GetCookies` returns, and WebView2 keeps its own
    // reference to the handler until it has called it.
    let asked = unsafe {
        webview
            .webview()
            .cast::<ICoreWebView2_2>()
            .and_then(|core| core.CookieManager())
            .and_then(|manager| manager.GetCookies(&url, &handler))
    };
    if let Err(e) = asked {
        eprintln!("[downloader] cannot ask for the sign-in cookies: {e}");
    }
}

/// The cookies in a WebView2 cookie list.
#[cfg(windows)]
fn read_cookie_list(
    list: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2CookieList,
) -> windows_core::Result<Vec<tuneforge::cookies::Cookie>> {
    use webview2_com::take_pwstr;
    use windows_core::{BOOL, PWSTR};

    let mut count = 0_u32;
    // SAFETY: `count` is a valid, writable local; WebView2 calls the
    // completion handler (and so this) on the UI thread that owns `list`.
    unsafe { list.Count(&mut count)? };
    let mut cookies = Vec::with_capacity(count as usize);
    for index in 0..count {
        // SAFETY: as above; `index` is below `count`. Each getter writes a
        // string WebView2 allocated, which `take_pwstr` copies and frees.
        let cookie = unsafe {
            let cookie = list.GetValueAtIndex(index)?;
            let text = |get: &dyn Fn(*mut PWSTR) -> windows_core::Result<()>| {
                let mut value = PWSTR::null();
                get(&mut value).map(|()| take_pwstr(value))
            };
            let flag = |get: &dyn Fn(*mut BOOL) -> windows_core::Result<()>| {
                let mut value = BOOL::default();
                get(&mut value).map(|()| value.as_bool())
            };
            let mut expires = 0.0_f64;
            cookie.Expires(&mut expires)?;
            let session = flag(&|v| cookie.IsSession(v))?;
            tuneforge::cookies::Cookie {
                domain: text(&|v| cookie.Domain(v))?,
                path: text(&|v| cookie.Path(v))?,
                name: text(&|v| cookie.Name(v))?,
                value: text(&|v| cookie.Value(v))?.into(),
                secure: flag(&|v| cookie.IsSecure(v))?,
                http_only: flag(&|v| cookie.IsHttpOnly(v))?,
                // Whole seconds are what cookies.txt holds.
                expires: (!session).then_some(expires as i64),
            }
        };
        cookies.push(cookie);
    }
    Ok(cookies)
}

/// Linux: the same through WebKitGTK's cookie manager.
#[cfg(not(windows))]
pub fn youtube_cookies(webview: &WebView, on_ready: impl FnOnce(CookieResult) + 'static) {
    use webkit2gtk::{CookieManagerExt, WebContextExt, WebViewExt};
    use wry::WebViewExtUnix;

    let Some(manager) = webview
        .webview()
        .context()
        .and_then(|context| context.cookie_manager())
    else {
        on_ready(Err("the web view has no cookie manager".into()));
        return;
    };
    manager.cookies(
        tuneforge::cookies::YOUTUBE_MUSIC_URL,
        None::<&webkit2gtk::gio::Cancellable>,
        move |result| {
            let cookies = result.map_err(|e| e.to_string()).map(|list| {
                list.into_iter()
                    .filter_map(|mut cookie| {
                        Some(tuneforge::cookies::Cookie {
                            domain: cookie.domain()?.to_string(),
                            path: cookie.path()?.to_string(),
                            name: cookie.name()?.to_string(),
                            value: cookie.value()?.to_string().into(),
                            secure: cookie.is_secure(),
                            http_only: cookie.is_http_only(),
                            expires: cookie.expires().map(|t| t.to_unix()),
                        })
                    })
                    .collect()
            });
            on_ready(cookies);
        },
    );
}

/// The filter engine, once a background thread has built it. Until then
/// (and if building fails) nothing is blocked.
pub type SharedBlocklist = std::sync::Arc<std::sync::OnceLock<tuneforge::blocklist::Blocklist>>;

/// Block ad and tracker requests matching the filter lists
/// ("With blocklists" mode of the ad blocker).
///
/// ORIGIN: Ghostery's `enableBlockingInSession`, which hooks Electron's
/// `webRequest`. Here WebView2 reports every request (`WebResourceRequested`)
/// and a blocked one gets an empty 403 answer instead of reaching the network.
/// Page loads themselves are never blocked.
///
/// # Errors
///
/// Returns the COM error if WebView2 refuses the subscription.
#[cfg(windows)]
pub fn block_requests(webview: &WebView, blocklist: SharedBlocklist) -> windows_core::Result<()> {
    use tuneforge::blocklist::ResourceKind;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST,
        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, ICoreWebView2_22,
    };
    use webview2_com::{WebResourceRequestedEventHandler, take_pwstr};
    use windows_core::{HSTRING, Interface, PWSTR};
    use wry::WebViewExtWindows;

    let kind = |context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT| match context {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => ResourceKind::Document,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => ResourceKind::Script,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => ResourceKind::Stylesheet,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => ResourceKind::Image,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => ResourceKind::Font,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => ResourceKind::Media,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST => ResourceKind::Xhr,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => ResourceKind::Fetch,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => ResourceKind::WebSocket,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => ResourceKind::Ping,
        _ => ResourceKind::Other,
    };

    let core = webview.webview();
    let environment = webview.environment();
    let everything = HSTRING::from("*");
    let reason = HSTRING::from("Blocked by TuneForge");
    let no_headers = HSTRING::new();

    let handler = WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
        let (Some(args), Some(blocklist)) = (args, blocklist.get()) else {
            return Ok(());
        };
        let mut uri = PWSTR::null();
        let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
        let mut page = PWSTR::null();
        // SAFETY: the out-pointers are valid locals; WebView2 calls this on
        // the UI thread that owns `args` and `sender`; `take_pwstr` frees the
        // strings WebView2 allocated.
        let (uri, context, page) = unsafe {
            args.Request()?.Uri(&mut uri)?;
            args.ResourceContext(&mut context)?;
            if let Some(sender) = &sender {
                sender.Source(&mut page)?;
            }
            (take_pwstr(uri), context, take_pwstr(page))
        };
        let kind = kind(context);
        if kind != ResourceKind::Document && blocklist.should_block(&uri, &page, kind) {
            if cfg!(debug_assertions) {
                eprintln!("[adblock] blocked {kind:?} {uri:.120}");
            }
            // SAFETY: as above; the HSTRINGs outlive the call.
            unsafe {
                let response =
                    environment.CreateWebResourceResponse(None, 403, &reason, &no_headers)?;
                args.SetResponse(&response)?;
            }
        }
        Ok(())
    }));

    let mut token = 0_i64;
    // SAFETY: `core` is the live ICoreWebView2 owned by wry, we are on its
    // UI thread, and `token` is a valid out-pointer.
    unsafe {
        // Newer WebView2 can also report requests from frames and workers.
        if let Ok(core22) = core.cast::<ICoreWebView2_22>() {
            core22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                &everything,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        } else {
            core.AddWebResourceRequestedFilter(&everything, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        }
        core.add_WebResourceRequested(&handler, &mut token)?;
    }
    Ok(())
}

/// Block ad and tracker requests on Linux ("With blocklists" mode of the
/// ad blocker), with the lists converted to WebKit content-blocker rules.
///
/// WebKitGTK cannot ask the app about each request the way WebView2 does;
/// instead it compiles the rules once into a filter (kept in
/// `<data dir>/tuneforge/content-filters`) and applies it itself. Rules that are
/// unchanged since last time ([`ContentRules::Cached`]) reuse that compiled
/// filter, so only new lists are compiled. Failures are logged; the page
/// then loads unfiltered.
///
/// [`ContentRules::Cached`]: tuneforge::blocklist::ContentRules::Cached
#[cfg(target_os = "linux")]
pub fn add_content_rules(webview: &WebView, rules: tuneforge::blocklist::ContentRules) {
    use webkit2gtk::WebViewExt;
    use wry::WebViewExtUnix;

    let Some(manager) = webview.webview().user_content_manager() else {
        eprintln!("[adblock] the page has no content manager; nothing is blocked");
        return;
    };
    let dir = dirs::data_local_dir()
        .unwrap_or_else(|| ".".into())
        .join(tuneforge::config::APP_DIR_NAME)
        .join("content-filters");
    content_filter::add(&dir, &manager, rules);
}

/// The parts of WebKitGTK's content filter API that webkit2gtk-rs does not
/// wrap, called through its raw C bindings (`ffi`).
///
/// The C functions are asynchronous: they take a callback (`on_finished`)
/// and a `void*` for it. A Rust closure is boxed and passed as that pointer,
/// and the callback turns it back into the box and runs it once.
#[cfg(target_os = "linux")]
mod content_filter {
    use glib::ObjectType;
    use glib::translate::{FromGlibPtrFull, ToGlibPtr};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::{self, NonNull};
    use tuneforge::blocklist::ContentRules;
    use webkit2gtk::{UserContentManager, ffi, gio, glib};

    type Store = ffi::WebKitUserContentFilterStore;

    /// `webkit_user_content_filter_store_{save,load,save_from_file}_finish`.
    type Finish = unsafe extern "C" fn(
        *mut Store,
        *mut gio::ffi::GAsyncResult,
        *mut *mut glib::ffi::GError,
    ) -> *mut ffi::WebKitUserContentFilter;

    /// What to do with the outcome; gets the store to start another step.
    type Done = Box<dyn FnOnce(*mut Store, Result<Filter, glib::Error>)>;

    /// A compiled filter we hold a reference to (released on drop).
    struct Filter(NonNull<ffi::WebKitUserContentFilter>);

    impl Drop for Filter {
        fn drop(&mut self) {
            // SAFETY: we own one reference, from a `*_finish` call.
            unsafe { ffi::webkit_user_content_filter_unref(self.0.as_ptr()) };
        }
    }

    /// The data handed through the C callback.
    struct Pending {
        finish: Finish,
        done: Done,
    }

    impl Pending {
        /// Box `self` as the `void*` for [`on_finished`].
        fn into_raw(finish: Finish, done: Done) -> glib::ffi::gpointer {
            Box::into_raw(Box::new(Self { finish, done })).cast()
        }
    }

    /// Callback of every store call: finish it and run the [`Done`].
    unsafe extern "C" fn on_finished(
        source: *mut glib::gobject_ffi::GObject,
        result: *mut gio::ffi::GAsyncResult,
        data: glib::ffi::gpointer,
    ) {
        // SAFETY: `data` is the box `Pending::into_raw` made for this call,
        // and GLib calls this exactly once; `source` is the store (kept alive
        // by GLib for the duration of the call).
        let (pending, store) = unsafe { (Box::from_raw(data.cast::<Pending>()), source.cast()) };
        let mut error = ptr::null_mut();
        // SAFETY: arguments as GLib passed them; `error` is a valid out-pointer.
        let filter = unsafe { (pending.finish)(store, result, &mut error) };
        let outcome = match NonNull::new(filter) {
            Some(filter) => Ok(Filter(filter)),
            // SAFETY: a `*_finish` that returns NULL sets `error`, which we
            // now own.
            None => Err(unsafe { glib::Error::from_glib_full(error) }),
        };
        (pending.done)(store, outcome);
    }

    /// Compile (or reuse) `rules` and add them to `manager`.
    pub fn add(dir: &Path, manager: &UserContentManager, rules: ContentRules) {
        let (Ok(dir), Ok(id)) = (
            CString::new(dir.as_os_str().as_bytes()),
            CString::new(rules.identifier()),
        ) else {
            eprintln!("[adblock] the filter folder name is not usable; nothing is blocked");
            return;
        };
        let manager = manager.clone();
        let use_filter = move |_: *mut Store, outcome: Result<Filter, glib::Error>| {
            match outcome {
                // SAFETY: both are live; the manager takes its own reference.
                Ok(filter) => unsafe {
                    ffi::webkit_user_content_manager_add_filter(
                        manager.to_glib_none().0,
                        filter.0.as_ptr(),
                    );
                },
                Err(e) => eprintln!("[adblock] WebKit cannot use the rules: {e}"),
            }
        };
        // SAFETY: `dir` is a valid C string; we own the returned reference
        // and `glib::Object` releases it (each pending call holds its own).
        let owned_store = unsafe {
            glib::Object::from_glib_full(
                ffi::webkit_user_content_filter_store_new(dir.as_ptr())
                    .cast::<glib::gobject_ffi::GObject>(),
            )
        };
        let store: *mut Store = owned_store.as_ptr().cast();
        match rules {
            ContentRules::Built { json, .. } => {
                let bytes = glib::Bytes::from_owned(json.into_bytes());
                save(store, &id, &bytes, Box::new(use_filter));
            }
            ContentRules::Cached(file) => {
                // Compiled last time? Else compile the cached JSON.
                let load_id = id.clone();
                let compile = move |store: *mut Store, outcome: Result<Filter, glib::Error>| {
                    if outcome.is_ok() {
                        use_filter(store, outcome);
                    } else {
                        save_from_file(store, &id, &file, Box::new(use_filter));
                    }
                };
                load(store, &load_id, Box::new(compile));
            }
        }
    }

    /// Compile `json` and store it as `id`.
    fn save(store: *mut Store, id: &CString, json: &glib::Bytes, done: Done) {
        let finish: Finish = ffi::webkit_user_content_filter_store_save_finish;
        // SAFETY: `store` is live, the strings and bytes outlive the call
        // (WebKit copies or references them), and `on_finished` receives
        // the matching `Pending`.
        unsafe {
            ffi::webkit_user_content_filter_store_save(
                store,
                id.as_ptr(),
                json.to_glib_none().0,
                ptr::null_mut(),
                Some(on_finished),
                Pending::into_raw(finish, done),
            );
        }
    }

    /// Compile the JSON in `file` and store it as `id`.
    fn save_from_file(store: *mut Store, id: &CString, file: &Path, done: Done) {
        let finish: Finish = ffi::webkit_user_content_filter_store_save_from_file_finish;
        let file = gio::File::for_path(file);
        // SAFETY: as in `save`.
        unsafe {
            ffi::webkit_user_content_filter_store_save_from_file(
                store,
                id.as_ptr(),
                file.to_glib_none().0,
                ptr::null_mut(),
                Some(on_finished),
                Pending::into_raw(finish, done),
            );
        }
    }

    /// Load the filter stored as `id` (fails if there is none).
    fn load(store: *mut Store, id: &CString, done: Done) {
        let finish: Finish = ffi::webkit_user_content_filter_store_load_finish;
        // SAFETY: as in `save`.
        unsafe {
            ffi::webkit_user_content_filter_store_load(
                store,
                id.as_ptr(),
                ptr::null_mut(),
                Some(on_finished),
                Pending::into_raw(finish, done),
            );
        }
    }
}

/// Add the lists' element-hiding CSS to the page (replacing earlier CSS).
pub fn apply_hiding_css(webview: &WebView, css: &str) {
    // serde_json output is a safe JS string literal.
    let js = format!(
        "(() => {{ const id = 'tuneforge-adblock-hide'; \
         const s = document.getElementById(id) ?? document.head.appendChild(Object.assign(\
         document.createElement('style'), {{ id }})); s.textContent = {}; }})();",
        serde_json::Value::from(css)
    );
    if let Err(e) = webview.evaluate_script(&js) {
        eprintln!("[adblock] cannot add the hiding CSS: {e}");
    }
}

/// Apply the saved zoom right after the web view is created.
pub fn restore_zoom(webview: &WebView, cfg: &Config) {
    let zoom = cfg.zoom();
    if zoom != 1.0
        && let Err(e) = webview.zoom(zoom)
    {
        eprintln!("[webview] could not restore zoom {zoom}: {e}");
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
        assert!(!is_premium_page("not a url"));
    }

    #[test]
    fn settings_become_a_js_global() {
        assert_eq!(
            with_settings("__x", &json!({ "a": "</script>" }), "run();"),
            "window.__x = {\"a\":\"</script>\"};\nrun();"
        );
    }

    #[cfg(windows)]
    #[test]
    fn browser_args_only_when_needed() {
        let mut cfg = Config::default();
        cfg.options.system_media_controls = false;
        assert_eq!(browser_args(&cfg), None);

        cfg.options.disable_hardware_acceleration = true;
        cfg.options.proxy = " socks5://127.0.0.1:1080 ".into();
        let args = browser_args(&cfg).expect("args are set");
        assert!(
            args.starts_with("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection ")
        );
        assert!(args.contains(" --disable-gpu"));
        assert!(args.ends_with(" --proxy-server=socks5://127.0.0.1:1080"));
    }

    #[cfg(windows)]
    #[test]
    fn own_media_controls_switch_off_chromiums() {
        let args = browser_args(&Config::default()).expect("on by default");
        assert_eq!(
            args,
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,HardwareMediaKeyHandling"
        );
    }

    #[cfg(windows)]
    #[test]
    fn suspicious_proxy_values_are_dropped() {
        let mut cfg = Config::default();
        cfg.options.system_media_controls = false;
        cfg.options.proxy = "http://x --remote-debugging-port=1".into();
        assert_eq!(browser_args(&cfg), None);
        cfg.options.proxy = "\"http://x\"".into();
        assert_eq!(browser_args(&cfg), None);
    }
}
