//! Local HTTP + WebSocket API for remote control (Stream Deck, scripts, web
//! remotes, ...).
//!
//! ORIGIN: the "api-server" plugin (`src/plugins/api-server/` in
//! pear-desktop). The original is a Hono + OpenAPI server on port 26538.
//! This port keeps the **same paths, verbs, JSON bodies and status codes**,
//! so clients of the original API work with it:
//!
//! | Method | Path                        | Body                                   | Reply |
//! |--------|-----------------------------|----------------------------------------|-------|
//! | POST   | /api/v1/previous, /next, /play, /pause, /toggle-play | | 204 |
//! | POST   | /api/v1/like, /dislike, /shuffle, /toggle-mute | | 204 |
//! | POST   | /api/v1/seek-to, /go-back, /go-forward | `{"seconds": n}`        | 204   |
//! | POST   | /api/v1/switch-repeat       | `{"iteration": n}`                     | 204   |
//! | POST   | /api/v1/volume              | `{"volume": n}`                        | 204   |
//! | POST   | /api/v1/fullscreen          | `{"state": bool}`                      | 204   |
//! | GET    | /api/v1/song (+ /song-info) |                                        | 200 SongInfo / 204 |
//! | GET    | /api/v1/song/cover          | (TuneForge only)                           | 200 image / 204 |
//! | GET    | /api/v1/like-state, /shuffle, /repeat-mode, /volume, /fullscreen | | 200 |
//! | GET    | /api/v1/queue (+ /queue-info) |                                      | 200 queue / 204 |
//! | GET    | /api/v1/queue/next          |                                        | 200 song / 204 |
//! | POST   | /api/v1/queue               | `{"videoId", "insertPosition"?}`       | 204   |
//! | PATCH  | /api/v1/queue               | `{"index": n}` (play that song)        | 204   |
//! | DELETE | /api/v1/queue               |                                        | 204   |
//! | PATCH  | /api/v1/queue/{index}       | `{"toIndex": n}`                       | 204   |
//! | DELETE | /api/v1/queue/{index}       |                                        | 204   |
//! | POST   | /api/v1/search              | `{"query", "params"?, "continuation"?}` | 200 results |
//! | GET    | /api/v1/ws                  | `?token=...` (WebSocket)               | 101   |
//! | POST   | /auth/{id}                  |                                        | 200 `{"accessToken"}` / 403 |
//!
//! Modules: `routes` (everything under `/api/v1` except the WebSocket),
//! `ws` (the WebSocket feed) and `auth` (tokens and who needs one).
//!
//! VOLUME QUIRK (inherited from the original, kept on purpose): `POST
//! /volume` sets the volume **slider** (`updateVolume()`), while `GET
//! /volume` reports the player's actual level (`getVolume()`). YouTube
//! Music maps one to the other with a curve, so they differ. Measured: slider
//! 100 → 100, 50 → 20, 37 → 12.
//!
//! SECURITY: see `auth`. In short, programs on this PC need no token, and
//! anything else needs one, which the user approves once per client.
//!
//! THREADING: the server runs a single-threaded `tokio` runtime on its own
//! thread. It never touches the window or web view. It reaches them through
//! the [`PlayerBackend`] trait (an event-loop proxy in main.rs), and answers
//! most GET requests from the [`NowPlaying`] cache the main thread keeps up
//! to date. Queue info and search need the page itself: they are
//! [`PageRequest`]s, answered asynchronously through [`PageRequests`].

mod auth;
mod routes;
mod ws;

use crate::bridge::PlayerState;
use crate::config::{ApiServerConfig, AuthStrategy};
use crate::player::PlayerCommand;
use crate::song_info::SongInfo;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread;
use tokio::sync::{broadcast, oneshot};

/// Everything the cached GET routes can report. Written by the main thread,
/// read by the API thread.
#[derive(Debug, Default)]
pub struct NowPlaying {
    /// The current track, or `None` before the first track starts.
    pub song: Option<SongInfo>,
    /// Volume, shuffle, repeat, like and fullscreen, as last reported by the page.
    pub player: PlayerState,
    /// The cover of the song it was downloaded for (see `crate::covers`).
    pub cover: Option<CoverImage>,
}

