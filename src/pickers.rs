//! The system's "open file" and "choose folder" dialogs.
//!
//! Windows uses `rfd` (the standard Windows dialogs); Linux uses GTK's file
//! chooser. Both block until the user answers and must be called on the
//! main thread. `None` means the dialog was cancelled.

use std::path::PathBuf;

/// What the dialog asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick<'a> {
    /// A file: filter name and file extensions (without the dot; an empty
    /// list allows any file).
    File(&'a str, &'a [&'a str]),
    /// A folder.
    Folder,
}

/// Ask for a file, showing only those with one of `extensions`.
///
/// # Arguments
///
/// * `title` - The dialog's title
/// * `filter` - Name of the file filter, e.g. `"CSS"`
/// * `extensions` - Extensions without the dot; empty allows any file
pub fn pick_file(title: &str, filter: &str, extensions: &[&str]) -> Option<PathBuf> {
    pick(title, Pick::File(filter, extensions))
}

/// Ask for a folder.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    pick(title, Pick::Folder)
}

#[cfg(windows)]
fn pick(title: &str, what: Pick<'_>) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new().set_title(title);
    match what {
        Pick::File(_, []) => dialog.pick_file(),
        Pick::File(filter, extensions) => dialog.add_filter(filter, extensions).pick_file(),
        Pick::Folder => dialog.pick_folder(),
    }
}

/// Linux: GTK's file chooser. The settings window process has not loaded
/// GTK yet, so it is started here if needed.
#[cfg(not(windows))]
fn pick(title: &str, what: Pick<'_>) -> Option<PathBuf> {
    use gtk::prelude::{DialogExt, FileChooserExt, GtkWindowExt};
    if !gtk::is_initialized_main_thread() && gtk::init().is_err() {
        eprintln!("[pickers] no display for the dialog");
        return None;
    }
    let action = match what {
        Pick::File(..) => gtk::FileChooserAction::Open,
        Pick::Folder => gtk::FileChooserAction::SelectFolder,
    };
    let dialog = gtk::FileChooserDialog::with_buttons(
        Some(title),
        None::<&gtk::Window>,
        action,
        &[
            ("Cancel", gtk::ResponseType::Cancel),
            ("Open", gtk::ResponseType::Accept),
        ],
    );
    if let Pick::File(name, extensions) = what
        && !extensions.is_empty()
    {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(name));
        for extension in extensions {
            filter.add_pattern(&format!("*.{extension}"));
        }
        dialog.add_filter(filter);
    }
    let picked = (dialog.run() == gtk::ResponseType::Accept)
        .then(|| dialog.filename())
        .flatten();
    dialog.close();
    // Let GTK remove the closed dialog from the screen.
    while gtk::events_pending() {
        gtk::main_iteration();
    }
    picked
}
