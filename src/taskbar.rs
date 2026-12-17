//! Previous, play/pause and next buttons in the taskbar's window preview
//! (port of the `taskbar-mediacontrol` plugin). Windows only: other systems
//! have no such buttons, and [`TaskbarButtons::install`] returns `None` there.
//!
//! The buttons, their tooltips and their commands ([`ThumbButton`]) and the
//! drawing of their icons ([`glyph_alpha`]) are plain Rust, tested on every
//! OS. The Windows part adds them with `ITaskbarList3::ThumbBarAddButtons`
//! and listens for their clicks, which Windows sends to the main window as
//! `WM_COMMAND` with the `THBN_CLICKED` code.

use crate::player::PlayerCommand;

/// One of the three buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbButton {
    /// Previous song.
    Previous,
    /// Play or pause.
    PlayPause,
    /// Next song.
    Next,
}

/// Something the taskbar reported (see [`TaskbarButtons::install`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarEvent {
    /// The window's taskbar button exists (again, after Explorer restarted):
    /// the buttons can be added now.
    Created,
    /// A button was clicked.
    Clicked(ThumbButton),
}

/// The picture on a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// Bar and left-pointing triangle.
    Previous,
    /// Right-pointing triangle.
    Play,
    /// Two bars.
    Pause,
    /// Right-pointing triangle and bar.
    Next,
}

/// The button ids Windows reports clicks with. High enough to stay clear of
/// the menu bar's ids, which also come as `WM_COMMAND` (with code 0).
const FIRST_ID: u32 = 0x7F01;

impl ThumbButton {
    /// The buttons, left to right.
    pub const ALL: [ThumbButton; 3] = [Self::Previous, Self::PlayPause, Self::Next];

    /// The id Windows reports this button's clicks with.
    pub fn id(self) -> u32 {
        FIRST_ID
            + match self {
                Self::Previous => 0,
                Self::PlayPause => 1,
                Self::Next => 2,
            }
    }

    /// The button with this id, if it is one of ours.
    ///
    /// # Examples
    ///
    /// ```
    /// use tuneforge::taskbar::ThumbButton;
    /// assert_eq!(ThumbButton::from_id(ThumbButton::Next.id()), Some(ThumbButton::Next));
    /// assert_eq!(ThumbButton::from_id(1), None);
    /// ```
    pub fn from_id(id: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|button| button.id() == id)
    }

    /// What a click does to the player.
    pub fn command(self) -> PlayerCommand {
        match self {
            Self::Previous => PlayerCommand::Previous,
            Self::PlayPause => PlayerCommand::PlayPause,
            Self::Next => PlayerCommand::Next,
        }
    }

    /// The tooltip, which for play/pause says what a click does now.
    ///
    /// # Arguments
    ///
    /// * `paused` - Whether the player is paused (or has nothing loaded)
    pub fn tooltip(self, paused: bool) -> &'static str {
        match self {
            Self::Previous => "Previous",
            Self::PlayPause if paused => "Play",
            Self::PlayPause => "Pause",
            Self::Next => "Next",
        }
    }

    /// The picture, which for play/pause shows what a click does now.
    ///
    /// # Arguments
    ///
    /// * `paused` - Whether the player is paused (or has nothing loaded)
    pub fn glyph(self, paused: bool) -> Glyph {
        match self {
            Self::Previous => Glyph::Previous,
            Self::PlayPause if paused => Glyph::Play,
            Self::PlayPause => Glyph::Pause,
            Self::Next => Glyph::Next,
        }
    }
}

/// Whether the point (`x`, `y`) of the unit square is inside `glyph`.
fn covers(glyph: Glyph, x: f32, y: f32) -> bool {
    // A triangle pointing right (or left, `mirrored`) between `left` and
    // `right`, its tip on the middle line.
    let triangle = |left: f32, right: f32, mirrored: bool| {
        let x = if mirrored { 1.0 - x } else { x };
        // The edges run from the base corners (left, 0.15) and (left, 0.85)
        // to the tip (right, 0.5): inside means within both.
        let half_height = 0.35 * (right - x) / (right - left);
        x >= left && x <= right && (y - 0.5).abs() <= half_height
    };
    let bar = |left: f32, right: f32| (left..=right).contains(&x) && (0.15..=0.85).contains(&y);
    match glyph {
        Glyph::Play => triangle(0.25, 0.85, false),
        Glyph::Pause => bar(0.22, 0.42) || bar(0.58, 0.78),
        Glyph::Next => triangle(0.18, 0.70, false) || bar(0.72, 0.84),
        Glyph::Previous => triangle(0.18, 0.70, true) || bar(0.16, 0.28),
    }
}

