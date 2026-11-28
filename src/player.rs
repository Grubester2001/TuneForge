//! Player commands: everything the app can ask the YouTube Music page to do.
//!
//! ORIGIN: `src/providers/song-controls.ts` (bundled as
//! `dist/main/song-controls-*.js`). In the original, every control is a
//! one-liner that sends an IPC message to the renderer, e.g.
//!
//! ```js
//! next:      () => win.webContents.send("peard:next-video"),
//! setVolume: (v) => win.webContents.send("peard:update-volume", v),
//! ```
//!
//! Here each control is a [`PlayerCommand`] variant, and
//! [`PlayerCommand::to_js`] turns it into a call to
//! `window.__ytmBridge.run(...)`, which src/bridge.js defines in the page.
//!
//! Commands come from four places: the tray menu (src/tray.rs), the media
//! keys (src/media_keys.rs), the HTTP API (src/api_server.rs) and
//! `youtubemusic://` links (src/protocol.rs).

use serde_json::json;

/// Like / dislike state as used by YouTube's `updateLikeStatus()`.
/// Port of the `LikeType` enum in `src/types/datahost-get-state.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LikeStatus {
    /// Thumbs up.
    Like,
    /// Thumbs down.
    Dislike,
    /// "Neither" — un-like. The original defines it but no control sends it;
    /// kept so the enum matches YouTube's three states.
    #[allow(dead_code)]
    Indifferent,
}

impl LikeStatus {
    /// The string YouTube's player API uses for this state.
    pub fn as_str(self) -> &'static str {
        match self {
            LikeStatus::Like => "LIKE",
            LikeStatus::Dislike => "DISLIKE",
            LikeStatus::Indifferent => "INDIFFERENT",
        }
    }
}

/// Where [`PlayerCommand::AddToQueue`] puts the song. Same strings as the
/// original's `insertPosition` (and YouTube's own `queueInsertPosition`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum InsertPosition {
    /// After the last song.
    #[default]
    InsertAtEnd,
    /// Right after the song that is playing ("Play next").
    InsertAfterCurrentVideo,
}

impl InsertPosition {
    /// The string YouTube's queue API uses.
    pub fn as_str(self) -> &'static str {
        match self {
            InsertPosition::InsertAtEnd => "INSERT_AT_END",
            InsertPosition::InsertAfterCurrentVideo => "INSERT_AFTER_CURRENT_VIDEO",
        }
    }

    /// Parse the string form, as given in `youtubemusic://` links.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "INSERT_AT_END" => Some(InsertPosition::InsertAtEnd),
            "INSERT_AFTER_CURRENT_VIDEO" => Some(InsertPosition::InsertAfterCurrentVideo),
            _ => None,
        }
    }
}

/// One action to perform on the player.
///
/// The comment on each variant gives the original song-controls.ts function
/// name and the IPC channel it sent.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerCommand {
    /// `previous()` → `peard:previous-video`
    Previous,
    /// `next()` → `peard:next-video`
    Next,
    /// `play()` → `peard:play`
    Play,
    /// `pause()` → `peard:pause`
    Pause,
    /// `playPause()` → `peard:toggle-play`
    PlayPause,
    /// `like()` / `dislike()` → `peard:update-like`
    SetLike(LikeStatus),
    /// `seekTo(seconds)` → `peard:seek-to`
    SeekTo(f64),
    /// `goBack(s)` / `goForward(s)` → `peard:seek-by` (negative = back)
    SeekBy(f64),
    /// `shuffle()` → `peard:shuffle`
    Shuffle,
    /// `switchRepeat(n)` → `peard:switch-repeat` (press repeat `n` times)
    SwitchRepeat(u32),
    /// `setVolume(v)` → `peard:update-volume` (0–100)
    SetVolume(f64),
    /// `muteUnmute()` → `peard:toggle-mute`
    ToggleMute,
    /// `setFullscreen(bool)` → native `win.setFullScreen(b)` **and**
    /// `peard:click-fullscreen-button` so the page's UI follows along.
    /// main.rs handles the native half; [`PlayerCommand::to_js`] the page half.
    SetFullscreen(bool),
    /// `addSongToQueue(videoId, position)` → `peard:add-to-queue`
    AddToQueue {
        /// YouTube video id of the song.
        video_id: String,
        /// Where it goes.
        position: InsertPosition,
    },
    /// `moveSongInQueue(from, to)` → `peard:move-in-queue`
    MoveInQueue {
        /// Index of the song to move.
        from: u32,
        /// Where it goes. Signed and unchecked, as in the original: the
        /// page's queue decides what an out-of-range index means.
        to: i64,
    },
    /// `removeSongFromQueue(index)` → `peard:remove-from-queue`
    RemoveFromQueue(u32),
    /// `setQueueIndex(index)` → `peard:set-queue-index` (play that song)
    SetQueueIndex(u32),
    /// `clearQueue()` → `peard:clear-queue`
    ClearQueue,
    /// One precise-volume step up (`true`) or down: the plugin's global
    /// shortcuts (`changeVolume` IPC in the original).
    ChangeVolume(bool),
}

