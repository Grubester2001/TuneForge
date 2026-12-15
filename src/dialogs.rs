//! Native dialogs (replace Electron's `dialog.showMessageBox`).
//!
//! Windows uses `rfd` task dialogs, which allow buttons with their own
//! labels (see the manifest in build.rs). Linux uses GTK message dialogs
//! (GTK is already loaded for the window). Every function **blocks** until
//! the user answers; closing a dialog gives the safe answer.

use crate::webview::PageFailure;
use std::net::IpAddr;
use tuneforge::updates::Release;

/// The answer to "a new version is available".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateChoice {
    /// Close the dialog ("OK").
    Later,
    /// Open the release page.
    Download,
    /// Download and run the installer (installed copies only).
    Install,
    /// Stop checking (`options.autoUpdates = false`).
    Disable,
}

/// The answer to "the page crashed / stopped responding".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureChoice {
    /// Do nothing and hope it recovers ("Wait").
    Wait,
    /// Load the page again.
    Reload,
    /// Restart the app.
    Relaunch,
    /// Quit the app.
    Quit,
}

/// How serious a dialog is (its icon).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Info,
    Warning,
    Error,
}

#[cfg(windows)]
mod native {
    use super::Level;
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

    /// Show a dialog with up to three labelled buttons; returns the label
    /// clicked, or `None` if it was closed. Works from any thread.
    pub fn ask(level: Level, title: &str, text: &str, buttons: &[&str]) -> Option<String> {
        let owned = |i: usize| buttons[i].to_owned();
        let buttons = match buttons.len() {
            1 => MessageButtons::OkCustom(owned(0)),
            2 => MessageButtons::OkCancelCustom(owned(0), owned(1)),
            _ => MessageButtons::YesNoCancelCustom(owned(0), owned(1), owned(2)),
        };
        let level = match level {
            Level::Info => MessageLevel::Info,
            Level::Warning => MessageLevel::Warning,
            Level::Error => MessageLevel::Error,
        };
        match MessageDialog::new()
            .set_level(level)
            .set_title(title)
            .set_description(text)
            .set_buttons(buttons)
            .show()
        {
            MessageDialogResult::Custom(label) => Some(label),
            _ => None,
        }
    }
}

#[cfg(not(windows))]
mod native {
    use super::Level;
    use gtk::glib;
    use gtk::prelude::{DialogExt, GtkWindowExt};
    use std::sync::mpsc;

    /// Show a dialog with labelled buttons; returns the label clicked, or
    /// `None` if it was closed.
    ///
    /// GTK may only be used on the main thread. The dialog is therefore
    /// handed to GLib's main context: called on the main thread it runs at
    /// once, from another thread (the update check, the API server) it runs
    /// on the main thread while this thread waits for the answer.
    pub fn ask(level: Level, title: &str, text: &str, buttons: &[&str]) -> Option<String> {
        let (title, text) = (title.to_owned(), text.to_owned());
        let buttons: Vec<String> = buttons.iter().map(|b| (*b).to_owned()).collect();
        let (answer_tx, answer_rx) = mpsc::channel();
        glib::MainContext::default().invoke(move || {
            let _ = answer_tx.send(show(level, &title, &text, &buttons));
        });
        answer_rx.recv().ok().flatten()
    }

    /// The dialog itself (main thread only).
    fn show(level: Level, title: &str, text: &str, buttons: &[String]) -> Option<String> {
        // Normally done already by the window; needed if start-up failed
        // before there was one.
        if !gtk::is_initialized_main_thread() && gtk::init().is_err() {
            eprintln!("[dialogs] no display for a dialog: {title}: {text}");
            return None;
        }
        let kind = match level {
            Level::Info => gtk::MessageType::Info,
            Level::Warning => gtk::MessageType::Warning,
            Level::Error => gtk::MessageType::Error,
        };
        let dialog = gtk::MessageDialog::new(
            None::<&gtk::Window>,
            gtk::DialogFlags::MODAL,
            kind,
            gtk::ButtonsType::None,
            text,
        );
        dialog.set_title(title);
        for (i, label) in buttons.iter().enumerate() {
            // Buttons are numbered by their position; there are at most 3.
            let id = u16::try_from(i).unwrap_or(u16::MAX);
            dialog.add_button(label, gtk::ResponseType::Other(id));
        }
        let response = dialog.run();
        dialog.close();
        // Let GTK remove the closed dialog from the screen.
        while gtk::events_pending() {
            gtk::main_iteration();
        }
        match response {
            gtk::ResponseType::Other(id) => buttons.get(usize::from(id)).cloned(),
            _ => None,
        }
    }
}

