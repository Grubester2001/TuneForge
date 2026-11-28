//! What the app does with messages from the page, and the synced-lyrics
//! cache.
//!
//! ORIGIN: the `ipcMain.on("peard:video-src-changed" | "peard:play-or-paused"
//! | "peard:time-changed")` handlers in song-info.ts, plus the main-process
//! half of the synced-lyrics plugin.
//!
//! This code used to live in main.rs. It touches no window or web view:
//! it updates the config and the [`SharedNowPlaying`] cache, publishes the
//! matching WebSocket events (see `api_server`), and returns a
//! [`BridgeOutcome`] telling main.rs what else to do. That keeps it testable.

use crate::api_server::{ApiEvent, SharedNowPlaying};
use crate::bridge::BridgeMessage;
use crate::config::{Config, PreciseVolumeConfig, VideoToggleConfig};
use crate::lyrics::{Lyrics, LyricsError, LyricsQuery};
use crate::song_info::SongInfo;
use crate::window::GeometrySaver;
use serde_json::{Value, json};
use std::collections::HashMap;

/// What [`on_bridge_message`] asks the event loop to do next.
#[derive(Debug, PartialEq)]
pub enum BridgeOutcome {
    /// Nothing more to do.
    Nothing,
    /// Play/pause changed: refresh the tray icon and tooltip.
    TrayChanged,
    /// A new track started: refresh the tray and look up its lyrics.
    /// Boxed because `SongInfo` is large and the other variants are empty.
    NewSong(Box<SongInfo>),
    /// The play position moved (about once a second): only status displays
    /// that show progress care (Discord).
    Progress,
    /// The page (re)loaded and bridge.js is ready: send it the lyrics we
    /// already have, because a reload wipes the page's copy.
    PageReady,
    /// The page answered request `id` (see `api_server::PageRequests`).
    PageResponse {
        /// The request's id.
        id: u64,
        /// The answer.
        data: Value,
    },
}

/// Handle one message from bridge.js.
///
/// # Arguments
///
/// * `raw` - The JSON string from `window.ipc.postMessage`
/// * `cfg` - Updated with the resume URL and the video-toggle choice
/// * `now_playing` - Cache of the current song and player state
/// * `saver` - Asked for a debounced save when `cfg` changes
///
/// # Returns
///
/// What the caller should do next. A message that does not parse is logged
/// and gives [`BridgeOutcome::Nothing`].
pub fn on_bridge_message(
    raw: &str,
    cfg: &mut Config,
    now_playing: &SharedNowPlaying,
    saver: &mut GeometrySaver,
) -> BridgeOutcome {
    let msg = match BridgeMessage::parse(raw) {
        Ok(m) => m,
        Err(e) => {
            // `{:.200}` prints at most 200 characters of the message.
            eprintln!("[bridge] bad message ({e}): {raw:.200}");
            return BridgeOutcome::Nothing;
        }
    };
    match msg {
        BridgeMessage::Ready => {
            eprintln!("[bridge] player found");
            BridgeOutcome::PageReady
        }

        BridgeMessage::VideoSrcChanged { player_response } => {
            let podcast_artist = cfg.options.use_podcast_participant_as_artist;
            let Some(song) = SongInfo::from_player_response(&player_response, podcast_artist)
            else {
                return BridgeOutcome::Nothing;
            };
            eprintln!("[song] {} - {}", song.artist, song.title);
            // Remember the song for `resumeOnStart`. The original stores the
            // full canonical URL; ours drops the `&...` part (same as `song.url`).
            if !song.url.is_empty() && cfg.url != song.url {
                cfg.url.clone_from(&song.url);
                saver.request_save();
            }
            now_playing.write().song = Some(song.clone());
            now_playing.publish(&ApiEvent::VideoChanged {
                song: &song,
                position: 0.0,
            });
            BridgeOutcome::NewSong(Box::new(song))
        }

        BridgeMessage::PlayOrPaused {
            is_paused,
            elapsed_seconds,
        } => {
            if let Some(song) = now_playing.write().song.as_mut() {
                song.is_paused = Some(is_paused);
                song.elapsed_seconds = elapsed_seconds;
            }
            now_playing.publish(&ApiEvent::PlayerStateChanged {
                is_playing: !is_paused,
                position: elapsed_seconds,
            });
            BridgeOutcome::TrayChanged
        }

        // The original tray ignores TimeChanged, so we only update the cache.
        BridgeMessage::TimeChanged { seconds } => {
            if let Some(song) = now_playing.write().song.as_mut() {
                song.elapsed_seconds = seconds;
            }
            now_playing.publish(&ApiEvent::PositionChanged { position: seconds });
            BridgeOutcome::Progress
        }

        // A snapshot: tell WebSocket clients about the parts that changed.
        BridgeMessage::State { state } => {
            let old = std::mem::replace(&mut now_playing.write().player, state.clone());
            if old.volume != state.volume || old.is_muted != state.is_muted {
                now_playing.publish(&ApiEvent::VolumeChanged {
                    volume: state.volume,
                    muted: state.is_muted,
                });
            }
            if old.repeat_mode != state.repeat_mode {
                let repeat = state.repeat_mode.as_deref().unwrap_or("NONE");
                now_playing.publish(&ApiEvent::RepeatChanged { repeat });
            }
            if old.shuffle != state.shuffle {
                now_playing.publish(&ApiEvent::ShuffleChanged {
                    shuffle: state.shuffle,
                });
            }
            BridgeOutcome::Nothing
        }

        // A volume the user chose: restored on the next start.
        BridgeMessage::PreciseVolumeSaved { volume } => {
            let mut pv: PreciseVolumeConfig = cfg.plugin("precise-volume");
            let volume = volume.clamp(0.0, 100.0);
            if pv.saved_volume != Some(volume) {
                pv.saved_volume = Some(volume);
                cfg.set_plugin("precise-volume", &pv);
                saver.request_save();
            }
            BridgeOutcome::Nothing
        }

        BridgeMessage::Response { id, data } => BridgeOutcome::PageResponse { id, data },

        // The video-toggle switch was flipped: remember it in config.json.
        BridgeMessage::VideoToggleHideVideo { hide_video } => {
            let mut vt: VideoToggleConfig = cfg.plugin("video-toggle");
            if vt.hide_video != hide_video {
                vt.hide_video = hide_video;
                cfg.set_plugin("video-toggle", &vt);
                saver.request_save();
            }
            BridgeOutcome::Nothing
        }
    }
}

