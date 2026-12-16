//! Scrobbling: tell Last.fm and/or ListenBrainz what you listen to.
//!
//! ORIGIN: `src/plugins/scrobbler/` (`main.ts`, `services/lastfm.ts`,
//! `services/listenbrainz.ts`). Same rules as the original:
//!
//! * On every song change and play/pause, the song is sent as "now playing",
//!   and a scrobble is scheduled for when half of it has played, or 4
//!   minutes, whichever comes first ([`scrobble_delay`]). Pausing cancels the
//!   timer; resuming schedules it again for the time still left.
//! * Last.fm needs a one-time approval: the app gets a token, you approve it
//!   on last.fm, and the app trades it for a session key, kept in config.json.
//!
//! DIFFERENCES:
//! * Credentials: the Last.fm API key and secret come from `.env`
//!   ([`Credentials::from_env`]), not from the code. Register your own at
//!   <https://www.last.fm/api/account/create>.
//! * The approval page opens in your normal browser, and the app waits
//!   (checking every few seconds, up to 5 minutes) until you approve. The
//!   original opened its own window and watched its navigation.
//! * The scrobble timestamp is when the song *started*, as Last.fm and
//!   ListenBrainz specify. The original subtracted seconds from milliseconds,
//!   which gave "now".
//! * ListenBrainz identifies the client as TuneForge, not as the original app.

use crate::config::ScrobblerConfig;
use crate::song_info::{MediaType, SongInfo};
use md5::{Digest, Md5};
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Last.fm's approval page.
const LASTFM_AUTH_PAGE: &str = "https://www.last.fm/api/auth/";
/// How often to check whether you approved the app.
const AUTH_POLL: Duration = Duration::from_secs(4);
/// How long to wait for the approval before giving up (until next start).
const AUTH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Last.fm error: the token is not approved yet.
const LASTFM_TOKEN_NOT_AUTHORIZED: i64 = 14;
/// Last.fm error: the session key is no longer valid.
const LASTFM_INVALID_SESSION: i64 = 9;
/// Scrobble after at most this much listening (`4 * 60` in the original).
const MAX_SCROBBLE_AFTER: f64 = 240.0;
/// A song of unknown length (a radio station's) is scrobbled after this much
/// listening: Last.fm's shortest scrobbleable track.
const UNKNOWN_LENGTH_SCROBBLE_AFTER: f64 = 30.0;

// -----------------------------------------------------------------------------
// Credentials (.env)
// -----------------------------------------------------------------------------

/// Load `.env` files, without overriding variables that are already set.
///
/// Looked for, in order: next to the program, in the config folder
/// (`%APPDATA%\tuneforge\.env`), and in the current folder (for `cargo run`).
/// Values from the first file win.
pub fn load_env_files() {
    let candidates = [
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join(".env"))),
        crate::config::Config::path()
            .parent()
            .map(|dir| dir.join(".env")),
        Some(PathBuf::from(".env")),
    ];
    for path in candidates.into_iter().flatten() {
        if path.is_file()
            && let Err(e) = dotenvy::from_path(&path)
        {
            eprintln!("[scrobbler] cannot read {}: {e}", path.display());
        }
    }
}

/// Read a non-empty environment variable as a secret.
fn secret_var(name: &str) -> Option<SecretString> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .map(SecretString::from)
}

/// Your Last.fm API account. `Debug` never prints the secret.
#[derive(Debug, Clone)]
pub struct Credentials {
    api_key: String,
    secret: SecretString,
}

impl Credentials {
    /// Build from an API key and secret.
    pub fn new(api_key: impl Into<String>, secret: SecretString) -> Self {
        Self {
            api_key: api_key.into(),
            secret,
        }
    }

    /// `LASTFM_API_KEY` and `LASTFM_SECRET` from the environment (`.env`).
    /// `None` if either is missing.
    pub fn from_env() -> Option<Self> {
        let api_key = std::env::var("LASTFM_API_KEY").ok()?.trim().to_owned();
        if api_key.is_empty() {
            return None;
        }
        Some(Self::new(api_key, secret_var("LASTFM_SECRET")?))
    }
}

/// `LISTENBRAINZ_TOKEN` from the environment (`.env`), if set.
pub fn listenbrainz_token_from_env() -> Option<SecretString> {
    secret_var("LISTENBRAINZ_TOKEN")
}

