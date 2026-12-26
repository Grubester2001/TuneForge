//! Linux desktop integration, the freedesktop.org (XDG) way.
//!
//! NEW IN THIS PORT (Linux). [`install`] writes, for the current user only:
//!
//! * `~/.local/share/icons/hicolor/256x256/apps/tuneforge.png`: the app icon;
//! * `~/.local/share/applications/tuneforge.desktop`: the launcher entry, which
//!   puts TuneForge in the app menu with its icon and, with
//!   `options.registerProtocol`, declares that it opens `youtubemusic://`;
//! * `~/.config/mimeapps.list`: makes TuneForge the default for those links, or
//!   removes that again (only if TuneForge is the one registered).
//!
//! Windows does the same through the registry (see `system`), so this module
//! is only called on Linux. Everything here takes its folders as arguments,
//! so it is tested on every system against a temporary folder.

use crate::system::Change;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The launcher entry's file name (also how other files refer to it).
pub const DESKTOP_FILE_NAME: &str = "tuneforge.desktop";

/// The MIME type desktops use for `youtubemusic://` links.
pub const LINK_MIME_TYPE: &str = "x-scheme-handler/youtubemusic";

/// Section of mimeapps.list that holds the default apps.
const DEFAULTS_SECTION: &str = "[Default Applications]";

/// The app icon (256x256), embedded in the binary.
const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

/// The user's XDG base folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XdgDirs {
    /// `$XDG_DATA_HOME`, usually `~/.local/share`.
    pub data_home: PathBuf,
    /// `$XDG_CONFIG_HOME`, usually `~/.config`.
    pub config_home: PathBuf,
}

impl XdgDirs {
    /// The current user's folders, or `None` if there is no home folder.
    pub fn of_user() -> Option<Self> {
        Some(Self {
            data_home: dirs::data_dir()?,
            config_home: dirs::config_dir()?,
        })
    }
}

/// `path` as one argument of a desktop entry's `Exec` line: in double
/// quotes, with `"`, `` ` ``, `$` and `\` escaped, as the desktop entry
/// specification asks.
pub fn exec_arg(path: &Path) -> String {
    let mut quoted = String::from("\"");
    for c in path.to_string_lossy().chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

/// The text of tuneforge.desktop. `%u` passes a clicked link to TuneForge, which
/// hands it to the running copy (see `instance`).
pub fn desktop_entry(exe: &Path, handle_links: bool) -> String {
    let mime = if handle_links {
        format!("MimeType={LINK_MIME_TYPE};\n")
    } else {
        String::new()
    };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=TuneForge\n\
         GenericName=Music player\n\
         Comment=Music player for YouTube Music, Spotify, Amazon Music, radio and Jellyfin\n\
         Exec={} %u\n\
         Icon=tuneforge\n\
         Terminal=false\n\
         Categories=AudioVideo;Audio;Player;\n\
         {mime}",
        exec_arg(exe)
    )
}

/// The app mimeapps.list names as the default for `mime`, if any.
pub fn default_handler<'a>(mimeapps: &'a str, mime: &str) -> Option<&'a str> {
    let mut in_defaults = false;
    for line in mimeapps.lines().map(str::trim) {
        if line.starts_with('[') {
            in_defaults = line == DEFAULTS_SECTION;
        } else if in_defaults
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == mime
        {
            return Some(value.trim());
        }
    }
    None
}

/// mimeapps.list with the default for `mime` set to `handler`, or removed
/// for `None`. Every other line is kept as it was.
pub fn set_default_handler(mimeapps: &str, mime: &str, handler: Option<&str>) -> String {
    let wanted = handler.map(|h| format!("{mime}={h}"));
    let mut out: Vec<&str> = Vec::new();
    let mut in_defaults = false;
    let mut placed = false;
    for line in mimeapps.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            // Leaving the defaults section without having seen `mime`.
            if in_defaults && !placed {
                out.extend(wanted.as_deref());
                placed = true;
            }
            in_defaults = trimmed == DEFAULTS_SECTION;
        } else if in_defaults
            && trimmed
                .split_once('=')
                .is_some_and(|(k, _)| k.trim() == mime)
        {
            // Replace the old line (or drop it for `None`).
            if !placed {
                out.extend(wanted.as_deref());
                placed = true;
            }
            continue;
        }
        out.push(line);
    }
    if !placed && let Some(line) = wanted.as_deref() {
        if !in_defaults {
            out.push(DEFAULTS_SECTION);
        }
        out.push(line);
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

/// Write `bytes` to `path` unless it already holds exactly that.
fn write_if_changed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|current| current == bytes) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, bytes)
}