/// Samples per pixel along each axis, for smooth edges.
const SUPERSAMPLING: u16 = 4;

/// Draw `glyph` as a `size` x `size` opacity mask (row by row, top to bottom;
/// 0 = transparent, 255 = opaque), anti-aliased.
///
/// # Arguments
///
/// * `glyph` - What to draw
/// * `size` - Width and height in pixels
///
/// # Returns
///
/// `size * size` opacity values.
///
/// # Examples
///
/// ```
/// use tuneforge::taskbar::{Glyph, glyph_alpha};
/// let pause = glyph_alpha(Glyph::Pause, 16);
/// assert_eq!(pause.len(), 256);
/// assert_eq!(pause[8 * 16 + 8], 0, "the gap between the bars");
/// ```
pub fn glyph_alpha(glyph: Glyph, size: u16) -> Vec<u8> {
    let samples = SUPERSAMPLING * SUPERSAMPLING;
    let step = 1.0 / (f32::from(size) * f32::from(SUPERSAMPLING));
    (0..size)
        .flat_map(|row| (0..size).map(move |column| (row, column)))
        .map(|(row, column)| {
            let inside = (0..samples)
                .filter(|sample| {
                    let (sub_row, sub_column) = (sample / SUPERSAMPLING, sample % SUPERSAMPLING);
                    // The centre of this sample, in the unit square.
                    let x = (f32::from(column * SUPERSAMPLING + sub_column) + 0.5) * step;
                    let y = (f32::from(row * SUPERSAMPLING + sub_row) + 0.5) * step;
                    covers(glyph, x, y)
                })
                .count();
            // `inside <= samples`, so this fits in a u8.
            u8::try_from(inside * 255 / usize::from(samples)).unwrap_or(u8::MAX)
        })
        .collect()
}

#[cfg(windows)]
pub use windows_impl::TaskbarButtons;

/// Without Windows there are no taskbar buttons; this stands in for them.
#[cfg(not(windows))]
#[derive(Debug)]
pub struct TaskbarButtons;

#[cfg(not(windows))]
impl TaskbarButtons {
    /// No taskbar buttons outside Windows: always `None`.
    pub fn install(
        _window: &tao::window::Window,
        _on_event: impl Fn(TaskbarEvent) + 'static,
    ) -> Option<Self> {
        None
    }

    /// Nothing to add outside Windows.
    pub fn add(&mut self) {}

    /// Nothing to show outside Windows.
    pub fn set_paused(&mut self, _paused: bool) {}
}

