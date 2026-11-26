//! Local HTTP API for remote control (Stream Deck, scripts, ...).
//!
//! ORIGIN: the "api-server" plugin (`dist/main/api-server-*.js`). The
//! original is a Hono + OpenAPI server on port 26538 with ~30 routes,
//! a WebSocket feed and token auth. This port keeps the **same paths, verbs,
//! JSON bodies and status codes** for the player-control routes, so existing
//! clients of the original API work with it:
//!
//! | Method | Path                     | Body                  | Reply |
//! |--------|--------------------------|-----------------------|-------|
//! | POST   | /api/v1/previous         |                       | 204   |
//! | POST   | /api/v1/next             |                       | 204   |
//! | POST   | /api/v1/play             |                       | 204   |
//! | POST   | /api/v1/pause            |                       | 204   |
//! | POST   | /api/v1/toggle-play      |                       | 204   |
//! | POST   | /api/v1/like             |                       | 204   |
//! | POST   | /api/v1/dislike          |                       | 204   |
//! | POST   | /api/v1/shuffle          |                       | 204   |
//! | POST   | /api/v1/toggle-mute      |                       | 204   |
//! | POST   | /api/v1/seek-to          | `{"seconds": n}`      | 204   |
//! | POST   | /api/v1/go-back          | `{"seconds": n}`      | 204   |
//! | POST   | /api/v1/go-forward       | `{"seconds": n}`      | 204   |
//! | POST   | /api/v1/switch-repeat    | `{"iteration": n}`    | 204   |
//! | POST   | /api/v1/volume           | `{"volume": n}`       | 204   |
//! | POST   | /api/v1/fullscreen       | `{"state": bool}`     | 204   |
//! | GET    | /api/v1/song (+ /song-info) |                    | 200 SongInfo / 204 if nothing |
//! | GET    | /api/v1/like-state       |                       | `{"state": "LIKE"\|...\|null}` |
//! | GET    | /api/v1/shuffle          |                       | `{"state": bool}` |
//! | GET    | /api/v1/repeat-mode      |                       | `{"mode": "NONE"\|"ALL"\|"ONE"\|null}` |
//! | GET    | /api/v1/volume           |                       | `{"state": n, "isMuted": bool}` |
//! | GET    | /api/v1/fullscreen       |                       | `{"state": bool}` |
//!
//! VOLUME QUIRK (inherited from the original, kept on purpose): `POST
//! /volume` sets the volume **slider** (`updateVolume()`), while `GET
//! /volume` reports the player's actual level (`getVolume()`). YouTube
//! Music maps one to the other with a curve, so they differ. Measured: slider
//! 100 → 100, 50 → 20, 37 → 12.
//!
//! NOT PORTED (they reply `501 Not Implemented`): the queue routes, search,
//! the WebSocket feed (`/api/v1/ws`) and the auth/token routes (`/auth/{id}`).
//!
//! SECURITY: there is **no authentication**, so the default host is
//! `127.0.0.1`, meaning only programs on this PC can connect. Do not
//! change `hostname` to `0.0.0.0` unless you trust everyone on your network.
//!
//! THREADING: the server runs on its own thread. It never touches the
//! window or web view directly. Commands go to the main thread through
//! the `send_command` callback (an event-loop proxy in main.rs), and GET
//! requests are answered from the [`NowPlaying`] cache the main thread keeps
//! up to date.
//!
//! TESTING: the private `route()` function holds all the routing logic and
//! takes plain values (method, URL, body reader), so the tests below
//! exercise every route without opening a socket.

use crate::bridge::PlayerState;
use crate::config::ApiServerConfig;
use crate::player::{LikeStatus, PlayerCommand};
use crate::song_info::SongInfo;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io::Read;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread;
use tiny_http::{Header, Method, Request, Response, Server};

/// Everything the GET routes can report. Written by the main thread,
/// read by the API thread.
#[derive(Debug, Default)]
pub struct NowPlaying {
    /// The current track, or `None` before the first track starts.
    pub song: Option<SongInfo>,
    /// Volume, shuffle, repeat, like and fullscreen, as last reported by the page.
    pub player: PlayerState,
}

