//! The operating system's media controls: what Windows shows in the volume
//! flyout, on the lock screen and for the keyboard's media keys (SMTC,
//! System Media Transport Controls), and MPRIS on Linux.
//!
//! NEW IN THIS PORT: Electron's Chromium connects YouTube Music's Media
//! Session to these controls by itself; a WebView2 window does not, so the
//! song never showed up there. The `souvlaki` crate does the OS part. This
//! module turns a song into what the OS shows ([`metadata`], [`playback`])
//! and the OS's button presses into player commands ([`action_for`]).

use crate::player::PlayerCommand;
use crate::song_info::SongInfo;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use std::ffi::c_void;
use std::time::Duration;

/// How far a plain "seek forward/back" moves.
const SEEK_STEP: f64 = 10.0;

/// What a press in the OS media controls asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaAction {
    /// A player command.
    Command(PlayerCommand),
    /// Bring the window to the front.
    Raise,
    /// Quit the app.
    Quit,
}

/// The action for an OS media-control event, if it means anything here.
pub fn action_for(event: &MediaControlEvent) -> Option<MediaAction> {
    let command = |cmd| Some(MediaAction::Command(cmd));
    let signed = |direction: &SeekDirection, seconds: f64| match direction {
        SeekDirection::Forward => seconds,
        SeekDirection::Backward => -seconds,
    };
    match event {
        MediaControlEvent::Play => command(PlayerCommand::Play),
        // Stop: the player has no stop, pausing is the closest.
        MediaControlEvent::Pause | MediaControlEvent::Stop => command(PlayerCommand::Pause),
        MediaControlEvent::Toggle => command(PlayerCommand::PlayPause),
        MediaControlEvent::Next => command(PlayerCommand::Next),
        MediaControlEvent::Previous => command(PlayerCommand::Previous),
        MediaControlEvent::Seek(direction) => {
            command(PlayerCommand::SeekBy(signed(direction, SEEK_STEP)))
        }
        MediaControlEvent::SeekBy(direction, by) => {
            command(PlayerCommand::SeekBy(signed(direction, by.as_secs_f64())))
        }
        MediaControlEvent::SetPosition(MediaPosition(at)) => {
            command(PlayerCommand::SeekTo(at.as_secs_f64()))
        }
        // The OS sends 0.0-1.0; the player's volume is 0-100.
        MediaControlEvent::SetVolume(v) => command(PlayerCommand::SetVolume(v * 100.0)),
        MediaControlEvent::Raise => Some(MediaAction::Raise),
        MediaControlEvent::Quit => Some(MediaAction::Quit),
        // Shuffle (macOS only), opening links, and future events: ignored.
        _ => None,
    }
}

/// What the OS shows for `song`.
pub fn metadata(song: &SongInfo) -> MediaMetadata<'_> {
    MediaMetadata {
        title: Some(song.title.as_str()).filter(|t| !t.is_empty()),
        album: song.album.as_deref(),
        artist: Some(song.artist.as_str()).filter(|a| !a.is_empty()),
        cover_url: song.image_src.as_deref(),
        duration: (song.song_duration > 0.0).then(|| Duration::from_secs_f64(song.song_duration)),
    }
}

/// Playing or paused, with the position.
pub fn playback(song: &SongInfo) -> MediaPlayback {
    let progress = Some(MediaPosition(Duration::from_secs_f64(
        song.elapsed_seconds.max(0.0),
    )));
    if song.is_paused == Some(true) {
        MediaPlayback::Paused { progress }
    } else {
        MediaPlayback::Playing { progress }
    }
}

/// The app's entry in the OS media controls.
pub struct MediaSession {
    controls: MediaControls,
    /// The song last shown, so its details are only sent when it changes.
    shown_video: Option<String>,
}

