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
}