/// The lyrics search input for a song.
pub fn lyrics_query(song: &SongInfo) -> LyricsQuery {
    LyricsQuery {
        title: song.title.clone(),
        alternative_title: song.alternative_title.clone(),
        artist: song.artist.clone(),
        album: song.album.clone(),
        duration_secs: song.song_duration,
        tags: song.tags.clone(),
    }
}

/// The message synced_lyrics.js shows while a search runs.
pub fn loading_payload(video_id: &str) -> Value {
    json!({ "videoId": video_id, "state": "loading", "lyrics": null, "error": null })
}

/// The message synced_lyrics.js shows when a search finished.
///
/// `"state"` is `"done"` (with `"lyrics"` set, or `null` for "none found")
/// or `"error"` (with the error text).
pub fn lyrics_payload(video_id: &str, result: &Result<Option<Lyrics>, LyricsError>) -> Value {
    match result {
        Ok(found) => {
            json!({ "videoId": video_id, "state": "done", "lyrics": found, "error": null })
        }
        Err(e) => json!({
            "videoId": video_id,
            "state": "error",
            "lyrics": null,
            "error": e.to_string(),
        }),
    }
}

/// Most lyrics results kept in memory. Each is a few KB; the cap only
/// matters for very long listening sessions.
const LYRICS_CACHE_LIMIT: usize = 200;

/// Lyrics payloads by video id, so replaying a song (or reloading the
/// page) does not search again.
///
/// A running search is stored as its "loading" payload, so the same song
/// is not searched twice at once.
#[derive(Debug, Default)]
pub struct LyricsCache {
    entries: HashMap<String, Value>,
}

impl LyricsCache {
    /// The stored payload for a video, if any.
    pub fn get(&self, video_id: &str) -> Option<&Value> {
        self.entries.get(video_id)
    }

    /// Store a payload. When the cache is full and this is a new video,
    /// everything is dropped first: a simple bound that costs nothing per
    /// lookup, unlike tracking which entry is oldest.
    pub fn insert(&mut self, video_id: String, payload: Value) {
        if self.entries.len() >= LYRICS_CACHE_LIMIT && !self.entries.contains_key(&video_id) {
            self.entries.clear();
        }
        self.entries.insert(video_id, payload);
    }

    /// Forget a video, so its next play searches again.
    pub fn remove(&mut self, video_id: &str) {
        self.entries.remove(video_id);
    }

    /// Number of stored payloads.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is stored.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::PlayerState;

    fn video_src_changed(video_id: &str, url: &str) -> String {
        json!({
            "type": "video-src-changed",
            "playerResponse": {
                "videoDetails": {
                    "title": "Get Lucky",
                    "author": "Daft Punk",
                    "videoId": video_id,
                    "lengthSeconds": "369",
                    "musicVideoType": "MUSIC_VIDEO_TYPE_ATV"
                },
                "microformat": { "microformatDataRenderer": { "urlCanonical": url } }
            }
        })
        .to_string()
    }

