//! Downloading the current song with yt-dlp ("downloader" plugin).
//!
//! ORIGIN: pear-desktop's "downloader" plugin, which downloads through a
//! JavaScript YouTube client. This port runs
//! [yt-dlp](https://github.com/yt-dlp/yt-dlp) instead, which is maintained
//! against YouTube's changes: perry's own copy, fetched and kept up to date
//! by perry (src/ytdlp.rs), unless a program is set
//! (`plugins.downloader.ytDlpPath`). The download folder (`downloadFolder`,
//! empty: the Downloads folder) and that path are set in the settings window.
//!
//! Two qualities ([`Quality`]): the best audio only, or the best video and
//! audio. For the latter, yt-dlp merges the two streams with ffmpeg if it is
//! installed, and otherwise picks the best file that already has both.
//!
//! [`download`] runs yt-dlp and reports progress through a callback. It
//! blocks, so main.rs calls it on a background thread.

use crate::config::DownloaderConfig;
use crate::http::HttpFetch;
use crate::ytdlp::{self, InstallError, ManagedYtDlp};
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;
use thiserror::Error;

/// The program run on systems yt-dlp publishes no build for, when no path
/// is set: `yt-dlp` found on the PATH.
pub const DEFAULT_PROGRAM: &str = "yt-dlp";

/// Prefix of the progress lines perry asks yt-dlp to print.
const PROGRESS_PREFIX: &str = "perry-progress ";
/// Prefix of the line with the finished file's path.
const DONE_PREFIX: &str = "perry-done ";

/// What to download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    /// The best audio stream only (no video).
    Audio,
    /// The best video and the best audio.
    Video,
}

impl Quality {
    /// How the quality is named in menus and messages.
    pub fn label(self) -> &'static str {
        match self {
            Quality::Audio => "Best audio only",
            Quality::Video => "Best video and audio",
        }
    }
}

