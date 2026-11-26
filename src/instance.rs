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
//! * The first copy receives that line and turns it into
//!   [`crate::UserEvent::SecondInstance`].
//!
//! DESIGN CHOICE: the port number is arbitrary (one above the API server's
//! 26538, which is already linked to this app). Only `127.0.0.1` is used, so
//! nothing from the network can reach it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

const INSTANCE_PORT: u16 = 26539;

/// Longest command line we accept from another instance (bytes).
const MAX_MESSAGE: u64 = 64 * 1024;

pub enum Lock {
    /// We are the first copy. Keep this alive for the whole run; dropping
    /// it releases the lock.
    Primary(TcpListener),
    /// Another copy is already running and has been sent our arguments.
    Secondary,
}

fn addr() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, INSTANCE_PORT))
}

/// Try to become the primary instance.
///
/// `wait_for_previous`: used after "Restart" from the tray. The old process
/// may still be shutting down, so keep trying to bind for a few seconds
/// instead of immediately handing off to it.
pub fn acquire(args: &[String], wait_for_previous: bool) -> Lock {
    let deadline = Instant::now() + Duration::from_secs(if wait_for_previous { 5 } else { 0 });
    loop {
        if let Ok(listener) = TcpListener::bind(addr()) {
            return Lock::Primary(listener);
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }

    // Someone else holds the port. Assume it is us and forward our args.
    match TcpStream::connect_timeout(&addr(), Duration::from_secs(2)) {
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
/// calls `on_args` with each copy's command line.
pub fn listen(listener: TcpListener, on_args: impl Fn(Vec<String>) + Send + 'static) {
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
        })
        .expect("failed to spawn single-instance thread");
}
