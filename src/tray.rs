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
//! NEW IN THIS PORT: the menu starts with the song playing, with its cover
//! (see `crate::covers`); clicking it shows the window.
//!
//! Clicks and menu selections arrive as events on the main event loop (see
//! `UserEvent::TrayIcon` / `UserEvent::Menu` in main.rs), which calls
//! [`Tray::action_for_menu`] to work out what was clicked.

use crate::covers::MENU_ICON_SIZE;
use crate::song_info::SongInfo;
use crate::window::APP_NAME;
use std::cell::RefCell;
use tray_icon::menu::{
    Icon as MenuIcon, IconMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// What a tray menu entry asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    /// Toggle play/pause.
    PlayPause,
    /// Skip to the next track.
    Next,
    /// Go to the previous track.
    Previous,
    /// Bring the window to the front.
    Show,
    /// Restart the app.
    Restart,
    /// Quit the app (closing the window only hides it while the tray exists).
    Quit,
}

/// Menu entries in order: same entries and order as the original template
/// (English labels from the original's `en` translation file).
const MENU: [(&str, TrayAction); 6] = [
    ("Play/Pause", TrayAction::PlayPause),
    ("Next", TrayAction::Next),
    ("Previous", TrayAction::Previous),
    ("Show", TrayAction::Show),
    ("Restart App", TrayAction::Restart),
    ("Quit", TrayAction::Quit),
];

/// Windows limits tray tooltips to 127 characters.
const MAX_TOOLTIP_CHARS: usize = 127;

/// Whether the menu has a separator line just above this entry (before
/// "Restart" and before "Quit").
fn separator_before(action: TrayAction) -> bool {
    matches!(action, TrayAction::Restart | TrayAction::Quit)
}

/// The tooltip's line for a song. Original string:
/// `"{{applicationName}}: {{artist}} - {{title}}"`.
fn song_line(song: &SongInfo) -> String {
    format!("{APP_NAME}: {} - {}", song.artist, song.title)
}

/// The whole tooltip: a download's progress (NEW IN THIS PORT) above the
/// song line, cut to [`MAX_TOOLTIP_CHARS`] characters (not bytes, so a
/// multi-byte character is never split).
fn tooltip(song_line: &str, status: Option<&str>) -> String {
    let mut tip = match status {
        Some(status) => format!("{status}\n{song_line}"),
        None => song_line.to_owned(),
    };
    // `char_indices().nth(n)` finds the byte offset of the (n+1)-th
    // character; cutting there keeps exactly n characters, in place.
    if let Some((cut, _)) = tip.char_indices().nth(MAX_TOOLTIP_CHARS) {
        tip.truncate(cut);
    }
    tip
}

/// Text of the "now playing" menu entry. A lone `&` in a Windows menu
/// underlines the next letter (a keyboard shortcut), so it is doubled to
/// show as itself.
fn now_playing_label(song: &SongInfo) -> String {
    format!("{} - {}", song.artist, song.title).replace('&', "&&")
}