/// Ask whether an API client may control the app. Port of the dialog in
/// the original's routes/auth.ts. Closing the dialog denies.
pub fn confirm_client(id: &str, origin: IpAddr) -> bool {
    const ALLOW: &str = "Allow";
    let text = format!(
        "A program at {origin} wants to control TuneForge through its API.\n\n\
         Client name: {id}\n\n\
         If you allow it, it can play, pause, skip, change the queue and see what is \
         playing, until you remove \"{id}\" from authorizedClients in config.json."
    );
    native::ask(
        Level::Warning,
        "Allow remote control?",
        &text,
        &[ALLOW, "Deny"],
    )
    .as_deref()
        == Some(ALLOW)
}

/// "A new version is available". Port of the original's update dialog
/// (buttons OK / Download / Disable Updates).
///
/// NEW IN THIS PORT: with `can_install` (an installed copy and a release
/// with an installer), the buttons are Install now / Later / Disable updates.
pub fn update_available(release: &Release, can_install: bool) -> UpdateChoice {
    let version = env!("CARGO_PKG_VERSION");
    let (text, buttons) = if can_install {
        (
            format!(
                "TuneForge {} is available (you have {version}).\n\nInstall it now? TuneForge closes, \
                 updates and starts again.",
                release.version
            ),
            ["Install now", "Later", "Disable updates"],
        )
    } else {
        (
            format!(
                "TuneForge {} is available (you have {version}).\n\nIt can be downloaded at {}",
                release.version, release.page_url
            ),
            ["OK", "Download", "Disable updates"],
        )
    };
    match native::ask(Level::Info, "Update available", &text, &buttons).as_deref() {
        Some("Install now") => UpdateChoice::Install,
        Some("Download") => UpdateChoice::Download,
        Some("Disable updates") => UpdateChoice::Disable,
        _ => UpdateChoice::Later,
    }
}

/// The page crashed or hung. Port of the original's "unresponsive" dialog
/// (Wait / Relaunch / Quit).
///
/// DIFFERENCE: when the page has *crashed* (not just hung), waiting cannot
/// help, so the first button is "Reload" instead of "Wait". When WebView2
/// itself is gone, only Relaunch and Quit are offered.
pub fn page_failed(failure: PageFailure) -> FailureChoice {
    let (first, text) = match failure {
        PageFailure::Unresponsive => (
            Some(("Wait", FailureChoice::Wait)),
            "YouTube Music is not responding.\n\nWait for it, relaunch the app, or quit?",
        ),
        PageFailure::Crashed => (
            Some(("Reload", FailureChoice::Reload)),
            "The YouTube Music page crashed.\n\nReload it, relaunch the app, or quit?",
        ),
        PageFailure::BrowserGone => (
            None,
            "The browser engine (WebView2) stopped.\n\nRelaunch the app, or quit?",
        ),
    };
    let mut buttons: Vec<&str> = first.iter().map(|(label, _)| *label).collect();
    buttons.extend(["Relaunch", "Quit"]);
    let answer = native::ask(Level::Error, "Window unresponsive", text, &buttons);
    match answer.as_deref() {
        Some("Relaunch") => FailureChoice::Relaunch,
        Some("Quit") => FailureChoice::Quit,
        // The first button, or the dialog was closed.
        _ => first.map_or(FailureChoice::Relaunch, |(_, choice)| choice),
    }
}

/// Download every song of `title` (an album or playlist) in `quality`?
pub fn confirm_playlist_download(title: &str, quality: &str) -> bool {
    let text = format!(
        "Download every song of \"{title}\" ({})?\n\nThe songs are saved in a folder named \
         after it, one after another.",
        quality.to_lowercase()
    );
    native::ask(
        Level::Info,
        "Download album or playlist",
        &text,
        &["Download all", "Cancel"],
    )
    .as_deref()
        == Some("Download all")
}

/// A menu change needs a restart: restart now? (the original's
/// "restartNeeded" prompt). Closing the dialog means "later".
pub fn restart_now() -> bool {
    let text = "This change takes effect after a restart.\n\nRestart TuneForge now?";
    native::ask(
        Level::Info,
        "Restart needed",
        text,
        &["Restart now", "Later"],
    )
    .as_deref()
        == Some("Restart now")
}

/// WebView2's profile is still held by leftover processes: close them and
/// try again? `false` quits.
pub fn profile_in_use() -> bool {
    let text = "TuneForge's browser data is still in use, probably by leftovers of an earlier \
                TuneForge that was closed by force.\n\nClose those leftover processes and try again?";
    native::ask(
        Level::Warning,
        "TuneForge is already starting",
        text,
        &["Close them and retry", "Quit"],
    )
    .as_deref()
        == Some("Close them and retry")
}

/// TuneForge cannot start: say why (release builds have no console).
pub fn startup_failed(reason: &str) {
    native::ask(Level::Error, "TuneForge could not start", reason, &["OK"]);
}
