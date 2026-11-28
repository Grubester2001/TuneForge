//! Everything under `/api/v1` except the WebSocket: player commands, cached
//! state, the queue and search. Port of `routes/control.ts`.

use super::{ApiState, PageRequest, auth};
use crate::player::{InsertPosition, LikeStatus, PlayerCommand};
use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequest, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;

/// Request bodies larger than this are rejected (they are all tiny JSON).
const MAX_BODY: usize = 16 * 1024;

/// How long to wait for the page to answer a queue or search request.
/// The original waits forever; a stuck request should not hang a client.
const PAGE_TIMEOUT: Duration = Duration::from_secs(10);

/// Shorthand for the state extractor every handler takes.
type St = State<Arc<ApiState>>;

/// A JSON request body. Unlike axum's `Json`, it does not insist on a
/// `Content-Type: application/json` header (this port never did), and every
/// failure (bad JSON, wrong shape, too large) is the same 400 reply.
struct Body<T>(T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = Bytes::from_request(req, state)
            .await
            .map_err(|_| ApiError::BadRequest)?;
        serde_json::from_slice(&bytes)
            .map(Body)
            .map_err(|_| ApiError::BadRequest)
    }
}

/// Why a request failed. Turned into the reply by `IntoResponse`, so a
/// handler can return `Result<_, ApiError>` and use `?`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApiError {
    /// 400: the body or a path parameter is invalid.
    BadRequest,
    /// 504: the page did not answer in time (or could not be asked).
    PageTimeout,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            ApiError::BadRequest => (StatusCode::BAD_REQUEST, "invalid JSON body"),
            ApiError::PageTimeout => (
                StatusCode::GATEWAY_TIMEOUT,
                "the YouTube Music page did not answer",
            ),
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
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
struct FullscreenState {
    state: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddToQueue {
    video_id: String,
    #[serde(default)]
    insert_position: InsertPosition,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveInQueue {
    to_index: f64,
}
#[derive(Deserialize)]
struct QueueIndex {
    index: u32,
}
#[derive(Deserialize)]
struct Search {
    query: String,
    params: Option<String>,
    continuation: Option<String>,
}

/// A handler that sends a fixed command and replies 204.
macro_rules! command {
    ($cmd:expr) => {
        |State(st): St| async move {
            st.backend.command($cmd);
            StatusCode::NO_CONTENT
        }
    };
}

/// A handler that builds a command from a JSON body and replies 204.
macro_rules! command_with_body {
    ($ty:ty, |$b:ident| $cmd:expr) => {
        |State(st): St, Body($b): Body<$ty>| async move {
            st.backend.command($cmd);
            StatusCode::NO_CONTENT
        }
    };
}

/// The `/api/v1` routes, behind the token check.
pub(super) fn router(state: &Arc<ApiState>) -> Router<Arc<ApiState>> {
    let api = Router::new()
        // ---- commands -------------------------------------------------------
        .route("/previous", post(command!(PlayerCommand::Previous)))
        .route("/next", post(command!(PlayerCommand::Next)))
        .route("/play", post(command!(PlayerCommand::Play)))
        .route("/pause", post(command!(PlayerCommand::Pause)))
        .route("/toggle-play", post(command!(PlayerCommand::PlayPause)))
        .route(
            "/like",
            post(command!(PlayerCommand::SetLike(LikeStatus::Like))),
        )
        .route(
            "/dislike",
            post(command!(PlayerCommand::SetLike(LikeStatus::Dislike))),
        )
        .route("/toggle-mute", post(command!(PlayerCommand::ToggleMute)))
        .route(
            "/seek-to",
            post(command_with_body!(Seconds, |b| PlayerCommand::SeekTo(
                b.seconds
            ))),
        )
        .route(
            "/go-back",
            post(command_with_body!(Seconds, |b| PlayerCommand::SeekBy(
                -b.seconds
            ))),
        )
        .route(
            "/go-forward",
            post(command_with_body!(Seconds, |b| PlayerCommand::SeekBy(
                b.seconds
            ))),
        )
        // `as u32` saturates: NaN and negatives become 0, huge values u32::MAX.
        .route(
            "/switch-repeat",
            post(command_with_body!(Iteration, |b| {
                PlayerCommand::SwitchRepeat(b.iteration as u32)
            })),
        )
        // ---- commands and cached state on the same path ---------------------
        .route(
            "/shuffle",
            get(shuffle_state).post(command!(PlayerCommand::Shuffle)),
        )
        .route(
            "/volume",
            get(volume_state).post(command_with_body!(Volume, |b| {
                PlayerCommand::SetVolume(b.volume)
            })),
        )
        .route(
            "/fullscreen",
            get(fullscreen_state).post(command_with_body!(FullscreenState, |b| {
                PlayerCommand::SetFullscreen(b.state)
            })),
        )
        // ---- cached state ---------------------------------------------------
        .route("/song", get(song))
        .route("/song-info", get(song))
        .route("/song/cover", get(song_cover))
        .route("/like-state", get(like_state))
        .route("/repeat-mode", get(repeat_mode))
        // ---- queue ----------------------------------------------------------
        .route(
            "/queue",
            get(queue_info)
                .post(command_with_body!(AddToQueue, |b| {
                    PlayerCommand::AddToQueue {
                        video_id: b.video_id,
                        position: b.insert_position,
                    }
                }))
                .patch(command_with_body!(QueueIndex, |b| {
                    PlayerCommand::SetQueueIndex(b.index)
                }))
                .delete(command!(PlayerCommand::ClearQueue)),
        )
        .route("/queue-info", get(queue_info))
        .route("/queue/next", get(next_in_queue))
        .route(
            "/queue/{index}",
            patch(move_in_queue).delete(remove_from_queue),
        )
        // ---- search ---------------------------------------------------------
        .route("/search", post(search))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_token,
        ));

