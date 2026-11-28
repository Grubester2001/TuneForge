//! Shared helpers for the API server tests: a fake [`PlayerBackend`] and a
//! way to send one request through the router without opening a socket.

use super::{ApiState, PageRequest, PlayerBackend, SharedNowPlaying, router};
use crate::config::{ApiServerConfig, AuthStrategy};
use crate::player::PlayerCommand;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tower::ServiceExt;

/// A request from a program on this PC.
pub const LOCAL: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 50_000);
/// A request from another device on the network.
pub const REMOTE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)), 50_000);

/// Records everything the server asks of the app.
#[derive(Default)]
pub struct FakeBackend {
    /// Commands sent, in order.
    pub commands: Mutex<Vec<PlayerCommand>>,
    /// Page requests made, in order.
    pub requests: Mutex<Vec<PageRequest>>,
    /// What the fake page answers. `None`: the page cannot be asked.
    pub answer: Mutex<Option<Value>>,
    /// What the user answers in the approval dialog.
    pub allow: Mutex<bool>,
    /// Approval dialogs shown: (client id, origin).
    pub dialogs: Mutex<Vec<(String, IpAddr)>>,
    /// Client ids saved to the config.
    pub saved_clients: Mutex<Vec<String>>,
}

impl FakeBackend {
    /// The commands sent so far.
    pub fn commands(&self) -> Vec<PlayerCommand> {
        self.commands.lock().expect("lock").clone()
    }
}

impl PlayerBackend for FakeBackend {
    fn command(&self, cmd: PlayerCommand) {
        self.commands.lock().expect("lock").push(cmd);
    }

    fn page_request(&self, request: PageRequest) -> oneshot::Receiver<Value> {
        self.requests.lock().expect("lock").push(request);
        let (tx, rx) = oneshot::channel();
        if let Some(answer) = self.answer.lock().expect("lock").clone() {
            let _ = tx.send(answer);
        } // else `tx` is dropped here: "the page could not be asked"
        rx
    }

    fn confirm_client(&self, id: &str, origin: IpAddr) -> bool {
        self.dialogs
            .lock()
            .expect("lock")
            .push((id.to_owned(), origin));
        *self.allow.lock().expect("lock")
    }

    fn client_authorized(&self, id: &str) {
        self.saved_clients.lock().expect("lock").push(id.to_owned());
    }
}

/// Config with a secret and the default auth strategy.
pub fn config() -> ApiServerConfig {
    ApiServerConfig {
        secret: "test-secret".into(),
        auth_strategy: AuthStrategy::AuthAtFirst,
        ..ApiServerConfig::default()
    }
}

/// Server state around a fake backend.
pub fn state(cfg: &ApiServerConfig) -> (Arc<ApiState>, Arc<FakeBackend>) {
    let backend = Arc::new(FakeBackend::default());
    let state = Arc::new(ApiState::new(
        cfg,
        SharedNowPlaying::default(),
        backend.clone(),
    ));
    (state, backend)
}

/// One request through the full router (auth, CORS, routes).
pub struct Call<'a> {
    /// HTTP method, e.g. `"POST"`.
    pub method: &'a str,
    /// Path and query.
    pub uri: &'a str,
    /// Request body.
    pub body: &'a str,
    /// Where the request comes from.
    pub peer: SocketAddr,
    /// Extra headers.
    pub headers: &'a [(&'a str, &'a str)],
}

impl Call<'_> {
    /// A request from this PC with no body or headers.
    pub fn local<'a>(method: &'a str, uri: &'a str) -> Call<'a> {
        Call {
            method,
            uri,
            body: "",
            peer: LOCAL,
            headers: &[],
        }
    }
}

/// Send `call` and return the status and the body (JSON if it parses,
/// else a JSON string; `null` when empty).
pub async fn send(state: &Arc<ApiState>, call: Call<'_>) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(call.method).uri(call.uri);
    for (name, value) in call.headers {
        builder = builder.header(*name, *value);
    }
    let mut request = builder
        .body(Body::from(call.body.to_owned()))
        .expect("valid test request");
    // What `into_make_service_with_connect_info` adds for a real connection.
    request.extensions_mut().insert(ConnectInfo(call.peer));

    let response = router(state.clone())
        .oneshot(request)
        .await
        .expect("router never fails");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, body)
}