// -----------------------------------------------------------------------------
// Pure rules
// -----------------------------------------------------------------------------

/// How long until `song` should be scrobbled, or `None` if it should not
/// be (paused, filtered out, or already past the point).
///
/// The point is half the song or 4 minutes, whichever comes first; a song
/// of unknown length (`song_duration` 0, as on the radio tabs) is
/// scrobbled after 30 seconds.
///
/// # Examples
///
/// ```
/// use tuneforge::config::ScrobblerConfig;
/// use tuneforge::song_info::SongInfo;
/// use std::time::Duration;
/// let song = SongInfo { song_duration: 200.0, elapsed_seconds: 30.0, is_paused: Some(false), ..Default::default() };
/// // Half of 200 s is 100 s; 30 s are done.
/// assert_eq!(tuneforge::scrobbler::scrobble_delay(&song, &ScrobblerConfig::default()), Some(Duration::from_secs(70)));
/// ```
pub fn scrobble_delay(song: &SongInfo, cfg: &ScrobblerConfig) -> Option<Duration> {
    if song.is_paused == Some(true) || !wanted(song, cfg) {
        return None;
    }
    let scrobble_at = if song.song_duration > 0.0 {
        (song.song_duration / 2.0).ceil().min(MAX_SCROBBLE_AFTER)
    } else {
        UNKNOWN_LENGTH_SCROBBLE_AFTER
    };
    let elapsed = song.elapsed_seconds.max(0.0);
    (scrobble_at > elapsed).then(|| Duration::from_secs_f64(scrobble_at - elapsed))
}

/// `scrobbleOtherMedia`: songs and official music videos are always
/// scrobbled; podcasts and other videos only when it is on.
fn wanted(song: &SongInfo, cfg: &ScrobblerConfig) -> bool {
    cfg.scrobble_other_media
        || matches!(
            song.media_type,
            MediaType::Audio | MediaType::OriginalMusicVideo
        )
}

/// The title and artist to report (`alternativeTitles`, `alternativeArtist`).
fn track_names<'a>(song: &'a SongInfo, cfg: &ScrobblerConfig) -> (&'a str, &'a str) {
    let title = song
        .alternative_title
        .as_deref()
        .filter(|_| cfg.alternative_titles)
        .unwrap_or(&song.title);
    let artist = song
        .tags
        .first()
        .map(String::as_str)
        .filter(|_| cfg.alternative_artist)
        .unwrap_or(&song.artist);
    (title, artist)
}

