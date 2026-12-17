//! Main window: creation, restoring size/position, and remembering them.
//!
//! ORIGIN: `createMainWindow()` in `src/index.ts` (`hc()` in
//! dist/main/index.js). The relevant original code is quoted in the
//! comments below.
//!
//! TESTING: the geometry maths ([`Rect`], [`is_offscreen`],
//! [`nearest_index`]) is pure, and [`GeometrySaver`] reads the window
//! through the [`WindowGeometry`] trait, so the tests run without a screen.

use crate::config::{Config, WindowPosition, WindowSize};
use crate::mini_player::{self, MiniPlayerConfig};
use std::time::{Duration, Instant};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::error::OsError;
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

/// How far (logical px) a window may hang off a screen's left or top edge
/// and still count as on-screen. Windows puts maximized and snapped windows
/// at about -7/-8 because of their invisible borders.
const EDGE_SLACK: f64 = 8.0;

/// Build the main window from the saved config. It starts hidden; the
/// caller shows it once the web view exists.
///
/// # Errors
///
/// Returns the OS error if the window cannot be created.
pub fn create<T: 'static>(
    target: &EventLoopWindowTarget<T>,
    cfg: &Config,
) -> Result<Window, OsError> {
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
        .build(target)?;

    restore_geometry(target, &window, cfg);

    if cfg.window_maximized {
        window.set_maximized(true);
    }
    Ok(window)
}

/// Create the mini player's window (hidden until its web view exists) at
/// its saved size, and at its saved place if that is still on a screen.
///
/// # Errors
///
/// Returns the OS error if the window cannot be created.
pub fn create_mini<T: 'static>(
    target: &EventLoopWindowTarget<T>,
    mini: &MiniPlayerConfig,
) -> Result<Window, OsError> {
    let [width, height] = mini.size;
    let window = WindowBuilder::new()
        .with_title(mini_player::TITLE)
        .with_inner_size(LogicalSize::new(width, height))
        .with_min_inner_size(LogicalSize::new(
            mini_player::MIN_SIZE[0],
            mini_player::MIN_SIZE[1],
        ))
        .with_window_icon(load_icon())
        .with_always_on_top(mini.always_on_top)
        .with_visible(false)
        .build(target)?;
    if let Some([x, y]) = mini.position {
        let on_screen = nearest_monitor(target, x + width / 2.0, y + height / 2.0)
            .is_some_and(|display| !is_offscreen(x, y, width, height, logical_bounds(&display)));
        if on_screen {
            window.set_outer_position(LogicalPosition::new(x, y));
        }
    }
    Ok(window)
}

