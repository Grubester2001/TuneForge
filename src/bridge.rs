//! Messages coming **from** the page (src/bridge.js) **to** Rust.
//!
//! ORIGIN: in the original these are separate `ipcMain.on("peard:...")`
//! channels (see `song-info.ts` and the `peard:*-changed` senders in the
//! renderer bundle). wry gives us a single string channel
//! (`window.ipc.postMessage`), so each message is a JSON object with a
//! `"type"` field, and serde picks the enum variant from it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One message from the page. `#[serde(tag = "type")]` means
/// `{"type":"time-changed","seconds":12}` → `BridgeMessage::TimeChanged { seconds: 12.0 }`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum BridgeMessage {
    /// The player was found and the bridge is fully installed.
    Ready,

    /// A new track started. Original channel: `peard:video-src-changed`.
    /// The payload is a trimmed YouTube player response, parsed by
    /// [`crate::song_info::SongInfo::from_player_response`].
    #[serde(rename_all = "camelCase")]
    VideoSrcChanged { player_response: Value },

    /// Play or pause happened. Original channel: `peard:play-or-paused`.
    #[serde(rename_all = "camelCase")]
    PlayOrPaused {
        is_paused: bool,
        elapsed_seconds: f64,
    },

    /// Progress changed (≈ once per second). Original: `peard:time-changed`.
    TimeChanged { seconds: f64 },

    /// Snapshot of volume / shuffle / repeat / like / fullscreen.
    /// Replaces the original's several `peard:*-changed` channels.
    State { state: PlayerState },

    /// The video-toggle switch was flipped (sent by src/video_toggle.js).
    /// Original: `window.mainConfig.plugins.setOptions("video-toggle", ...)`.
    #[serde(rename_all = "camelCase")]
    VideoToggleHideVideo { hide_video: bool },
}

/// Cached player state, served by the HTTP API's GET endpoints.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlayerState {
    /// 0–100.
    pub volume: f64,
    pub is_muted: bool,
    pub shuffle: bool,
    /// `"NONE" | "ALL" | "ONE"`, or `None` if unknown.
    pub repeat_mode: Option<String>,
    /// `"LIKE" | "DISLIKE" | "INDIFFERENT"`, or `None` if unknown.
    pub like_status: Option<String>,
    /// Whether YouTube Music's own full-screen player UI is open.
    pub fullscreen: bool,
}

impl BridgeMessage {
    /// Parse the raw string received by wry's IPC handler.
    pub fn parse(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_kind() {
        assert!(matches!(
            BridgeMessage::parse(r#"{"type":"ready"}"#).unwrap(),
            BridgeMessage::Ready
        ));
        assert!(matches!(
            BridgeMessage::parse(r#"{"type":"time-changed","seconds":3}"#).unwrap(),
            BridgeMessage::TimeChanged { seconds } if seconds == 3.0
        ));
        assert!(matches!(
            BridgeMessage::parse(r#"{"type":"play-or-paused","isPaused":true,"elapsedSeconds":7}"#)
                .unwrap(),
            BridgeMessage::PlayOrPaused {
                is_paused: true,
                ..
            }
        ));
        let msg = BridgeMessage::parse(
            r#"{"type":"state","state":{"volume":50,"isMuted":false,"shuffle":true,"repeatMode":"ALL","likeStatus":null,"fullscreen":false}}"#,
        )
        .unwrap();
        assert!(
            matches!(msg, BridgeMessage::State { state } if state.shuffle && state.volume == 50.0)
        );
    }

    #[test]
    fn parses_video_toggle_message() {
        assert!(matches!(
            BridgeMessage::parse(r#"{"type":"video-toggle-hide-video","hideVideo":true}"#).unwrap(),
            BridgeMessage::VideoToggleHideVideo { hide_video: true }
        ));
    }

    #[test]
    fn rejects_unknown_types() {
        assert!(BridgeMessage::parse(r#"{"type":"evil"}"#).is_err());
    }
}