/// A song's cover as `GET /api/v1/song/cover` serves it.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverImage {
    /// The video it belongs to; only served while that video is playing.
    pub video_id: String,
    /// The image file. `Bytes` is a reference-counted buffer, so each reply
    /// shares it instead of copying it.
    pub bytes: axum::body::Bytes,
    /// Its MIME type, e.g. `"image/jpeg"`.
    pub mime_type: &'static str,
}

/// How many WebSocket events may queue up for a slow client before it
/// starts skipping old ones.
const EVENT_BUFFER: usize = 64;

/// [`NowPlaying`] shared between the main thread (the only writer) and the
/// API thread, plus the feed of [`ApiEvent`]s for WebSocket clients.
///
/// An `RwLock` lets the API thread read without waiting on other readers.
/// `Arc` is a thread-safe reference count, so `clone()` hands out another
/// handle to the **same** data (like passing a Python object reference),
/// not a copy.
#[derive(Debug, Clone)]
pub struct SharedNowPlaying {
    state: Arc<RwLock<NowPlaying>>,
    /// Each event is serialised once and shared (`Arc<str>`) by every client.
    events: broadcast::Sender<Arc<str>>,
}

impl Default for SharedNowPlaying {
    fn default() -> Self {
        Self {
            state: Arc::default(),
            events: broadcast::channel(EVENT_BUFFER).0,
        }
    }
}

impl SharedNowPlaying {
    /// Lock for reading. The guard unlocks when it goes out of scope.
    ///
    /// A thread that panics while holding the lock "poisons" it. Every
    /// write here is a plain field assignment, so the data is still
    /// consistent then, and we keep using it instead of failing.
    pub fn read(&self) -> RwLockReadGuard<'_, NowPlaying> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lock for writing. Poisoning is handled as in [`Self::read`].
    pub fn write(&self) -> RwLockWriteGuard<'_, NowPlaying> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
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

    /// Send an event to every connected WebSocket client. Does nothing (and
    /// costs only the serialisation) when nobody is connected.
    pub fn publish(&self, event: &ApiEvent<'_>) {
        if self.events.receiver_count() == 0 {
            return;
        }
        match serde_json::to_string(event) {
            // `send` only fails when there are no receivers; that is fine.
            Ok(json) => drop(self.events.send(json.into())),
            Err(e) => eprintln!("[api-server] cannot serialise event: {e}"),
        }
    }

    /// Start receiving published events.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<str>> {
        self.events.subscribe()
    }

    /// The `PLAYER_INFO` snapshot a WebSocket client gets when it connects.
    pub fn player_info(&self) -> String {
        let now = self.read();
        let event = ApiEvent::PlayerInfo {
            song: now.song.as_ref(),
            // Original: `songInfo ? !songInfo.isPaused : false`, where an
            // unknown (undefined) isPaused counts as playing.
            is_playing: now.song.as_ref().is_some_and(|s| s.is_paused != Some(true)),
            muted: now.player.is_muted,
            position: now.song.as_ref().map_or(0.0, |s| s.elapsed_seconds),
            volume: now.player.volume,
            repeat: now.player.repeat_mode.as_deref().unwrap_or("NONE"),
            shuffle: now.player.shuffle,
        };
        serde_json::to_string(&event).unwrap_or_else(|_| json!({"type": "PLAYER_INFO"}).to_string())
    }
}