/// Why a download failed.
#[derive(Debug, Error)]
pub enum DownloadError {
    /// yt-dlp could not be started (usually: not installed or wrong path).
    #[error("cannot run yt-dlp ({program}): {source}. Set its path in Settings > Downloads")]
    NotFound {
        /// The program perry tried to run.
        program: String,
        /// The OS error.
        #[source]
        source: io::Error,
    },
    /// Reading yt-dlp's output failed.
    #[error("lost contact with yt-dlp: {0}")]
    Io(#[from] io::Error),
    /// yt-dlp exited with an error.
    #[error("yt-dlp failed: {0}")]
    Failed(String),
    /// perry's copy of yt-dlp could not be fetched or updated.
    #[error("{0}")]
    Install(#[from] InstallError),
}

/// What a download reports while it runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// perry is fetching (or updating) its copy of yt-dlp first.
    FetchingYtDlp,
    /// Download progress, 0 to 100.
    Progress(f32),
    /// The finished file.
    Done(PathBuf),
}

/// The yt-dlp program set in the settings, if any.
pub fn configured_program(cfg: &DownloaderConfig) -> Option<&str> {
    Some(cfg.yt_dlp_path.trim()).filter(|path| !path.is_empty())
}

/// The yt-dlp to run: the configured one, else perry's own copy (fetched or
/// updated first if needed, reported as [`Event::FetchingYtDlp`]), else
/// [`DEFAULT_PROGRAM`] where yt-dlp has no build for this system.
fn resolve_program(
    cfg: &DownloaderConfig,
    on_event: &mut impl FnMut(&Event),
) -> Result<PathBuf, DownloadError> {
    if let Some(path) = configured_program(cfg) {
        return Ok(PathBuf::from(path));
    }
    match ManagedYtDlp::for_this_system() {
        Ok(copy) => Ok(copy.ensure(
            &HttpFetch::with_timeout(ytdlp::DOWNLOAD_TIMEOUT),
            SystemTime::now(),
            || on_event(&Event::FetchingYtDlp),
        )?),
        Err(InstallError::Unsupported) => Ok(PathBuf::from(DEFAULT_PROGRAM)),
        Err(e) => Err(e.into()),
    }
}

/// The folder downloads go to: the configured one, or the user's Downloads
/// folder (the original's default), or the current folder as a last resort.
pub fn folder(cfg: &DownloaderConfig) -> PathBuf {
    match cfg.download_folder.trim() {
        "" => dirs::download_dir().unwrap_or_else(|| PathBuf::from(".")),
        path => PathBuf::from(path),
    }
}

/// The page address yt-dlp gets for a video.
pub fn video_url(video_id: &str) -> String {
    format!("https://music.youtube.com/watch?v={video_id}")
}

/// yt-dlp's arguments for downloading `url` into `folder`.
///
/// * Audio: `-f ba/b`, the best audio-only stream, or the best file if
///   there is none. Video: no `-f`, so yt-dlp's own default applies (best
///   video plus best audio when ffmpeg can merge them, else the best file
///   that has both).
/// * Files are named `Title [video id].ext`, videos `Title [video id]
///   (video).ext`: both can come out as `.webm`, and with one name yt-dlp
///   would skip the second download as "already downloaded". Only this
///   song is downloaded, never the playlist the address belongs to.
/// * `--progress-template` and `--print` make yt-dlp print lines
///   [`parse_line`] understands; `--print` silences everything else.
/// * `--encoding utf-8`: into a pipe, yt-dlp on Windows otherwise writes in
///   the old Windows code page, which drops or garbles characters in titles.
pub fn arguments(quality: Quality, folder: &Path, url: &str) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::with_capacity(18);
    let name = match quality {
        Quality::Audio => {
            args.extend(["-f".into(), "ba/b".into()]);
            "%(title)s [%(id)s].%(ext)s"
        }
        Quality::Video => "%(title)s [%(id)s] (video).%(ext)s",
    };
    args.extend([
        "--encoding".into(),
        "utf-8".into(),
        "--no-playlist".into(),
        "--newline".into(),
        "--progress".into(),
        "--progress-template".into(),
        format!("download:{PROGRESS_PREFIX}%(progress._percent_str)s").into(),
        "--print".into(),
        format!("after_move:{DONE_PREFIX}%(filepath)s").into(),
        "-P".into(),
        folder.as_os_str().to_owned(),
        "-o".into(),
        name.into(),
        url.into(),
    ]);
    args
}

/// Understand one line of yt-dlp's output, if it is one perry asked for.
pub fn parse_line(line: &str) -> Option<Event> {
    let line = line.trim();
    if let Some(percent) = line.strip_prefix(PROGRESS_PREFIX) {
        let value: f32 = percent.trim().trim_end_matches('%').trim().parse().ok()?;
        return Some(Event::Progress(value.clamp(0.0, 100.0)));
    }
    line.strip_prefix(DONE_PREFIX)
        .map(|path| Event::Done(PathBuf::from(path.trim())))
}

/// Download `video_id` in `quality` with the settings in `cfg`, calling
/// `on_event` for each progress line. Blocks until yt-dlp exits.
///
/// # Returns
///
/// The downloaded file (as yt-dlp reported it).
///
/// # Errors
///
/// * [`DownloadError::Install`] if perry's copy of yt-dlp cannot be fetched.
/// * [`DownloadError::NotFound`] if yt-dlp cannot be started.
/// * [`DownloadError::Failed`] with yt-dlp's last error line if it fails.
/// * [`DownloadError::Io`] if its output cannot be read.
pub fn download(
    cfg: &DownloaderConfig,
    quality: Quality,
    video_id: &str,
    mut on_event: impl FnMut(&Event),
) -> Result<PathBuf, DownloadError> {
    let program = resolve_program(cfg, &mut on_event)?;
    let folder = folder(cfg);
    run(
        &program,
        &arguments(quality, &folder, &video_url(video_id)),
        on_event,
    )
}

