//! Discord Rich Presence: show "Listening to ..." with the current song.
//!
//! ORIGIN: `src/plugins/discord/` (`discord-service.ts`, `utils.ts`). The
//! original uses the `@xhayper/discord-rpc` library; this is a direct port
//! of what it sends, using Discord's local IPC protocol:
//!
//! * Discord listens on a named pipe `\\.\pipe\discord-ipc-N` (Windows) or a
//!   Unix socket `discord-ipc-N` in the runtime/temp folder (Linux), N = 0-9.
//! * Each message is a frame: opcode (u32, little-endian), length (u32), JSON.
//! * The client says hello (`HANDSHAKE` with its application id), Discord
//!   answers `READY`, then every `SET_ACTIVITY` command gets one reply.
//!
//! Everything runs on one background thread ([`Presence`]); main.rs only
//! hands it the current song. The thread keeps the original's behaviour:
//! retry every 5 s while Discord is closed, send song/pause/seek changes at
//! once but progress at most every 15 s, and clear the status after 10
//! minutes of pause.
//!
//! WHY NO READER THREAD: on Windows, a pipe opened for ordinary (blocking)
//! I/O cannot be read and written at the same time; a waiting read blocks
//! every write. So each command reads its reply right away instead.

use crate::config::DiscordConfig;
use crate::song_info::SongInfo;
use crate::tabs::Tab;
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Progress-only updates are sent at most this often (`PROGRESS_THROTTLE_MS`).
const PROGRESS_THROTTLE: Duration = Duration::from_secs(15);
/// Wait between connection attempts while Discord is not running.
const RECONNECT_DELAY: Duration = Duration::from_secs(5);
/// Discord's limit for activity texts.
const MAX_TEXT_CHARS: usize = 128;
/// Largest frame accepted from Discord (its replies are a few KB).
const MAX_FRAME: u32 = 1 << 20;
/// Pads 1-character titles, as Discord needs at least 2 (`HANGUL_FILLER`).
const HANGUL_FILLER: char = '\u{3164}';
/// Activity type 2 = "Listening to".
const LISTENING: u8 = 2;

/// IPC message kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opcode {
    /// First message: `{"v": 1, "client_id": ...}`.
    Handshake = 0,
    /// A command or its reply.
    Frame = 1,
    /// The connection is being closed (with a reason).
    Close = 2,
}

/// Encode one frame: opcode, payload length, payload.
pub fn encode_frame(op: Opcode, payload: &Value) -> Vec<u8> {
    let body = payload.to_string();
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&(op as u32).to_le_bytes());
    // Payloads are small JSON; anything near 4 GB cannot be built here.
    frame.extend_from_slice(&u32::try_from(body.len()).unwrap_or(u32::MAX).to_le_bytes());
    frame.extend_from_slice(body.as_bytes());
    frame
}

/// Read one frame: `(opcode, payload)`.
///
/// # Errors
///
/// Returns the I/O error, or `InvalidData` for an oversized or non-JSON frame.
pub fn read_frame(reader: &mut impl Read) -> io::Result<(u32, Value)> {
    let mut header = [0_u8; 8];
    reader.read_exact(&mut header)?;
    let (op, len) = header.split_at(4);
    let op = u32::from_le_bytes(op.try_into().expect("4 bytes"));
    let len = u32::from_le_bytes(len.try_into().expect("4 bytes"));
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut body = vec![0_u8; len as usize];
    reader.read_exact(&mut body)?;
    let payload =
        serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((op, payload))
}

// -----------------------------------------------------------------------------
// The activity (port of `buildActivityInfo` and its helpers in utils.ts)
// -----------------------------------------------------------------------------

/// `sanitizeActivityText`: trimmed, at most 128 characters (cut with
/// "..."), at least 2 (padded with a blank Braille character), with
/// `fallback` for empty text.
fn sanitize(input: Option<&str>, fallback: &str) -> String {
    let text = input
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(fallback.trim());
    let mut text: String = if text.chars().count() > MAX_TEXT_CHARS {
        text.chars()
            .take(MAX_TEXT_CHARS - 3)
            .chain("...".chars())
            .collect()
    } else {
        text.to_owned()
    };
    if text.is_empty() {
        return fallback.to_owned();
    }
    if text.chars().count() < 2 {
        text.push('\u{2800}');
    }
    text
}