/// A message on the WebSocket feed. Same `type` names and fields as the
/// original's `DataTypes` (routes/websocket.ts).
#[derive(Debug, Serialize)]
#[serde(
    tag = "type",
    rename_all = "SCREAMING_SNAKE_CASE",
    rename_all_fields = "camelCase"
)]
pub enum ApiEvent<'a> {
    /// Full state, sent once when a client connects.
    PlayerInfo {
        /// The current track, if any.
        song: Option<&'a SongInfo>,
        /// Whether it is playing.
        is_playing: bool,
        /// Whether the player is muted.
        muted: bool,
        /// Position in seconds.
        position: f64,
        /// Volume 0-100.
        volume: f64,
        /// `"NONE"`, `"ALL"` or `"ONE"`.
        repeat: &'a str,
        /// Whether shuffle is on.
        shuffle: bool,
    },
    /// A new track started.
    VideoChanged {
        /// The new track.
        song: &'a SongInfo,
        /// Always 0.
        position: f64,
    },
    /// Play or pause.
    PlayerStateChanged {
        /// Whether it is playing now.
        is_playing: bool,
        /// Position in seconds.
        position: f64,
    },
    /// Progress (about once a second).
    PositionChanged {
        /// Position in seconds.
        position: f64,
    },
    /// Volume or mute changed.
    VolumeChanged {
        /// Volume 0-100.
        volume: f64,
        /// Whether the player is muted.
        muted: bool,
    },
    /// Repeat mode changed.
    RepeatChanged {
        /// `"NONE"`, `"ALL"` or `"ONE"`.
        repeat: &'a str,
    },
    /// Shuffle changed.
    ShuffleChanged {
        /// Whether shuffle is on.
        shuffle: bool,
    },
}

/// Something only the page can answer.
#[derive(Debug, Clone, PartialEq)]
pub enum PageRequest {
    /// The queue's items (`#queue`'s internal list), as in the original's
    /// `peard:get-queue`.
    Queue,
    /// A YouTube Music search, as in the original's `peard:search`.
    Search {
        /// What to search for.
        query: String,
        /// YouTube's search filter token (e.g. "songs only"), if any.
        params: Option<String>,
        /// Token for the next page of a previous search, if any.
        continuation: Option<String>,
    },
}

impl PageRequest {
    /// The JavaScript that asks bridge.js; it answers with a
    /// [`crate::bridge::BridgeMessage::Response`] carrying the same `id`.
    /// Arguments go through `serde_json`, so they cannot inject code.
    pub fn to_js(&self, id: u64) -> String {
        let (name, args) = match self {
            PageRequest::Queue => ("getQueue", json!([])),
            PageRequest::Search {
                query,
                params,
                continuation,
            } => ("search", json!([query, params, continuation])),
        };
        format!(
            "window.__ytmBridge?.request({id}, {}, ...{args});",
            json!(name)
        )
    }
}

/// Page requests waiting for their answer, by id. Owned by the main thread.
#[derive(Debug, Default)]
pub struct PageRequests {
    next_id: u64,
    pending: HashMap<u64, oneshot::Sender<Value>>,
}

impl PageRequests {
    /// Remember where an answer goes; returns the id to send the page.
    /// Requests whose API caller already gave up are dropped first, so the
    /// map cannot grow while the page is not answering.
    pub fn insert(&mut self, reply: oneshot::Sender<Value>) -> u64 {
        self.pending.retain(|_, waiting| !waiting.is_closed());
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.pending.insert(id, reply);
        id
    }

    /// Deliver the page's answer. Returns `false` for an unknown id (or a
    /// caller that already gave up).
    pub fn resolve(&mut self, id: u64, data: Value) -> bool {
        self.pending
            .remove(&id)
            .is_some_and(|reply| reply.send(data).is_ok())
    }

    /// Forget one request (its caller then gets "no answer" at once).
    pub fn cancel(&mut self, id: u64) {
        self.pending.remove(&id);
    }

    /// Forget every request, e.g. when the page reloads and can no longer
    /// answer what the old page was asked.
    pub fn cancel_all(&mut self) {
        self.pending.clear();
    }

    /// Number of requests still waiting.
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    /// Whether no request is waiting.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

/// How the API server reaches the rest of the app. main.rs implements it by
/// posting events to the window's event loop; the tests use a fake.
///
/// `Send + Sync + 'static` means one instance can be shared by every
/// request handler on the server thread.
pub trait PlayerBackend: Send + Sync + 'static {
    /// Run a player command (fire and forget).
    fn command(&self, cmd: PlayerCommand);

