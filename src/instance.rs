//! Single-instance lock.
//!
//! ORIGIN: `src/index.ts`:
//!
//! ```js
//! app.requestSingleInstanceLock() || app.exit();
//! app.on("second-instance", (event, argv) => {
//!   // 1. if argv has a youtubemusic:// link -> run that command
//!   // 2. otherwise restore + show + focus the window
//! });
//! ```
//!
//! Electron implements this with an OS-specific named pipe/socket. We use a
//! TCP socket on localhost, which works the same way on every OS:
//!
//! * The **first** copy binds `127.0.0.1:INSTANCE_PORT` and keeps listening.
//! * A **second** copy fails to bind, connects instead, sends its command
//!   line as one JSON line, and exits.
//! * The first copy receives that line and hands it to the callback given
//!   to [`listen`] (main.rs turns it into a `UserEvent::SecondInstance`).
//!
//! DESIGN CHOICE: the port number is arbitrary (one above the API server's
//! 26538, which is already linked to this app). Only `127.0.0.1` is used, so
//! nothing from the network can reach it.
//!
//! The settings window (`tuneforge --settings`, a separate process) has its own
//! lock on the next port ([`acquire_settings`]), so opening it twice brings
//! the open one to the front, and it asks the app to restart with
//! [`send_to_app`] and [`RESTART_REQUEST`].

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

/// Localhost port the first copy listens on.
const INSTANCE_PORT: u16 = 26539;

/// Localhost port the open settings window listens on.
const SETTINGS_PORT: u16 = 26540;

/// Sent to the running app (as its whole command line) to make it restart,
/// so changes that need one take effect.
pub const RESTART_REQUEST: &str = "--restart-request";

/// `127.0.0.1:port`.
fn local(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

/// Longest command line we accept from another instance (bytes).
const MAX_MESSAGE: u64 = 64 * 1024;

/// Result of [`acquire`].
#[derive(Debug)]
pub enum Lock {
    /// We are the first copy. Keep this alive for the whole run; dropping
    /// it releases the lock.
    Primary(TcpListener),
    /// Another copy is already running and has been sent our arguments.
    Secondary,
}

/// Try to become the primary instance.
///
/// # Arguments
///
/// * `args` - This process's command line, forwarded if another copy runs
/// * `wait_for_previous` - Used after "Restart" from the tray. The old
///   process may still be shutting down, so keep trying to bind for a few
///   seconds instead of immediately handing off to it.
pub fn acquire(args: &[String], wait_for_previous: bool) -> Lock {
    acquire_at(local(INSTANCE_PORT), args, wait_for_previous)
}

/// [`acquire`] for the settings window: `Secondary` means one is already
/// open and has been sent `args` (it then comes to the front).
pub fn acquire_settings(args: &[String]) -> Lock {
    acquire_at(local(SETTINGS_PORT), args, false)
}

/// Whether a settings window is open (it holds its lock).
pub fn settings_window_open() -> bool {
    TcpListener::bind(local(SETTINGS_PORT)).is_err()
}

/// Send `args` to the running app, as a second copy would.
///
/// # Errors
///
/// Returns the I/O error if the app is not running (nothing listens).
pub fn send_to_app(args: &[String]) -> io::Result<()> {
    send(local(INSTANCE_PORT), args)
}

/// Send `args` as one JSON line to the copy listening on `addr`.
fn send(addr: SocketAddr, args: &[String]) -> io::Result<()> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    let line = serde_json::to_string(args).map_err(io::Error::other)?;
    writeln!(stream, "{line}")
}

/// [`acquire`] on any address (tests use a free port).
fn acquire_at(addr: SocketAddr, args: &[String], wait_for_previous: bool) -> Lock {
    let deadline = Instant::now() + Duration::from_secs(if wait_for_previous { 5 } else { 0 });
    loop {
        if let Ok(listener) = TcpListener::bind(addr) {
            return Lock::Primary(listener);
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }

    // Someone else holds the port. Assume it is us and forward our args.
    if let Err(err) = send(addr, args) {
        // Port is taken by something that is *not* accepting connections.
        eprintln!("[instance] {addr} busy and unreachable ({err})");
    }
    Lock::Secondary
}

/// Spawn a background thread that accepts connections from later copies and
/// calls `on_args` with each copy's command line. Lines that are not a JSON
/// list of strings are ignored.
///
/// # Errors
///
/// Returns the I/O error if the thread cannot be started.
pub fn listen(
    listener: TcpListener,
    on_args: impl Fn(Vec<String>) + Send + 'static,
) -> io::Result<()> {
    thread::Builder::new()
        .name("single-instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                // `take` bounds how much a misbehaving client can make us read.
                if BufReader::new(stream.take(MAX_MESSAGE))
                    .read_line(&mut line)
                    .is_ok()
                    && let Ok(args) = serde_json::from_str::<Vec<String>>(line.trim())
                {
                    on_args(args);
                }
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A primary listening on a free port (port 0 = "OS, pick one").
    fn primary() -> (TcpListener, SocketAddr) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind a free port");
        let addr = listener.local_addr().expect("listener has an address");
        (listener, addr)
    }

    #[test]
    fn second_copy_forwards_its_args() {
        let (listener, addr) = primary();
        let (tx, rx) = mpsc::channel();
        listen(listener, move |args| {
            let _ = tx.send(args);
        })
        .expect("listener thread starts");

        let args = vec!["tuneforge.exe".to_owned(), "youtubemusic://next".to_owned()];
        assert!(matches!(acquire_at(addr, &args, false), Lock::Secondary));

        let got = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("args arrive");
        assert_eq!(got, args);
    }

    #[test]
    fn garbage_lines_are_ignored() {
        let (listener, addr) = primary();
        let (tx, rx) = mpsc::channel();
        listen(listener, move |args| {
            let _ = tx.send(args);
        })
        .expect("listener thread starts");

        let mut bad = TcpStream::connect(addr).expect("connect");
        writeln!(bad, "not json").expect("write");
        drop(bad);
        let good = vec!["ok".to_owned()];
        assert!(matches!(acquire_at(addr, &good, false), Lock::Secondary));

        let got = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("args arrive");
        assert_eq!(got, good);
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn send_fails_when_nobody_listens() {
        let (listener, addr) = primary();
        drop(listener);
        assert!(send(addr, &["x".to_owned()]).is_err());
    }

    #[test]
    fn free_port_makes_us_primary() {
        let (listener, addr) = primary();
        drop(listener); // free it again
        assert!(matches!(acquire_at(addr, &[], false), Lock::Primary(_)));
    }
}
