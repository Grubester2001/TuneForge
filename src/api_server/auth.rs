//! Who may use the API, and the access tokens that prove it. Port of
//! `routes/auth.ts` and the JWT middleware in `main.ts`.
//!
//! HOW IT WORKS (same as the original):
//! 1. A client calls `POST /auth/{id}` with a name of its choosing.
//! 2. The first time an id is seen, a dialog asks the user to allow it.
//!    Allowed ids are saved in `authorizedClients`.
//! 3. The reply is `{"accessToken": "<JWT>"}`: an HS256 JSON Web Token
//!    `{"id", "iat"}` signed with `secret`.
//! 4. The client sends `Authorization: Bearer <token>` on every `/api/...`
//!    request (or `?token=` for the WebSocket). A token whose id was removed
//!    from `authorizedClients` stops working.
//!
//! DIFFERENCE (chosen for this port): with `AUTH_AT_FIRST`, a request from
//! **a program on this PC** needs no token. "On this PC" means it comes
//! from a loopback address *and* is not sent by a web page of another site:
//! browsers add an `Origin` header to such requests, and a website you
//! visit must not be able to control the player. Scripts and tools like
//! curl send no `Origin`, so they work as before.

use super::ApiState;
use crate::config::AuthStrategy;
use axum::Json;
use axum::Router;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// `{"alg":"HS256","typ":"JWT"}`, base64url-encoded: the header of every
/// token, the same bytes Hono's `sign()` produces.
const JWT_HEADER: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9";

/// HMAC-SHA256, the "HS256" signature of a JWT.
type HmacSha256 = Hmac<Sha256>;

/// The token's payload. Same fields as the original's `JWTPayloadSchema`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Claims {
    /// The client id that was approved.
    pub id: String,
    /// When the token was issued (seconds since 1970).
    pub iat: u64,
}

/// The `/auth/{id}` route.
pub(super) fn router() -> Router<Arc<ApiState>> {
    Router::new().route("/auth/{id}", post(request_token))
}

/// The HMAC of `signed_part` with `secret`.
fn mac(secret: &[u8], signed_part: &str) -> HmacSha256 {
    // HMAC accepts keys of any length, so this cannot fail.
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC takes keys of any length");
    mac.update(signed_part.as_bytes());
    mac
}

/// Make a token: `header.payload.signature`, each part base64url.
pub(super) fn sign(claims: &Claims, secret: &[u8]) -> String {
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap_or_default());
    let signed_part = format!("{JWT_HEADER}.{payload}");
    let signature = URL_SAFE_NO_PAD.encode(mac(secret, &signed_part).finalize().into_bytes());
    format!("{signed_part}.{signature}")
}

/// Check a token's signature and read its claims.
///
/// Only HS256 is accepted, whatever the token's header claims: trusting the
/// header's `alg` is a classic JWT hole (e.g. `"alg": "none"`).
pub(super) fn verify(token: &str, secret: &[u8]) -> Option<Claims> {
    let (signed_part, signature) = token.rsplit_once('.')?;
    let (header, payload) = signed_part.split_once('.')?;
    let header: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
    if header.get("alg")?.as_str()? != "HS256" {
        return None;
    }
    let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
    // `verify_slice` compares in constant time, so timing reveals nothing.
    mac(secret, signed_part).verify_slice(&signature).ok()?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()
}

/// Whether a host name from an `Origin` header is this PC.
fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Whether a request comes from a program on this PC (see the module docs).
fn is_local(peer: IpAddr, headers: &HeaderMap) -> bool {
    // `to_canonical` turns `::ffff:127.0.0.1` (IPv4 over IPv6) into 127.0.0.1.
    if !peer.to_canonical().is_loopback() {
        return false;
    }
    match headers.get(header::ORIGIN) {
        None => true,
        Some(origin) => origin
            .to_str()
            .ok()
            .and_then(|o| url::Url::parse(o).ok())
            .and_then(|u| u.host_str().map(is_loopback_host))
            .unwrap_or(false),
    }
}

