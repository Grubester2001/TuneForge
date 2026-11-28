//! System-wide keys: the hardware media keys (Play/Pause, Next, Previous)
//! and precise-volume's optional volume shortcuts.
//!
//! ORIGIN: the "shortcuts" plugin (`dist/main/shortcuts-*.js`):
//!
//! ```js
//! if (config.overrideMediaKeys) {
//!   register(win.webContents, "MediaPlayPause",     playPause);
//!   register(win.webContents, "MediaNextTrack",     next);
//!   register(win.webContents, "MediaPreviousTrack", previous);
//! }
//! ```
//!
//! and the "precise-volume" plugin's `globalShortcut.register(volumeUp, ...)`.
//! See `ShortcutsConfig` in src/config.rs for why this port turns the media
//! keys on by default.
//!
//! The keys work while the window is hidden or unfocused. Presses arrive on
//! the event loop as `UserEvent::HotKey` (see main.rs) and are converted
//! with [`GlobalKeys::command_for`].

use crate::config::VolumeShortcuts;
use crate::player::PlayerCommand;
use global_hotkey::hotkey::{Code, HotKey};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

/// The registered system-wide keys.
pub struct GlobalKeys {
    /// Must be kept alive: dropping the manager unregisters every key.
    _manager: GlobalHotKeyManager,
    /// (hotkey id, command) pairs.
    bindings: Vec<(u32, PlayerCommand)>,
}

impl GlobalKeys {
    /// Register `wanted`. A key another app already owns is skipped with a
    /// warning instead of failing the whole startup.
    ///
    /// # Errors
    ///
    /// Returns the `global-hotkey` error if the hotkey manager cannot start.
    pub fn register(wanted: Vec<(HotKey, PlayerCommand)>) -> Result<Self, global_hotkey::Error> {
        let manager = GlobalHotKeyManager::new()?;
        let mut bindings = Vec::with_capacity(wanted.len());
        for (hotkey, cmd) in wanted {
            match manager.register(hotkey) {
                Ok(()) => bindings.push((hotkey.id(), cmd)),
                Err(err) => eprintln!("[global-keys] could not register {hotkey}: {err}"),
            }
        }
        Ok(Self {
            _manager: manager,
            bindings,
        })
    }

    /// Map a hotkey event to a player command. Only key *presses* count, so
    /// one press does not fire twice (press + release).
    pub fn command_for(&self, event: &GlobalHotKeyEvent) -> Option<PlayerCommand> {
        lookup(&self.bindings, event)
    }
}

/// The three media keys and what each one does.
pub fn media_key_bindings() -> Vec<(HotKey, PlayerCommand)> {
    [
        (Code::MediaPlayPause, PlayerCommand::PlayPause),
        (Code::MediaTrackNext, PlayerCommand::Next),
        (Code::MediaTrackPrevious, PlayerCommand::Previous),
    ]
    .into_iter()
    .map(|(code, cmd)| (HotKey::new(None, code), cmd))
    .collect()
}

/// precise-volume's `globalShortcuts`. Electron accelerator strings such as
/// `"CommandOrControl+Shift+Up"` are parsed as-is; empty entries are skipped,
/// and invalid ones are skipped with a warning.
pub fn volume_bindings(shortcuts: &VolumeShortcuts) -> Vec<(HotKey, PlayerCommand)> {
    [
        (&shortcuts.volume_up, true),
        (&shortcuts.volume_down, false),
    ]
    .into_iter()
    .filter(|(accelerator, _)| !accelerator.trim().is_empty())
    .filter_map(
        |(accelerator, up)| match accelerator.trim().parse::<HotKey>() {
            Ok(hotkey) => Some((hotkey, PlayerCommand::ChangeVolume(up))),
            Err(e) => {
                eprintln!("[global-keys] ignoring the volume shortcut {accelerator:?}: {e}");
                None
            }
        },
    )
    .collect()
}

/// The command bound to the key in `event`, for presses only.
fn lookup(bindings: &[(u32, PlayerCommand)], event: &GlobalHotKeyEvent) -> Option<PlayerCommand> {
    if event.state != HotKeyState::Pressed {
        return None;
    }
    bindings
        .iter()
        .find(|(id, _)| *id == event.id)
        .map(|(_, cmd)| cmd.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use global_hotkey::hotkey::Modifiers;

    /// The bindings `register` would make if every key were free. Builds
    /// ids without touching the OS.
    fn ids(wanted: Vec<(HotKey, PlayerCommand)>) -> Vec<(u32, PlayerCommand)> {
        wanted.into_iter().map(|(k, cmd)| (k.id(), cmd)).collect()
    }

    fn event(hotkey: HotKey, state: HotKeyState) -> GlobalHotKeyEvent {
        GlobalHotKeyEvent {
            id: hotkey.id(),
            state,
        }
    }

    #[test]
    fn media_key_presses_map_to_commands() {
        let b = ids(media_key_bindings());
        let press = |code| lookup(&b, &event(HotKey::new(None, code), HotKeyState::Pressed));
        assert_eq!(press(Code::MediaPlayPause), Some(PlayerCommand::PlayPause));
        assert_eq!(press(Code::MediaTrackNext), Some(PlayerCommand::Next));
        assert_eq!(
            press(Code::MediaTrackPrevious),
            Some(PlayerCommand::Previous)
        );
    }

    #[test]
    fn releases_and_unknown_keys_do_nothing() {
        let b = ids(media_key_bindings());
        let play = HotKey::new(None, Code::MediaPlayPause);
        assert_eq!(lookup(&b, &event(play, HotKeyState::Released)), None);
        assert_eq!(
            lookup(
                &b,
                &event(HotKey::new(None, Code::KeyA), HotKeyState::Pressed)
            ),
            None
        );
    }

    #[test]
    fn volume_shortcuts_parse_electron_accelerators() {
        let shortcuts = VolumeShortcuts {
            volume_up: "CommandOrControl+Shift+Up".into(),
            volume_down: "Alt+F9".into(),
        };
        let b = volume_bindings(&shortcuts);
        let up = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::ArrowUp);
        let down = HotKey::new(Some(Modifiers::ALT), Code::F9);
        assert_eq!(
            b,
            [
                (up, PlayerCommand::ChangeVolume(true)),
                (down, PlayerCommand::ChangeVolume(false))
            ]
        );
    }

    #[test]
    fn empty_and_invalid_volume_shortcuts_are_skipped() {
        assert!(volume_bindings(&VolumeShortcuts::default()).is_empty());
        let bad = VolumeShortcuts {
            volume_up: "Shift+NotAKey".into(),
            volume_down: "  ".into(),
        };
        assert!(volume_bindings(&bad).is_empty());
    }
}