    struct Setup {
        cfg: Config,
        now: SharedNowPlaying,
        saver: GeometrySaver,
    }

    impl Setup {
        fn new() -> Self {
            Self {
                cfg: Config::default(),
                now: SharedNowPlaying::default(),
                saver: GeometrySaver::default(),
            }
        }

        fn send(&mut self, raw: &str) -> BridgeOutcome {
            on_bridge_message(raw, &mut self.cfg, &self.now, &mut self.saver)
        }
    }

    #[test]
    fn new_song_updates_cache_and_resume_url() {
        let mut s = Setup::new();
        let url = "https://music.youtube.com/watch?v=abc";

        let outcome = s.send(&video_src_changed("abc", &format!("{url}&list=PL1")));

        let BridgeOutcome::NewSong(song) = outcome else {
            panic!("expected NewSong, got {outcome:?}");
        };
        assert_eq!(song.video_id, "abc");
        assert_eq!(s.now.current_video_id().as_deref(), Some("abc"));
        assert_eq!(s.cfg.url, url);
        assert!(s.saver.deadline().is_some());
    }

    #[test]
    fn same_url_does_not_schedule_a_save() {
        let mut s = Setup::new();
        let url = "https://music.youtube.com/watch?v=abc";
        s.cfg.url = url.to_owned();

        s.send(&video_src_changed("abc", url));

        assert!(s.saver.deadline().is_none());
    }

    #[test]
    fn response_without_video_details_is_ignored() {
        let mut s = Setup::new();
        let raw = r#"{"type":"video-src-changed","playerResponse":{}}"#;
        assert_eq!(s.send(raw), BridgeOutcome::Nothing);
        assert!(s.now.read().song.is_none());
    }