    /// Ask the page something. The answer arrives on the returned receiver;
    /// if the sender is dropped instead, the page could not be asked.
    fn page_request(&self, request: PageRequest) -> oneshot::Receiver<Value>;

    /// Ask the user whether client `id`, connecting from `origin`, may
    /// control the app. **Blocks** until they answer.
    fn confirm_client(&self, id: &str, origin: IpAddr) -> bool;

    /// Client `id` was approved: remember it in the config file.
    fn client_authorized(&self, id: &str);
}

/// Who may use the API without a token, and how tokens are signed.
#[derive(Debug)]
struct AuthSettings {
    strategy: AuthStrategy,
    secret: Vec<u8>,
    authorized: HashSet<String>,
}

/// Everything a request handler can reach. Shared by all handlers.
struct ApiState {
    now_playing: SharedNowPlaying,
    backend: Arc<dyn PlayerBackend>,
    auth: RwLock<AuthSettings>,
    /// Held while an approval dialog is open, so a client cannot stack up
    /// dialogs by sending many requests at once.
    dialog: tokio::sync::Mutex<()>,
}

impl ApiState {
    fn new(
        cfg: &ApiServerConfig,
        now_playing: SharedNowPlaying,
        backend: Arc<dyn PlayerBackend>,
    ) -> Self {
        Self {
            now_playing,
            backend,
            auth: RwLock::new(AuthSettings {
                strategy: cfg.auth_strategy,
                secret: cfg.secret.as_bytes().to_vec(),
                authorized: cfg.authorized_clients.iter().cloned().collect(),
            }),
            dialog: tokio::sync::Mutex::new(()),
        }
    }

    fn auth(&self) -> RwLockReadGuard<'_, AuthSettings> {
        self.auth.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn auth_mut(&self) -> RwLockWriteGuard<'_, AuthSettings> {
        self.auth.write().unwrap_or_else(PoisonError::into_inner)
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
        /// The OS error.
        source: std::io::Error,
    },
    /// The OS refused to start the server thread.
    #[error("cannot start the API server thread: {0}")]
    Spawn(#[source] std::io::Error),
    /// `secret` is empty; call [`ApiServerConfig::ensure_secret`] first.
    #[error("the API server has no token secret")]
    NoSecret,
}

/// Start the server on a background thread.
///
/// # Arguments
///
/// * `cfg` - Address, auth strategy, secret and approved clients
/// * `now_playing` - Cache the GET routes answer from, and the event feed
/// * `backend` - How commands and page requests reach the app
///
/// # Errors
///
/// Returns [`ApiServerError::NoSecret`] without a secret,
/// [`ApiServerError::Bind`] if the address cannot be bound and
/// [`ApiServerError::Spawn`] if the thread cannot be created.
pub fn start(
    cfg: &ApiServerConfig,
    now_playing: SharedNowPlaying,
    backend: Arc<dyn PlayerBackend>,
) -> Result<(), ApiServerError> {
    if cfg.secret.is_empty() {
        return Err(ApiServerError::NoSecret);
    }
    let addr = format!("{}:{}", cfg.hostname, cfg.port);
    // Bind here, on the caller's thread, so a busy port is reported at once.
    let bind_error = |source| ApiServerError::Bind {
        addr: addr.clone(),
        source,
    };
    let listener = TcpListener::bind(&addr).map_err(bind_error)?;
    listener.set_nonblocking(true).map_err(bind_error)?;
    eprintln!("[api-server] listening on http://{addr}/api/v1/");

    let state = Arc::new(ApiState::new(cfg, now_playing, backend));
    thread::Builder::new()
        .name("api-server".into())
        .spawn(move || {
            // One thread is plenty: handlers only wait on the page or a dialog.
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => return eprintln!("[api-server] cannot start runtime: {e}"),
            };
            if let Err(e) = runtime.block_on(serve(listener, state)) {
                eprintln!("[api-server] stopped: {e}");
            }
        })
        .map_err(ApiServerError::Spawn)?;
    Ok(())
}

/// Serve requests on `listener` until the process exits.
async fn serve(listener: TcpListener, state: Arc<ApiState>) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    // `with_connect_info` gives handlers the client's address (for auth).
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