/// The app icon, embedded into the binary at compile time.
fn load_icon() -> Option<Icon> {
    let img = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .ok()?
        .into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

/// An axis-aligned rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

impl Rect {
    /// Squared distance from the point to the nearest edge; 0 inside.
    /// Squared because only the ordering matters, so `sqrt` is skipped.
    pub fn distance_sq(&self, x: f64, y: f64) -> f64 {
        let dx = (self.x - x).max(0.0).max(x - (self.x + self.width));
        let dy = (self.y - y).max(0.0).max(y - (self.y + self.height));
        dx * dx + dy * dy
    }
}

/// The original's off-screen test for a window at `(x, y)` with size
/// `width` x `height` on `display`:
///
/// ```js
/// if (x + w/2 < display.x - 8 || x + w/2 > display.x + display.width ||
///     y < display.y - 8     || y + h/2 > display.y + display.height) {
///   // off-screen: keep the OS default position
/// }
/// ```
///
/// # Examples
///
/// ```
/// use tuneforge::window::{Rect, is_offscreen};
/// let screen = Rect { x: 0.0, y: 0.0, width: 1920.0, height: 1080.0 };
/// assert!(!is_offscreen(100.0, 100.0, 800.0, 600.0, screen));
/// assert!(is_offscreen(5000.0, 100.0, 800.0, 600.0, screen));
/// ```
pub fn is_offscreen(x: f64, y: f64, width: f64, height: f64, display: Rect) -> bool {
    let center_x = x + width / 2.0;
    center_x < display.x - EDGE_SLACK
        || center_x > display.x + display.width
        || y < display.y - EDGE_SLACK
        || y + height / 2.0 > display.y + display.height
}

/// Index of the monitor nearest to `(x, y)`: the one containing it, or else
/// the one whose edge is closest. Each entry is `(bounds, is_primary)`.
///
/// TIE-BREAK: a point exactly as far from two monitors (e.g. in the gap of
/// a non-rectangular layout) prefers the **primary** monitor, so the result
/// does not depend on the order the OS happens to list monitors in.
///
/// Returns `None` only for an empty list.
pub fn nearest_index(monitors: &[(Rect, bool)], x: f64, y: f64) -> Option<usize> {
    monitors
        .iter()
        .enumerate()
        .min_by(|(_, (a, a_primary)), (_, (b, b_primary))| {
            a.distance_sq(x, y)
                .total_cmp(&b.distance_sq(x, y))
                // Equal distance: the primary sorts first (`true` > `false`,
                // so compare b to a).
                .then_with(|| b_primary.cmp(a_primary))
        })
        .map(|(i, _)| i)
}

/// Port of the original "is the saved position still on a screen?" check.
///
/// This matters when a monitor was unplugged since the last run: without
/// it the window could open somewhere you cannot see it.
///
/// DIFFERENCE: the original picks the monitor nearest the window's
/// **top-left corner**. On Windows that corner is often a few pixels outside
/// its own screen (see [`EDGE_SLACK`]). With a second monitor to the left,
/// the corner then belongs to the *wrong* screen, and the check rejects a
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

    // Original: `is.windows() ? primary.scaleFactor / display.scaleFactor : 1`.
    let c = if cfg!(windows) {
        primary_scale / display.scale_factor()
    } else {
        1.0
    };
    let w = (cfg.window_size.width * c).floor();
    let h = (cfg.window_size.height * c).floor();

    let bounds = logical_bounds(&display);
    if is_offscreen(x, y, w, h, bounds) {
        eprintln!(
            "[window] saved position ({x}, {y}) size ({w}x{h}) is off-screen for monitor \
             {bounds:?}; using the default position"
        );
    } else {
        window.set_inner_size(LogicalSize::new(w, h));
        window.set_outer_position(LogicalPosition::new(x, y));
    }
}

/// A monitor's bounds in logical pixels. Electron's `display.bounds` is in
/// logical units ("DIPs"); tao reports physical pixels, so convert.
fn logical_bounds(m: &MonitorHandle) -> Rect {
    let scale = m.scale_factor();
    let pos = m.position().to_logical::<f64>(scale);
    let size = m.size().to_logical::<f64>(scale);
    Rect {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
    }
}

/// Equivalent of `screen.getDisplayNearestPoint()`, see [`nearest_index`].
fn nearest_monitor<T: 'static>(
    target: &EventLoopWindowTarget<T>,
    x: f64,
    y: f64,
) -> Option<MonitorHandle> {
    let primary = target.primary_monitor();
    let monitors: Vec<MonitorHandle> = target.available_monitors().collect();
    let bounds: Vec<(Rect, bool)> = monitors
        .iter()
        .map(|m| (logical_bounds(m), primary.as_ref() == Some(m)))
        .collect();
    match nearest_index(&bounds, x, y) {
        Some(i) => monitors.into_iter().nth(i),
        None => primary,
    }
}

/// The parts of a window [`GeometrySaver`] looks at, in logical pixels.
///
/// Implemented for tao's [`Window`]; the tests implement it for a fake.
pub trait WindowGeometry {
    /// Whether the window is maximized.
    fn maximized(&self) -> bool;
    /// Whether the window is minimized.
    fn minimized(&self) -> bool;
    /// Top-left corner of the window frame, if the OS reports one.
    fn logical_position(&self) -> Option<WindowPosition>;
    /// Size of the window's content area.
    fn logical_size(&self) -> WindowSize;
}

impl WindowGeometry for Window {
    fn maximized(&self) -> bool {
        self.is_maximized()
    }

    fn minimized(&self) -> bool {
        self.is_minimized()
    }

    fn logical_position(&self) -> Option<WindowPosition> {
        let pos = self
            .outer_position()
            .ok()?
            .to_logical::<f64>(self.scale_factor());
        Some(WindowPosition { x: pos.x, y: pos.y })
    }

