//! The log file of release builds.
//!
//! NEW IN THIS PORT. Release builds have no console, so everything TuneForge
//! writes to stderr (all its `eprintln!` messages, and panics) used to go
//! nowhere. [`start`] points the process's stderr at a pipe; a background
//! thread reads it, puts a UTC timestamp in front of each line and appends
//! it to `tuneforge.log` in [`log_dir`] (`%LOCALAPPDATA%\tuneforge\logs`, Linux:
//! `~/.local/share/tuneforge/logs`). When the file passes [`MAX_LOG_BYTES`] it
//! is renamed to `tuneforge.log.1` (replacing the older one) and a new one
//! starts, so the logs never take more than about twice that.
//!
//! Debug builds keep writing to the console instead (main.rs only calls
//! [`start`] in release builds).

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// A log file is rotated once it is this large.
pub const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

/// The folder the logs are in, or `None` if there is no data folder.
pub fn log_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join(crate::config::APP_DIR_NAME).join("logs"))
}

/// `time` as `YYYY-MM-DD HH:MM:SS` in UTC.
pub fn timestamp(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The calendar date `days` after 1970-01-01 (Howard Hinnant's
/// "civil_from_days", for the proleptic Gregorian calendar).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

/// `line` as one log entry: a timestamp in front, one line ending.
fn entry(time: SystemTime, line: &str) -> String {
    format!("{} {}\n", timestamp(time), line.trim_end())
}

/// Append one entry to the log at `path` straight away, without going
/// through the pipe (no rotation: this is for the last words of a panic).
///
/// # Errors
///
/// Returns the I/O error if the file cannot be opened or written.
pub fn append_line(path: &Path, time: SystemTime, line: &str) -> io::Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(entry(time, line).as_bytes())
}

/// An append-only log file that starts over (keeping one older file) when
/// it grows past a size.
#[derive(Debug)]
pub struct RotatingFile {
    path: PathBuf,
    file: File,
    written: u64,
    max_bytes: u64,
}

impl RotatingFile {
    /// Open (or create) the log at `path`, rotating at `max_bytes`.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the folder or file cannot be made.
    pub fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata()?.len();
        Ok(Self {
            path,
            file,
            written,
            max_bytes,
        })
    }

    /// Append `line` with a timestamp, rotating first if the file is full.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the line cannot be written.
    pub fn write_line(&mut self, time: SystemTime, line: &str) -> io::Result<()> {
        if self.written >= self.max_bytes {
            self.rotate()?;
        }
        let entry = entry(time, line);
        self.file.write_all(entry.as_bytes())?;
        self.written += entry.len() as u64;
        Ok(())
    }

    /// Rename the full log to `<name>.1` and start an empty one.
    fn rotate(&mut self) -> io::Result<()> {
        let mut older = self.path.clone().into_os_string();
        older.push(".1");
        fs::rename(&self.path, PathBuf::from(older))?;
        self.file = File::create(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

/// Send this process's stderr to `<log_dir>/<name>` from now on.
///
/// # Returns
///
/// The log file's path.
///
/// # Errors
///
/// Returns the I/O error if the log folder, the file or the pipe cannot be
/// made, or stderr cannot be redirected; stderr is then left as it was.
pub fn start(name: &str) -> io::Result<PathBuf> {
    let dir = log_dir().ok_or_else(|| io::Error::other("no data folder for the log"))?;
    let path = dir.join(name);
    let mut log = RotatingFile::open(path.clone(), MAX_LOG_BYTES)?;
    let (reader, writer) = io::pipe()?;
    redirect_stderr(writer)?;
    std::thread::Builder::new()
        .name("log".into())
        .spawn(move || {
            // Lines are read as bytes, so text that is not UTF-8 is still logged.
            for line in BufReader::new(reader).split(b'\n').map_while(Result::ok) {
                let text = String::from_utf8_lossy(&line);
                // Blank lines (some libraries print them) carry nothing.
                if text.trim().is_empty() {
                    continue;
                }
                // Nowhere is left to report a failed write to.
                let _ = log.write_line(SystemTime::now(), &text);
            }
        })?;
    // Release builds stop the moment something panics (`panic = "abort"` in
    // Cargo.toml), which can be before the thread above has copied the panic
    // message out of the pipe, so the panic is written to the file directly.
    // `move` gives the closure its own copy of the path (like a Python
    // closure capturing a value rather than a variable).
    let crash_log = path.clone();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        // Nowhere is left to report a failed write to.
        let _ = append_line(
            &crash_log,
            SystemTime::now(),
            &format!("thread '{name}' {info}"),
        );
    }));
    Ok(path)
}

