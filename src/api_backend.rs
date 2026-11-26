//! How the API server reaches the app: the [`PlayerBackend`] that main.rs
//! hands to `api_server::start`.
//!
//! Every call becomes a [`UserEvent`] on the window's event loop, because
//! only the main thread may touch the web view. The one exception is the
//! approval dialog, which the API server runs on a worker thread of its own.

use crate::UserEvent;
use perry::api_server::{PageRequest, PlayerBackend};
use perry::player::PlayerCommand;
use serde_json::Value;
use std::net::IpAddr;
use tao::event_loop::EventLoopProxy;
use tokio::sync::oneshot;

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
        confirm_dialog(id, origin)
    }

    fn client_authorized(&self, id: &str) {
        self.post(UserEvent::ApiClientAuthorized(id.to_owned()));
    }
}

/// Ask the user to allow an API client. Port of the original's
/// `dialog.showMessageBox` in routes/auth.ts; "No" is the safe answer if the
/// dialog is closed.
#[cfg(windows)]
fn confirm_dialog(id: &str, origin: IpAddr) -> bool {
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
    let answer = MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title("perry: allow remote control?")
        .set_description(format!(
            "A program at {origin} wants to control perry through its API.\n\n\
             Client name: {id}\n\n\
             Allow it? It can then play, pause, skip, change the queue and read what is \
             playing until you remove \"{id}\" from authorizedClients in config.json."
        ))
        .set_buttons(MessageButtons::YesNo)
        .show();
    answer == MessageDialogResult::Yes
}

/// No dialog on this platform yet (see Cargo.toml): deny, and say how to
/// approve the client by hand.
#[cfg(not(windows))]
fn confirm_dialog(id: &str, origin: IpAddr) -> bool {
    eprintln!(
        "[api-server] denied client {id:?} from {origin}. To allow it, add it to \
         plugins.api-server.authorizedClients in config.json and restart."
    );
    false
}
