//! A desktop notification when a song starts (port of the `notifications`
//! plugin): the title, the artist and album, and the cover.
//!
//! [`Announcer`] decides when (a new song that plays, or optionally a song
//! that plays again after a pause); [`show`] puts the notification up,
//! through the `notify-rust` crate: a toast on Windows, the desktop's
//! notification service (D-Bus) on Linux.
//!
//! On Windows a toast names the app that sent it by its AppUserModelID. An
//! app without an installer-registered identity gets "Windows PowerShell",
//! so [`register_app_identity`] registers TuneForge's under
//! `HKCU\Software\Classes\AppUserModelId`, with its name and icon. That
//! needs no shortcut, so the zip version is named correctly too.

use crate::config::{NotificationUrgency, NotificationsConfig};
use crate::song_info::SongInfo;
use std::path::PathBuf;

/// TuneForge's AppUserModelID: Windows shows toasts under the name and icon
/// registered for it.
pub const APP_USER_MODEL_ID: &str = "TuneForge.Player";

/// Why a notification could not be shown.
#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    /// The system refused it (no notification service, notifications off).
    #[error("could not show the notification: {0}")]
    Show(String),
    /// TuneForge's name and icon could not be registered (Windows).
    #[error("could not register TuneForge for notifications: {0}")]
    Register(String),
}

/// What one notification says.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// The song's title.
    pub title: String,
    /// "Artist" or "Artist - Album".
    pub body: String,
    /// The cover's file, when it is cached.
    pub image: Option<PathBuf>,
}

impl Notice {
    /// The notification for `song`.
    ///
    /// # Arguments
    ///
    /// * `song` - What started playing
    /// * `image` - The cover's file, if there is one
    ///
    /// # Examples
    ///
    /// ```
    /// use tuneforge::notifications::Notice;
    /// use tuneforge::song_info::SongInfo;
    /// let song = SongInfo {
    ///     title: "Sleigh Ride".into(),
    ///     artist: "Andy Williams".into(),
    ///     album: Some("Christmas Album".into()),
    ///     ..SongInfo::default()
    /// };
    /// assert_eq!(Notice::for_song(&song, None).body, "Andy Williams - Christmas Album");
    /// ```
    pub fn for_song(song: &SongInfo, image: Option<PathBuf>) -> Self {
        let body = match song.album.as_deref().filter(|album| !album.is_empty()) {
            Some(album) if !song.artist.is_empty() => format!("{} - {album}", song.artist),
            Some(album) => album.to_owned(),
            None => song.artist.clone(),
        };
        Self {
            title: song.title.clone(),
            body,
            image,
        }
    }
}

/// Decides which play events get a notification. One per source (YouTube
/// Music, the stations), as their songs are told apart by their ids.
#[derive(Debug, Default)]
pub struct Announcer {
    /// The song last announced.
    announced: Option<String>,
    /// Whether the song last seen was paused.
    was_paused: bool,
}

impl Announcer {
    /// Whether `song`, as just reported, should be announced: a song that
    /// starts playing for the first time, or (with `unpauseNotification`) a
    /// song that plays again after a pause.
    ///
    /// # Arguments
    ///
    /// * `song` - The song as the page reports it now
    /// * `cfg` - The plugin's settings
    ///
    /// # Examples
    ///
    /// ```
    /// use tuneforge::config::NotificationsConfig;
    /// use tuneforge::notifications::Announcer;
    /// use tuneforge::song_info::SongInfo;
    /// let mut announcer = Announcer::default();
    /// let cfg = NotificationsConfig { enabled: true, ..Default::default() };
    /// let playing = SongInfo {
    ///     video_id: "a".into(),
    ///     title: "Song".into(),
    ///     is_paused: Some(false),
    ///     ..Default::default()
    /// };
    /// assert!(announcer.should_announce(&playing, &cfg));
    /// assert!(!announcer.should_announce(&playing, &cfg), "once per song");
    /// ```
    pub fn should_announce(&mut self, song: &SongInfo, cfg: &NotificationsConfig) -> bool {
        let paused = song.is_paused != Some(false);
        let resumed = self.was_paused && !paused;
        self.was_paused = paused;
        if !cfg.enabled || paused || song.title.is_empty() {
            return false;
        }
        let first_play = self.announced.as_deref() != Some(song.video_id.as_str());
        if first_play || (resumed && cfg.unpause_notification) {
            self.announced = Some(song.video_id.clone());
            return true;
        }
        false
    }
}

/// Put `notice` up. Blocking (it talks to the system): call it from a
/// background thread.
///
/// # Arguments
///
/// * `notice` - What it says
/// * `urgency` - How insistent it is
///
/// # Errors
///
/// Returns [`NotifyError::Show`] if the system refuses it.
pub fn show(notice: &Notice, urgency: NotificationUrgency) -> Result<(), NotifyError> {
    let mut notification = notify_rust::Notification::new();
    notification
        .summary(&notice.title)
        .body(&notice.body)
        .appname("TuneForge");
    // macOS has no urgency in notify-rust without a preview feature.
    #[cfg(not(target_os = "macos"))]
    notification.urgency(match urgency {
        NotificationUrgency::Low => notify_rust::Urgency::Low,
        NotificationUrgency::Normal => notify_rust::Urgency::Normal,
        NotificationUrgency::Critical => notify_rust::Urgency::Critical,
    });
    #[cfg(target_os = "macos")]
    let _ = urgency;
    #[cfg(windows)]
    notification.app_id(APP_USER_MODEL_ID);
    if let Some(image) = notice.image.as_deref().and_then(|path| path.to_str()) {
        notification.image_path(image);
    }
    notification
        .show()
        .map(drop)
        .map_err(|e| NotifyError::Show(e.to_string()))
}