impl PlayerCommand {
    /// Build the JavaScript that performs this command inside the page.
    ///
    /// Arguments are serialised with `serde_json` so they are always valid
    /// JS literals, which means nothing from outside can inject code here.
    /// The `?.` keeps it a no-op if the bridge has not loaded yet (e.g.
    /// while the Google sign-in page is showing).
    pub fn to_js(&self) -> String {
        let (name, args) = match self {
            PlayerCommand::Previous => ("previous", json!([])),
            PlayerCommand::Next => ("next", json!([])),
            PlayerCommand::Play => ("play", json!([])),
            PlayerCommand::Pause => ("pause", json!([])),
            PlayerCommand::PlayPause => ("togglePlay", json!([])),
            PlayerCommand::SetLike(s) => ("updateLike", json!([s.as_str()])),
            PlayerCommand::SeekTo(s) => ("seekTo", json!([s])),
            PlayerCommand::SeekBy(s) => ("seekBy", json!([s])),
            PlayerCommand::Shuffle => ("shuffle", json!([])),
            PlayerCommand::SwitchRepeat(n) => ("switchRepeat", json!([n])),
            PlayerCommand::SetVolume(v) => ("setVolume", json!([v.clamp(0.0, 100.0)])),
            PlayerCommand::ToggleMute => ("toggleMute", json!([])),
            PlayerCommand::SetFullscreen(b) => ("setFullscreenUi", json!([b])),
            PlayerCommand::AddToQueue { video_id, position } => {
                ("addToQueue", json!([video_id, position.as_str()]))
            }
            PlayerCommand::MoveInQueue { from, to } => ("moveInQueue", json!([from, to])),
            PlayerCommand::RemoveFromQueue(i) => ("removeFromQueue", json!([i])),
            PlayerCommand::SetQueueIndex(i) => ("setQueueIndex", json!([i])),
            PlayerCommand::ClearQueue => ("clearQueue", json!([])),
            PlayerCommand::ChangeVolume(up) => ("changeVolume", json!([up])),
        };
        // `run(name, ...args)` — spread the JSON array into arguments.
        format!("window.__ytmBridge?.run({}, ...{args});", json!(name))
    }