    #[test]
    fn play_pause_and_time_update_the_current_song() {
        let mut s = Setup::new();
        s.send(&video_src_changed("abc", ""));

        let raw = r#"{"type":"play-or-paused","isPaused":true,"elapsedSeconds":12}"#;
        assert_eq!(s.send(raw), BridgeOutcome::TrayChanged);
        {
            let now = s.now.read();
            let song = now.song.as_ref().expect("song is set");
            assert_eq!(song.is_paused, Some(true));
            assert_eq!(song.elapsed_seconds, 12.0);
        }

        assert_eq!(
            s.send(r#"{"type":"time-changed","seconds":20}"#),
            BridgeOutcome::Progress
        );
        let elapsed = s.now.read().song.as_ref().map(|song| song.elapsed_seconds);
        assert_eq!(elapsed, Some(20.0));
    }

    #[test]
    fn state_snapshot_replaces_player_state() {
        let mut s = Setup::new();
        let raw = r#"{"type":"state","state":{"volume":30,"isMuted":false,"shuffle":true,
            "repeatMode":"ONE","likeStatus":null,"fullscreen":false}}"#;
        s.send(raw);
        assert_eq!(
            s.now.read().player,
            PlayerState {
                volume: 30.0,
                shuffle: true,
                repeat_mode: Some("ONE".into()),
                ..PlayerState::default()
            }
        );
    }

    /// Every event published since the last call, as JSON.
    fn drain(rx: &mut tokio::sync::broadcast::Receiver<std::sync::Arc<str>>) -> Vec<Value> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .map(|json| serde_json::from_str(&json).expect("event JSON"))
            .collect()
    }

    #[test]
    fn page_messages_become_websocket_events() {
        let mut s = Setup::new();
        let mut rx = s.now.subscribe();

        s.send(&video_src_changed("abc", ""));
        s.send(r#"{"type":"play-or-paused","isPaused":true,"elapsedSeconds":12}"#);
        s.send(r#"{"type":"time-changed","seconds":13}"#);

        let events = drain(&mut rx);
        assert_eq!(events[0]["type"], "VIDEO_CHANGED");
        assert_eq!(events[0]["song"]["videoId"], "abc");
        assert_eq!(events[0]["position"], 0.0);
        assert_eq!(
            events[1],
            json!({ "type": "PLAYER_STATE_CHANGED", "isPlaying": false, "position": 12.0 })
        );
        assert_eq!(
            events[2],
            json!({ "type": "POSITION_CHANGED", "position": 13.0 })
        );
    }

    #[test]
    fn state_snapshots_publish_only_what_changed() {
        let mut s = Setup::new();
        let mut rx = s.now.subscribe();
        let snapshot = |volume: u32, shuffle: bool, repeat: &str| {
            format!(
                r#"{{"type":"state","state":{{"volume":{volume},"isMuted":false,
                "shuffle":{shuffle},"repeatMode":{repeat},"likeStatus":null,"fullscreen":false}}}}"#
            )
        };

        s.send(&snapshot(50, false, "\"ALL\""));
        assert_eq!(
            drain(&mut rx),
            [
                json!({ "type": "VOLUME_CHANGED", "volume": 50.0, "muted": false }),
                json!({ "type": "REPEAT_CHANGED", "repeat": "ALL" }),
            ]
        );

        s.send(&snapshot(50, true, "null"));
        assert_eq!(
            drain(&mut rx),
            [
                json!({ "type": "REPEAT_CHANGED", "repeat": "NONE" }),
                json!({ "type": "SHUFFLE_CHANGED", "shuffle": true }),
            ]
        );

        s.send(&snapshot(50, true, "null"));
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn chosen_volume_is_saved() {
        let mut s = Setup::new();
        s.send(r#"{"type":"precise-volume-saved","volume":37}"#);
        let pv: PreciseVolumeConfig = s.cfg.plugin("precise-volume");
        assert_eq!(pv.saved_volume, Some(37.0));
        assert!(s.saver.deadline().is_some());

        let mut fresh = GeometrySaver::default();
        on_bridge_message(
            r#"{"type":"precise-volume-saved","volume":37}"#,
            &mut s.cfg,
            &s.now,
            &mut fresh,
        );
        assert!(fresh.deadline().is_none(), "same value: no new save");
    }

    #[test]
    fn page_responses_are_handed_back() {
        let mut s = Setup::new();
        assert_eq!(
            s.send(r#"{"type":"response","id":4,"data":[1]}"#),
            BridgeOutcome::PageResponse {
                id: 4,
                data: json!([1])
            }
        );
    }

    #[test]
    fn video_toggle_choice_is_saved_once() {
        let mut s = Setup::new();
        let raw = r#"{"type":"video-toggle-hide-video","hideVideo":true}"#;

        s.send(raw);
        let vt: VideoToggleConfig = s.cfg.plugin("video-toggle");
        assert!(vt.hide_video);
        assert!(s.saver.deadline().is_some());

        // Same value again: no new save.
        let mut fresh_saver = GeometrySaver::default();
        on_bridge_message(raw, &mut s.cfg, &s.now, &mut fresh_saver);
        assert!(fresh_saver.deadline().is_none());
    }

    #[test]
    fn ready_and_bad_messages() {
        let mut s = Setup::new();
        assert_eq!(s.send(r#"{"type":"ready"}"#), BridgeOutcome::PageReady);
        assert_eq!(s.send("not json"), BridgeOutcome::Nothing);
        assert_eq!(s.send(r#"{"type":"unknown"}"#), BridgeOutcome::Nothing);
    }

    #[test]
    fn query_copies_the_song_fields() {
        let song = SongInfo {
            title: "T".into(),
            artist: "A".into(),
            album: Some("Al".into()),
            song_duration: 100.0,
            tags: vec!["tag".into()],
            ..SongInfo::default()
        };
        let q = lyrics_query(&song);
        assert_eq!(q.title, "T");
        assert_eq!(q.artist, "A");
        assert_eq!(q.album.as_deref(), Some("Al"));
        assert_eq!(q.duration_secs, 100.0);
        assert_eq!(q.tags, ["tag"]);
    }

    #[test]
    fn payloads_have_the_shape_the_page_expects() {
        assert_eq!(loading_payload("v")["state"], "loading");

        let none = lyrics_payload("v", &Ok(None));
        assert_eq!(none["state"], "done");
        assert!(none["lyrics"].is_null());

        let err = lyrics_payload(
            "v",
            &Err(LyricsError::Request(ureq::Error::ConnectionFailed)),
        );
        assert_eq!(err["state"], "error");
        assert!(
            err["error"]
                .as_str()
                .is_some_and(|e| e.starts_with("LRCLib"))
        );
    }

    #[test]
    fn cache_is_bounded() {
        let mut cache = LyricsCache::default();
        for i in 0..LYRICS_CACHE_LIMIT {
            cache.insert(format!("v{i}"), Value::Null);
        }
        assert_eq!(cache.len(), LYRICS_CACHE_LIMIT);

        // Updating an existing video keeps everything.
        cache.insert("v0".into(), json!(1));
        assert_eq!(cache.len(), LYRICS_CACHE_LIMIT);

        // A new video when full starts over.
        cache.insert("new".into(), json!(2));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("new"), Some(&json!(2)));

        cache.remove("new");
        assert!(cache.is_empty());
    }
}