/// `padHangulFields`: a 1-character value gets the Hangul filler.
fn pad_short(value: &str) -> String {
    match value.chars().count() {
        1 => format!("{value}{HANGUL_FILLER}"),
        _ => value.to_owned(),
    }
}

/// The `activity` object for `SET_ACTIVITY`.
///
/// # Arguments
///
/// * `song` - What is playing
/// * `cfg` - The plugin settings (buttons, time left, status text)
/// * `now_ms` - The current time in ms since 1970 (for the progress bar)
pub fn activity(song: &SongInfo, cfg: &DiscordConfig, now_ms: u64) -> Value {
    let title = pad_short(song.alternative_title.as_deref().unwrap_or(&song.title));
    // Same as the original: the first YouTube tag, else the artist.
    let artist = pad_short(
        song.tags
            .first()
            .map_or(song.artist.as_str(), String::as_str),
    );
    let album = song.album.as_deref().map(pad_short);

    let mut activity = Map::new();
    activity.insert("type".into(), json!(LISTENING));
    activity.insert("status_display_type".into(), json!(cfg.status_display_type));
    activity.insert("details".into(), json!(sanitize(Some(&title), "undefined")));
    activity.insert("state".into(), json!(sanitize(Some(&artist), "undefined")));
    if !song.url.is_empty() {
        activity.insert("details_url".into(), json!(song.url));
    }
    if !song.artist_url.is_empty() {
        activity.insert("state_url".into(), json!(song.artist_url));
    }

    let mut assets = Map::new();
    if let Some(image) = &song.image_src {
        assets.insert("large_image".into(), json!(image));
    }
    if song.is_paused == Some(true) {
        assets.insert("large_text".into(), json!("\u{23F8}\u{FE0E}"));
    } else {
        if let Some(album) = &album {
            assets.insert(
                "large_text".into(),
                json!(sanitize(Some(album), "undefined")),
            );
        }
        if !cfg.hide_duration_left && song.song_duration > 0.0 {
            // Start and end in seconds, from which Discord draws the bar.
            let start_ms = now_ms.saturating_sub((song.elapsed_seconds.max(0.0) * 1000.0) as u64);
            let end_ms = start_ms + (song.song_duration * 1000.0) as u64;
            activity.insert(
                "timestamps".into(),
                json!({ "start": start_ms / 1000, "end": end_ms / 1000 }),
            );
        }
    }
    if !assets.is_empty() {
        activity.insert("assets".into(), Value::Object(assets));
    }

    let mut buttons = Vec::new();
    if cfg.play_on_youtube_music && !song.url.is_empty() {
        buttons.push(json!({ "label": play_label(&song.url), "url": song.url }));
    }
    if !cfg.hide_github_button {
        buttons.push(json!({ "label": "View App On GitHub", "url": env!("CARGO_PKG_REPOSITORY") }));
    }
    if !buttons.is_empty() {
        activity.insert("buttons".into(), Value::Array(buttons));
    }
    Value::Object(activity)
}

// -----------------------------------------------------------------------------
// When to send (port of `updateActivity`'s throttling and the pause timeout)
// -----------------------------------------------------------------------------

/// The play button's text for `url`: the station's name for a station tab's
/// page, else YouTube Music.
fn play_label(url: &str) -> Cow<'static, str> {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().and_then(Tab::station_for_host))
        .map_or(Cow::Borrowed("Play on YouTube Music"), |tab| {
            Cow::Owned(format!("Listen on {}", tab.name()))
        })
}

/// What the tracker wants sent.
#[derive(Debug, Clone, PartialEq)]
enum Update {
    /// Show this song.
    Song(Box<SongInfo>),
    /// Remove the status.
    Clear,
}

/// Decides when to update Discord. Pure logic: time comes in as arguments.
#[derive(Debug, Default)]
struct Tracker {
    /// The song as last reported.
    last: Option<SongInfo>,
    /// When the status was last sent.
    last_sent: Option<Instant>,
    /// A progress update held back by the throttle.
    pending: Option<SongInfo>,
    /// When to clear the status because playback stays paused.
    clear_at: Option<Instant>,
}