/// Last.fm's request signature: every parameter except `format`, sorted by
/// name, as `name` + `value`, then the secret, MD5 in hex
/// (<https://www.last.fm/api/authspec>).
pub fn api_signature(params: &[(&str, String)], secret: &str) -> String {
    let mut sorted: Vec<&(&str, String)> = params.iter().filter(|(k, _)| *k != "format").collect();
    sorted.sort_unstable_by_key(|(k, _)| *k);
    let mut hasher = Md5::new();
    for (key, value) in sorted {
        hasher.update(key.as_bytes());
        hasher.update(value.as_bytes());
    }
    hasher.update(secret.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The ListenBrainz `submit-listens` body (`listen_type` "playing_now" or
/// "single"; `listened_at` only for "single").
fn listenbrainz_body(
    listen_type: &str,
    song: &SongInfo,
    cfg: &ScrobblerConfig,
    listened_at: Option<u64>,
) -> Value {
    let (title, artist) = track_names(song, cfg);
    let client = concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"));
    let mut listen = json!({
        "track_metadata": {
            "artist_name": artist,
            "track_name": title,
            "release_name": song.album,
            "additional_info": {
                "media_player": "TuneForge",
                "submission_client": client,
                "origin_url": song.url,
                "duration": song.song_duration.round() as u64,
            },
        },
    });
    if let Some(at) = listened_at {
        listen["listened_at"] = json!(at);
    }
    json!({ "listen_type": listen_type, "payload": [listen] })
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// -----------------------------------------------------------------------------
// HTTP
// -----------------------------------------------------------------------------

/// Why a call failed.
#[derive(Debug, thiserror::Error)]
pub enum ScrobbleError {
    /// The request failed (network, HTTP error).
    #[error("request failed: {0}")]
    Request(String),
    /// Last.fm answered with an error code.
    #[error("Last.fm error {code}: {message}")]
    LastFm {
        /// Last.fm's error number (e.g. 9 = invalid session).
        code: i64,
        /// Its description.
        message: String,
    },
    /// You did not approve the app within the time limit.
    #[error("Last.fm access was not approved in time")]
    NotApproved,
}

/// The HTTP calls the scrobblers make. [`HttpClient`] in the app, a fake in
/// the tests.
pub trait Http: Send + Sync {
    /// GET with query parameters; the JSON reply, even for HTTP errors
    /// (Last.fm describes errors in the body).
    ///
    /// # Errors
    ///
    /// Returns [`ScrobbleError::Request`] on network failure or non-JSON.
    fn get_json(&self, url: &str, query: &[(&str, String)]) -> Result<Value, ScrobbleError>;
    /// POST a form; the JSON reply, as for `get_json`.
    ///
    /// # Errors
    ///
    /// As for `get_json`.
    fn post_form(&self, url: &str, form: &[(&str, String)]) -> Result<Value, ScrobbleError>;
    /// POST JSON with `Authorization: Token <token>` (ListenBrainz).
    ///
    /// # Errors
    ///
    /// Returns [`ScrobbleError::Request`] on failure or an HTTP error.
    fn post_json(&self, url: &str, token: &SecretString, body: &Value)
    -> Result<(), ScrobbleError>;
}

/// Real HTTP, with the app's shared client.
#[derive(Debug, Clone, Copy, Default)]
pub struct HttpClient;

fn request_error(e: impl std::fmt::Display) -> ScrobbleError {
    ScrobbleError::Request(e.to_string())
}

impl Http for HttpClient {
    fn get_json(&self, url: &str, query: &[(&str, String)]) -> Result<Value, ScrobbleError> {
        crate::http::AGENT
            .get(url)
            .query_pairs(query.iter().map(|(k, v)| (*k, v.as_str())))
            .config()
            .http_status_as_error(false)
            .build()
            .call()
            .map_err(request_error)?
            .body_mut()
            .read_json()
            .map_err(request_error)
    }

    fn post_form(&self, url: &str, form: &[(&str, String)]) -> Result<Value, ScrobbleError> {
        crate::http::AGENT
            .post(url)
            .config()
            .http_status_as_error(false)
            .build()
            .send_form(form.iter().map(|(k, v)| (*k, v.as_str())))
            .map_err(request_error)?
            .body_mut()
            .read_json()
            .map_err(request_error)
    }

    fn post_json(
        &self,
        url: &str,
        token: &SecretString,
        body: &Value,
    ) -> Result<(), ScrobbleError> {
        crate::http::AGENT
            .post(url)
            .header("Authorization", format!("Token {}", token.expose_secret()))
            .send_json(body)
            .map(drop)
            .map_err(request_error)
    }
}

// -----------------------------------------------------------------------------
// Last.fm
// -----------------------------------------------------------------------------

/// A Last.fm client for one API account and (once approved) one session.
pub struct LastFm<H: Http> {
    http: H,
    credentials: Credentials,
    api_root: String,
    session: RwLock<Option<SecretString>>,
}

impl<H: Http> std::fmt::Debug for LastFm<H> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LastFm")
            .field("api_root", &self.api_root)
            .finish_non_exhaustive()
    }
}

impl<H: Http> LastFm<H> {
    /// A client; `session` is the saved session key, if any.
    pub fn new(
        http: H,
        credentials: Credentials,
        api_root: &str,
        session: Option<SecretString>,
    ) -> Self {
        Self {
            http,
            credentials,
            api_root: api_root.to_owned(),
            session: RwLock::new(session),
        }
    }

    /// Whether a session key is known.
    pub fn has_session(&self) -> bool {
        self.session
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    fn set_session(&self, session: Option<SecretString>) {
        *self.session.write().unwrap_or_else(PoisonError::into_inner) = session;
    }

    /// Add `api_key`, `format` and the signature to `params`.
    fn signed<'a>(&self, mut params: Vec<(&'a str, String)>) -> Vec<(&'a str, String)> {
        params.push(("api_key", self.credentials.api_key.clone()));
        let signature = api_signature(&params, self.credentials.secret.expose_secret());
        params.push(("api_sig", signature));
        params.push(("format", "json".to_owned()));
        params
    }

    /// Turn an `{"error": n, "message": ...}` reply into an error.
    fn check(reply: Value) -> Result<Value, ScrobbleError> {
        match reply.get("error").and_then(Value::as_i64) {
            Some(code) => Err(ScrobbleError::LastFm {
                code,
                message: reply["message"].as_str().unwrap_or_default().to_owned(),
            }),
            None => Ok(reply),
        }
    }

    /// `auth.getToken`: a token to approve.
    fn get_token(&self) -> Result<String, ScrobbleError> {
        let reply = self.http.get_json(
            &self.api_root,
            &self.signed(vec![("method", "auth.getToken".into())]),
        )?;
        Self::check(reply)?["token"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| request_error("no token in the reply"))
    }

    /// `auth.getSession`: the session key, once `token` is approved.
    fn get_session(&self, token: &str) -> Result<SecretString, ScrobbleError> {
        let params = self.signed(vec![
            ("method", "auth.getSession".into()),
            ("token", token.into()),
        ]);
        let reply = Self::check(self.http.get_json(&self.api_root, &params)?)?;
        reply
            .pointer("/session/key")
            .and_then(Value::as_str)
            .map(|key| SecretString::from(key.to_owned()))
            .ok_or_else(|| request_error("no session key in the reply"))
    }

    /// The page where you approve `token`.
    fn approval_url(&self, token: &str) -> String {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("api_key", &self.credentials.api_key)
            .append_pair("token", token)
            .finish();
        format!("{LASTFM_AUTH_PAGE}?{query}")
    }

    /// Get approval: open the approval page with `open_page`, then check
    /// every `poll` until it is approved or `timeout` passes. Stores and
    /// returns the session key.
    ///
    /// # Errors
    ///
    /// Returns [`ScrobbleError::NotApproved`] on timeout, or the Last.fm or
    /// network error.
    pub fn authorize(
        &self,
        open_page: impl FnOnce(&str),
        poll: Duration,
        timeout: Duration,
    ) -> Result<SecretString, ScrobbleError> {
        let token = self.get_token()?;
        open_page(&self.approval_url(&token));
        let give_up = Instant::now() + timeout;
        loop {
            std::thread::sleep(poll);
            match self.get_session(&token) {
                Ok(session) => {
                    self.set_session(Some(session.clone()));
                    return Ok(session);
                }
                Err(ScrobbleError::LastFm { code, .. }) if code == LASTFM_TOKEN_NOT_AUTHORIZED => {
                    if Instant::now() >= give_up {
                        return Err(ScrobbleError::NotApproved);
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// POST `track.updateNowPlaying` or `track.scrobble` for `song`.
    fn send_track(
        &self,
        method: &str,
        song: &SongInfo,
        cfg: &ScrobblerConfig,
        started_at: Option<u64>,
    ) -> Result<(), ScrobbleError> {
        let Some(session) = self
            .session
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|s| s.expose_secret().to_owned())
        else {
            return Ok(()); // not approved (yet): nothing to do
        };
        let (title, artist) = track_names(song, cfg);
        let mut params = vec![
            ("method", method.to_owned()),
            ("track", title.to_owned()),
            ("artist", artist.to_owned()),
            ("duration", (song.song_duration.round() as u64).to_string()),
            ("sk", session),
        ];
        if let Some(album) = song.album.as_deref().filter(|a| !a.is_empty()) {
            params.push(("album", album.to_owned()));
        }
        if let Some(at) = started_at {
            params.push(("timestamp", at.to_string()));
        }
        let result = self
            .http
            .post_form(&self.api_root, &self.signed(params))
            .and_then(Self::check);
        if let Err(ScrobbleError::LastFm { code, .. }) = &result
            && *code == LASTFM_INVALID_SESSION
        {
            self.set_session(None);
        }
        result.map(drop)
    }

    /// Show `song` as "now playing" on your profile.
    ///
    /// # Errors
    ///
    /// The network or Last.fm error; error 9 also forgets the session.
    pub fn now_playing(&self, song: &SongInfo, cfg: &ScrobblerConfig) -> Result<(), ScrobbleError> {
        self.send_track("track.updateNowPlaying", song, cfg, None)
    }

    /// Add `song` to your listening history, as started at `started_at`
    /// (seconds since 1970).
    ///
    /// # Errors
    ///
    /// As for [`Self::now_playing`].
    pub fn scrobble(
        &self,
        song: &SongInfo,
        cfg: &ScrobblerConfig,
        started_at: u64,
    ) -> Result<(), ScrobbleError> {
        self.send_track("track.scrobble", song, cfg, Some(started_at))
    }
}

// -----------------------------------------------------------------------------
// The background thread
// -----------------------------------------------------------------------------

/// What the scrobbler thread needs to know at start.
pub struct Setup {
    /// The plugin settings.
    pub cfg: ScrobblerConfig,
    /// Last.fm credentials, when Last.fm is enabled and `.env` has them.
    pub lastfm: Option<Credentials>,
    /// The saved Last.fm session key.
    pub lastfm_session: Option<SecretString>,
    /// ListenBrainz user token, when ListenBrainz is enabled.
    pub listenbrainz_token: Option<SecretString>,
    /// Called with a new session key after approval, or `None` when Last.fm
    /// rejected the saved one; main.rs saves it in config.json.
    pub on_session: Box<dyn Fn(Option<String>) + Send + Sync>,
}

/// Handle to the scrobbler thread. Dropping it stops the thread.
#[derive(Debug)]
pub struct Scrobbler {
    tx: Sender<Box<SongInfo>>,
}

impl Scrobbler {
    /// Start the thread. If Last.fm has no session yet, the approval page
    /// opens in the browser.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if a thread cannot be started.
    pub fn start(setup: Setup) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let services = Arc::new(Services {
            lastfm: setup.lastfm.map(|c| {
                let root = &setup.cfg.scrobblers.lastfm.api_root;
                LastFm::new(HttpClient, c, root, setup.lastfm_session)
            }),
            listenbrainz: setup.listenbrainz_token,
            on_session: setup.on_session,
            authorizing: AtomicBool::new(false),
            cfg: setup.cfg,
        });
        if services.lastfm.as_ref().is_some_and(|l| !l.has_session()) {
            services.start_authorization()?;
        }
        std::thread::Builder::new()
            .name("scrobbler".into())
            .spawn(move || run(&rx, &services))?;
        Ok(Self { tx })
    }

    /// Report the song after a song change or play/pause (not for every
    /// progress tick: that is how the original decides).
    pub fn update(&self, song: &SongInfo) {
        let _ = self.tx.send(Box::new(song.clone()));
    }
}

struct Services {
    cfg: ScrobblerConfig,
    lastfm: Option<LastFm<HttpClient>>,
    listenbrainz: Option<SecretString>,
    on_session: Box<dyn Fn(Option<String>) + Send + Sync>,
    /// Set while an approval is in progress, so only one runs.
    authorizing: AtomicBool,
}

impl Services {
    /// Get Last.fm approval on a thread of its own (it waits for you).
    fn start_authorization(self: &Arc<Self>) -> std::io::Result<()> {
        if self.authorizing.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let services = Arc::clone(self);
        std::thread::Builder::new()
            .name("lastfm-auth".into())
            .spawn(move || {
                let Some(lastfm) = &services.lastfm else { return };
                eprintln!("[scrobbler] opening the Last.fm approval page in your browser");
                let opened = |url: &str| {
                    if let Err(e) = open::that_detached(url) {
                        eprintln!("[scrobbler] cannot open the browser ({e}); visit: {url}");
                    }
                };
                match lastfm.authorize(opened, AUTH_POLL, AUTH_TIMEOUT) {
                    Ok(session) => {
                        eprintln!("[scrobbler] Last.fm access approved");
                        (services.on_session)(Some(session.expose_secret().to_owned()));
                    }
                    Err(e) => eprintln!("[scrobbler] Last.fm: {e}; scrobbling to Last.fm is off until the next start"),
                }
                services.authorizing.store(false, Ordering::SeqCst);
            })
            .map(drop)
    }

    /// After a Last.fm call: a rejected session is forgotten and approval
    /// starts again.
    fn after_lastfm(self: &Arc<Self>, result: Result<(), ScrobbleError>) {
        match result {
            Ok(()) => {}
            Err(ScrobbleError::LastFm { code, .. }) if code == LASTFM_INVALID_SESSION => {
                eprintln!(
                    "[scrobbler] Last.fm rejected the saved session; asking for approval again"
                );
                (self.on_session)(None);
                if let Err(e) = self.start_authorization() {
                    eprintln!("[scrobbler] {e}");
                }
            }
            Err(e) => eprintln!("[scrobbler] Last.fm: {e}"),
        }
    }

    fn now_playing(self: &Arc<Self>, song: &SongInfo) {
        if let Some(lastfm) = &self.lastfm {
            self.after_lastfm(lastfm.now_playing(song, &self.cfg));
        }
        if let Some(token) = &self.listenbrainz {
            let body = listenbrainz_body("playing_now", song, &self.cfg, None);
            self.submit_listen(token, &body);
        }
    }

    fn scrobble(self: &Arc<Self>, song: &SongInfo, started_at: u64) {
        eprintln!("[scrobbler] scrobbling {} - {}", song.artist, song.title);
        if let Some(lastfm) = &self.lastfm {
            self.after_lastfm(lastfm.scrobble(song, &self.cfg, started_at));
        }
        if let Some(token) = &self.listenbrainz {
            let body = listenbrainz_body("single", song, &self.cfg, Some(started_at));
            self.submit_listen(token, &body);
        }
    }

    fn submit_listen(&self, token: &SecretString, body: &Value) {
        let url = format!(
            "{}submit-listens",
            self.cfg.scrobblers.listenbrainz.api_root
        );
        if let Err(e) = HttpClient.post_json(&url, token, body) {
            eprintln!("[scrobbler] ListenBrainz: {e}");
        }
    }
}

/// The thread: send "now playing" on each update, and scrobble when the
/// scheduled moment comes.
fn run(rx: &Receiver<Box<SongInfo>>, services: &Arc<Services>) {
    // (when to scrobble, the song, when it started)
    let mut pending: Option<(Instant, Box<SongInfo>, u64)> = None;
    loop {
        let received = match &pending {
            Some((at, _, _)) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(song) => {
                // Like the original: every update replaces the timer.
                pending = None;
                if song.is_paused == Some(true) || !wanted(&song, &services.cfg) {
                    continue;
                }
                let started_at = unix_now().saturating_sub(song.elapsed_seconds.max(0.0) as u64);
                if let Some(delay) = scrobble_delay(&song, &services.cfg) {
                    pending = Some((Instant::now() + delay, song.clone(), started_at));
                }
                services.now_playing(&song);
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some((_, song, started_at)) = pending.take() {
                    services.scrobble(&song, started_at);
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn song() -> SongInfo {
        SongInfo {
            title: "Get Lucky".into(),
            artist: "Daft Punk".into(),
            album: Some("RAM".into()),
            song_duration: 369.0,
            elapsed_seconds: 0.0,
            is_paused: Some(false),
            url: "https://music.youtube.com/watch?v=x".into(),
            ..SongInfo::default()
        }
    }

    fn secret(s: &str) -> SecretString {
        SecretString::from(s.to_owned())
    }

    #[test]
    fn scrobbles_at_half_or_four_minutes() {
        let cfg = ScrobblerConfig::default();
        let mut s = song();
        // 369 s: half (185 s, rounded up) comes before 4 minutes.
        assert_eq!(scrobble_delay(&s, &cfg), Some(Duration::from_secs(185)));
        // A 10-minute song: 4 minutes come first.
        s.song_duration = 600.0;
        assert_eq!(scrobble_delay(&s, &cfg), Some(Duration::from_secs(240)));
        s.song_duration = 181.0; // half, rounded up: 91 s
        s.elapsed_seconds = 11.0;
        assert_eq!(scrobble_delay(&s, &cfg), Some(Duration::from_secs(80)));
        s.elapsed_seconds = 95.0;
        assert_eq!(scrobble_delay(&s, &cfg), None);
        s.elapsed_seconds = 0.0;
        s.is_paused = Some(true);
        assert_eq!(scrobble_delay(&s, &cfg), None);
    }

    #[test]
    fn songs_of_unknown_length_scrobble_after_30_seconds() {
        let cfg = ScrobblerConfig::default();
        let mut s = song();
        s.song_duration = 0.0;
        s.elapsed_seconds = 0.0;
        assert_eq!(scrobble_delay(&s, &cfg), Some(Duration::from_secs(30)));
        s.elapsed_seconds = 31.0;
        assert_eq!(scrobble_delay(&s, &cfg), None);
    }

    #[test]
    fn other_media_follow_the_setting() {
        let mut s = song();
        s.media_type = MediaType::PodcastEpisode;
        assert!(scrobble_delay(&s, &ScrobblerConfig::default()).is_some());
        let songs_only = ScrobblerConfig {
            scrobble_other_media: false,
            ..ScrobblerConfig::default()
        };
        assert!(scrobble_delay(&s, &songs_only).is_none());
        s.media_type = MediaType::OriginalMusicVideo;
        assert!(scrobble_delay(&s, &songs_only).is_some());
    }

    #[test]
    fn alternative_names_follow_the_settings() {
        let mut s = song();
        s.alternative_title = Some("ゲット・ラッキー".into());
        s.tags = vec!["Daft Punk & Pharrell".into()];
        assert_eq!(
            track_names(&s, &ScrobblerConfig::default()),
            ("ゲット・ラッキー", "Daft Punk & Pharrell")
        );
        let plain = ScrobblerConfig {
            alternative_titles: false,
            alternative_artist: false,
            ..ScrobblerConfig::default()
        };
        assert_eq!(track_names(&s, &plain), ("Get Lucky", "Daft Punk"));
    }

    #[test]
    fn signature_follows_the_last_fm_spec() {
        let params = vec![
            ("method", "auth.getSession".to_owned()),
            ("token", "T".to_owned()),
            ("api_key", "K".to_owned()),
            ("format", "json".to_owned()),
        ];
        // Sorted, without `format`, then the secret.
        let expected: String = Md5::digest(b"api_keyKmethodauth.getSessiontokenTS")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(api_signature(&params, "S"), expected);
        assert_eq!(expected.len(), 32);
    }

    #[test]
    fn listenbrainz_body_shape() {
        let body = listenbrainz_body("single", &song(), &ScrobblerConfig::default(), Some(100));
        assert_eq!(body["listen_type"], "single");
        let listen = &body["payload"][0];
        assert_eq!(listen["listened_at"], 100);
        assert_eq!(listen["track_metadata"]["track_name"], "Get Lucky");
        assert_eq!(listen["track_metadata"]["release_name"], "RAM");
        assert_eq!(listen["track_metadata"]["additional_info"]["duration"], 369);
        assert_eq!(
            listen["track_metadata"]["additional_info"]["media_player"],
            "TuneForge"
        );
        let now = listenbrainz_body("playing_now", &song(), &ScrobblerConfig::default(), None);
        assert!(now["payload"][0].get("listened_at").is_none());
    }

    #[test]
    fn credentials_never_print_the_secret() {
        let creds = Credentials::new("key", secret("very-secret-value"));
        assert!(!format!("{creds:?}").contains("very-secret-value"));
    }

    /// A fake Last.fm: GET replies come from a queue; POSTs are recorded.
    #[derive(Default)]
    struct FakeLastFm {
        gets: Mutex<Vec<Value>>,
        get_params: Mutex<Vec<Vec<(String, String)>>>,
        post_reply: Mutex<Option<Value>>,
        posts: Mutex<Vec<Vec<(String, String)>>>,
    }

    fn owned(params: &[(&str, String)]) -> Vec<(String, String)> {
        params
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect()
    }

    impl Http for &FakeLastFm {
        fn get_json(&self, _url: &str, query: &[(&str, String)]) -> Result<Value, ScrobbleError> {
            self.get_params.lock().expect("lock").push(owned(query));
            let mut gets = self.gets.lock().expect("lock");
            Ok(if gets.is_empty() {
                json!({})
            } else {
                gets.remove(0)
            })
        }
        fn post_form(&self, _url: &str, form: &[(&str, String)]) -> Result<Value, ScrobbleError> {
            self.posts.lock().expect("lock").push(owned(form));
            Ok(self
                .post_reply
                .lock()
                .expect("lock")
                .clone()
                .unwrap_or(json!({})))
        }
        fn post_json(&self, _: &str, _: &SecretString, _: &Value) -> Result<(), ScrobbleError> {
            Ok(())
        }
    }

    fn param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
        params
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn authorization_waits_for_approval() {
        let fake = FakeLastFm::default();
        *fake.gets.lock().expect("lock") = vec![
            json!({ "token": "tok" }),
            json!({ "error": 14, "message": "This token has not been authorized" }),
            json!({ "session": { "name": "me", "key": "sess" } }),
        ];
        let lastfm = LastFm::new(
            &fake,
            Credentials::new("key", secret("s")),
            "https://api/",
            None,
        );
        let mut opened = String::new();

        let session = lastfm
            .authorize(
                |url| opened = url.to_owned(),
                Duration::ZERO,
                Duration::from_secs(60),
            )
            .expect("approved");

        assert_eq!(session.expose_secret(), "sess");
        assert!(lastfm.has_session());
        assert_eq!(
            opened,
            "https://www.last.fm/api/auth/?api_key=key&token=tok"
        );
        let gets = fake.get_params.lock().expect("lock");
        assert_eq!(param(&gets[0], "method"), Some("auth.getToken"));
        assert_eq!(param(&gets[2], "token"), Some("tok"));
        assert!(param(&gets[2], "api_sig").is_some_and(|s| s.len() == 32));
    }

    #[test]
    fn authorization_gives_up_after_the_timeout() {
        let fake = FakeLastFm::default();
        *fake.gets.lock().expect("lock") = vec![
            json!({ "token": "tok" }),
            json!({ "error": 14, "message": "" }),
        ];
        let lastfm = LastFm::new(
            &fake,
            Credentials::new("key", secret("s")),
            "https://api/",
            None,
        );
        let result = lastfm.authorize(|_| {}, Duration::ZERO, Duration::ZERO);
        assert!(matches!(result, Err(ScrobbleError::NotApproved)));
    }

    #[test]
    fn scrobble_posts_signed_track_data() {
        let fake = FakeLastFm::default();
        let lastfm = LastFm::new(
            &fake,
            Credentials::new("key", secret("s")),
            "https://api/",
            Some(secret("sess")),
        );

        lastfm
            .scrobble(&song(), &ScrobblerConfig::default(), 1_700_000_000)
            .expect("ok");

        let posts = fake.posts.lock().expect("lock");
        let p = &posts[0];
        assert_eq!(param(p, "method"), Some("track.scrobble"));
        assert_eq!(param(p, "track"), Some("Get Lucky"));
        assert_eq!(param(p, "artist"), Some("Daft Punk"));
        assert_eq!(param(p, "album"), Some("RAM"));
        assert_eq!(param(p, "duration"), Some("369"));
        assert_eq!(param(p, "timestamp"), Some("1700000000"));
        assert_eq!(param(p, "sk"), Some("sess"));
        assert_eq!(param(p, "format"), Some("json"));
        // The signature covers everything but `format` and itself.
        let signed: Vec<(&str, String)> = p
            .iter()
            .filter(|(k, _)| k != "api_sig")
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        assert_eq!(
            param(p, "api_sig"),
            Some(api_signature(&signed, "s").as_str())
        );
    }

    #[test]
    fn no_session_means_no_requests_and_invalid_sessions_are_forgotten() {
        let fake = FakeLastFm::default();
        let lastfm = LastFm::new(
            &fake,
            Credentials::new("key", secret("s")),
            "https://api/",
            None,
        );
        lastfm
            .now_playing(&song(), &ScrobblerConfig::default())
            .expect("ok");
        assert!(fake.posts.lock().expect("lock").is_empty());

        let fake = FakeLastFm::default();
        *fake.post_reply.lock().expect("lock") =
            Some(json!({ "error": 9, "message": "Invalid session key" }));
        let lastfm = LastFm::new(
            &fake,
            Credentials::new("key", secret("s")),
            "https://api/",
            Some(secret("old")),
        );
        let err = lastfm
            .now_playing(&song(), &ScrobblerConfig::default())
            .expect_err("rejected");
        assert!(matches!(err, ScrobbleError::LastFm { code: 9, .. }));
        assert!(!lastfm.has_session());
    }
}