/// The page notice while perry fetches or updates its copy of yt-dlp.
pub const FETCHING_YT_DLP_MESSAGE: &str =
    "Getting yt-dlp for downloads (first time or an update; this takes a moment)...";

/// The page notice while `title` downloads (`percent` done).
pub fn progress_message(title: &str, quality: Quality, percent: f32) -> String {
    format!(
        "Downloading \"{title}\" ({}): {percent:.0}%",
        quality.label().to_lowercase()
    )
}

/// The page notice when a download has finished.
pub fn result_message(title: &str, result: &Result<PathBuf, DownloadError>) -> String {
    match result {
        Ok(file) => format!(
            "Saved \"{title}\" as {}",
            file.file_name().map_or_else(
                || file.display().to_string(),
                |name| name.to_string_lossy().into_owned()
            )
        ),
        Err(e) => format!("Could not download \"{title}\": {e}"),
    }
}

/// JavaScript that shows `text` in the page notice (src/toast.js);
/// `sticky` keeps it up until the next one. serde_json output is a safe
/// JavaScript string literal, so the text cannot inject code.
pub fn notice_script(text: &str, sticky: bool) -> String {
    format!(
        "window.__perryToast?.({}, {sticky});",
        serde_json::Value::from(text)
    )
}

/// Run `program` with `args` and follow its output (see [`download`]).
/// Separate so tests can run a stand-in program.
fn run(
    program: &Path,
    args: &[OsString],
    mut on_event: impl FnMut(&Event),
) -> Result<PathBuf, DownloadError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Windows: perry has no console, so a console program would open a
    // black window of its own. CREATE_NO_WINDOW prevents that.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|source| DownloadError::NotFound {
        program: program.display().to_string(),
        source,
    })?;

    // stderr is read on its own thread, so neither pipe can fill up and
    // stall yt-dlp while the other one is being read.
    let stderr = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            BufReader::new(stderr)
                .lines()
                .map_while(Result::ok)
                .filter(|line| !line.trim().is_empty())
                .last()
        })
    });

    let mut done = None;
    if let Some(stdout) = child.stdout.take() {
        // Lines are read as bytes and decoded leniently: a stray byte that is
        // not UTF-8 must not end the download.
        for line in BufReader::new(stdout).split(b'\n') {
            if let Some(event) = parse_line(&String::from_utf8_lossy(&line?)) {
                on_event(&event);
                if let Event::Done(path) = event {
                    done = Some(path);
                }
            }
        }
    }
    let status = child.wait()?;
    let last_error = stderr.and_then(|thread| thread.join().ok().flatten());

    match (status.success(), done) {
        (true, Some(path)) => Ok(path),
        (true, None) => Err(DownloadError::Failed(
            "it finished without reporting a file".into(),
        )),
        (false, _) => Err(DownloadError::Failed(
            last_error.unwrap_or_else(|| format!("exit status {status}")),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_asks_for_the_best_audio_and_video_uses_the_default() {
        let folder = Path::new("/music");
        let audio = arguments(Quality::Audio, folder, "https://x/watch?v=abc");
        assert_eq!(&audio[..2], ["-f", "ba/b"]);
        let video = arguments(Quality::Video, folder, "https://x/watch?v=abc");
        assert!(!video.iter().any(|a| a == "-f"));
        // Different names, so one never stands in for the other.
        let name = |args: &[OsString]| {
            let o = args.iter().position(|a| a == "-o").expect("-o");
            args[o + 1].clone()
        };
        assert_eq!(name(&audio), "%(title)s [%(id)s].%(ext)s");
        assert_eq!(name(&video), "%(title)s [%(id)s] (video).%(ext)s");
        for args in [&audio, &video] {
            let joined: Vec<&str> = args.iter().filter_map(|a| a.to_str()).collect();
            assert!(joined.contains(&"--no-playlist"));
            assert!(joined.windows(2).any(|w| w == ["--encoding", "utf-8"]));
            let p = joined.iter().position(|a| *a == "-P").expect("-P");
            assert_eq!(joined[p + 1], "/music");
            assert_eq!(*joined.last().expect("url"), "https://x/watch?v=abc");
        }
    }

    #[test]
    fn progress_and_done_lines_are_understood() {
        assert_eq!(
            parse_line("perry-progress  45.3%"),
            Some(Event::Progress(45.3))
        );
        assert_eq!(
            parse_line("perry-progress 100.0%\r"),
            Some(Event::Progress(100.0))
        );
        assert_eq!(parse_line("perry-progress N/A"), None);
        assert_eq!(
            parse_line("perry-done /music/Song [abc].m4a"),
            Some(Event::Done(PathBuf::from("/music/Song [abc].m4a")))
        );
        assert_eq!(parse_line("[youtube] abc: Downloading webpage"), None);
    }

    #[test]
    fn empty_settings_fall_back_to_defaults() {
        let cfg = DownloaderConfig::default();
        assert_eq!(configured_program(&cfg), None);
        assert_eq!(
            folder(&cfg),
            dirs::download_dir().unwrap_or_else(|| PathBuf::from("."))
        );
        let set = DownloaderConfig {
            yt_dlp_path: " C:\\Tools\\yt-dlp.exe ".into(),
            download_folder: "D:\\Music".into(),
            ..DownloaderConfig::default()
        };
        assert_eq!(configured_program(&set), Some("C:\\Tools\\yt-dlp.exe"));
        assert_eq!(folder(&set), PathBuf::from("D:\\Music"));
        assert_eq!(video_url("abc"), "https://music.youtube.com/watch?v=abc");
    }

    #[test]
    fn messages_and_the_notice_script() {
        assert_eq!(
            progress_message("Song", Quality::Audio, 45.6),
            "Downloading \"Song\" (best audio only): 46%"
        );
        let saved = Ok(PathBuf::from("/music/Song [abc].m4a"));
        assert_eq!(
            result_message("Song", &saved),
            "Saved \"Song\" as Song [abc].m4a"
        );
        let failed = Err(DownloadError::Failed("ERROR: Video unavailable".into()));
        assert_eq!(
            result_message("Song", &failed),
            "Could not download \"Song\": yt-dlp failed: ERROR: Video unavailable"
        );
        assert_eq!(
            notice_script("a \"quoted\" </script>", true),
            r#"window.__perryToast?.("a \"quoted\" </script>", true);"#
        );
    }

    /// A stand-in for yt-dlp: the system shell printing `script`'s output.
    fn shell(script: &str) -> (&'static Path, Vec<OsString>) {
        if cfg!(windows) {
            (Path::new("cmd"), vec!["/C".into(), script.into()])
        } else {
            (Path::new("sh"), vec!["-c".into(), script.into()])
        }
    }

    #[test]
    fn a_run_reports_progress_and_the_file() {
        let (program, args) = shell(if cfg!(windows) {
            "echo perry-progress 50.0%& echo noise& echo perry-done out.m4a"
        } else {
            "echo 'perry-progress 50.0%'; echo noise; echo 'perry-done out.m4a'"
        });
        let mut seen = Vec::new();

        let file = run(program, &args, |e| seen.push(e.clone())).expect("success");

        assert_eq!(file, PathBuf::from("out.m4a"));
        assert_eq!(
            seen,
            [Event::Progress(50.0), Event::Done(PathBuf::from("out.m4a"))]
        );
    }

    #[test]
    fn failures_carry_the_last_error_line() {
        let (program, args) = shell(if cfg!(windows) {
            "echo ERROR: Video unavailable 1>&2& exit 1"
        } else {
            "echo 'ERROR: Video unavailable' >&2; exit 1"
        });
        let error = run(program, &args, |_| {}).expect_err("fails");
        assert!(
            matches!(&error, DownloadError::Failed(m) if m.contains("Video unavailable")),
            "{error}"
        );

        let missing = run(Path::new("perry-no-such-program"), &[], |_| {}).expect_err("missing");
        assert!(matches!(missing, DownloadError::NotFound { .. }));
    }
}