    Router::new()
        .nest("/api/v1", api)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        // Hono answers unknown paths *and* wrong verbs with 404; axum would
        // say 405 for a wrong verb.
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// 200 with the JSON, or 204 when there is nothing (`null`).
fn json_or_no_content(value: Value) -> Response {
    if value.is_null() {
        StatusCode::NO_CONTENT.into_response()
    } else {
        Json(value).into_response()
    }
}

// ---- cached state -----------------------------------------------------------

/// NEW IN THIS PORT: the current song's cover image, or 204 while it is
/// still downloading (or could not be had; `imageSrc` still has its URL).
async fn song_cover(State(st): St) -> Response {
    let now = st.now_playing.read();
    match (&now.song, &now.cover) {
        (Some(song), Some(cover)) if song.video_id == cover.video_id => (
            [
                (header::CONTENT_TYPE, cover.mime_type),
                // It changes with the song, at the same URL.
                (header::CACHE_CONTROL, "no-cache"),
            ],
            cover.bytes.clone(),
        )
            .into_response(),
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

/// The original strips the image data before replying; ours has none.
async fn song(State(st): St) -> Response {
    let value = st
        .now_playing
        .read()
        .song
        .as_ref()
        .map_or(Value::Null, |song| {
            serde_json::to_value(song).unwrap_or(Value::Null)
        });
    json_or_no_content(value)
}

async fn like_state(State(st): St) -> Json<Value> {
    Json(json!({ "state": st.now_playing.read().player.like_status }))
}

async fn shuffle_state(State(st): St) -> Json<Value> {
    Json(json!({ "state": st.now_playing.read().player.shuffle }))
}

async fn repeat_mode(State(st): St) -> Json<Value> {
    Json(json!({ "mode": st.now_playing.read().player.repeat_mode }))
}

async fn volume_state(State(st): St) -> Json<Value> {
    let now = st.now_playing.read();
    Json(json!({ "state": now.player.volume, "isMuted": now.player.is_muted }))
}

async fn fullscreen_state(State(st): St) -> Json<Value> {
    Json(json!({ "state": st.now_playing.read().player.fullscreen }))
}

// ---- page requests ----------------------------------------------------------

/// Ask the page and wait (at most [`PAGE_TIMEOUT`]) for its answer.
async fn ask_page(st: &ApiState, request: PageRequest) -> Result<Value, ApiError> {
    let reply = st.backend.page_request(request);
    match tokio::time::timeout(PAGE_TIMEOUT, reply).await {
        Ok(Ok(data)) => Ok(data),
        // Timed out, or the page was never asked (still loading, or reloaded).
        _ => Err(ApiError::PageTimeout),
    }
}

async fn queue_info(State(st): St) -> Result<Response, ApiError> {
    Ok(json_or_no_content(ask_page(&st, PageRequest::Queue).await?))
}

async fn next_in_queue(State(st): St) -> Result<Response, ApiError> {
    let queue = ask_page(&st, PageRequest::Queue).await?;
    Ok(json_or_no_content(next_song(&queue).unwrap_or(Value::Null)))
}

/// A queue item's video renderer: plain, or inside the wrapper YouTube uses
/// for songs that have both an audio and a video version.
fn video_renderer(item: &Value) -> Option<&Value> {
    item.get("playlistPanelVideoRenderer").or_else(|| {
        item.pointer(
            "/playlistPanelVideoWrapperRenderer/primaryRenderer/playlistPanelVideoRenderer",
        )
    })
}

/// The song after the selected one, in the original's reply shape. If no
/// item is selected, that is the first one (`findIndex` gives -1, +1 = 0).
fn next_song(queue: &Value) -> Option<Value> {
    let items = queue.get("items")?.as_array()?;
    let selected = items.iter().position(|item| {
        video_renderer(item).and_then(|r| r.get("selected")) == Some(&Value::Bool(true))
    });
    let next = video_renderer(items.get(selected.map_or(0, |i| i + 1))?)?;

    // Fields missing on the page are left out, like `undefined` in JSON.stringify.
    let fields = [
        ("title", next.pointer("/title/runs/0/text")),
        ("videoId", next.get("videoId")),
        ("thumbnail", next.get("thumbnail")),
        ("lengthText", next.get("lengthText")),
        ("shortBylineText", next.get("shortBylineText")),
    ];
    let out: Map<String, Value> = fields
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?.clone())))
        .collect();
    Some(Value::Object(out))
}

