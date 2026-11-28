//! `GET /api/v1/ws`: a WebSocket that pushes player changes as they happen.
//! Port of `routes/websocket.ts`.
//!
//! On connect the client gets one `PLAYER_INFO` message with the full
//! state, then an [`super::ApiEvent`] for every change (`VIDEO_CHANGED`,
//! `PLAYER_STATE_CHANGED`, `POSITION_CHANGED`, `VOLUME_CHANGED`,
//! `REPEAT_CHANGED`, `SHUFFLE_CHANGED`). The events are published by
//! `session::on_bridge_message` as the page reports them.
//!
//! Auth: like the original, the connection is accepted and then closed with
//! code 1008 "Unauthorized" if a token is needed (see `auth`) and the
//! `?token=` query parameter is missing or invalid.

use super::{ApiState, auth};
use axum::Router;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use serde::Deserialize;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::broadcast::error::RecvError;

/// WebSocket close code for "policy violation", used for a bad token.
const UNAUTHORIZED: u16 = 1008;

#[derive(Deserialize)]
struct WsQuery {
    token: Option<String>,
}

/// The `/api/v1/ws` route (outside the token middleware: it checks
/// `?token=` itself, as browsers cannot set headers on a WebSocket).
pub(super) fn router() -> Router<Arc<ApiState>> {
    Router::new().route("/api/v1/ws", get(upgrade))
}

async fn upgrade(
    State(st): State<Arc<ApiState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let allowed = auth::exempt(&st, peer.ip(), &headers)
        || query
            .token
            .as_deref()
            .is_some_and(|t| auth::token_ok(&st, t));
    ws.on_upgrade(move |socket| client(socket, st, allowed))
}

/// Serve one connected client until it disconnects.
async fn client(mut socket: WebSocket, st: Arc<ApiState>, allowed: bool) {
    if !allowed {
        let frame = CloseFrame {
            code: UNAUTHORIZED,
            reason: "Unauthorized".into(),
        };
        let _ = socket.send(Message::Close(Some(frame))).await;
        return;
    }
    // Subscribe before taking the snapshot, so no change falls between them.
    let mut events = st.now_playing.subscribe();
    if socket
        .send(Message::Text(st.now_playing.player_info().into()))
        .await
        .is_err()
    {
        return;
    }
    loop {
        // `select!` waits for whichever happens first: an event to forward,
        // or something from the client (only a close matters; pings are
        // answered automatically).
        tokio::select! {
            event = events.recv() => match event {
                Ok(json) => {
                    if socket.send(Message::Text((&*json).into())).await.is_err() {
                        break;
                    }
                }
                // Too slow to keep up: skip the missed events, carry on.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{config, state};
    use super::super::{ApiEvent, serve};
    use futures_util::StreamExt;
    use serde_json::Value;
    use std::net::TcpListener;
    use std::time::Duration;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message;

    /// Start a real server on a free port and return its address.
    async fn running_server() -> (std::sync::Arc<super::ApiState>, std::net::SocketAddr) {
        let (st, _) = state(&config());
        let listener = TcpListener::bind("127.0.0.1:0").expect("free port");
        listener.set_nonblocking(true).expect("non-blocking");
        let addr = listener.local_addr().expect("address");
        tokio::spawn(serve(listener, st.clone()));
        (st, addr)
    }

    async fn next_json<S>(stream: &mut S) -> Value
    where
        S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        let msg = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("message in time")
            .expect("stream open")
            .expect("valid frame");
        serde_json::from_str(msg.to_text().expect("text frame")).expect("JSON")
    }

    #[tokio::test]
    async fn local_client_gets_player_info_then_events() {
        let (st, addr) = running_server().await;
        let (mut socket, _) = connect_async(format!("ws://{addr}/api/v1/ws"))
            .await
            .expect("connect");

        let info = next_json(&mut socket).await;
        assert_eq!(info["type"], "PLAYER_INFO");
        assert_eq!(info["isPlaying"], false);

        st.now_playing
            .publish(&ApiEvent::ShuffleChanged { shuffle: true });
        let event = next_json(&mut socket).await;
        assert_eq!(
            event,
            serde_json::json!({ "type": "SHUFFLE_CHANGED", "shuffle": true })
        );

        socket.close(None).await.expect("close");
    }

    #[tokio::test]
    async fn foreign_website_without_token_is_closed_with_1008() {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let (_, addr) = running_server().await;
        let mut request = format!("ws://{addr}/api/v1/ws")
            .into_client_request()
            .expect("request");
        request
            .headers_mut()
            .insert("Origin", "https://evil.example".parse().expect("header"));
        let (mut socket, _) = connect_async(request).await.expect("connect");

        let msg = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("message in time")
            .expect("stream open")
            .expect("valid frame");
        let Message::Close(Some(frame)) = msg else {
            panic!("expected a close frame, got {msg:?}");
        };
        assert_eq!(u16::from(frame.code), super::UNAUTHORIZED);
        assert_eq!(frame.reason, "Unauthorized");
    }
}