/// Make `writer` the process's stderr. It stays open for the rest of the
/// run (that is what stderr is), so it is deliberately never closed.
#[cfg(windows)]
fn redirect_stderr(writer: io::PipeWriter) -> io::Result<()> {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, SetStdHandle};
    // `into_raw_handle` gives up ownership, so Rust never closes the handle.
    let handle = writer.into_raw_handle();
    // SAFETY: `handle` is a valid, open pipe handle that is never closed
    // (ownership was released above), so stderr never points at a closed
    // handle. Rust's `eprintln!` looks the handle up on every write.
    if unsafe { SetStdHandle(STD_ERROR_HANDLE, handle) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Make `writer` the process's stderr (file descriptor 2).
#[cfg(unix)]
fn redirect_stderr(writer: io::PipeWriter) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: both descriptors are open; `dup2` makes 2 a copy of the
    // pipe's write end, which stays valid after `writer` is dropped.
    if unsafe { libc::dup2(writer.as_raw_fd(), libc::STDERR_FILENO) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Open the log folder in the file manager.
///
/// # Errors
///
/// Returns the I/O error if there is no data folder or it cannot be opened.
pub fn open_folder() -> io::Result<()> {
    let dir = log_dir().ok_or_else(|| io::Error::other("no data folder for the log"))?;
    fs::create_dir_all(&dir)?;
    open::that_detached(&dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn append_line_adds_a_timestamped_entry_to_the_end() {
        let dir = std::env::temp_dir().join(format!("tuneforge-crash-log-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("crash.log");
        fs::write(&path, "earlier\n").expect("write");

        append_line(&path, at(0), "panicked at x.rs:1:1:\nboom\n").expect("append");

        let text = fs::read_to_string(&path).expect("read");
        assert_eq!(
            text,
            "earlier\n1970-01-01 00:00:00 panicked at x.rs:1:1:\nboom\n"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn timestamps_are_utc_calendar_times() {
        assert_eq!(timestamp(at(0)), "1970-01-01 00:00:00");
        // 2000-02-29 (a leap day) 12:34:56.
        assert_eq!(timestamp(at(951_827_696)), "2000-02-29 12:34:56");
        // 2026-12-03 01:38:55.
        assert_eq!(timestamp(at(1_796_261_935)), "2026-12-03 01:38:55");
    }

    #[test]
    fn lines_are_stamped_and_the_file_rotates() {
        let dir = std::env::temp_dir().join(format!("tuneforge-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("tuneforge.log");
        let mut log = RotatingFile::open(path.clone(), 60).expect("open");

        log.write_line(at(0), "[tools] first\r\n").expect("write");
        log.write_line(at(1), "[tools] second").expect("write");
        assert_eq!(
            fs::read_to_string(&path).expect("log"),
            "1970-01-01 00:00:00 [tools] first\n1970-01-01 00:00:01 [tools] second\n"
        );

        // Past 60 bytes: the next line starts a new file.
        log.write_line(at(2), "[tools] third").expect("write");
        assert_eq!(
            fs::read_to_string(&path).expect("log"),
            "1970-01-01 00:00:02 [tools] third\n"
        );
        let older = fs::read_to_string(dir.join("tuneforge.log.1")).expect("older");
        assert!(older.ends_with("[tools] second\n"));

        // Reopening appends and remembers the size.
        drop(log);
        let reopened = RotatingFile::open(path, 60).expect("reopen");
        assert_eq!(reopened.written, 34);
        let _ = fs::remove_dir_all(&dir);
    }
}