/// Whether this request may skip the token check.
pub(super) fn exempt(st: &ApiState, peer: IpAddr, headers: &HeaderMap) -> bool {
    st.auth().strategy == AuthStrategy::Disabled || is_local(peer, headers)
}

/// Whether `token` is valid and its client still approved.
pub(super) fn token_ok(st: &ApiState, token: &str) -> bool {
    let auth = st.auth();
    verify(token, &auth.secret).is_some_and(|claims| auth.authorized.contains(&claims.id))
}

/// The token from an `Authorization: Bearer <token>` header.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

/// Middleware for `/api/v1/...`: let the request through, or reply 401.
pub(super) async fn require_token(
    State(st): State<Arc<ApiState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();
    if exempt(&st, peer.ip(), headers) || bearer(headers).is_some_and(|t| token_ok(&st, t)) {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, "Unauthorized").into_response()
    }
}

/// `POST /auth/{id}`: approve the client if needed, then issue a token.
async fn request_token(
    State(st): State<Arc<ApiState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let known = |st: &ApiState| st.auth().authorized.contains(&id);
    if !known(&st) && !exempt(&st, peer.ip(), &headers) {
        // One dialog at a time; the client may have been approved while we
        // waited for the previous one.
        let _dialog = st.dialog.lock().await;
        if !known(&st) {
            let backend = st.backend.clone();
            let (client, origin) = (id.clone(), peer.ip());
            // The dialog blocks, so run it off the async thread.
            let allowed =
                tokio::task::spawn_blocking(move || backend.confirm_client(&client, origin))
                    .await
                    .unwrap_or(false);
            if !allowed {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
    }

    if !known(&st) {
        st.auth_mut().authorized.insert(id.clone());
        st.backend.client_authorized(&id);
    }
    let iat = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let token = sign(&Claims { id, iat }, &st.auth().secret);
    Json(json!({ "accessToken": token })).into_response()
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{Call, LOCAL, REMOTE, config, send, state};
    use super::*;
    use crate::config::ApiServerConfig;
    use serde_json::Value;

    const SECRET: &[u8] = b"test-secret";

    fn claims(id: &str) -> Claims {
        Claims {
            id: id.into(),
            iat: 1_700_000_000,
        }
    }

    #[test]
    fn tokens_round_trip_and_reject_tampering() {
        let token = sign(&claims("deck"), SECRET);
        assert!(token.starts_with(JWT_HEADER));
        assert_eq!(verify(&token, SECRET), Some(claims("deck")));

        assert_eq!(verify(&token, b"other-secret"), None);
        // Swap in another payload, keep the signature.
        let (head, rest) = token.split_once('.').expect("three parts");
        let (_, signature) = rest.split_once('.').expect("three parts");
        let forged_payload = URL_SAFE_NO_PAD.encode(br#"{"id":"admin","iat":0}"#);
        assert_eq!(
            verify(&format!("{head}.{forged_payload}.{signature}"), SECRET),
            None
        );
        assert_eq!(verify("not.a.token", SECRET), None);
        assert_eq!(verify("", SECRET), None);
    }

    #[test]
    fn alg_none_is_rejected() {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(br#"{"id":"deck","iat":0}"#);
        assert_eq!(verify(&format!("{header}.{payload}."), SECRET), None);
    }

    #[test]
    fn local_means_loopback_and_no_foreign_origin() {
        let none = HeaderMap::new();
        let with_origin = |origin: &'static str| {
            let mut h = HeaderMap::new();
            h.insert(header::ORIGIN, origin.parse().expect("header"));
            h
        };
        assert!(is_local(LOCAL.ip(), &none));
        assert!(is_local("::1".parse().expect("ip"), &none));
        assert!(is_local("::ffff:127.0.0.1".parse().expect("ip"), &none));
        assert!(is_local(LOCAL.ip(), &with_origin("http://localhost:5173")));
        assert!(is_local(LOCAL.ip(), &with_origin("http://127.0.0.1")));
        assert!(is_local(LOCAL.ip(), &with_origin("http://[::1]:8080")));

        assert!(!is_local(REMOTE.ip(), &none));
        assert!(!is_local(LOCAL.ip(), &with_origin("https://evil.example")));
        assert!(!is_local(LOCAL.ip(), &with_origin("null")));
    }

    async fn status(st: &Arc<ApiState>, peer: SocketAddr, headers: &[(&str, &str)]) -> StatusCode {
        let call = Call {
            peer,
            headers,
            ..Call::local("POST", "/api/v1/next")
        };
        send(st, call).await.0
    }

    async fn request_token_for(
        st: &Arc<ApiState>,
        id: &str,
        peer: SocketAddr,
    ) -> (StatusCode, Value) {
        let uri = format!("/auth/{id}");
        send(
            st,
            Call {
                peer,
                ..Call::local("POST", &uri)
            },
        )
        .await
    }

    #[tokio::test]
    async fn local_programs_need_no_token() {
        let (st, backend) = state(&config());
        assert_eq!(status(&st, LOCAL, &[]).await, StatusCode::NO_CONTENT);
        assert_eq!(backend.commands().len(), 1);
    }

    #[tokio::test]
    async fn remote_clients_and_foreign_websites_need_a_token() {
        let (st, backend) = state(&config());
        assert_eq!(status(&st, REMOTE, &[]).await, StatusCode::UNAUTHORIZED);
        assert_eq!(
            status(&st, LOCAL, &[("Origin", "https://evil.example")]).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(&st, REMOTE, &[("Authorization", "Bearer junk")]).await,
            StatusCode::UNAUTHORIZED
        );
        assert!(backend.commands().is_empty());
    }

    #[tokio::test]
    async fn approved_remote_client_gets_a_working_token() {
        let (st, backend) = state(&config());
        *backend.allow.lock().expect("lock") = true;

        let (code, body) = request_token_for(&st, "deck", REMOTE).await;

        assert_eq!(code, StatusCode::OK);
        assert_eq!(
            *backend.dialogs.lock().expect("lock"),
            [("deck".to_owned(), REMOTE.ip())]
        );
        assert_eq!(*backend.saved_clients.lock().expect("lock"), ["deck"]);
        let token = body["accessToken"].as_str().expect("token");
        let bearer = format!("Bearer {token}");
        assert_eq!(
            status(&st, REMOTE, &[("Authorization", &bearer)]).await,
            StatusCode::NO_CONTENT
        );

        // A known client is not asked again.
        assert_eq!(
            request_token_for(&st, "deck", REMOTE).await.0,
            StatusCode::OK
        );
        assert_eq!(backend.dialogs.lock().expect("lock").len(), 1);

        // Removing it from the approved list revokes the token.
        st.auth_mut().authorized.remove("deck");
        assert_eq!(
            status(&st, REMOTE, &[("Authorization", &bearer)]).await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn denied_client_gets_403() {
        let (st, backend) = state(&config()); // allow = false
        assert_eq!(
            request_token_for(&st, "stranger", REMOTE).await.0,
            StatusCode::FORBIDDEN
        );
        assert!(backend.saved_clients.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn local_token_requests_skip_the_dialog() {
        let (st, backend) = state(&config());
        assert_eq!(
            request_token_for(&st, "script", LOCAL).await.0,
            StatusCode::OK
        );
        assert!(backend.dialogs.lock().expect("lock").is_empty());
        assert_eq!(*backend.saved_clients.lock().expect("lock"), ["script"]);
    }

    #[tokio::test]
    async fn auth_strategy_none_lets_everyone_in() {
        let cfg = ApiServerConfig {
            auth_strategy: AuthStrategy::Disabled,
            ..config()
        };
        let (st, _) = state(&cfg);
        assert_eq!(status(&st, REMOTE, &[]).await, StatusCode::NO_CONTENT);
        assert_eq!(
            request_token_for(&st, "any", REMOTE).await.0,
            StatusCode::OK
        );
    }
}