    fn logical_size(&self) -> WindowSize {
        let size = self.inner_size().to_logical::<f64>(self.scale_factor());
        WindowSize {
            width: size.width,
            height: size.height,
        }
    }
}

/// Tracks window moves/resizes and writes them to the config after
/// 600 ms of quiet (the original's debounce), like the original `u(key, value)` helper.
#[derive(Debug, Default)]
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
    /// as maximized. So `maximized()` can still be false here for that
    /// move. To avoid saving the bogus position, the position is only held as
    /// *pending*. [`Self::on_resized`] throws it away if the window turned
    /// out to be maximizing, and [`Self::commit`] only applies it if the
    /// window is still not maximized when the debounce expires.
    pub fn on_moved(&mut self, window: &impl WindowGeometry) {
        if window.maximized() || window.minimized() {
            return;
        }
        if let Some(pos) = window.logical_position() {
            self.pending_position = Some(pos);
            self.schedule();
        }
    }

    /// Move the pending position (if any) into the config, unless the window
    /// is maximized or minimized by now. Call before every config save.
    pub fn commit(&mut self, window: &impl WindowGeometry, cfg: &mut Config) {
        if let Some(pos) = self.pending_position.take()
            && !window.maximized()
            && !window.minimized()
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
    pub fn on_resized(&mut self, window: &impl WindowGeometry, cfg: &mut Config) -> bool {
        if window.minimized() {
            return false; // minimizing reports a 0x0 size, so ignore it
        }
        let maximized = window.maximized();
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
            cfg.window_size = window.logical_size();
            self.schedule();
        }
        save_now
    }

    fn schedule(&mut self) {
        self.deadline = Some(Instant::now() + SAVE_DEBOUNCE);
    }

    /// Ask for a debounced save after any other config change that should be
    /// batched (e.g. the resume URL).
    pub fn request_save(&mut self) {
        self.schedule();
    }

    /// When the event loop should wake up next to perform a save.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Returns `true` (and clears the timer) when the debounce has expired.
    pub fn take_due(&mut self) -> bool {
        self.take_due_at(Instant::now())
    }

    /// [`Self::take_due`] with an explicit "now", so tests need not sleep.
    fn take_due_at(&mut self, now: Instant) -> bool {
        match self.deadline {
            Some(d) if now >= d => {
                self.deadline = None;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
    };

    /// A window whose state the test sets by hand.
    #[derive(Default)]
    struct FakeWindow {
        maximized: bool,
        minimized: bool,
        position: Option<WindowPosition>,
        size: Option<WindowSize>,
    }

    impl WindowGeometry for FakeWindow {
        fn maximized(&self) -> bool {
            self.maximized
        }
        fn minimized(&self) -> bool {
            self.minimized
        }
        fn logical_position(&self) -> Option<WindowPosition> {
            self.position
        }
        fn logical_size(&self) -> WindowSize {
            self.size.unwrap_or_default()
        }
    }

    fn at(x: f64, y: f64) -> FakeWindow {
        FakeWindow {
            position: Some(WindowPosition { x, y }),
            ..FakeWindow::default()
        }
    }

    #[test]
    fn offscreen_check_matches_the_original() {
        assert!(!is_offscreen(100.0, 100.0, 800.0, 600.0, SCREEN));
        // Snapped windows sit a few px off the top-left edge: still visible.
        assert!(!is_offscreen(-7.0, -7.0, 800.0, 600.0, SCREEN));
        assert!(is_offscreen(-500.0, 100.0, 800.0, 600.0, SCREEN));
        assert!(is_offscreen(100.0, -9.0, 800.0, 600.0, SCREEN));
        assert!(is_offscreen(1600.0, 100.0, 800.0, 600.0, SCREEN));
        assert!(is_offscreen(100.0, 900.0, 800.0, 600.0, SCREEN));
    }

    #[test]
    fn distance_is_zero_inside_and_squared_outside() {
        assert_eq!(SCREEN.distance_sq(10.0, 10.0), 0.0);
        assert_eq!(SCREEN.distance_sq(-3.0, 10.0), 9.0);
        assert_eq!(SCREEN.distance_sq(1923.0, 1084.0), 25.0);
    }

    #[test]
    fn nearest_monitor_prefers_containing_then_closest_then_primary() {
        let left = Rect {
            x: -1920.0,
            ..SCREEN
        };
        let monitors = [(left, false), (SCREEN, true)];
        assert_eq!(nearest_index(&monitors, -100.0, 50.0), Some(0));
        assert_eq!(nearest_index(&monitors, 100.0, 50.0), Some(1));
        assert_eq!(nearest_index(&monitors, -100.0, 5000.0), Some(0));

        // Equally far from both (a gap between them): primary wins, in
        // either list order.
        let gap_left = Rect {
            x: -2020.0,
            ..SCREEN
        };
        let point = (-50.0, 50.0);
        let a = [(gap_left, false), (SCREEN, true)];
        let b = [(SCREEN, true), (gap_left, false)];
        assert_eq!(nearest_index(&a, point.0, point.1), Some(1));
        assert_eq!(nearest_index(&b, point.0, point.1), Some(0));

        assert_eq!(nearest_index(&[], 0.0, 0.0), None);
    }

    #[test]
    fn move_is_pending_until_commit() {
        let mut saver = GeometrySaver::default();
        let mut cfg = Config::default();

        saver.on_moved(&at(10.0, 20.0));
        assert!(saver.deadline().is_some());
        assert_eq!(cfg.window_position, WindowPosition::default());

        saver.commit(&at(10.0, 20.0), &mut cfg);
        assert_eq!(cfg.window_position, WindowPosition { x: 10.0, y: 20.0 });
    }

    #[test]
    fn moves_while_maximized_or_minimized_are_ignored() {
        let mut saver = GeometrySaver::default();
        let mut window = at(10.0, 20.0);
        window.maximized = true;
        saver.on_moved(&window);
        window.maximized = false;
        window.minimized = true;
        saver.on_moved(&window);
        assert!(saver.deadline().is_none());
    }

    #[test]
    fn maximizing_drops_the_pending_move_and_saves_now() {
        let mut saver = GeometrySaver::default();
        let mut cfg = Config::default();

        // Windows reports the (-8, -8) move before the maximized state.
        saver.on_moved(&at(-8.0, -8.0));
        let mut window = at(-8.0, -8.0);
        window.maximized = true;
        assert!(saver.on_resized(&window, &mut cfg));
        assert!(cfg.window_maximized);

        // Un-maximized again later: the bogus position never lands.
        saver.commit(&at(-8.0, -8.0), &mut cfg);
        assert_eq!(cfg.window_position, WindowPosition::default());
    }

    #[test]
    fn resize_records_size_only_when_not_maximized() {
        let mut saver = GeometrySaver::default();
        let mut cfg = Config::default();
        let size = WindowSize {
            width: 900.0,
            height: 700.0,
        };
        let window = FakeWindow {
            size: Some(size),
            ..FakeWindow::default()
        };
        // First resize sees "not maximized", which matches the config: no
        // immediate save, just a debounced one.
        assert!(!saver.on_resized(&window, &mut cfg));
        assert_eq!(cfg.window_size, size);
        assert!(saver.deadline().is_some());

        let maximized = FakeWindow {
            maximized: true,
            size: Some(WindowSize {
                width: 1920.0,
                height: 1080.0,
            }),
            ..FakeWindow::default()
        };
        saver.on_resized(&maximized, &mut cfg);
        assert_eq!(cfg.window_size, size);
    }

    #[test]
    fn minimized_resize_is_ignored() {
        let mut saver = GeometrySaver::default();
        let mut cfg = Config::default();
        let window = FakeWindow {
            minimized: true,
            ..FakeWindow::default()
        };
        assert!(!saver.on_resized(&window, &mut cfg));
        assert_eq!(cfg.window_size, WindowSize::default());
        assert!(saver.deadline().is_none());
    }

    #[test]
    fn debounce_fires_once_after_the_deadline() {
        let mut saver = GeometrySaver::default();
        let start = Instant::now();
        assert!(!saver.take_due_at(start));

        saver.request_save();
        assert!(!saver.take_due_at(start));
        let later = start + SAVE_DEBOUNCE * 2;
        assert!(saver.take_due_at(later));
        assert!(!saver.take_due_at(later));
        assert!(saver.deadline().is_none());
    }
}
