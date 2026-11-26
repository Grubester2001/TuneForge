//! System tray icon.
//!
//! ORIGIN: `src/tray.ts` (in `dist/main/tray-*.js`). The original:
//!
//! * only creates the tray when `options.tray` is true;
//! * left-click shows/hides the window, or toggles play/pause when
//!   `options.trayClickPlayPause` is set;
//! * right-click menu: Play/Pause, Next, Previous, Show, ─, Restart, ─, Quit;
//! * changes the icon to a "paused" variant and the tooltip to
//!   "YouTube Music: Artist - Title" whenever song info changes.
//!
//! Clicks and menu selections arrive as events on the main event loop (see
//! `UserEvent::TrayIcon` / `UserEvent::Menu` in main.rs), which calls
//! [`Tray::action_for_menu`] to work out what was clicked.

use crate::song_info::SongInfo;
use crate::window::APP_NAME;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// What a tray menu entry asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    PlayPause,
    Next,
    Previous,
    Show,
    Restart,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    /// Normal icon (`tray.png`).
    playing_icon: Icon,
    /// Shown while paused (`tray-paused.png`).
    paused_icon: Icon,
    /// Menu item ids, so events can be mapped back to actions.
    items: Vec<(MenuId, TrayAction)>,
}

/// Decode a PNG embedded in the binary into a tray icon.
fn icon_from_png(bytes: &[u8]) -> Icon {
    let img = image::load_from_memory(bytes)
        .expect("embedded tray icon is valid PNG")
        .into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).expect("embedded tray icon has valid size")
}

impl Tray {
    /// Create the tray icon and its menu. Call only when `options.tray` is on.
    ///
    /// Must be called on the main thread after the event loop exists (a
    /// Windows tray icon is tied to the thread that created it).
    pub fn new() -> Result<Self, tray_icon::Error> {
        // The original resizes to 16x16 * display scale; Windows scales the
        // icon to the right tray size on its own, so we pass it as-is.
        let playing_icon = icon_from_png(include_bytes!("../assets/tray.png"));
        let paused_icon = icon_from_png(include_bytes!("../assets/tray-paused.png"));

        // Same entries and order as the original template (English labels
        // from the original's `en` translation file).
        let entries = [
            ("Play/Pause", TrayAction::PlayPause),
            ("Next", TrayAction::Next),
            ("Previous", TrayAction::Previous),
            ("Show", TrayAction::Show),
            ("Restart App", TrayAction::Restart),
            ("Quit", TrayAction::Quit),
        ];
        let menu = Menu::new();
        let mut items = Vec::new();
        for (label, action) in entries {
            // Separators go before "Restart" and before "Quit".
            if matches!(action, TrayAction::Restart | TrayAction::Quit) {
                let _ = menu.append(&PredefinedMenuItem::separator());
            }
            let item = MenuItem::new(label, true, None);
            items.push((item.id().clone(), action));
            let _ = menu.append(&item);
        }

        let icon = TrayIconBuilder::new()
            .with_icon(playing_icon.clone())
            .with_tooltip(APP_NAME)
            .with_menu(Box::new(menu))
            // Left click is handled by us (show/hide); only right click
            // should open the menu. Same as the original on Windows.
            .with_menu_on_left_click(false)
            .build()?;

        Ok(Self {
            icon,
            playing_icon,
            paused_icon,
            items,
        })
    }

    /// Which action a menu event refers to (None if it is not one of ours).
    pub fn action_for_menu(&self, event: &MenuEvent) -> Option<TrayAction> {
        self.items
            .iter()
            .find(|(id, _)| *id == event.id)
            .map(|(_, a)| *a)
    }

    /// Update icon + tooltip from the current song. Port of the
    /// `registerCallback(...)` block at the end of tray.ts.
    pub fn update(&self, song: Option<&SongInfo>) {
        let Some(song) = song else { return };
        match song.is_paused {
            // No play/pause event seen yet: plain icon, keep the tooltip.
            None => {
                let _ = self.icon.set_icon(Some(self.playing_icon.clone()));
            }
            Some(paused) => {
                // Original string: "{{applicationName}}: {{artist}} - {{title}}"
                let tip = format!("{APP_NAME}: {} - {}", song.artist, song.title);
                // Windows limits tray tooltips to 127 characters.
                let tip: String = tip.chars().take(127).collect();
                let _ = self.icon.set_tooltip(Some(tip));
                let icon = if paused {
                    &self.paused_icon
                } else {
                    &self.playing_icon
                };
                let _ = self.icon.set_icon(Some(icon.clone()));
            }
        }
    }
}