impl MediaSession {
    /// Register with the OS. `hwnd` is the main window (required on
    /// Windows); `on_event` is called, on an OS thread, for every press.
    ///
    /// # Errors
    ///
    /// Returns souvlaki's error if the OS refuses.
    pub fn start(
        hwnd: Option<*mut c_void>,
        on_event: impl Fn(MediaControlEvent) + Send + 'static,
    ) -> Result<Self, souvlaki::Error> {
        let mut controls = MediaControls::new(PlatformConfig {
            display_name: "TuneForge",
            dbus_name: "tuneforge",
            hwnd,
        })?;
        controls.attach(on_event)?;
        Ok(Self {
            controls,
            shown_video: None,
        })
    }

    /// Show `song`: its details when it is a new song, and always the
    /// play/pause state and position.
    pub fn update(&mut self, song: &SongInfo) {
        if self.shown_video.as_deref() != Some(song.video_id.as_str()) {
            if let Err(e) = self.controls.set_metadata(metadata(song)) {
                eprintln!("[media-session] cannot show the song: {e:?}");
            }
            self.shown_video = Some(song.video_id.clone());
        }
        if let Err(e) = self.controls.set_playback(playback(song)) {
            eprintln!("[media-session] cannot show the play state: {e:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(event: MediaControlEvent) -> Option<PlayerCommand> {
        match action_for(&event)? {
            MediaAction::Command(c) => Some(c),
            _ => None,
        }
    }

    #[test]
    fn buttons_map_to_commands() {
        assert_eq!(
            cmd(MediaControlEvent::Toggle),
            Some(PlayerCommand::PlayPause)
        );
        assert_eq!(cmd(MediaControlEvent::Play), Some(PlayerCommand::Play));
        assert_eq!(cmd(MediaControlEvent::Stop), Some(PlayerCommand::Pause));
        assert_eq!(cmd(MediaControlEvent::Next), Some(PlayerCommand::Next));
        assert_eq!(
            cmd(MediaControlEvent::Previous),
            Some(PlayerCommand::Previous)
        );
    }

    #[test]
    fn seeking_and_volume() {
        assert_eq!(
            cmd(MediaControlEvent::Seek(SeekDirection::Backward)),
            Some(PlayerCommand::SeekBy(-10.0))
        );
        assert_eq!(
            cmd(MediaControlEvent::SeekBy(
                SeekDirection::Forward,
                Duration::from_secs(30)
            )),
            Some(PlayerCommand::SeekBy(30.0))
        );
        assert_eq!(
            cmd(MediaControlEvent::SetPosition(MediaPosition(
                Duration::from_millis(61_500)
            ))),
            Some(PlayerCommand::SeekTo(61.5))
        );
        assert_eq!(
            cmd(MediaControlEvent::SetVolume(0.25)),
            Some(PlayerCommand::SetVolume(25.0))
        );
    }

    #[test]
    fn window_actions_and_ignored_events() {
        assert_eq!(
            action_for(&MediaControlEvent::Raise),
            Some(MediaAction::Raise)
        );
        assert_eq!(
            action_for(&MediaControlEvent::Quit),
            Some(MediaAction::Quit)
        );
        assert_eq!(action_for(&MediaControlEvent::OpenUri("x".into())), None);
    }

    #[test]
    fn song_details_and_state() {
        let song = SongInfo {
            title: "Get Lucky".into(),
            artist: "Daft Punk".into(),
            album: Some("RAM".into()),
            image_src: Some("https://img/x.jpg".into()),
            song_duration: 369.0,
            elapsed_seconds: 12.5,
            is_paused: Some(true),
            ..SongInfo::default()
        };
        let m = metadata(&song);
        assert_eq!(
            (m.title, m.artist, m.album),
            (Some("Get Lucky"), Some("Daft Punk"), Some("RAM"))
        );
        assert_eq!(m.cover_url, Some("https://img/x.jpg"));
        assert_eq!(m.duration, Some(Duration::from_secs(369)));
        assert!(matches!(
            playback(&song),
            MediaPlayback::Paused { progress: Some(MediaPosition(p)) } if p == Duration::from_millis(12_500)
        ));
        let nothing = SongInfo::default();
        let empty = metadata(&nothing);
        assert_eq!((empty.title, empty.duration), (None, None));
        assert!(matches!(
            playback(&SongInfo::default()),
            MediaPlayback::Playing { .. }
        ));
    }
}