/// Install the icon and the launcher entry for `exe`, and make TuneForge the
/// default for `youtubemusic://` links or stop being it.
///
/// # Arguments
///
/// * `dirs` - Where to write (the user's XDG folders, or a test folder)
/// * `exe` - This program, for the `Exec` line
/// * `handle_links` - `options.registerProtocol`
///
/// # Returns
///
/// How the link default changed ([`Change::Unchanged`] if it already was
/// as wanted, or belongs to another app and is left alone).
///
/// # Errors
///
/// Returns the I/O error if a file cannot be read or written.
pub fn install(dirs: &XdgDirs, exe: &Path, handle_links: bool) -> io::Result<Change> {
    let icon = dirs
        .data_home
        .join("icons/hicolor/256x256/apps/tuneforge.png");
    write_if_changed(&icon, ICON_PNG)?;
    let entry = dirs.data_home.join("applications").join(DESKTOP_FILE_NAME);
    write_if_changed(&entry, desktop_entry(exe, handle_links).as_bytes())?;

    let mimeapps_path = dirs.config_home.join("mimeapps.list");
    let mimeapps = match fs::read_to_string(&mimeapps_path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let ours = default_handler(&mimeapps, LINK_MIME_TYPE) == Some(DESKTOP_FILE_NAME);
    let (handler, change) = match (handle_links, ours) {
        (true, false) => (Some(DESKTOP_FILE_NAME), Change::Enabled),
        (false, true) => (None, Change::Disabled),
        (true, true) | (false, false) => return Ok(Change::Unchanged),
    };
    let updated = set_default_handler(&mimeapps, LINK_MIME_TYPE, handler);
    write_if_changed(&mimeapps_path, updated.as_bytes())?;
    Ok(change)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIME: &str = LINK_MIME_TYPE;

    #[test]
    fn the_linux_package_launcher_entry_is_the_generated_one() {
        // packaging/linux/tuneforge.desktop goes into the .deb (see Cargo.toml);
        // it is the entry `install` would write for a `tuneforge` on the PATH.
        let packaged = include_str!("../packaging/linux/tuneforge.desktop");
        assert_eq!(packaged, desktop_entry(Path::new("tuneforge"), true));
    }

    #[test]
    fn exec_paths_are_quoted_and_escaped() {
        assert_eq!(exec_arg(Path::new("/opt/tuneforge")), r#""/opt/tuneforge""#);
        assert_eq!(
            exec_arg(Path::new(r#"/home/a b/$x"`y`\tuneforge"#)),
            r#""/home/a b/\$x\"\`y\`\\tuneforge""#
        );
    }

    #[test]
    fn the_entry_declares_links_only_when_asked() {
        let with = desktop_entry(Path::new("/opt/tuneforge"), true);
        assert!(with.starts_with("[Desktop Entry]\n"));
        assert!(with.contains("\nExec=\"/opt/tuneforge\" %u\n"));
        assert!(with.contains("\nIcon=tuneforge\n"));
        assert!(with.ends_with(&format!("MimeType={MIME};\n")));
        assert!(!desktop_entry(Path::new("/opt/tuneforge"), false).contains("MimeType"));
    }

    #[test]
    fn default_is_added_replaced_and_removed() {
        // No file yet: the section is created.
        let added = set_default_handler("", MIME, Some("tuneforge.desktop"));
        assert_eq!(
            added,
            format!("[Default Applications]\n{MIME}=tuneforge.desktop\n")
        );
        assert_eq!(default_handler(&added, MIME), Some("tuneforge.desktop"));

        // Replaced in place; other sections and keys are kept.
        let existing = format!(
            "[Default Applications]\ntext/html=firefox.desktop\n{MIME}=other.desktop\n\n\
             [Added Associations]\n{MIME}=other.desktop;\n"
        );
        let replaced = set_default_handler(&existing, MIME, Some("tuneforge.desktop"));
        assert_eq!(
            replaced,
            format!(
                "[Default Applications]\ntext/html=firefox.desktop\n{MIME}=tuneforge.desktop\n\n\
                 [Added Associations]\n{MIME}=other.desktop;\n"
            )
        );

        // Removed: only the line in the defaults section goes.
        let removed = set_default_handler(&replaced, MIME, None);
        assert_eq!(default_handler(&removed, MIME), None);
        assert!(removed.contains("text/html=firefox.desktop"));
        assert!(removed.contains(&format!("[Added Associations]\n{MIME}=other.desktop;")));
    }

    #[test]
    fn a_defaults_section_before_another_gets_the_line() {
        let text = "[Default Applications]\ntext/html=firefox.desktop\n[Other]\nx=y\n";
        assert_eq!(
            set_default_handler(text, MIME, Some("tuneforge.desktop")),
            format!(
                "[Default Applications]\ntext/html=firefox.desktop\n{MIME}=tuneforge.desktop\n\
                 [Other]\nx=y\n"
            )
        );
    }

    /// A fresh, empty pair of XDG folders.
    fn temp_dirs(name: &str) -> XdgDirs {
        let base =
            std::env::temp_dir().join(format!("tuneforge-xdg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        XdgDirs {
            data_home: base.join("share"),
            config_home: base.join("config"),
        }
    }

    #[test]
    fn install_writes_everything_and_leaves_other_apps_alone() {
        let dirs = temp_dirs("install");
        let exe = Path::new("/opt/tuneforge/tuneforge");

        assert_eq!(install(&dirs, exe, true).expect("install"), Change::Enabled);
        assert_eq!(install(&dirs, exe, true).expect("again"), Change::Unchanged);
        let icon = dirs
            .data_home
            .join("icons/hicolor/256x256/apps/tuneforge.png");
        assert_eq!(fs::read(icon).expect("icon"), ICON_PNG);
        let entry = fs::read_to_string(dirs.data_home.join("applications/tuneforge.desktop"))
            .expect("entry");
        assert!(entry.contains("MimeType="));

        assert_eq!(install(&dirs, exe, false).expect("off"), Change::Disabled);
        let mimeapps = fs::read_to_string(dirs.config_home.join("mimeapps.list")).expect("list");
        assert_eq!(default_handler(&mimeapps, MIME), None);

        // Another app's default is not removed when TuneForge's is off.
        let other = set_default_handler("", MIME, Some("other.desktop"));
        fs::write(dirs.config_home.join("mimeapps.list"), &other).expect("write");
        assert_eq!(install(&dirs, exe, false).expect("off"), Change::Unchanged);
        let kept = fs::read_to_string(dirs.config_home.join("mimeapps.list")).expect("list");
        assert_eq!(kept, other);

        let _ = fs::remove_dir_all(dirs.data_home.parent().expect("base"));
    }
}