/// [`NowPlaying`] shared between the main thread (the only writer) and the
/// API thread (a reader).
///
/// An `RwLock` lets the API thread read without waiting on other readers.
/// `Arc` is a thread-safe reference count, so `clone()` hands out another
/// handle to the **same** data (like passing a Python object reference),
/// not a copy.
#[derive(Debug, Clone, Default)]
pub struct SharedNowPlaying(Arc<RwLock<NowPlaying>>);

impl SharedNowPlaying {
    /// Lock for reading. The guard unlocks when it goes out of scope.
    ///
    /// A thread that panics while holding the lock "poisons" it. Every
    /// write here is a plain field assignment, so the data is still
    /// consistent then, and we keep using it instead of failing.
    pub fn read(&self) -> RwLockReadGuard<'_, NowPlaying> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lock for writing. Poisoning is handled as in [`Self::read`].
    pub fn write(&self) -> RwLockWriteGuard<'_, NowPlaying> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Video id of the current track, if any.
    pub fn current_video_id(&self) -> Option<String> {
        self.read().song.as_ref().map(|s| s.video_id.clone())
    }

    /// Whether `video_id` is the track playing now.
    pub fn is_current(&self, video_id: &str) -> bool {
        self.read()
            .song
            .as_ref()
            .is_some_and(|s| s.video_id == video_id)
    }
}