impl Tracker {
    fn on_song(&mut self, song: SongInfo, now: Instant, cfg: &DiscordConfig) -> Option<Update> {
        if song.title.is_empty() && song.artist.is_empty() {
            let had_song = self.last.take().is_some();
            self.pending = None;
            self.clear_at = None;
            return had_song.then_some(Update::Clear);
        }
        self.clear_at = None;
        let important = self.last.as_ref().is_none_or(|last| {
            last.video_id != song.video_id
                || last.is_paused != song.is_paused
                // A jump of more than 2 s is a seek (`isSeek`).
                || (last.elapsed_seconds - song.elapsed_seconds).abs() > 2.0
        });
        let throttle_over = self
            .last_sent
            .is_none_or(|t| now.duration_since(t) > PROGRESS_THROTTLE);
        self.last = Some(song.clone());
        if important || throttle_over {
            Some(self.sent(song, now, cfg))
        } else {
            self.pending = Some(song);
            None
        }
    }

    /// Bookkeeping for a song about to be sent.
    fn sent(&mut self, song: SongInfo, now: Instant, cfg: &DiscordConfig) -> Update {
        self.pending = None;
        self.last_sent = Some(now);
        if song.is_paused == Some(true)
            && cfg.activity_timeout_enabled
            && cfg.activity_timeout_time > 0
        {
            self.clear_at = Some(now + Duration::from_millis(cfg.activity_timeout_time));
        }
        Update::Song(Box::new(song))
    }

    fn on_tick(&mut self, now: Instant, cfg: &DiscordConfig) -> Option<Update> {
        if self.clear_at.is_some_and(|at| now >= at) {
            self.clear_at = None;
            self.last = None;
            self.pending = None;
            return Some(Update::Clear);
        }
        let due = self
            .last_sent
            .is_none_or(|t| now.duration_since(t) >= PROGRESS_THROTTLE);
        if due && let Some(song) = self.pending.take() {
            return Some(self.sent(song, now, cfg));
        }
        None
    }

    fn deadline(&self) -> Option<Instant> {
        let pending = self
            .pending
            .as_ref()
            .and(self.last_sent)
            .map(|t| t + PROGRESS_THROTTLE);
        [pending, self.clear_at].into_iter().flatten().min()
    }
}

// -----------------------------------------------------------------------------
// Connection
// -----------------------------------------------------------------------------

/// A connection to Discord (a pipe or socket; a fake in the tests).
pub trait IpcStream: Read + Write + Send {}
impl<T: Read + Write + Send> IpcStream for T {}

/// Connect to the running Discord app.
///
/// # Errors
///
/// Returns `NotFound` if Discord is not running (no IPC endpoint).
pub fn connect_local() -> io::Result<Box<dyn IpcStream>> {
    #[cfg(windows)]
    {
        for n in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{n}");
            if let Ok(pipe) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
            {
                return Ok(Box::new(pipe));
            }
        }
    }
    #[cfg(unix)]
    {
        let bases = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(std::path::PathBuf::from)
            .chain([std::path::PathBuf::from("/tmp")]);
        for base in bases {
            // Plain install, Flatpak and Snap.
            for sub in ["", "app/com.discordapp.Discord", "snap.discord"] {
                for n in 0..10 {
                    let path = base.join(sub).join(format!("discord-ipc-{n}"));
                    if let Ok(socket) = std::os::unix::net::UnixStream::connect(path) {
                        return Ok(Box::new(socket));
                    }
                }
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Discord is not running",
    ))
}

/// An open, handshaken connection.
struct Connection {
    stream: Box<dyn IpcStream>,
    nonce: u64,
}

impl Connection {
    /// Say hello and wait for `READY`.
    fn open(mut stream: Box<dyn IpcStream>, client_id: &str) -> io::Result<Self> {
        stream.write_all(&encode_frame(
            Opcode::Handshake,
            &json!({ "v": 1, "client_id": client_id }),
        ))?;
        let (op, reply) = read_frame(&mut stream)?;
        if op != Opcode::Frame as u32 || reply["evt"] != "READY" {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                format!("Discord refused the connection: {reply}"),
            ));
        }
        Ok(Self { stream, nonce: 0 })
    }

    /// `SET_ACTIVITY`; `None` clears the status. Reads the reply.
    fn set_activity(&mut self, activity: Option<Value>) -> io::Result<()> {
        self.nonce += 1;
        let mut args = json!({ "pid": std::process::id() });
        if let Some(activity) = activity {
            args["activity"] = activity;
        }
        let command =
            json!({ "cmd": "SET_ACTIVITY", "args": args, "nonce": self.nonce.to_string() });
        self.stream
            .write_all(&encode_frame(Opcode::Frame, &command))?;
        let (op, reply) = read_frame(&mut self.stream)?;
        if op == Opcode::Close as u32 {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                reply.to_string(),
            ));
        }
        if reply["evt"] == "ERROR" {
            // Discord rejected the activity (e.g. a bad field); the
            // connection itself is fine.
            eprintln!("[discord] activity rejected: {}", reply["data"]);
        }
        Ok(())
    }
}

