//! Native dialogs (replace Electron's `dialog.showMessageBox`).
//!
//! Windows uses `rfd` task dialogs, which allow buttons with their own
//! labels (see the manifest in build.rs). Other systems have no dialog yet:
//! each function logs what it would have asked and returns the safe answer.
//! Every function **blocks** until the user answers.

use crate::webview::PageFailure;
use perry::updates::Release;
use std::net::IpAddr;

/// The answer to "a new version is available".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateChoice {
    /// Close the dialog ("OK").
    Later,
    /// Open the release page.
    Download,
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

#[cfg(windows)]
mod native {
    pub use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

    /// Show a dialog with up to three labelled buttons; returns the label
    /// clicked, or `None` if it was closed.
    pub fn ask(level: MessageLevel, title: &str, text: &str, buttons: &[&str]) -> Option<String> {
        let owned = |i: usize| buttons[i].to_owned();
        let buttons = match buttons.len() {
            1 => MessageButtons::OkCustom(owned(0)),
            2 => MessageButtons::OkCancelCustom(owned(0), owned(1)),
            _ => MessageButtons::YesNoCancelCustom(owned(0), owned(1), owned(2)),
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

/// Ask whether an API client may control the app. Port of the dialog in
/// the original's routes/auth.ts. Closing the dialog denies.
pub fn confirm_client(id: &str, origin: IpAddr) -> bool {
    const ALLOW: &str = "Allow";
    let text = format!(
        "A program at {origin} wants to control perry through its API.\n\n\
         Client name: {id}\n\n\
         If you allow it, it can play, pause, skip, change the queue and see what is \
         playing, until you remove \"{id}\" from authorizedClients in config.json."
    );
    #[cfg(windows)]
    {
        use native::MessageLevel;
        native::ask(
            MessageLevel::Warning,
            "Allow remote control?",
            &text,
            &[ALLOW, "Deny"],
        )
        .as_deref()
            == Some(ALLOW)
    }
    #[cfg(not(windows))]
    {
        eprintln!("[api-server] denied (no dialog on this system): {text}");
        false
    }
}

/// "A new version is available". Port of the original's update dialog
/// (buttons OK / Download / Disable Updates).
pub fn update_available(release: &Release) -> UpdateChoice {
    let text = format!(
        "perry {} is available (you have {}).\n\nIt can be downloaded at {}",
        release.version,
        env!("CARGO_PKG_VERSION"),
        release.page_url
    );
    #[cfg(windows)]
    {
        use native::MessageLevel;
        let buttons = ["OK", "Download", "Disable updates"];
        match native::ask(MessageLevel::Info, "Update available", &text, &buttons).as_deref() {
            Some("Download") => UpdateChoice::Download,
            Some("Disable updates") => UpdateChoice::Disable,
            _ => UpdateChoice::Later,
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("[updates] {text}");
        UpdateChoice::Later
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
    #[cfg(windows)]
    {
        use native::MessageLevel;
        let mut buttons: Vec<&str> = first.iter().map(|(label, _)| *label).collect();
        buttons.extend(["Relaunch", "Quit"]);
        let answer = native::ask(MessageLevel::Error, "Window unresponsive", text, &buttons);
        match answer.as_deref() {
            Some("Relaunch") => FailureChoice::Relaunch,
            Some("Quit") => FailureChoice::Quit,
            // The first button, or the dialog was closed.
            _ => first.map_or(FailureChoice::Relaunch, |(_, choice)| choice),
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("[webview] {text}");
        first.map_or(FailureChoice::Relaunch, |(_, choice)| choice)
    }
}

/// A menu change needs a restart: restart now? (the original's
/// "restartNeeded" prompt). Closing the dialog means "later".
pub fn restart_now() -> bool {
    #[cfg(windows)]
    {
        use native::MessageLevel;
        let text = "This change takes effect after a restart.\n\nRestart perry now?";
        native::ask(
            MessageLevel::Info,
            "Restart needed",
            text,
            &["Restart now", "Later"],
        )
        .as_deref()
            == Some("Restart now")
    }
    #[cfg(not(windows))]
    {
        eprintln!("[menu] restart perry to apply the change");
        false
    }
}

/// Pick a CSS file to import as a theme (Options > Visual tweaks > Theme).
pub fn pick_css_file() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        rfd::FileDialog::new()
            .set_title("Import a CSS theme")
            .add_filter("CSS", &["css"])
            .pick_file()
    }
    #[cfg(not(windows))]
    {
        eprintln!("[menu] no file dialog on this system yet; add the file to options.themes");
        None
    }
}

/// WebView2's profile is still held by leftover processes: close them and
/// try again? `false` quits.
pub fn profile_in_use() -> bool {
    let text = "perry's browser data is still in use, probably by leftovers of an earlier \
                perry that was closed by force.\n\nClose those leftover processes and try again?";
    #[cfg(windows)]
    {
        use native::MessageLevel;
        native::ask(
            MessageLevel::Warning,
            "perry is already starting",
            text,
            &["Close them and retry", "Quit"],
        )
        .as_deref()
            == Some("Close them and retry")
    }
    #[cfg(not(windows))]
    {
        eprintln!("[webview] {text}");
        false
    }
}

/// perry cannot start: say why (release builds have no console).
pub fn startup_failed(reason: &str) {
    #[cfg(windows)]
    {
        use native::MessageLevel;
        native::ask(
            MessageLevel::Error,
            "perry could not start",
            reason,
            &["OK"],
        );
    }
    #[cfg(not(windows))]
    let _ = reason;
}