/// Parse a `{index}` path segment: a whole number >= 0, as the original's
/// `z.coerce.number().int().nonnegative()`.
fn path_index(raw: &str) -> Result<u32, ApiError> {
    raw.parse().map_err(|_| ApiError::BadRequest)
}

async fn move_in_queue(
    State(st): St,
    Path(index): Path<String>,
    Body(body): Body<MoveInQueue>,
) -> Result<StatusCode, ApiError> {
    let from = path_index(&index)?;
    // `as i64` saturates and drops any fraction.
    let to = body.to_index as i64;
    st.backend.command(PlayerCommand::MoveInQueue { from, to });
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_from_queue(
    State(st): St,
    Path(index): Path<String>,
) -> Result<StatusCode, ApiError> {
    st.backend
        .command(PlayerCommand::RemoveFromQueue(path_index(&index)?));
    Ok(StatusCode::NO_CONTENT)
}

async fn search(State(st): St, Body(body): Body<Search>) -> Result<Response, ApiError> {
    let request = PageRequest::Search {
        query: body.query,
        params: body.params,
        continuation: body.continuation,
    };
    Ok(json_or_no_content(ask_page(&st, request).await?))
}

#[cfg(test)]
mod tests {
    use super::super::CoverImage;
    use super::super::test_support::{Call, config, send, state};
    use super::*;
    use crate::bridge::PlayerState;
    use crate::song_info::SongInfo;

    async fn local(st: &Arc<ApiState>, method: &str, uri: &str, body: &str) -> (StatusCode, Value) {
        send(
            st,
            Call {
                body,
                ..Call::local(method, uri)
            },
        )
        .await
    }

    #[tokio::test]
    async fn simple_commands_send_and_reply_204() {
        let (st, backend) = state(&config());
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
            ("/api/v1/queue", PlayerCommand::ClearQueue),
        ];
        for (uri, expected) in cases {
            let method = if expected == PlayerCommand::ClearQueue {
                "DELETE"
            } else {
                "POST"
            };
            let (status, _) = local(&st, method, uri, "").await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{uri}");
            assert_eq!(backend.commands().pop(), Some(expected), "{uri}");
        }
    }

    #[tokio::test]
    async fn body_commands_parse_their_json() {
        let (st, backend) = state(&config());
        let add = |video_id: &str, position| PlayerCommand::AddToQueue {
            video_id: video_id.into(),
            position,
        };
        let cases = [
            (
                "POST",
                "/api/v1/seek-to",
                r#"{"seconds":30}"#,
                PlayerCommand::SeekTo(30.0),
            ),
            (
                "POST",
                "/api/v1/go-back",
                r#"{"seconds":5}"#,
                PlayerCommand::SeekBy(-5.0),
            ),
            (
                "POST",
                "/api/v1/go-forward",
                r#"{"seconds":5}"#,
                PlayerCommand::SeekBy(5.0),
            ),
            (
                "POST",
                "/api/v1/switch-repeat",
                r#"{"iteration":2}"#,
                PlayerCommand::SwitchRepeat(2),
            ),
            (
                "POST",
                "/api/v1/switch-repeat",
                r#"{"iteration":-3}"#,
                PlayerCommand::SwitchRepeat(0),
            ),
            (
                "POST",
                "/api/v1/volume",
                r#"{"volume":40}"#,
                PlayerCommand::SetVolume(40.0),
            ),
            (
                "POST",
                "/api/v1/fullscreen",
                r#"{"state":true}"#,
                PlayerCommand::SetFullscreen(true),
            ),
            (
                "POST",
                "/api/v1/queue",
                r#"{"videoId":"v1"}"#,
                add("v1", InsertPosition::InsertAtEnd),
            ),
            (
                "POST",
                "/api/v1/queue",
                r#"{"videoId":"v2","insertPosition":"INSERT_AFTER_CURRENT_VIDEO"}"#,
                add("v2", InsertPosition::InsertAfterCurrentVideo),
            ),
            (
                "PATCH",
                "/api/v1/queue",
                r#"{"index":3}"#,
                PlayerCommand::SetQueueIndex(3),
            ),
            (
                "PATCH",
                "/api/v1/queue/2",
                r#"{"toIndex":0}"#,
                PlayerCommand::MoveInQueue { from: 2, to: 0 },
            ),
            (
                "DELETE",
                "/api/v1/queue/4",
                "",
                PlayerCommand::RemoveFromQueue(4),
            ),
        ];
        for (method, uri, body, expected) in cases {
            let (status, _) = local(&st, method, uri, body).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{method} {uri} {body}");
            assert_eq!(
                backend.commands().pop(),
                Some(expected),
                "{method} {uri} {body}"
            );
        }
    }

    #[tokio::test]
    async fn bad_bodies_and_indexes_are_400_and_send_nothing() {
        let (st, backend) = state(&config());
        let oversized = format!(r#"{{"seconds":1,"pad":"{}"}}"#, " ".repeat(MAX_BODY));
        let cases = [
            ("POST", "/api/v1/seek-to", ""),
            ("POST", "/api/v1/seek-to", "not json"),
            ("POST", "/api/v1/seek-to", r#"{"seconds":"ten"}"#),
            ("POST", "/api/v1/seek-to", oversized.as_str()),
            (
                "POST",
                "/api/v1/queue",
                r#"{"videoId":"v","insertPosition":"SIDEWAYS"}"#,
            ),
            ("PATCH", "/api/v1/queue", r#"{"index":-1}"#),
            ("PATCH", "/api/v1/queue/-1", r#"{"toIndex":0}"#),
            ("PATCH", "/api/v1/queue/x", r#"{"toIndex":0}"#),
            ("DELETE", "/api/v1/queue/1.5", ""),
            ("POST", "/api/v1/search", r#"{"q":"x"}"#),
        ];
        for (method, uri, body) in cases {
            let (status, reply) = local(&st, method, uri, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri} {body:.40}");
            assert_eq!(reply["error"], "invalid JSON body");
        }
        assert!(backend.commands().is_empty());
    }

    #[tokio::test]
    async fn song_is_204_until_something_plays() {
        let (st, _) = state(&config());
        assert_eq!(
            local(&st, "GET", "/api/v1/song", "").await.0,
            StatusCode::NO_CONTENT
        );

        st.now_playing.write().song = Some(SongInfo {
            title: "Get Lucky".into(),
            video_id: "abc".into(),
            ..SongInfo::default()
        });
        for uri in ["/api/v1/song", "/api/v1/song-info", "/api/v1/song?x=1"] {
            let (status, body) = local(&st, "GET", uri, "").await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(body["title"], "Get Lucky");
            assert_eq!(body["videoId"], "abc");
        }
    }

    #[tokio::test]
    async fn cover_is_served_only_for_the_current_song() {
        let (st, _) = state(&config());
        let cover = |video_id: &str| CoverImage {
            video_id: video_id.into(),
            bytes: Bytes::from_static(b"jpeg bytes"),
            mime_type: "image/jpeg",
        };
        let get = || local(&st, "GET", "/api/v1/song/cover", "");
        assert_eq!(get().await.0, StatusCode::NO_CONTENT);

        st.now_playing.write().song = Some(SongInfo {
            video_id: "abc".into(),
            ..SongInfo::default()
        });
        st.now_playing.write().cover = Some(cover("old"));
        assert_eq!(get().await.0, StatusCode::NO_CONTENT);

        st.now_playing.write().cover = Some(cover("abc"));
        assert_eq!(get().await, (StatusCode::OK, json!("jpeg bytes")));
    }

    #[tokio::test]
    async fn state_queries_read_the_cache() {
        let (st, _) = state(&config());
        st.now_playing.write().player = PlayerState {
            volume: 20.0,
            is_muted: true,
            shuffle: true,
            repeat_mode: Some("ALL".into()),
            like_status: Some("LIKE".into()),
            fullscreen: true,
        };
        let cases = [
            ("/api/v1/like-state", json!({ "state": "LIKE" })),
            ("/api/v1/shuffle", json!({ "state": true })),
            ("/api/v1/repeat-mode", json!({ "mode": "ALL" })),
            ("/api/v1/volume", json!({ "state": 20.0, "isMuted": true })),
            ("/api/v1/fullscreen", json!({ "state": true })),
        ];
        for (uri, expected) in cases {
            assert_eq!(
                local(&st, "GET", uri, "").await,
                (StatusCode::OK, expected),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn queue_info_comes_from_the_page() {
        let (st, backend) = state(&config());
        let queue = json!({ "items": [ { "playlistPanelVideoRenderer": { "videoId": "a" } } ] });
        *backend.answer.lock().expect("lock") = Some(queue.clone());

        for uri in ["/api/v1/queue", "/api/v1/queue-info"] {
            assert_eq!(
                local(&st, "GET", uri, "").await,
                (StatusCode::OK, queue.clone())
            );
        }
        assert_eq!(
            *backend.requests.lock().expect("lock"),
            [PageRequest::Queue, PageRequest::Queue]
        );
    }

    #[tokio::test]
    async fn page_that_cannot_answer_is_504() {
        let (st, _) = state(&config()); // fake answer: None
        let (status, body) = local(&st, "GET", "/api/v1/queue", "").await;
        assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
        assert!(
            body["error"]
                .as_str()
                .is_some_and(|e| e.contains("did not answer"))
        );
    }

    #[tokio::test]
    async fn search_passes_query_params_and_continuation() {
        let (st, backend) = state(&config());
        *backend.answer.lock().expect("lock") = Some(json!({ "contents": [] }));
        let body = r#"{"query":"daft punk","params":"EgWKAQIIAWoKEAoQAxAEEAkQBQ%3D%3D"}"#;

        let (status, reply) = local(&st, "POST", "/api/v1/search", body).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(reply, json!({ "contents": [] }));
        assert_eq!(
            *backend.requests.lock().expect("lock"),
            [PageRequest::Search {
                query: "daft punk".into(),
                params: Some("EgWKAQIIAWoKEAoQAxAEEAkQBQ%3D%3D".into()),
                continuation: None,
            }]
        );
    }

    #[test]
    fn next_song_follows_the_selected_item() {
        let item = |id: &str, selected: bool| {
            json!({ "playlistPanelVideoRenderer": {
                "videoId": id, "selected": selected,
                "title": { "runs": [ { "text": format!("Song {id}") } ] },
                "lengthText": { "runs": [ { "text": "3:00" } ] }
            }})
        };
        let wrapped = json!({ "playlistPanelVideoWrapperRenderer": { "primaryRenderer": {
            "playlistPanelVideoRenderer": { "videoId": "w" } } } });

        let queue = json!({ "items": [item("a", false), item("b", true), wrapped] });
        assert_eq!(next_song(&queue), Some(json!({ "videoId": "w" })));

        let queue = json!({ "items": [item("a", true), item("b", false)] });
        let next = next_song(&queue).expect("next");
        assert_eq!(next["title"], "Song b");
        assert_eq!(next["lengthText"]["runs"][0]["text"], "3:00");

        // Nothing selected: the first item. Last selected: nothing.
        assert_eq!(
            next_song(&json!({ "items": [item("a", false)] })).expect("first")["videoId"],
            "a"
        );
        assert_eq!(next_song(&json!({ "items": [item("a", true)] })), None);
        assert_eq!(next_song(&json!({})), None);
    }

    #[tokio::test]
    async fn queue_next_route() {
        let (st, backend) = state(&config());
        *backend.answer.lock().expect("lock") = Some(json!({ "items": [] }));
        assert_eq!(
            local(&st, "GET", "/api/v1/queue/next", "").await.0,
            StatusCode::NO_CONTENT
        );
    }

    #[tokio::test]
    async fn unknown_routes_and_wrong_verbs_are_404() {
        let (st, backend) = state(&config());
        for (method, uri) in [
            ("GET", "/api/v1/nope"),
            ("GET", "/api/v1/next"),
            ("POST", "/api/v1/song"),
            ("PUT", "/api/v1/queue"),
            ("GET", "/"),
        ] {
            assert_eq!(
                local(&st, method, uri, "").await.0,
                StatusCode::NOT_FOUND,
                "{method} {uri}"
            );
        }
        assert!(backend.commands().is_empty());
    }

    #[tokio::test]
    async fn cors_headers_are_sent() {
        let (st, _) = state(&config());
        let (status, _) = send(
            &st,
            Call {
                headers: &[
                    ("Origin", "http://localhost:3000"),
                    ("Access-Control-Request-Method", "POST"),
                    ("Access-Control-Request-Private-Network", "true"),
                ],
                ..Call::local("OPTIONS", "/api/v1/next")
            },
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }
}