/// The whole API: routes, auth and CORS.
fn router(state: Arc<ApiState>) -> axum::Router {
    use tower_http::cors::CorsLayer;

    axum::Router::new()
        .merge(routes::router(&state))
        .merge(ws::router())
        .merge(auth::router())
        // Hono's `cors()` default: any origin, the usual methods. Plus the
        // header web remotes need to reach a local address from a website.
        .layer(CorsLayer::permissive().allow_private_network(true))
        .with_state(state)
}

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_requests_deliver_answers_by_id() {
        let mut pending = PageRequests::default();
        let (tx_a, mut rx_a) = oneshot::channel();
        let (tx_b, mut rx_b) = oneshot::channel();
        let a = pending.insert(tx_a);
        let b = pending.insert(tx_b);
        assert_ne!(a, b);

        assert!(pending.resolve(b, json!("second")));
        assert!(pending.resolve(a, json!("first")));
        assert_eq!(rx_a.try_recv().ok(), Some(json!("first")));
        assert_eq!(rx_b.try_recv().ok(), Some(json!("second")));
        assert!(!pending.resolve(a, Value::Null)); // already answered
        assert!(pending.is_empty());
    }

    #[test]
    fn abandoned_requests_are_pruned_and_cancel_drops_the_sender() {
        let mut pending = PageRequests::default();
        let (tx, rx) = oneshot::channel();
        pending.insert(tx);
        drop(rx); // the API caller timed out
        let (tx, mut rx) = oneshot::channel();
        let id = pending.insert(tx);
        assert_eq!(pending.len(), 1);

        pending.cancel(id);
        assert!(rx.try_recv().is_err());
        pending.cancel_all();
        assert!(pending.is_empty());
    }

    #[test]
    fn page_request_js_is_escaped() {
        assert_eq!(
            PageRequest::Queue.to_js(3),
            r#"window.__ytmBridge?.request(3, "getQueue", ...[]);"#
        );
        let search = PageRequest::Search {
            query: "a\"); evil(".into(),
            params: None,
            continuation: Some("c".into()),
        };
        assert_eq!(
            search.to_js(4),
            r#"window.__ytmBridge?.request(4, "search", ...["a\"); evil(",null,"c"]);"#
        );
    }

    #[test]
    fn events_use_the_original_names() {
        let now = SharedNowPlaying::default();
        let mut rx = now.subscribe();
        now.publish(&ApiEvent::PlayerStateChanged {
            is_playing: true,
            position: 3.0,
        });
        let got: Value = serde_json::from_str(&rx.try_recv().expect("event")).expect("JSON");
        assert_eq!(
            got,
            json!({ "type": "PLAYER_STATE_CHANGED", "isPlaying": true, "position": 3.0 })
        );
    }

    #[test]
    fn player_info_snapshot() {
        let now = SharedNowPlaying::default();
        let empty: Value = serde_json::from_str(&now.player_info()).expect("JSON");
        assert_eq!(empty["type"], "PLAYER_INFO");
        assert_eq!(empty["isPlaying"], false);
        assert_eq!(empty["repeat"], "NONE");
        assert!(empty["song"].is_null());

        now.write().song = Some(SongInfo {
            video_id: "v".into(),
            elapsed_seconds: 12.0,
            ..SongInfo::default()
        });
        now.write().player.repeat_mode = Some("ONE".into());
        let info: Value = serde_json::from_str(&now.player_info()).expect("JSON");
        assert_eq!(info["isPlaying"], true); // isPaused unknown counts as playing
        assert_eq!(info["position"], 12.0);
        assert_eq!(info["repeat"], "ONE");
        assert_eq!(info["song"]["videoId"], "v");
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

    #[test]
    fn start_needs_a_secret() {
        let backend = Arc::new(test_support::FakeBackend::default());
        let err = start(
            &ApiServerConfig::default(),
            SharedNowPlaying::default(),
            backend,
        )
        .expect_err("no secret");
        assert!(matches!(err, ApiServerError::NoSecret));
    }
}