    /// Parse a command by its **original song-controls.ts name** plus string
    /// arguments. Used by `youtubemusic://<name> <args...>` links, which in
    /// the original call `songControls[name](...args)` directly
    /// (see protocol-handler.ts). Returns `None` for unknown names or bad args.
    pub fn from_name(name: &str, args: &[&str]) -> Option<Self> {
        let num = |i: usize| args.get(i).and_then(|s| s.parse::<f64>().ok());
        // A queue index: a whole number >= 0.
        let index = |i: usize| args.get(i).and_then(|s| s.parse::<u32>().ok());
        Some(match name {
            "previous" => PlayerCommand::Previous,
            "next" => PlayerCommand::Next,
            "play" => PlayerCommand::Play,
            "pause" => PlayerCommand::Pause,
            "playPause" => PlayerCommand::PlayPause,
            "like" => PlayerCommand::SetLike(LikeStatus::Like),
            "dislike" => PlayerCommand::SetLike(LikeStatus::Dislike),
            "seekTo" => PlayerCommand::SeekTo(num(0)?),
            "goBack" => PlayerCommand::SeekBy(-num(0)?),
            "goForward" => PlayerCommand::SeekBy(num(0)?),
            "shuffle" => PlayerCommand::Shuffle,
            // The original defaults `switchRepeat(e = 1)`.
            "switchRepeat" => PlayerCommand::SwitchRepeat(num(0).unwrap_or(1.0).max(0.0) as u32),
            "setVolume" => PlayerCommand::SetVolume(num(0)?),
            "muteUnmute" => PlayerCommand::ToggleMute,
            "setFullscreen" => PlayerCommand::SetFullscreen(args.first()? == &"true"),
            "addSongToQueue" => PlayerCommand::AddToQueue {
                video_id: (*args.first().filter(|id| !id.is_empty())?).to_owned(),
                position: match args.get(1) {
                    Some(p) => InsertPosition::parse(p)?,
                    None => InsertPosition::default(),
                },
            },
            "moveSongInQueue" => PlayerCommand::MoveInQueue {
                from: index(0)?,
                to: args.get(1)?.parse().ok()?,
            },
            "removeSongFromQueue" => PlayerCommand::RemoveFromQueue(index(0)?),
            "setQueueIndex" => PlayerCommand::SetQueueIndex(index(0)?),
            "clearQueue" => PlayerCommand::ClearQueue,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_is_well_formed() {
        assert_eq!(
            PlayerCommand::SeekBy(-10.0).to_js(),
            r#"window.__ytmBridge?.run("seekBy", ...[-10.0]);"#
        );
        assert_eq!(
            PlayerCommand::SetLike(LikeStatus::Dislike).to_js(),
            r#"window.__ytmBridge?.run("updateLike", ...["DISLIKE"]);"#
        );
    }

    #[test]
    fn parses_original_names() {
        assert_eq!(
            PlayerCommand::from_name("goBack", &["5"]),
            Some(PlayerCommand::SeekBy(-5.0))
        );
        assert_eq!(
            PlayerCommand::from_name("switchRepeat", &[]),
            Some(PlayerCommand::SwitchRepeat(1))
        );
        assert_eq!(PlayerCommand::from_name("seekTo", &["abc"]), None);
        assert_eq!(PlayerCommand::from_name("rm -rf", &[]), None);
    }

    #[test]
    fn volume_is_clamped() {
        assert!(PlayerCommand::SetVolume(500.0).to_js().contains("100.0"));
    }

    #[test]
    fn queue_commands_build_bridge_calls() {
        let add = PlayerCommand::AddToQueue {
            video_id: "abc\"".into(),
            position: InsertPosition::InsertAfterCurrentVideo,
        };
        // The id is JSON-escaped, so a quote cannot break out of the string.
        assert_eq!(
            add.to_js(),
            r#"window.__ytmBridge?.run("addToQueue", ...["abc\"","INSERT_AFTER_CURRENT_VIDEO"]);"#
        );
        assert_eq!(
            PlayerCommand::MoveInQueue { from: 2, to: -1 }.to_js(),
            r#"window.__ytmBridge?.run("moveInQueue", ...[2,-1]);"#
        );
        assert_eq!(
            PlayerCommand::ClearQueue.to_js(),
            r#"window.__ytmBridge?.run("clearQueue", ...[]);"#
        );
    }

    #[test]
    fn parses_original_queue_names() {
        assert_eq!(
            PlayerCommand::from_name("addSongToQueue", &["abc"]),
            Some(PlayerCommand::AddToQueue {
                video_id: "abc".into(),
                position: InsertPosition::InsertAtEnd
            })
        );
        assert_eq!(
            PlayerCommand::from_name("addSongToQueue", &["abc", "INSERT_AFTER_CURRENT_VIDEO"]),
            Some(PlayerCommand::AddToQueue {
                video_id: "abc".into(),
                position: InsertPosition::InsertAfterCurrentVideo
            })
        );
        assert_eq!(
            PlayerCommand::from_name("addSongToQueue", &["abc", "SIDEWAYS"]),
            None
        );
        assert_eq!(PlayerCommand::from_name("addSongToQueue", &[""]), None);
        assert_eq!(
            PlayerCommand::from_name("moveSongInQueue", &["3", "0"]),
            Some(PlayerCommand::MoveInQueue { from: 3, to: 0 })
        );
        assert_eq!(
            PlayerCommand::from_name("removeSongFromQueue", &["-1"]),
            None
        );
        assert_eq!(
            PlayerCommand::from_name("setQueueIndex", &["4"]),
            Some(PlayerCommand::SetQueueIndex(4))
        );
        assert_eq!(
            PlayerCommand::from_name("clearQueue", &[]),
            Some(PlayerCommand::ClearQueue)
        );
    }
}