#[cfg(windows)]
mod windows_impl {
    use super::{Glyph, TaskbarEvent, ThumbButton, glyph_alpha};
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HGDIOBJ};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{
        DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass, THB_FLAGS,
        THB_ICON, THB_TOOLTIP, THBF_ENABLED, THBN_CLICKED, THUMBBUTTON, TaskbarList,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, DestroyIcon, GetSystemMetrics, HICON, ICONINFO, RegisterWindowMessageW,
        SM_CXSMICON, WM_COMMAND,
    };
    use windows::core::w;

    /// Our subclass's id on the window (any number unique to this code).
    const SUBCLASS_ID: usize = 0x7466_7462; // "tftb"

    /// What the subclass procedure needs; owned by [`TaskbarButtons`].
    struct Listener {
        /// The message Explorer sends when the window's taskbar button exists.
        created_message: u32,
        on_event: Box<dyn Fn(TaskbarEvent)>,
    }

    /// The buttons on the main window's taskbar preview.
    pub struct TaskbarButtons {
        hwnd: HWND,
        list: ITaskbarList3,
        /// The icons, by [`Glyph`] in declaration order.
        icons: [HICON; 4],
        /// Whether play/pause shows "Play".
        paused: bool,
        /// Freed in `drop`, after the subclass is removed.
        listener: *mut Listener,
    }

    impl std::fmt::Debug for TaskbarButtons {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("TaskbarButtons")
                .field("paused", &self.paused)
                .finish_non_exhaustive()
        }
    }

    impl TaskbarButtons {
        /// Listen for the taskbar's messages to `window` and prepare the
        /// buttons; they are shown by [`TaskbarButtons::add`] once
        /// `on_event` reports [`TaskbarEvent::Created`].
        ///
        /// # Arguments
        ///
        /// * `window` - The main window
        /// * `on_event` - Called on the window's thread for each event
        ///
        /// # Returns
        ///
        /// `None` (logged) if the taskbar cannot be reached.
        pub fn install(
            window: &tao::window::Window,
            on_event: impl Fn(TaskbarEvent) + 'static,
        ) -> Option<Self> {
            let hwnd = HWND(window.hwnd() as *mut std::ffi::c_void);
            // SAFETY: COM is initialised on this (the UI) thread by tao, and
            // `TaskbarList` is the documented class for `ITaskbarList3`.
            let list: ITaskbarList3 =
                match unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) } {
                    Ok(list) => list,
                    Err(e) => {
                        eprintln!("[taskbar] no taskbar: {e}");
                        return None;
                    }
                };
            // SAFETY: `list` is a live COM object.
            if let Err(e) = unsafe { list.HrInit() } {
                eprintln!("[taskbar] no taskbar: {e}");
                return None;
            }
            // SAFETY: plain call with a static string.
            let created_message = unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) };
            let listener = Box::into_raw(Box::new(Listener {
                created_message,
                on_event: Box::new(on_event),
            }));
            // SAFETY: `hwnd` is the live main window and this is its thread;
            // `listener` stays valid until `drop` removes the subclass.
            let subclassed = unsafe {
                SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, listener as usize)
            };
            if !subclassed.as_bool() {
                // SAFETY: the subclass was not installed, so nothing else
                // holds `listener`.
                drop(unsafe { Box::from_raw(listener) });
                eprintln!("[taskbar] cannot listen to the window");
                return None;
            }
            let size = u16::try_from(unsafe { GetSystemMetrics(SM_CXSMICON) })
                .ok()
                .filter(|&size| size > 0)
                .unwrap_or(16);
            let icons = [Glyph::Previous, Glyph::Play, Glyph::Pause, Glyph::Next]
                .map(|glyph| make_icon(glyph, size));
            Some(Self {
                hwnd,
                list,
                icons,
                paused: true,
                listener,
            })
        }

        /// Add the buttons. Call it when the taskbar reports
        /// [`TaskbarEvent::Created`] (again after Explorer restarts).
        pub fn add(&mut self) {
            let buttons = ThumbButton::ALL.map(|button| self.describe(button));
            // SAFETY: `hwnd` is the live main window; `buttons` is read
            // during the call only.
            if let Err(e) = unsafe { self.list.ThumbBarAddButtons(self.hwnd, &buttons) } {
                eprintln!("[taskbar] cannot add the buttons: {e}");
            }
        }

        /// Show play or pause on the middle button.
        ///
        /// # Arguments
        ///
        /// * `paused` - Whether the player is paused (or has nothing loaded)
        pub fn set_paused(&mut self, paused: bool) {
            if self.paused == paused {
                return;
            }
            self.paused = paused;
            let button = [self.describe(ThumbButton::PlayPause)];
            // SAFETY: as in `add`. Before the buttons exist this fails
            // harmlessly; `add` then uses the new state.
            let _ = unsafe { self.list.ThumbBarUpdateButtons(self.hwnd, &button) };
        }

        /// The Windows description of `button` in the current state.
        fn describe(&self, button: ThumbButton) -> THUMBBUTTON {
            let glyph = button.glyph(self.paused);
            let icon = match glyph {
                Glyph::Previous => self.icons[0],
                Glyph::Play => self.icons[1],
                Glyph::Pause => self.icons[2],
                Glyph::Next => self.icons[3],
            };
            let mut tip = [0u16; 260];
            // Leave the last element 0: the tooltip is NUL-terminated.
            for (slot, unit) in tip[..259]
                .iter_mut()
                .zip(button.tooltip(self.paused).encode_utf16())
            {
                *slot = unit;
            }
            THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: button.id(),
                hIcon: icon,
                szTip: tip,
                dwFlags: THBF_ENABLED,
                ..Default::default()
            }
        }
    }

    impl Drop for TaskbarButtons {
        fn drop(&mut self) {
            // SAFETY: removing our own subclass (harmless if the window is
            // gone); after that nothing calls `subclass_proc` with
            // `listener`, so it can be freed. The icons are ours.
            unsafe {
                let _ = RemoveWindowSubclass(self.hwnd, Some(subclass_proc), SUBCLASS_ID);
                drop(Box::from_raw(self.listener));
                for icon in self.icons {
                    let _ = DestroyIcon(icon);
                }
            }
        }
    }

    /// A white icon of `glyph`, `size` pixels square.
    fn make_icon(glyph: Glyph, size: u16) -> HICON {
        // Icons take BGRA pixels with straight (not premultiplied) alpha.
        let pixels: Vec<u8> = glyph_alpha(glyph, size)
            .into_iter()
            .flat_map(|alpha| [255, 255, 255, alpha])
            .collect();
        let (width, height) = (i32::from(size), i32::from(size));
        // SAFETY: `pixels` holds size*size 32-bit pixels and outlives the
        // call; the bitmaps are copied by `CreateIconIndirect` and deleted
        // afterwards.
        unsafe {
            let color = CreateBitmap(width, height, 1, 32, Some(pixels.as_ptr().cast()));
            // With alpha in the colour bitmap the mask is unused, but required.
            let mask = CreateBitmap(width, height, 1, 1, None);
            let info = ICONINFO {
                fIcon: true.into(),
                hbmMask: mask,
                hbmColor: color,
                ..Default::default()
            };
            let icon = CreateIconIndirect(&info).unwrap_or_default();
            let _ = DeleteObject(HGDIOBJ(color.0));
            let _ = DeleteObject(HGDIOBJ(mask.0));
            icon
        }
    }

    /// Sees the main window's messages before tao does: a click on one of our
    /// buttons and the "taskbar button created" message.
    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _subclass_id: usize,
        ref_data: usize,
    ) -> LRESULT {
        // SAFETY: `ref_data` is the `Listener` given to `SetWindowSubclass`,
        // alive until the subclass is removed.
        let listener = unsafe { &*(ref_data as *const Listener) };
        // WM_COMMAND packs the notification code in the high word of
        // `wparam` and the button id in the low word.
        let (code, id) = ((wparam.0 >> 16) & 0xFFFF, wparam.0 & 0xFFFF);
        if message == WM_COMMAND && code == THBN_CLICKED as usize {
            if let Some(button) = u32::try_from(id).ok().and_then(ThumbButton::from_id) {
                (listener.on_event)(TaskbarEvent::Clicked(button));
                return LRESULT(0);
            }
        } else if message == listener.created_message {
            (listener.on_event)(TaskbarEvent::Created);
        }
        // SAFETY: passing the message on, as a subclass must.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_commands_match() {
        for button in ThumbButton::ALL {
            assert_eq!(ThumbButton::from_id(button.id()), Some(button));
        }
        assert_eq!(ThumbButton::from_id(0), None, "menu ids are not ours");
        assert_eq!(ThumbButton::Previous.command(), PlayerCommand::Previous);
        assert_eq!(ThumbButton::PlayPause.command(), PlayerCommand::PlayPause);
        assert_eq!(ThumbButton::Next.command(), PlayerCommand::Next);
    }

    #[test]
    fn play_pause_shows_what_a_click_does() {
        assert_eq!(ThumbButton::PlayPause.tooltip(true), "Play");
        assert_eq!(ThumbButton::PlayPause.glyph(true), Glyph::Play);
        assert_eq!(ThumbButton::PlayPause.tooltip(false), "Pause");
        assert_eq!(ThumbButton::PlayPause.glyph(false), Glyph::Pause);
        assert_eq!(
            ThumbButton::Next.glyph(true),
            ThumbButton::Next.glyph(false)
        );
    }

    #[test]
    fn previous_mirrors_next() {
        let size = 16;
        let (next, previous) = (
            glyph_alpha(Glyph::Next, size),
            glyph_alpha(Glyph::Previous, size),
        );
        let size = usize::from(size);
        for row in 0..size {
            let next_row = &next[row * size..(row + 1) * size];
            let mut mirrored = previous[row * size..(row + 1) * size].to_vec();
            mirrored.reverse();
            // Within one sample's worth of rounding at the edges.
            for (a, b) in next_row.iter().zip(&mirrored) {
                assert!(
                    a.abs_diff(*b) <= 64,
                    "row {row}: {next_row:?} vs {mirrored:?}"
                );
            }
        }
    }

    #[test]
    fn glyphs_are_solid_inside_and_clear_outside() {
        let size: usize = 32;
        let at = |alpha: &[u8], x: usize, y: usize| alpha[y * size + x];
        let play = glyph_alpha(Glyph::Play, 32);
        assert_eq!(at(&play, 14, 16), 255, "inside the triangle");
        assert_eq!(at(&play, 2, 16), 0, "left of it");
        assert_eq!(at(&play, 26, 4), 0, "above the tip");
        let pause = glyph_alpha(Glyph::Pause, 32);
        assert_eq!(at(&pause, 10, 16), 255, "left bar");
        assert_eq!(at(&pause, 16, 16), 0, "gap");
        assert_eq!(at(&pause, 22, 16), 255, "right bar");
        assert!(play.iter().any(|&a| a > 0 && a < 255), "anti-aliased edges");
    }
}
