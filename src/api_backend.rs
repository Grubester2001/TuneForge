//! How the API server reaches the app: the [`PlayerBackend`] that main.rs
//! hands to `api_server::start`.
//!
//! Every call becomes a [`UserEvent`] on the window's event loop, because
//! only the main thread may touch the web view. The one exception is the
//! approval dialog (src/dialogs.rs), which the API server runs on a worker
//! thread of its own.

use crate::UserEvent;
use serde_json::Value;
use std::net::IpAddr;
use tao::event_loop::EventLoopProxy;
use tokio::sync::oneshot;
use tuneforge::api_server::{PageRequest, PlayerBackend};
use tuneforge::player::PlayerCommand;

/// Forwards API calls to the event loop.
pub struct EventLoopBackend {
    proxy: EventLoopProxy<UserEvent>,
}

impl EventLoopBackend {
    /// Wrap a proxy of the app's event loop.
    pub fn new(proxy: EventLoopProxy<UserEvent>) -> Self {
        Self { proxy }
    }

    fn post(&self, event: UserEvent) {
        // Fails only while the app is quitting; nothing left to do then.
        let _ = self.proxy.send_event(event);
    }
}

impl PlayerBackend for EventLoopBackend {
    fn command(&self, cmd: PlayerCommand) {
        self.post(UserEvent::Player(cmd));
    }

    fn page_request(&self, request: PageRequest) -> oneshot::Receiver<Value> {
        let (reply, answer) = oneshot::channel();
        self.post(UserEvent::PageRequest { request, reply });
        answer
    }

    fn confirm_client(&self, id: &str, origin: IpAddr) -> bool {
        crate::dialogs::confirm_client(id, origin)
    }

    fn client_authorized(&self, id: &str) {
        self.post(UserEvent::ApiClientAuthorized(id.to_owned()));
    }
}
