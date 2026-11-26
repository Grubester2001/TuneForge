//! Main window: creation, restoring size/position, and remembering them.
//!
//! ORIGIN: `createMainWindow()` in `src/index.ts` (`hc()` in
//! dist/main/index.js). The relevant original code is quoted in the
//! comments below.

use crate::config::{Config, WindowPosition, WindowSize};
use std::time::{Duration, Instant};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event_loop::EventLoopWindowTarget;
use tao::monitor::MonitorHandle;
use tao::window::{Icon, Window, WindowBuilder};

/// Window title. In the original it is `productName` from package.json.
pub const APP_NAME: &str = "YouTube Music";

/// `minWidth: 325, minHeight: 425` in the original BrowserWindow options.
const MIN_SIZE: LogicalSize<f64> = LogicalSize::new(325.0, 425.0);

/// The original waits 600 ms after the last move/resize before saving
/// (`setTimeout(..., 600)` inside `hc()`), so dragging does not cause a
/// disk write on every pixel.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(600);

/// Build the main window from the saved config.
pub fn create<T: 'static>(target: &EventLoopWindowTarget<T>, cfg: &Config) -> Window {
    let window = WindowBuilder::new()
        .with_title(
            cfg.options
                .custom_window_title
                .as_deref()
                .unwrap_or(APP_NAME),
        )
        .with_inner_size(LogicalSize::new(
            cfg.window_size.width,
            cfg.window_size.height,
        ))
        .with_min_inner_size(MIN_SIZE)
        .with_window_icon(load_icon())
        // `show: false` in the original; shown later, once the web view
        // exists, if `options.appVisible` is true (the `ready-to-show` handler).
        .with_visible(false)
        .with_always_on_top(cfg.options.always_on_top)
        .build(target)
        .expect("failed to create the main window");

    restore_geometry(target, &window, cfg);

    if cfg.window_maximized {
        window.set_maximized(true);
    }
    window
}

/// The app icon, embedded into the binary at compile time.
fn load_icon() -> Option<Icon> {
    let img = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .ok()?
        .into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

/// Port of the original "is the saved position still on a screen?" check:
///
/// ```js
/// const display = screen.getDisplayNearestPoint(position);
/// const primary = screen.getPrimaryDisplay();
/// const c = is.windows() ? primary.scaleFactor / display.scaleFactor : 1;
/// const w = Math.floor(size.width * c), h = Math.floor(size.height * c);
/// if (x + w/2 < display.x - 8 || x + w/2 > display.x + display.width ||
///     y < display.y - 8     || y + h/2 > display.y + display.height) {
///   // off-screen: keep the OS default position
/// } else {
///   win.setSize(w, h); win.setPosition(x, y);
/// }
/// ```
///
/// This matters when a monitor was unplugged since the last run: without
/// it the window could open somewhere you cannot see it.
///
/// DIFFERENCE: the original picks the monitor nearest the window's
/// **top-left corner**. On Windows that corner is often a few pixels outside
/// its own screen (snapped or maximized windows sit at about `x = -7`/`-8`
/// because of invisible borders). With a second monitor to the left, the
/// corner then belongs to the *wrong* screen, and the check rejects a
/// perfectly visible position. We pick the monitor nearest the window's
/// **center** instead; the on-screen test itself is unchanged.
fn restore_geometry<T: 'static>(target: &EventLoopWindowTarget<T>, window: &Window, cfg: &Config) {
    let WindowPosition { x, y } = cfg.window_position;
    let center_x = x + cfg.window_size.width / 2.0;
    let center_y = y + cfg.window_size.height / 2.0;
    let Some(display) = nearest_monitor(target, center_x, center_y) else {
        return;
    };
    let primary_scale = target.primary_monitor().map_or(1.0, |m| m.scale_factor());

    let c = if cfg!(windows) {
        primary_scale / display.scale_factor()
    } else {
        1.0
    };
    let w = (cfg.window_size.width * c).floor();
    let h = (cfg.window_size.height * c).floor();

    let (dx, dy, dw, dh) = logical_bounds(&display);
    let offscreen =
        x + w / 2.0 < dx - 8.0 || x + w / 2.0 > dx + dw || y < dy - 8.0 || y + h / 2.0 > dy + dh;

    if offscreen {
        eprintln!(
            "[window] saved position ({x}, {y}) size ({w}x{h}) is off-screen for monitor \
             ({dx}, {dy}, {dw}x{dh}); using the default position"
        );
    } else {
        window.set_inner_size(LogicalSize::new(w, h));
        window.set_outer_position(LogicalPosition::new(x, y));
    }
}

/// A monitor's bounds in logical pixels: (x, y, width, height).
/// Electron's `display.bounds` is in logical units ("DIPs"); tao reports
/// physical pixels, so convert.
fn logical_bounds(m: &MonitorHandle) -> (f64, f64, f64, f64) {
    let scale = m.scale_factor();
    let pos = m.position().to_logical::<f64>(scale);
    let size = m.size().to_logical::<f64>(scale);
    (pos.x, pos.y, size.width, size.height)
}

