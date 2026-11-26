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
//! | GET    | /api/v1/like-state       |                       | `{"state": "LIKE"|...|null}` |
//! | GET    | /api/v1/shuffle          |                       | `{"state": bool}` |
//! | GET    | /api/v1/repeat-mode      |                       | `{"mode": "NONE"|"ALL"|"ONE"|null}` |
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

use crate::bridge::PlayerState;
use crate::config::ApiServerConfig;
use crate::player::{LikeStatus, PlayerCommand};
use crate::song_info::SongInfo;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::thread;
use tiny_http::{Header, Method, Request, Response, Server};

/// Everything the GET routes can report. Written by the main thread,
/// read by the API thread.
#[derive(Debug, Default)]
pub struct NowPlaying {
    pub song: Option<SongInfo>,
    pub player: PlayerState,
}

pub type SharedNowPlaying = Arc<Mutex<NowPlaying>>;

/// Request bodies larger than this are rejected (they are all tiny JSON).
const MAX_BODY: u64 = 16 * 1024;

/// Start the server on a background thread.
pub fn start(
    cfg: &ApiServerConfig,
    state: SharedNowPlaying,
    send_command: impl Fn(PlayerCommand) + Send + 'static,
) -> Result<(), String> {
    let addr = format!("{}:{}", cfg.hostname, cfg.port);
    let server = Server::http(&addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    eprintln!("[api-server] listening on http://{addr}/api/v1/");

    thread::Builder::new()
        .name("api-server".into())
        .spawn(move || {
            // tiny_http hands us requests one at a time; every handler is
            // quick (no waiting on the page), so one thread is plenty.
            for request in server.incoming_requests() {
                handle(request, &state, &send_command);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Read and parse a JSON body into `T`.
fn read_json<T: for<'de> Deserialize<'de>>(req: &mut Request) -> Option<T> {
    let mut body = String::new();
    req.as_reader()
        .take(MAX_BODY)
        .read_to_string(&mut body)
        .ok()?;
    serde_json::from_str(&body).ok()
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
enum Reply {
    NoContent,
    Json(Value),
    BadRequest,
    NotFound,
    NotImplemented,
}

fn handle(mut req: Request, state: &SharedNowPlaying, send: &impl Fn(PlayerCommand)) {
    // Drop any "?query" part; none of the ported routes use it.
    let path = req.url().split('?').next().unwrap_or("").to_owned();
    let method = req.method().clone();

    // Helper for "POST with a JSON body -> command".
    macro_rules! with_body {
        ($ty:ty, |$b:ident| $cmd:expr) => {
            match read_json::<$ty>(&mut req) {
                Some($b) => {
                    send($cmd);
                    Reply::NoContent
                }
                None => Reply::BadRequest,
            }
        };
    }
    // Helper for "POST without a body -> command".
    let simple = |cmd: PlayerCommand| {
        send(cmd);
        Reply::NoContent
    };

    let reply = match (&method, path.as_str()) {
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
            with_body!(Seconds, |b| PlayerCommand::SeekTo(b.seconds))
        }
        (Method::Post, "/api/v1/go-back") => {
            with_body!(Seconds, |b| PlayerCommand::SeekBy(-b.seconds))
        }
        (Method::Post, "/api/v1/go-forward") => {
            with_body!(Seconds, |b| PlayerCommand::SeekBy(b.seconds))
        }
        (Method::Post, "/api/v1/switch-repeat") => {
            with_body!(Iteration, |b| PlayerCommand::SwitchRepeat(
                b.iteration.max(0.0) as u32
            ))
        }
        (Method::Post, "/api/v1/volume") => {
            with_body!(Volume, |b| PlayerCommand::SetVolume(b.volume))
        }
        (Method::Post, "/api/v1/fullscreen") => {
            with_body!(State, |b| PlayerCommand::SetFullscreen(b.state))
        }

        // ---- queries (answered from the cache) -------------------------------
        (Method::Get, "/api/v1/song" | "/api/v1/song-info") => {
            let now = state.lock().unwrap();
            match &now.song {
                Some(song) => Reply::Json(serde_json::to_value(song).unwrap_or(Value::Null)),
                None => Reply::NoContent, // original: 204 when nothing is playing
            }
        }
        (Method::Get, path) if path.starts_with("/api/v1/") => {
            let p = state.lock().unwrap().player.clone();
            match path {
                "/api/v1/like-state" => Reply::Json(json!({ "state": p.like_status })),
                "/api/v1/shuffle" => Reply::Json(json!({ "state": p.shuffle })),
                "/api/v1/repeat-mode" => Reply::Json(json!({ "mode": p.repeat_mode })),
                "/api/v1/volume" => {
                    Reply::Json(json!({ "state": p.volume, "isMuted": p.is_muted }))
                }
                "/api/v1/fullscreen" => Reply::Json(json!({ "state": p.fullscreen })),
                "/api/v1/queue" | "/api/v1/queue-info" | "/api/v1/queue/next" | "/api/v1/ws" => {
                    Reply::NotImplemented
                }
                _ => Reply::NotFound,
            }
        }

        // ---- original routes this port does not implement --------------------
        (_, p)
            if p.starts_with("/api/v1/queue")
                || p == "/api/v1/search"
                || p.starts_with("/auth/") =>
        {
            Reply::NotImplemented
        }

        _ => Reply::NotFound,
    };

    let json_header = Header::from_bytes("Content-Type", "application/json").unwrap();
    let result = match reply {
        Reply::NoContent => req.respond(Response::empty(204)),
        Reply::Json(v) => {
            req.respond(Response::from_string(v.to_string()).with_header(json_header))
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
    if let Err(err) = result {
        eprintln!("[api-server] failed to send response: {err}");
    }
}
