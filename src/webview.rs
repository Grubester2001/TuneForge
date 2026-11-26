//! The web view that shows music.youtube.com: creation, injected scripts,
//! navigation rules and zoom.
//!
//! ORIGIN: the `BrowserWindow` / `webContents` setup in `src/index.ts`.

use crate::UserEvent;
use perry::config::{
    self, AdblockConfig, Config, PreciseVolumeConfig, SyncedLyricsConfig, VideoToggleConfig,
};
use serde_json::{Value, json};
use std::time::Duration;
use tao::event_loop::EventLoopProxy;
use tao::window::Window;
use wry::{WebContext, WebView, WebViewBuilder};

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

    // Mouse-wheel volume ("precise-volume" plugin). `steps()` is a clamped
    // integer, so the generated JS is always a plain number literal.
    let precise_volume: PreciseVolumeConfig = cfg.plugin("precise-volume");
    if precise_volume.enabled {
        builder = builder.with_initialization_script(with_settings(
            "__ytmScrollVolumeSteps",
            &json!(precise_volume.steps()),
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

/// Other platforms: wry cannot read the zoom there, so keep the saved value.
#[cfg(not(windows))]
pub fn capture_zoom(_webview: &WebView, _cfg: &mut Config) {}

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
            let _ = load_proxy.send_event(UserEvent::LoadFailed(status.0));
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

/// Other systems: not hooked up yet, so failures show WebKit's own pages.
#[cfg(not(windows))]
pub fn watch_failures(
    _webview: &WebView,
    _proxy: &EventLoopProxy<UserEvent>,
) -> Result<(), std::convert::Infallible> {
    Ok(())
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
        assert_eq!(browser_args(&cfg), None);

        cfg.options.disable_hardware_acceleration = true;
        cfg.options.proxy = " socks5://127.0.0.1:1080 ".into();
        let args = browser_args(&cfg).expect("args are set");
        assert!(args.starts_with("--disable-features="));
        assert!(args.contains(" --disable-gpu"));
        assert!(args.ends_with(" --proxy-server=socks5://127.0.0.1:1080"));
    }

    #[cfg(windows)]
    #[test]
    fn suspicious_proxy_values_are_dropped() {
        let mut cfg = Config::default();
        cfg.options.proxy = "http://x --remote-debugging-port=1".into();
        assert_eq!(browser_args(&cfg), None);
        cfg.options.proxy = "\"http://x\"".into();
        assert_eq!(browser_args(&cfg), None);
    }
}