// -----------------------------------------------------------------------------
// The background thread
// -----------------------------------------------------------------------------

enum Message {
    Song(Box<SongInfo>),
    Clear,
    Shutdown,
}

/// Handle to the Rich Presence thread. Dropping it stops the thread and
/// clears the status.
#[derive(Debug)]
pub struct Presence {
    tx: Sender<Message>,
}

impl Presence {
    /// Start the thread, which connects to Discord (and keeps retrying if
    /// `autoReconnect` is on).
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the thread cannot be started.
    pub fn start(cfg: DiscordConfig) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("discord".into())
            .spawn(move || run(&rx, &cfg, connect_local))?;
        Ok(Self { tx })
    }

    /// Report the current song (call on every change, including progress).
    pub fn update(&self, song: &SongInfo) {
        let _ = self.tx.send(Message::Song(Box::new(song.clone())));
    }

    /// Remove the status (e.g. nothing is playing).
    pub fn clear(&self) {
        let _ = self.tx.send(Message::Clear);
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Shutdown);
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The thread's loop. `connect` is a parameter so the tests can use a fake.
fn run(
    rx: &Receiver<Message>,
    cfg: &DiscordConfig,
    mut connect: impl FnMut() -> io::Result<Box<dyn IpcStream>>,
) {
    let mut tracker = Tracker::default();
    let mut connection: Option<Connection> = None;
    // Connect right away; later attempts follow RECONNECT_DELAY.
    let mut reconnect_at = Some(Instant::now());

    loop {
        let now = Instant::now();
        // Reconnect when due. A fresh connection shows the current song
        // (the original's `ready` handler).
        if connection.is_none() && reconnect_at.is_some_and(|at| now >= at) {
            reconnect_at = cfg.auto_reconnect.then(|| now + RECONNECT_DELAY);
            match connect().and_then(|s| Connection::open(s, &cfg.client_id)) {
                Ok(mut conn) => {
                    eprintln!("[discord] connected");
                    reconnect_at = None;
                    let current = tracker
                        .last
                        .clone()
                        .map(|song| tracker.sent(song, now, cfg));
                    if let Some(Update::Song(song)) = current
                        && conn
                            .set_activity(Some(activity(&song, cfg, now_ms())))
                            .is_err()
                    {
                        reconnect_at = cfg.auto_reconnect.then(|| now + RECONNECT_DELAY);
                    } else {
                        connection = Some(conn);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => eprintln!("[discord] cannot connect: {e}"),
            }
        }

        let deadline = [
            tracker.deadline(),
            reconnect_at.filter(|_| connection.is_none()),
        ]
        .into_iter()
        .flatten()
        .min();
        let received = match deadline {
            Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let now = Instant::now();
        let action = match received {
            Ok(Message::Song(song)) => tracker.on_song(*song, now, cfg),
            Ok(Message::Clear) => tracker.on_song(SongInfo::default(), now, cfg),
            Ok(Message::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(conn) = connection.as_mut() {
                    let _ = conn.set_activity(None);
                }
                return;
            }
            Err(RecvTimeoutError::Timeout) => tracker.on_tick(now, cfg),
        };

        let (Some(action), Some(conn)) = (action, connection.as_mut()) else {
            continue;
        };
        let result = match action {
            Update::Song(song) => conn.set_activity(Some(activity(&song, cfg, now_ms()))),
            Update::Clear => conn.set_activity(None),
        };
        if let Err(e) = result {
            eprintln!("[discord] disconnected: {e}");
            connection = None;
            reconnect_at = cfg.auto_reconnect.then(|| now + RECONNECT_DELAY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn song(video_id: &str, elapsed: f64, paused: Option<bool>) -> SongInfo {
        SongInfo {
            title: "Get Lucky".into(),
            artist: "Daft Punk".into(),
            album: Some("Random Access Memories".into()),
            video_id: video_id.into(),
            url: format!("https://music.youtube.com/watch?v={video_id}"),
            artist_url: "https://music.youtube.com/channel/UC1".into(),
            image_src: Some("https://img/x.jpg".into()),
            song_duration: 369.0,
            elapsed_seconds: elapsed,
            is_paused: paused,
            ..SongInfo::default()
        }
    }

    #[test]
    fn frames_round_trip() {
        let frame = encode_frame(Opcode::Frame, &json!({ "cmd": "X" }));
        assert_eq!(&frame[..4], &1_u32.to_le_bytes());
        assert_eq!(&frame[4..8], &11_u32.to_le_bytes());
        let (op, payload) = read_frame(&mut frame.as_slice()).expect("valid frame");
        assert_eq!((op, payload), (1, json!({ "cmd": "X" })));

        let mut huge = 1_u32.to_le_bytes().to_vec();
        huge.extend_from_slice(&(MAX_FRAME + 1).to_le_bytes());
        assert!(read_frame(&mut huge.as_slice()).is_err());
        assert!(read_frame(&mut [0_u8; 3].as_slice()).is_err());
    }

    #[test]
    fn texts_are_sanitised_like_the_original() {
        assert_eq!(sanitize(Some("  Song  "), "undefined"), "Song");
        assert_eq!(sanitize(Some("   "), "undefined"), "undefined");
        assert_eq!(sanitize(None, "undefined"), "undefined");
        assert_eq!(sanitize(Some("A"), "x"), "A\u{2800}");
        let long = "é".repeat(200);
        let cut = sanitize(Some(&long), "x");
        assert_eq!(cut.chars().count(), 128);
        assert!(cut.ends_with("..."));
        assert_eq!(pad_short("가"), "가\u{3164}");
        assert_eq!(pad_short("ab"), "ab");
    }

    #[test]
    fn playing_activity() {
        let cfg = DiscordConfig {
            hide_github_button: false,
            ..DiscordConfig::default()
        };
        let a = activity(&song("v1", 60.0, Some(false)), &cfg, 1_000_000_000);
        assert_eq!(a["type"], 2);
        assert_eq!(a["status_display_type"], 2);
        assert_eq!(a["details"], "Get Lucky");
        assert_eq!(a["state"], "Daft Punk");
        assert_eq!(a["details_url"], "https://music.youtube.com/watch?v=v1");
        assert_eq!(a["state_url"], "https://music.youtube.com/channel/UC1");
        assert_eq!(a["assets"]["large_image"], "https://img/x.jpg");
        assert_eq!(a["assets"]["large_text"], "Random Access Memories");
        // Started 60 s before "now" (1,000,000 s), 369 s long.
        assert_eq!(
            a["timestamps"],
            json!({ "start": 999_940, "end": 1_000_309 })
        );
        let labels: Vec<&str> = a["buttons"]
            .as_array()
            .expect("buttons")
            .iter()
            .filter_map(|b| b["label"].as_str())
            .collect();
        assert_eq!(labels, ["Play on YouTube Music", "View App On GitHub"]);
        assert_eq!(
            play_label("https://www.iheart.com/live/kjrn/"),
            "Listen on iHeartRadio"
        );
        assert_eq!(
            play_label("https://www.pandora.com@evil.example/"),
            "Play on YouTube Music"
        );
    }

    #[test]
    fn paused_and_trimmed_activities() {
        let cfg = DiscordConfig {
            play_on_youtube_music: false,
            ..DiscordConfig::default()
        };
        let paused = activity(&song("v1", 60.0, Some(true)), &cfg, 0);
        assert_eq!(paused["assets"]["large_text"], "\u{23F8}\u{FE0E}");
        assert!(paused.get("timestamps").is_none());
        assert!(paused.get("buttons").is_none());

        let no_time = DiscordConfig {
            hide_duration_left: true,
            ..DiscordConfig::default()
        };
        assert!(
            activity(&song("v1", 1.0, None), &no_time, 0)
                .get("timestamps")
                .is_none()
        );

        // The first tag wins over the artist, as in the original.
        let mut tagged = song("v1", 0.0, None);
        tagged.tags = vec!["Daft Punk & Pharrell".into()];
        assert_eq!(activity(&tagged, &cfg, 0)["state"], "Daft Punk & Pharrell");
    }

    #[test]
    fn tracker_sends_changes_and_throttles_progress() {
        let cfg = DiscordConfig::default();
        let mut t = Tracker::default();
        let t0 = Instant::now();
        let sent = |s: Option<Update>| matches!(s, Some(Update::Song(_)));

        assert!(sent(t.on_song(song("a", 0.0, Some(false)), t0, &cfg)));
        // Normal progress within 15 s: held back.
        assert!(
            t.on_song(
                song("a", 1.0, Some(false)),
                t0 + Duration::from_secs(1),
                &cfg
            )
            .is_none()
        );
        assert_eq!(t.deadline(), Some(t0 + PROGRESS_THROTTLE));
        assert!(t.on_tick(t0 + Duration::from_secs(10), &cfg).is_none());
        assert!(sent(t.on_tick(t0 + PROGRESS_THROTTLE, &cfg)));
        assert_eq!(t.deadline(), None);

        let t1 = t0 + PROGRESS_THROTTLE;
        // Seek, pause and song change go out at once.
        assert!(sent(t.on_song(song("a", 100.0, Some(false)), t1, &cfg)));
        assert!(sent(t.on_song(song("a", 100.0, Some(true)), t1, &cfg)));
        assert!(sent(t.on_song(song("b", 0.0, Some(false)), t1, &cfg)));
    }

    #[test]
    fn tracker_clears_after_a_long_pause_or_when_nothing_plays() {
        let cfg = DiscordConfig {
            activity_timeout_time: 1000,
            ..DiscordConfig::default()
        };
        let mut t = Tracker::default();
        let t0 = Instant::now();
        t.on_song(song("a", 5.0, Some(true)), t0, &cfg);
        assert_eq!(t.deadline(), Some(t0 + Duration::from_millis(1000)));
        assert_eq!(
            t.on_tick(t0 + Duration::from_millis(1000), &cfg),
            Some(Update::Clear)
        );

        t.on_song(song("a", 5.0, Some(false)), t0, &cfg);
        assert_eq!(
            t.on_song(SongInfo::default(), t0, &cfg),
            Some(Update::Clear)
        );
        // Nothing shown, nothing to clear.
        assert_eq!(t.on_song(SongInfo::default(), t0, &cfg), None);
    }

    /// A fake Discord: answers every frame with a canned reply and records
    /// what the client wrote.
    struct FakeDiscord {
        replies: io::Cursor<Vec<u8>>,
        written: Arc<Mutex<Vec<u8>>>,
    }
    impl Read for FakeDiscord {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.replies.read(buf)
        }
    }
    impl Write for FakeDiscord {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.lock().expect("lock").extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn written_frames(bytes: &[u8]) -> Vec<(u32, Value)> {
        let mut reader = bytes;
        std::iter::from_fn(|| read_frame(&mut reader).ok()).collect()
    }

    #[test]
    fn thread_handshakes_sets_and_clears_the_activity() {
        let mut replies = encode_frame(Opcode::Frame, &json!({ "evt": "READY" }));
        for _ in 0..2 {
            replies.extend(encode_frame(Opcode::Frame, &json!({ "evt": null })));
        }
        let written = Arc::new(Mutex::new(Vec::new()));
        let fake = FakeDiscord {
            replies: io::Cursor::new(replies),
            written: written.clone(),
        };
        let mut fake = Some(fake);
        let (tx, rx) = mpsc::channel();
        tx.send(Message::Song(Box::new(song("a", 0.0, Some(false)))))
            .expect("send");
        tx.send(Message::Shutdown).expect("send");

        run(&rx, &DiscordConfig::default(), move || {
            fake.take()
                .map(|f| Box::new(f) as Box<dyn IpcStream>)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "gone"))
        });

        let frames = written_frames(&written.lock().expect("lock"));
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].0, Opcode::Handshake as u32);
        assert_eq!(frames[0].1["client_id"], crate::config::DISCORD_CLIENT_ID);
        assert_eq!(frames[1].1["cmd"], "SET_ACTIVITY");
        assert_eq!(frames[1].1["args"]["activity"]["details"], "Get Lucky");
        assert_eq!(frames[1].1["args"]["pid"], std::process::id());
        // Shutdown clears the status (no `activity`).
        assert!(frames[2].1["args"].get("activity").is_none());
    }
}
