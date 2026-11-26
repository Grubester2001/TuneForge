//! Hardware media keys (Play/Pause, Next, Previous).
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
//! See `ShortcutsConfig` in src/config.rs for why this port turns the keys
//! on by default.
//!
//! The keys are registered system-wide, so they work while the window is
//! hidden or unfocused. Presses arrive on the event loop as
//! `UserEvent::HotKey` (see main.rs) and are converted with
//! [`MediaKeys::command_for`].

use crate::player::PlayerCommand;
use global_hotkey::hotkey::{Code, HotKey};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

/// The three system-wide media keys, while registered.
pub struct MediaKeys {
    /// Must be kept alive: dropping the manager unregisters every key.
    _manager: GlobalHotKeyManager,
    /// (hotkey id, command) pairs.
    bindings: Vec<(u32, PlayerCommand)>,
}

impl MediaKeys {
    /// Register the three media keys. A key another app already owns is
    /// skipped with a warning instead of failing the whole startup.
    ///
    /// # Errors
    ///
    /// Returns the `global-hotkey` error if the hotkey manager cannot start.
    pub fn register() -> Result<Self, global_hotkey::Error> {
        let manager = GlobalHotKeyManager::new()?;
        let mut bindings = Vec::with_capacity(WANTED.len());
        for (code, cmd) in WANTED {
            let hotkey = HotKey::new(None, code);
            match manager.register(hotkey) {
                Ok(()) => bindings.push((hotkey.id(), cmd)),
                Err(err) => eprintln!("[media-keys] could not register {code:?}: {err}"),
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

/// The keys we want and what each one does.
const WANTED: [(Code, PlayerCommand); 3] = [
    (Code::MediaPlayPause, PlayerCommand::PlayPause),
    (Code::MediaTrackNext, PlayerCommand::Next),
    (Code::MediaTrackPrevious, PlayerCommand::Previous),
];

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

    /// The bindings `register` would make if every key were free. Builds
    /// ids without touching the OS.
    fn bindings() -> Vec<(u32, PlayerCommand)> {
        WANTED
            .iter()
            .map(|(code, cmd)| (HotKey::new(None, *code).id(), cmd.clone()))
            .collect()
    }

    fn event(code: Code, state: HotKeyState) -> GlobalHotKeyEvent {
        GlobalHotKeyEvent {
            id: HotKey::new(None, code).id(),
            state,
        }
    }

    #[test]
    fn presses_map_to_commands() {
        let b = bindings();
        let press = |code| lookup(&b, &event(code, HotKeyState::Pressed));
        assert_eq!(press(Code::MediaPlayPause), Some(PlayerCommand::PlayPause));
        assert_eq!(press(Code::MediaTrackNext), Some(PlayerCommand::Next));
        assert_eq!(
            press(Code::MediaTrackPrevious),
            Some(PlayerCommand::Previous)
        );
    }

    #[test]
    fn releases_and_unknown_keys_do_nothing() {
        let b = bindings();
        assert_eq!(
            lookup(&b, &event(Code::MediaPlayPause, HotKeyState::Released)),
            None
        );
        assert_eq!(lookup(&b, &event(Code::KeyA, HotKeyState::Pressed)), None);
    }
}
