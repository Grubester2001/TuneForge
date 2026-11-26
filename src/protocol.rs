//! `youtubemusic://` links.
//!
//! ORIGIN: `src/providers/protocol-handler.ts` (in `dist/main/tray-*.js`)
//! plus the `second-instance` handler in `src/index.ts`.
//!
//! The original registers itself as the handler for `youtubemusic://`
//! (`app.setAsDefaultProtocolClient("youtubemusic")`). Opening e.g.
//! `youtubemusic://seekTo%2030` launches a *second* copy of the app; that
//! copy hands its command line to the running copy and exits. The running
//! copy then:
//!
//! ```js
//! let cmd = url.slice("youtubemusic://".length, url.endsWith("/") ? -1 : undefined);
//! let [name, ...args] = decodeURIComponent(cmd).split(" ");
//! songControls[name](...args);
//! ```
//!
//! This module is the parsing part. The "hand the command line over" part is
//! in src/instance.rs.
//!
//! NOT PORTED: registering the protocol with Windows. That means writing
//! registry keys, which this port does not do automatically. README.md has a
//! `.reg` snippet if you want links to work.

use crate::player::PlayerCommand;

/// The URL scheme, same as the original.
pub const SCHEME: &str = "youtubemusic";

/// Look through a command line for a `youtubemusic://...` argument and turn
/// it into a [`PlayerCommand`]. Returns `None` if there is no such argument
/// or the command is unknown/invalid.
pub fn command_from_args<S: AsRef<str>>(args: &[S]) -> Option<PlayerCommand> {
    let prefix = format!("{SCHEME}://");
    let link = args
        .iter()
        .map(AsRef::as_ref)
        .find(|a| a.starts_with(&prefix))?;
    parse_link(&link[prefix.len()..])
}

/// Parse the part after `youtubemusic://`.
fn parse_link(rest: &str) -> Option<PlayerCommand> {
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let decoded = percent_decode(rest);
    let mut parts = decoded.split(' ');
    let name = parts.next()?;
    let args: Vec<&str> = parts.collect();
    PlayerCommand::from_name(name, &args)
}

/// Minimal `decodeURIComponent`: turns `%20` into a space, and so on.
/// Invalid escapes are kept as-is rather than failing.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        // Need two more bytes after the '%' for a valid escape.
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_links() {
        let args = ["app.exe", "youtubemusic://seekTo%2030/"];
        assert_eq!(command_from_args(&args), Some(PlayerCommand::SeekTo(30.0)));
        assert_eq!(
            command_from_args(&["youtubemusic://next"]),
            Some(PlayerCommand::Next)
        );
        assert_eq!(command_from_args(&["app.exe"]), None);
        assert_eq!(command_from_args(&["youtubemusic://doesNotExist"]), None);
    }

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }
}
