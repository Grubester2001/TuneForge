//! Hooks into the operating system: the `youtubemusic://` link handler and
//! start at login.
//!
//! ORIGIN: `app.setAsDefaultProtocolClient("youtubemusic")` in
//! protocol-handler.ts and `app.setLoginItemSettings({ openAtLogin })` in
//! index.ts. Like the original, main.rs applies both settings on every start,
//! so they keep pointing at the right file if the exe was moved.
//!
//! Both only touch the current user's settings (no administrator rights):
//! * Start at login: the `auto-launch` crate (Windows `HKCU\...\Run` value,
//!   Linux `~/.config/autostart/tuneforge.desktop`).
//! * `youtubemusic://`: `HKCU\Software\Classes\youtubemusic` on Windows; on
//!   Linux a launcher entry plus `mimeapps.list` (see `xdg`).

use std::path::Path;

/// Name used for the login item.
const APP_NAME: &str = "TuneForge";

/// Why a setting could not be applied.
#[derive(Debug, thiserror::Error)]
pub enum SystemError {
    /// The exe path is not valid Unicode, so it cannot be written to the OS.
    #[error("the program path {0:?} is not valid Unicode")]
    BadPath(std::path::PathBuf),
    /// Reading or writing the start-at-login entry failed.
    #[error("start at login: {0}")]
    StartAtLogin(#[from] auto_launch::Error),
    /// Reading or writing the registry failed.
    #[cfg(windows)]
    #[error("registry: {0}")]
    Registry(#[from] windows_core::Error),
    /// Writing the launcher entry or link settings failed (Linux).
    #[error("desktop entry: {0}")]
    Io(#[from] std::io::Error),
    /// The user has no home folder to write the launcher entry to (Linux).
    #[error("no home folder")]
    NoHomeFolder,
}

/// What a setter did, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The OS already matched the setting.
    Unchanged,
    /// Turned on (or re-pointed at this exe).
    Enabled,
    /// Turned off.
    Disabled,
}

fn path_str(exe: &Path) -> Result<&str, SystemError> {
    exe.to_str()
        .ok_or_else(|| SystemError::BadPath(exe.to_path_buf()))
}

/// Start `exe` when the user signs in, or stop doing so.
///
/// # Errors
///
/// Returns [`SystemError`] if the path is not Unicode or the OS refuses.
pub fn set_start_at_login(enabled: bool, exe: &Path) -> Result<Change, SystemError> {
    let launcher = auto_launch::AutoLaunchBuilder::new()
        .set_app_name(APP_NAME)
        .set_app_path(path_str(exe)?)
        .build()?;
    match (enabled, launcher.is_enabled()?) {
        (true, _) => {
            // Always (re)write, so the entry follows a moved exe.
            launcher.enable()?;
            Ok(Change::Enabled)
        }
        (false, true) => {
            launcher.disable()?;
            Ok(Change::Disabled)
        }
        (false, false) => Ok(Change::Unchanged),
    }
}

/// The command Windows runs for a link: `"C:\path\tuneforge.exe" "%1"`
/// (`%1` is replaced by the link).
pub fn handler_command(exe: &Path) -> String {
    format!("\"{}\" \"%1\"", exe.display())
}

/// Make `exe` the handler for `youtubemusic://` links, or remove that.
///
/// Turning it off only removes a registration that points at `exe` (on
/// Linux: at TuneForge's launcher entry), so another app's is left alone. On
/// Linux this also installs TuneForge's icon and launcher entry (see `xdg`).
///
/// # Errors
///
/// Returns [`SystemError`] if the registry or the files cannot be written.
pub fn set_protocol_handler(enabled: bool, exe: &Path) -> Result<Change, SystemError> {
    #[cfg(windows)]
    {
        registry::set_handler(registry::CLASSES, enabled, exe)
    }
    #[cfg(not(windows))]
    {
        let dirs = crate::xdg::XdgDirs::of_user().ok_or(SystemError::NoHomeFolder)?;
        Ok(crate::xdg::install(&dirs, exe, enabled)?)
    }
}

#[cfg(windows)]
mod registry {
    use super::{Change, SystemError, handler_command};
    use crate::protocol::SCHEME;
    use std::path::Path;
    use windows_registry::CURRENT_USER;

    /// Per-user file and link associations.
    pub const CLASSES: &str = r"Software\Classes";

    /// Register or unregister under `HKCU\<classes>\youtubemusic`.
    /// `classes` is a parameter so tests can use a scratch key.
    pub fn set_handler(classes: &str, enabled: bool, exe: &Path) -> Result<Change, SystemError> {
        let scheme_key = format!(r"{classes}\{SCHEME}");
        let command_key = format!(r"{scheme_key}\shell\open\command");
        let wanted = handler_command(exe);
        // The value "" is the key's default value.
        let current = CURRENT_USER
            .open(&command_key)
            .and_then(|k| k.get_string(""))
            .ok();

        if enabled {
            if current.as_deref() == Some(wanted.as_str()) {
                return Ok(Change::Unchanged);
            }
            if let Some(other) = current {
                eprintln!("[system] replacing the youtubemusic:// handler {other}");
            }
            let scheme = CURRENT_USER.create(&scheme_key)?;
            scheme.set_string("", format!("URL:{SCHEME}"))?;
            scheme.set_string("URL Protocol", "")?;
            CURRENT_USER.create(&command_key)?.set_string("", &wanted)?;
            Ok(Change::Enabled)
        } else if current.as_deref() == Some(wanted.as_str()) {
            CURRENT_USER.remove_tree(&scheme_key)?;
            Ok(Change::Disabled)
        } else {
            Ok(Change::Unchanged)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A scratch key under HKCU, removed again when the test ends (also
        /// on failure, because `Drop` runs during a panic).
        struct Scratch(String);
        impl Scratch {
            fn new(name: &str) -> Self {
                Self(format!(
                    r"Software\tuneforge-test-{name}-{}",
                    std::process::id()
                ))
            }
        }
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = CURRENT_USER.remove_tree(&self.0);
            }
        }

        fn command(classes: &str) -> Option<String> {
            CURRENT_USER
                .open(format!(r"{classes}\{SCHEME}\shell\open\command"))
                .and_then(|k| k.get_string(""))
                .ok()
        }

        #[test]
        fn register_and_unregister() {
            let scratch = Scratch::new("protocol");
            let exe = Path::new(r"C:\Apps\tuneforge.exe");

            assert_eq!(
                set_handler(&scratch.0, true, exe).expect("write"),
                Change::Enabled
            );
            assert_eq!(
                command(&scratch.0).as_deref(),
                Some(r#""C:\Apps\tuneforge.exe" "%1""#)
            );
            let scheme = CURRENT_USER
                .open(format!(r"{}\{SCHEME}", scratch.0))
                .expect("scheme key");
            assert_eq!(scheme.get_string("URL Protocol").expect("marker"), "");

            assert_eq!(
                set_handler(&scratch.0, true, exe).expect("write"),
                Change::Unchanged
            );
            assert_eq!(
                set_handler(&scratch.0, false, exe).expect("write"),
                Change::Disabled
            );
            assert_eq!(command(&scratch.0), None);
        }

        #[test]
        fn another_apps_handler_is_not_removed() {
            let scratch = Scratch::new("other");
            let original = Path::new(r"C:\Program Files\YouTube Music\YouTube Music.exe");
            set_handler(&scratch.0, true, original).expect("write");

            let ours = Path::new(r"C:\Apps\tuneforge.exe");
            assert_eq!(
                set_handler(&scratch.0, false, ours).expect("ok"),
                Change::Unchanged
            );
            assert!(command(&scratch.0).is_some_and(|c| c.contains("YouTube Music.exe")));

            // Enabling takes it over.
            assert_eq!(
                set_handler(&scratch.0, true, ours).expect("write"),
                Change::Enabled
            );
            assert!(command(&scratch.0).is_some_and(|c| c.contains("tuneforge.exe")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handler_command_quotes_the_path_and_link() {
        assert_eq!(
            handler_command(Path::new(r"C:\My Apps\tuneforge.exe")),
            r#""C:\My Apps\tuneforge.exe" "%1""#
        );
    }
}