/// Register TuneForge's name and icon for its toasts (Windows; nothing to do
/// elsewhere). The icon is written next to the app's other data, as the
/// registry can only point at a file. Safe to call on every start.
///
/// # Errors
///
/// Returns [`NotifyError::Register`] if the icon or the registry key cannot
/// be written.
pub fn register_app_identity() -> Result<(), NotifyError> {
    #[cfg(windows)]
    {
        let dir = dirs::data_local_dir()
            .ok_or_else(|| NotifyError::Register("no local data folder".into()))?
            .join(crate::config::APP_DIR_NAME);
        windows::register(windows::CLASSES, &dir)
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

#[cfg(windows)]
mod windows {
    use super::{APP_USER_MODEL_ID, NotifyError};
    use std::path::Path;
    use windows_registry::CURRENT_USER;

    /// Per-user registrations.
    pub const CLASSES: &str = r"Software\Classes";

    /// TuneForge's icon, as Windows shows it on a toast.
    const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

    /// Write the icon into `dir` and the `AppUserModelId\TuneForge.Player`
    /// key under `classes` (parameters so tests can use scratch ones).
    pub fn register(classes: &str, dir: &Path) -> Result<(), NotifyError> {
        let fail = |e: &dyn std::fmt::Display| NotifyError::Register(e.to_string());
        let icon = dir.join("notification-icon.png");
        let current = std::fs::read(&icon).ok();
        if current.as_deref() != Some(ICON_PNG) {
            std::fs::create_dir_all(dir).map_err(|e| fail(&e))?;
            std::fs::write(&icon, ICON_PNG).map_err(|e| fail(&e))?;
        }
        let key = CURRENT_USER
            .create(format!(r"{classes}\AppUserModelId\{APP_USER_MODEL_ID}"))
            .map_err(|e| fail(&e))?;
        key.set_string("DisplayName", "TuneForge")
            .map_err(|e| fail(&e))?;
        key.set_string("IconUri", icon.to_string_lossy().as_ref())
            .map_err(|e| fail(&e))?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn registers_the_name_and_icon() {
            let scratch = format!("tuneforge-test-aumid-{}", std::process::id());
            let classes = format!(r"Software\{scratch}");
            let dir = std::env::temp_dir().join(&scratch);
            let result = register(&classes, &dir);
            let key = CURRENT_USER.open(format!(r"{classes}\AppUserModelId\{APP_USER_MODEL_ID}"));
            let name = key
                .as_ref()
                .ok()
                .and_then(|k| k.get_string("DisplayName").ok());
            let icon = key.as_ref().ok().and_then(|k| k.get_string("IconUri").ok());
            let _ = CURRENT_USER.remove_tree(&classes);
            let icon_written = dir.join("notification-icon.png").is_file();
            let _ = std::fs::remove_dir_all(&dir);

            result.expect("registered");
            assert_eq!(name.as_deref(), Some("TuneForge"));
            assert!(icon.is_some_and(|icon| icon.ends_with("notification-icon.png")));
            assert!(icon_written);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, paused: Option<bool>) -> SongInfo {
        SongInfo {
            video_id: id.into(),
            title: format!("Song {id}"),
            artist: "Artist".into(),
            is_paused: paused,
            ..SongInfo::default()
        }
    }

    fn on(unpause: bool) -> NotificationsConfig {
        NotificationsConfig {
            enabled: true,
            unpause_notification: unpause,
            ..NotificationsConfig::default()
        }
    }

    #[test]
    fn a_song_is_announced_when_it_first_plays() {
        let mut announcer = Announcer::default();
        // Loaded paused (resume on start): announced once it plays.
        assert!(!announcer.should_announce(&song("a", Some(true)), &on(false)));
        assert!(announcer.should_announce(&song("a", Some(false)), &on(false)));
        assert!(!announcer.should_announce(&song("a", Some(false)), &on(false)));
        assert!(announcer.should_announce(&song("b", Some(false)), &on(false)));
    }

    #[test]
    fn resuming_is_announced_only_when_asked() {
        let mut quiet = Announcer::default();
        let mut chatty = Announcer::default();
        for (announcer, unpause) in [(&mut quiet, false), (&mut chatty, true)] {
            assert!(announcer.should_announce(&song("a", Some(false)), &on(unpause)));
            assert!(!announcer.should_announce(&song("a", Some(true)), &on(unpause)));
            assert_eq!(
                announcer.should_announce(&song("a", Some(false)), &on(unpause)),
                unpause
            );
        }
    }

    #[test]
    fn nothing_is_announced_while_off_or_untitled() {
        let mut announcer = Announcer::default();
        assert!(
            !announcer.should_announce(&song("a", Some(false)), &NotificationsConfig::default())
        );
        let untitled = SongInfo {
            title: String::new(),
            ..song("b", Some(false))
        };
        assert!(!announcer.should_announce(&untitled, &on(false)));
    }

    #[test]
    fn the_body_names_artist_and_album() {
        let mut s = song("a", Some(false));
        assert_eq!(Notice::for_song(&s, None).body, "Artist");
        s.album = Some("Album".into());
        assert_eq!(Notice::for_song(&s, None).body, "Artist - Album");
        s.artist.clear();
        assert_eq!(Notice::for_song(&s, None).body, "Album");
        assert_eq!(Notice::for_song(&s, None).title, "Song a");
    }
}
