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

pub struct MediaKeys {
    /// Must be kept alive: dropping the manager unregisters every key.
    _manager: GlobalHotKeyManager,
    /// (hotkey id, command) pairs.
    bindings: Vec<(u32, PlayerCommand)>,
}

impl MediaKeys {
    /// Register the three media keys. A key another app already owns is
    /// skipped with a warning instead of failing the whole startup.
    pub fn register() -> Result<Self, global_hotkey::Error> {
        let manager = GlobalHotKeyManager::new()?;
        let wanted = [
            (Code::MediaPlayPause, PlayerCommand::PlayPause),
            (Code::MediaTrackNext, PlayerCommand::Next),
            (Code::MediaTrackPrevious, PlayerCommand::Previous),
        ];
        let mut bindings = Vec::new();
        for (code, cmd) in wanted {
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
        if event.state != HotKeyState::Pressed {
            return None;
        }
        self.bindings
            .iter()
            .find(|(id, _)| *id == event.id)
            .map(|(_, cmd)| cmd.clone())
    }
}