/// The tray icon with its menu. Dropping it removes the icon.
pub struct Tray {
    icon: TrayIcon,
    /// The first menu entry: the song playing, with its cover.
    now_playing: IconMenuItem,
    /// Normal icon (`tray.png`).
    playing_icon: Icon,
    /// Shown while paused (`tray-paused.png`).
    paused_icon: Icon,
    /// Menu item ids, so events can be mapped back to actions.
    items: Vec<(MenuId, TrayAction)>,
    /// The tooltip's song line. `RefCell` allows changing it through `&self`
    /// (the tray is only used on the UI thread).
    song_line: RefCell<String>,
    /// A running download's progress, shown above the song line.
    status: RefCell<Option<String>>,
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
    ///
    /// # Errors
    ///
    /// Returns the `tray-icon` error if the OS refuses to add the icon.
    pub fn new() -> Result<Self, tray_icon::Error> {
        // The original resizes to 16x16 * display scale; Windows scales the
        // icon to the right tray size on its own, so we pass it as-is.
        let playing_icon = icon_from_png(include_bytes!("../assets/tray.png"));
        let paused_icon = icon_from_png(include_bytes!("../assets/tray-paused.png"));

        let menu = Menu::new();
        let mut items = Vec::with_capacity(MENU.len() + 1);
        let now_playing = IconMenuItem::new(APP_NAME, true, None, None);
        items.push((now_playing.id().clone(), TrayAction::Show));
        let _ = menu.append(&now_playing);
        let _ = menu.append(&PredefinedMenuItem::separator());
        for (label, action) in MENU {
            if separator_before(action) {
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
            now_playing,
            playing_icon,
            paused_icon,
            items,
            song_line: RefCell::new(APP_NAME.to_owned()),
            status: RefCell::new(None),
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
        self.now_playing.set_text(now_playing_label(song));
        match song.is_paused {
            // No play/pause event seen yet: plain icon, keep the tooltip.
            None => {
                let _ = self.icon.set_icon(Some(self.playing_icon.clone()));
            }
            Some(paused) => {
                *self.song_line.borrow_mut() = song_line(song);
                self.refresh_tooltip();
                let icon = if paused {
                    &self.paused_icon
                } else {
                    &self.playing_icon
                };
                let _ = self.icon.set_icon(Some(icon.clone()));
            }
        }
    }

    /// Show a download's progress in the tooltip, or stop showing it.
    pub fn set_status(&self, status: Option<&str>) {
        *self.status.borrow_mut() = status.map(str::to_owned);
        self.refresh_tooltip();
    }

    fn refresh_tooltip(&self) {
        let tip = tooltip(&self.song_line.borrow(), self.status.borrow().as_deref());
        let _ = self.icon.set_tooltip(Some(tip));
    }

    /// Show `rgba` ([`MENU_ICON_SIZE`] square RGBA pixels, from
    /// `Cover::into_parts`) as the song's cover in the menu, or none.
    pub fn set_cover(&self, rgba: Option<Vec<u8>>) {
        let icon = rgba.and_then(|rgba| {
            MenuIcon::from_rgba(rgba, MENU_ICON_SIZE, MENU_ICON_SIZE)
                .map_err(|e| eprintln!("[tray] cannot show the cover: {e}"))
                .ok()
        });
        self.now_playing.set_icon(icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(artist: &str, title: &str) -> SongInfo {
        SongInfo {
            artist: artist.into(),
            title: title.into(),
            ..SongInfo::default()
        }
    }

    #[test]
    fn menu_matches_the_original_order() {
        let labels: Vec<&str> = MENU.iter().map(|(label, _)| *label).collect();
        assert_eq!(
            labels,
            [
                "Play/Pause",
                "Next",
                "Previous",
                "Show",
                "Restart App",
                "Quit"
            ]
        );
        let separated: Vec<TrayAction> = MENU
            .iter()
            .map(|(_, a)| *a)
            .filter(|a| separator_before(*a))
            .collect();
        assert_eq!(separated, [TrayAction::Restart, TrayAction::Quit]);
    }

    #[test]
    fn now_playing_shows_ampersands_as_themselves() {
        assert_eq!(
            now_playing_label(&song("Simon & Garfunkel", "Mrs. Robinson")),
            "Simon && Garfunkel - Mrs. Robinson"
        );
    }

    #[test]
    fn tooltip_names_artist_and_title() {
        let line = song_line(&song("Daft Punk", "Get Lucky"));
        assert_eq!(tooltip(&line, None), "YouTube Music: Daft Punk - Get Lucky");
        assert_eq!(
            tooltip(&line, Some("Downloading: 5%")),
            "Downloading: 5%\nYouTube Music: Daft Punk - Get Lucky"
        );
    }

    #[test]
    fn tooltip_is_cut_by_characters_not_bytes() {
        // Multibyte characters: a byte-based cut could split one and panic.
        let long = "\u{00e9}".repeat(300);
        let tip = tooltip(&song_line(&song("Artist", &long)), None);
        assert_eq!(tip.chars().count(), MAX_TOOLTIP_CHARS);
        assert!(tip.starts_with("YouTube Music: Artist - \u{00e9}"));

        let short = tooltip(&song_line(&song("A", "B")), None);
        assert_eq!(short, "YouTube Music: A - B");
    }
}