/// Equivalent of `screen.getDisplayNearestPoint()`: the monitor containing
/// the point, or else the one whose edge is closest to it.
///
/// TIE-BREAK: a point exactly as far from two monitors (e.g. in the gap of
/// a non-rectangular layout) prefers the **primary** monitor, so the result
/// does not depend on the order the OS happens to list monitors in.
fn nearest_monitor<T: 'static>(
    target: &EventLoopWindowTarget<T>,
    x: f64,
    y: f64,
) -> Option<MonitorHandle> {
    let primary = target.primary_monitor();
    let is_primary = |m: &MonitorHandle| primary.as_ref() == Some(m);
    let distance = |m: &MonitorHandle| {
        let (mx, my, mw, mh) = logical_bounds(m);
        let dx = (mx - x).max(0.0).max(x - (mx + mw));
        let dy = (my - y).max(0.0).max(y - (my + mh));
        dx * dx + dy * dy // 0 when the point is inside
    };
    target
        .available_monitors()
        .min_by(|a, b| {
            distance(a)
                .total_cmp(&distance(b))
                // Equal distance: the primary sorts first (`true` > `false`, so compare b to a).
                .then_with(|| is_primary(b).cmp(&is_primary(a)))
        })
        .or(primary)
}

/// Tracks window moves/resizes and writes them to the config after
/// [`SAVE_DEBOUNCE`] of quiet, like the original `u(key, value)` helper.
#[derive(Default)]
pub struct GeometrySaver {
    /// When the pending save should happen, if one is pending.
    deadline: Option<Instant>,
    /// Last maximized state we saw, to detect changes (the original's `c`).
    last_maximized: Option<bool>,
    /// A moved-to position not yet written into the config. See [`Self::on_moved`].
    pending_position: Option<WindowPosition>,
}

impl GeometrySaver {
    /// Call on `WindowEvent::Moved`.
    ///
    /// Original: `if (win.isMaximized()) return; save("window-position", ...)`
    ///
    /// RACE: when you maximize, Windows first *moves* the window to
    /// `(-8, -8)` (the frame hangs just off-screen) and only then reports it
    /// as maximized. So `is_maximized()` can still be false here for that
    /// move. To avoid saving the bogus position, the position is only held as
    /// *pending*. [`Self::on_resized`] throws it away if the window turned
    /// out to be maximizing, and [`Self::commit`] only applies it if the
    /// window is still not maximized when the debounce expires.
    pub fn on_moved(&mut self, window: &Window) {
        if window.is_maximized() || window.is_minimized() {
            return;
        }
        if let Ok(pos) = window.outer_position() {
            let pos = pos.to_logical::<f64>(window.scale_factor());
            self.pending_position = Some(WindowPosition { x: pos.x, y: pos.y });
            self.schedule();
        }
    }

    /// Move the pending position (if any) into the config, unless the window
    /// is maximized or minimized by now. Call before every config save.
    pub fn commit(&mut self, window: &Window, cfg: &mut Config) {
        if let Some(pos) = self.pending_position.take()
            && !window.is_maximized()
            && !window.is_minimized()
        {
            cfg.window_position = pos;
        }
    }

    /// Call on `WindowEvent::Resized`.
    ///
    /// Original: a change in maximized state is saved straight away; the size
    /// is only remembered while *not* maximized, so un-maximizing restores
    /// the size you had before.
    ///
    /// Returns `true` if the config must be saved right now.
    pub fn on_resized(&mut self, window: &Window, cfg: &mut Config) -> bool {
        if window.is_minimized() {
            return false; // minimizing reports a 0x0 size, so ignore it
        }
        let maximized = window.is_maximized();
        let mut save_now = false;
        if self.last_maximized != Some(maximized) {
            self.last_maximized = Some(maximized);
            if maximized {
                // The move just before this was caused by maximizing; drop it.
                self.pending_position = None;
            }
            if cfg.window_maximized != maximized {
                cfg.window_maximized = maximized;
                save_now = true;
            }
        }
        if !maximized {
            let size = window.inner_size().to_logical::<f64>(window.scale_factor());
            cfg.window_size = WindowSize {
                width: size.width,
                height: size.height,
            };
            self.schedule();
        }
        save_now
    }

    fn schedule(&mut self) {
        self.deadline = Some(Instant::now() + SAVE_DEBOUNCE);
    }

    /// Like [`schedule`](Self::schedule) but callable from outside, for
    /// other config changes that should be batched (e.g. the resume URL).
    pub fn request_save(&mut self) {
        self.schedule();
    }

    /// When the event loop should wake up next to perform a save.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Returns `true` (and clears the timer) when the debounce has expired.
    pub fn take_due(&mut self) -> bool {
        match self.deadline {
            Some(d) if Instant::now() >= d => {
                self.deadline = None;
                true
            }
            _ => false,
        }
    }
}
