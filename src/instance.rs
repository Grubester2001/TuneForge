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

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

/// Localhost port the first copy listens on.
const INSTANCE_PORT: u16 = 26539;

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
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, INSTANCE_PORT));
    acquire_at(addr, args, wait_for_previous)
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
    match TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
        Ok(mut stream) => {
            let line = serde_json::to_string(args).unwrap_or_else(|_| "[]".into());
            let _ = writeln!(stream, "{line}");
            Lock::Secondary
        }
        Err(err) => {
            // Port is taken by something that is *not* accepting connections.
            // Better to run without the single-instance guarantee than not run.
            eprintln!(
                "[instance] port {INSTANCE_PORT} busy and unreachable ({err}); continuing without lock"
            );
            Lock::Secondary
        }
    }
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

        let args = vec!["perry.exe".to_owned(), "youtubemusic://next".to_owned()];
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
    fn free_port_makes_us_primary() {
        let (listener, addr) = primary();
        drop(listener); // free it again
        assert!(matches!(acquire_at(addr, &[], false), Lock::Primary(_)));
    }
}