/// Why the API server could not start.
#[derive(Debug, thiserror::Error)]
pub enum ApiServerError {
    /// The address is invalid or the port is already in use.
    #[error("cannot listen on {addr}: {source}")]
    Bind {
        /// The `hostname:port` that was tried.
        addr: String,
        /// The error from the HTTP server.
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// The OS refused to start the server thread.
    #[error("cannot start the API server thread: {0}")]
    Spawn(#[from] std::io::Error),
}

/// Request bodies larger than this are rejected (they are all tiny JSON).
const MAX_BODY: u64 = 16 * 1024;

/// Start the server on a background thread.
///
/// # Arguments
///
/// * `cfg` - Host and port to listen on
/// * `state` - Cache the GET routes answer from
/// * `send_command` - Called (on the server thread) for every command route
///
/// # Errors
///
/// Returns [`ApiServerError::Bind`] if the address cannot be bound and
/// [`ApiServerError::Spawn`] if the thread cannot be created.
pub fn start(
    cfg: &ApiServerConfig,
    state: SharedNowPlaying,
    send_command: impl Fn(PlayerCommand) + Send + 'static,
) -> Result<(), ApiServerError> {
    let addr = format!("{}:{}", cfg.hostname, cfg.port);
    let server = Server::http(&addr).map_err(|source| ApiServerError::Bind {
        addr: addr.clone(),
        source,
    })?;
    eprintln!("[api-server] listening on http://{addr}/api/v1/");

    // Built once here instead of once per request. The bytes are a fixed
    // ASCII header, so this cannot fail.
    let json_header = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
        .expect("static Content-Type header is valid ASCII");

    thread::Builder::new()
        .name("api-server".into())
        .spawn(move || {
            // tiny_http hands us requests one at a time; every handler is
            // quick (no waiting on the page), so one thread is plenty.
            for request in server.incoming_requests() {
                handle(request, &state, &send_command, &json_header);
            }
        })?;
    Ok(())
}

/// Parse a JSON body into `T`, reading at most [`MAX_BODY`] bytes.
/// `DeserializeOwned` means "can be built from JSON without borrowing from it".
fn read_json<T: DeserializeOwned>(body: impl Read) -> Option<T> {
    serde_json::from_reader(body.take(MAX_BODY)).ok()
}

// Request body shapes, same field names as the original zod schemas.
#[derive(Deserialize)]
struct Seconds {
    seconds: f64,
}
#[derive(Deserialize)]
struct Iteration {
    iteration: f64,
}
#[derive(Deserialize)]
struct Volume {
    volume: f64,
}
#[derive(Deserialize)]
struct State {
    state: bool,
}

/// What to send back.
#[derive(Debug, PartialEq)]
enum Reply {
    NoContent,
    Json(Value),
    BadRequest,
    NotFound,
    NotImplemented,
}

/// Work out the reply to one request, sending a command if it is one.
/// `body` is only read by the routes that take a JSON body.
fn route(
    method: &Method,
    url: &str,
    body: impl Read,
    state: &SharedNowPlaying,
    send: &impl Fn(PlayerCommand),
) -> Reply {
    // Drop any "?query" part; none of the ported routes use it.
    let path = url.split('?').next().unwrap_or_default();

    // A parsed command is sent and answered with 204; a body that did not
    // parse (`None`) is a 400.
    let dispatch = |cmd: Option<PlayerCommand>| match cmd {
        Some(cmd) => {
            send(cmd);
            Reply::NoContent
        }
        None => Reply::BadRequest,
    };
    let simple = |cmd: PlayerCommand| dispatch(Some(cmd));

    match (method, path) {
        // ---- commands -------------------------------------------------------
        (Method::Post, "/api/v1/previous") => simple(PlayerCommand::Previous),
        (Method::Post, "/api/v1/next") => simple(PlayerCommand::Next),
        (Method::Post, "/api/v1/play") => simple(PlayerCommand::Play),
        (Method::Post, "/api/v1/pause") => simple(PlayerCommand::Pause),
        (Method::Post, "/api/v1/toggle-play") => simple(PlayerCommand::PlayPause),
        (Method::Post, "/api/v1/like") => simple(PlayerCommand::SetLike(LikeStatus::Like)),
        (Method::Post, "/api/v1/dislike") => simple(PlayerCommand::SetLike(LikeStatus::Dislike)),
        (Method::Post, "/api/v1/shuffle") => simple(PlayerCommand::Shuffle),
        (Method::Post, "/api/v1/toggle-mute") => simple(PlayerCommand::ToggleMute),
        (Method::Post, "/api/v1/seek-to") => {
            dispatch(read_json(body).map(|b: Seconds| PlayerCommand::SeekTo(b.seconds)))
        }
        (Method::Post, "/api/v1/go-back") => {
            dispatch(read_json(body).map(|b: Seconds| PlayerCommand::SeekBy(-b.seconds)))
        }
        (Method::Post, "/api/v1/go-forward") => {
            dispatch(read_json(body).map(|b: Seconds| PlayerCommand::SeekBy(b.seconds)))
        }
        // `as u32` saturates: NaN and negatives become 0, huge values u32::MAX.
        (Method::Post, "/api/v1/switch-repeat") => dispatch(
            read_json(body).map(|b: Iteration| PlayerCommand::SwitchRepeat(b.iteration as u32)),
        ),
        (Method::Post, "/api/v1/volume") => {
            dispatch(read_json(body).map(|b: Volume| PlayerCommand::SetVolume(b.volume)))
        }
        (Method::Post, "/api/v1/fullscreen") => {
            dispatch(read_json(body).map(|b: State| PlayerCommand::SetFullscreen(b.state)))
        }

        // ---- queries (answered from the cache) -------------------------------
        (Method::Get, "/api/v1/song" | "/api/v1/song-info") => match &state.read().song {
            Some(song) => Reply::Json(serde_json::to_value(song).unwrap_or(Value::Null)),
            None => Reply::NoContent, // original: 204 when nothing is playing
        },
        (Method::Get, "/api/v1/like-state") => {
            Reply::Json(json!({ "state": state.read().player.like_status }))
        }
        (Method::Get, "/api/v1/shuffle") => {
            Reply::Json(json!({ "state": state.read().player.shuffle }))
        }
        (Method::Get, "/api/v1/repeat-mode") => {
            Reply::Json(json!({ "mode": state.read().player.repeat_mode }))
        }
        (Method::Get, "/api/v1/volume") => {
            let now = state.read();
            Reply::Json(json!({ "state": now.player.volume, "isMuted": now.player.is_muted }))
        }
        (Method::Get, "/api/v1/fullscreen") => {
            Reply::Json(json!({ "state": state.read().player.fullscreen }))
        }

        // ---- original routes this port does not implement --------------------
        (_, p)
            if p.starts_with("/api/v1/queue")
                || p == "/api/v1/ws"
                || p == "/api/v1/search"
                || p.starts_with("/auth/") =>
        {
            Reply::NotImplemented
        }

        _ => Reply::NotFound,
    }
}

/// Answer one request and send the response.
fn handle(
    mut req: Request,
    state: &SharedNowPlaying,
    send: &impl Fn(PlayerCommand),
    json_header: &Header,
) {
    // Copied out because reading the body below borrows `req` mutably.
    let url = req.url().to_owned();
    let method = req.method().clone();
    let reply = route(&method, &url, req.as_reader(), state, send);

    let response = match reply {
        Reply::NoContent => req.respond(Response::empty(204)),
        Reply::Json(v) => {
            req.respond(Response::from_string(v.to_string()).with_header(json_header.clone()))
        }
        Reply::BadRequest => req.respond(
            Response::from_string(r#"{"error":"invalid JSON body"}"#).with_status_code(400),
        ),
        Reply::NotFound => req.respond(Response::empty(404)),
        Reply::NotImplemented => req.respond(
            Response::from_string(r#"{"error":"not implemented in this port"}"#)
                .with_status_code(501),
        ),
    };
    if let Err(err) = response {
        eprintln!("[api-server] failed to send response: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Run one request through [`route`] and return the reply plus every
    /// command it sent. `RefCell` lets the `Fn` closure push into the list.
    fn call(
        method: Method,
        url: &str,
        body: &str,
        state: &SharedNowPlaying,
    ) -> (Reply, Vec<PlayerCommand>) {
        let sent = RefCell::new(Vec::new());
        let reply = route(&method, url, body.as_bytes(), state, &|cmd| {
            sent.borrow_mut().push(cmd)
        });
        (reply, sent.into_inner())
    }

    #[test]
    fn simple_commands_send_and_reply_204() {
        let state = SharedNowPlaying::default();
        let cases = [
            ("/api/v1/previous", PlayerCommand::Previous),
            ("/api/v1/next", PlayerCommand::Next),
            ("/api/v1/play", PlayerCommand::Play),
            ("/api/v1/pause", PlayerCommand::Pause),
            ("/api/v1/toggle-play", PlayerCommand::PlayPause),
            ("/api/v1/like", PlayerCommand::SetLike(LikeStatus::Like)),
            (
                "/api/v1/dislike",
                PlayerCommand::SetLike(LikeStatus::Dislike),
            ),
            ("/api/v1/shuffle", PlayerCommand::Shuffle),
            ("/api/v1/toggle-mute", PlayerCommand::ToggleMute),
        ];
        for (url, expected) in cases {
            let (reply, sent) = call(Method::Post, url, "", &state);
            assert_eq!(reply, Reply::NoContent, "{url}");
            assert_eq!(sent, vec![expected], "{url}");
        }
    }

    #[test]
    fn body_commands_parse_their_json() {
        let state = SharedNowPlaying::default();
        let cases = [
            (
                "/api/v1/seek-to",
                r#"{"seconds":30}"#,
                PlayerCommand::SeekTo(30.0),
            ),
            (
                "/api/v1/go-back",
                r#"{"seconds":5}"#,
                PlayerCommand::SeekBy(-5.0),
            ),
            (
                "/api/v1/go-forward",
                r#"{"seconds":5}"#,
                PlayerCommand::SeekBy(5.0),
            ),
            (
                "/api/v1/switch-repeat",
                r#"{"iteration":2}"#,
                PlayerCommand::SwitchRepeat(2),
            ),
            (
                "/api/v1/switch-repeat",
                r#"{"iteration":-3}"#,
                PlayerCommand::SwitchRepeat(0),
            ),
            (
                "/api/v1/volume",
                r#"{"volume":40}"#,
                PlayerCommand::SetVolume(40.0),
            ),
            (
                "/api/v1/fullscreen",
                r#"{"state":true}"#,
                PlayerCommand::SetFullscreen(true),
            ),
        ];
        for (url, body, expected) in cases {
            let (reply, sent) = call(Method::Post, url, body, &state);
            assert_eq!(reply, Reply::NoContent, "{url} {body}");
            assert_eq!(sent, vec![expected], "{url} {body}");
        }
    }

    #[test]
    fn bad_body_is_400_and_sends_nothing() {
        let state = SharedNowPlaying::default();
        for body in ["", "not json", r#"{"seconds":"ten"}"#, r#"{"wrong":1}"#] {
            let (reply, sent) = call(Method::Post, "/api/v1/seek-to", body, &state);
            assert_eq!(reply, Reply::BadRequest, "{body}");
            assert!(sent.is_empty(), "{body}");
        }
    }

    #[test]
    fn oversized_body_is_rejected() {
        let state = SharedNowPlaying::default();
        let padding = " ".repeat(MAX_BODY as usize);
        let body = format!(r#"{{{padding}"seconds":1}}"#);
        let (reply, sent) = call(Method::Post, "/api/v1/seek-to", &body, &state);
        assert_eq!(reply, Reply::BadRequest);
        assert!(sent.is_empty());
    }

    #[test]
    fn song_is_204_until_something_plays() {
        let state = SharedNowPlaying::default();
        assert_eq!(
            call(Method::Get, "/api/v1/song", "", &state).0,
            Reply::NoContent
        );

        state.write().song = Some(SongInfo {
            title: "Get Lucky".into(),
            video_id: "abc".into(),
            ..SongInfo::default()
        });
        for url in ["/api/v1/song", "/api/v1/song-info", "/api/v1/song?x=1"] {
            let Reply::Json(body) = call(Method::Get, url, "", &state).0 else {
                panic!("{url}: expected JSON");
            };
            assert_eq!(body["title"], "Get Lucky");
            assert_eq!(body["videoId"], "abc");
        }
    }

    #[test]
    fn state_queries_read_the_cache() {
        let state = SharedNowPlaying::default();
        state.write().player = PlayerState {
            volume: 20.0,
            is_muted: true,
            shuffle: true,
            repeat_mode: Some("ALL".into()),
            like_status: Some("LIKE".into()),
            fullscreen: true,
        };
        let get = |url| call(Method::Get, url, "", &state).0;
        assert_eq!(
            get("/api/v1/like-state"),
            Reply::Json(json!({ "state": "LIKE" }))
        );
        assert_eq!(
            get("/api/v1/shuffle"),
            Reply::Json(json!({ "state": true }))
        );
        assert_eq!(
            get("/api/v1/repeat-mode"),
            Reply::Json(json!({ "mode": "ALL" }))
        );
        assert_eq!(
            get("/api/v1/volume"),
            Reply::Json(json!({ "state": 20.0, "isMuted": true }))
        );
        assert_eq!(
            get("/api/v1/fullscreen"),
            Reply::Json(json!({ "state": true }))
        );
    }

    #[test]
    fn unported_routes_are_501() {
        let state = SharedNowPlaying::default();
        let cases = [
            (Method::Get, "/api/v1/queue"),
            (Method::Get, "/api/v1/queue-info"),
            (Method::Post, "/api/v1/queue"),
            (Method::Delete, "/api/v1/queue/3"),
            (Method::Get, "/api/v1/ws"),
            (Method::Post, "/api/v1/search"),
            (Method::Post, "/auth/some-client"),
        ];
        for (method, url) in cases {
            let (reply, sent) = call(method, url, "", &state);
            assert_eq!(reply, Reply::NotImplemented, "{url}");
            assert!(sent.is_empty());
        }
    }

    #[test]
    fn unknown_routes_and_wrong_verbs_are_404() {
        let state = SharedNowPlaying::default();
        for (method, url) in [
            (Method::Get, "/api/v1/nope"),
            (Method::Get, "/api/v1/next"),
            (Method::Post, "/api/v1/song"),
            (Method::Get, "/"),
        ] {
            let (reply, sent) = call(method, url, "", &state);
            assert_eq!(reply, Reply::NotFound, "{url}");
            assert!(sent.is_empty());
        }
    }

    #[test]
    fn current_video_helpers() {
        let state = SharedNowPlaying::default();
        assert_eq!(state.current_video_id(), None);
        assert!(!state.is_current("abc"));
        state.write().song = Some(SongInfo {
            video_id: "abc".into(),
            ..SongInfo::default()
        });
        assert_eq!(state.current_video_id().as_deref(), Some("abc"));
        assert!(state.is_current("abc"));
        assert!(!state.is_current("xyz"));
    }
}
