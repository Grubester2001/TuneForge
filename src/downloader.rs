//! Downloading the current song with yt-dlp ("downloader" plugin).
//!
//! ORIGIN: pear-desktop's "downloader" plugin, which downloads through a
//! JavaScript YouTube client. This port runs
//! [yt-dlp](https://github.com/yt-dlp/yt-dlp) instead, which is maintained
//! against YouTube's changes: TuneForge's own copy, fetched and kept up to date
//! by TuneForge (src/tools.rs), unless a program is set
//! (`plugins.downloader.ytDlpPath`). The download folder (`downloadFolder`,
//! empty: the Downloads folder) and that path are set in the settings window.
//!
//! Two qualities ([`Quality`]): the best audio only, saved as `.opus` or
//! `.mp3` (`plugins.downloader.audioFormat`), or the best video and audio,
//! saved as `.mp4`, or `.mkv` when the codecs do not fit in an MP4. Those
//! conversions are done by ffmpeg, also a copy TuneForge keeps itself. If that
//! cannot be had, an installed ffmpeg is used; with none, yt-dlp saves the
//! best file as YouTube serves it (often `.webm`), and the notice says so.
//!
//! [`download`] runs yt-dlp and reports progress through a callback. It
//! blocks, so main.rs calls it on a background thread.

use crate::config::{AudioFormat, DownloaderConfig};
use crate::cookies::{self, CookieFile};
use crate::download_queue::{Request, Target};
use crate::http::HttpFetch;
use crate::tools::{self, InstallError, ManagedTool, Tool};
use secrecy::SecretString;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;
use thiserror::Error;

/// The program run on systems yt-dlp publishes no build for, when no path
/// is set: `yt-dlp` found on the PATH.
pub const DEFAULT_PROGRAM: &str = "yt-dlp";

/// Prefix of the progress lines TuneForge asks yt-dlp to print.
const PROGRESS_PREFIX: &str = "tuneforge-progress ";
/// Prefix of the line with the finished file's path.
const DONE_PREFIX: &str = "tuneforge-done ";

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
    /// "Cancel downloads" stopped it.
    #[error("cancelled")]
    Cancelled,
    /// yt-dlp could not be started (usually: not installed or wrong path).
    #[error("cannot run yt-dlp ({program}): {source}. Set its path in Settings > Downloads")]
    NotFound {
        /// The program TuneForge tried to run.
        program: String,
        /// The OS error.
        #[source]
        source: io::Error,
    },
    /// Reading yt-dlp's output failed.
    #[error("lost contact with yt-dlp: {0}")]
    Io(#[from] io::Error),
    /// The sign-in cookies could not be written for yt-dlp.
    #[error("cannot pass the sign-in to yt-dlp: {0}")]
    Cookies(#[source] io::Error),
    /// yt-dlp exited with an error.
    #[error("yt-dlp failed: {0}")]
    Failed(String),
    /// YouTube asked to confirm the viewer's age (an explicit or
    /// age-restricted song), which only a signed-in, age-verified account can.
    // In thiserror's message, `.signed_in` is a reference to this variant's
    // field (like `self.signed_in` in a Python `__str__`); `*` copies the bool.
    #[error("{}", age_check_hint(*.signed_in))]
    AgeCheck {
        /// Whether the download already used the YouTube Music sign-in.
        signed_in: bool,
    },
    /// TuneForge's copy of yt-dlp could not be fetched or updated.
    #[error("{0}")]
    Install(#[from] InstallError),
}

/// What to do about YouTube's age check, depending on whether the download
/// already used the sign-in (`plugins.downloader.useSignIn`).
fn age_check_hint(signed_in: bool) -> &'static str {
    if signed_in {
        "YouTube asks to confirm your age: sign in to YouTube Music in TuneForge with an \
         account verified as 18 or older"
    } else {
        "YouTube asks to confirm your age: turn on Settings > Downloads > Download with my \
         YouTube Music sign-in"
    }
}

/// Turn yt-dlp's "Sign in to confirm your age" failure into
/// [`DownloadError::AgeCheck`]; other errors are returned unchanged.
fn with_age_check(error: DownloadError, signed_in: bool) -> DownloadError {
    match error {
        DownloadError::Failed(line) if line.to_ascii_lowercase().contains("confirm your age") => {
            DownloadError::AgeCheck { signed_in }
        }
        other => other,
    }
}

/// What a download reports while it runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// TuneForge is fetching (or updating) its copy of this tool first
    /// (`"yt-dlp"` or `"ffmpeg"`).
    Fetching(&'static str),
    /// Download progress.
    Progress {
        /// How far the file being downloaded is, 0 to 100.
        percent: f32,
        /// For an album or playlist: which song (from 1) of how many.
        item: Option<(u32, u32)>,
    },
    /// The finished file.
    Done(PathBuf),
}

/// The yt-dlp program set in the settings, if any.
pub fn configured_program(cfg: &DownloaderConfig) -> Option<&str> {
    Some(cfg.yt_dlp_path.trim()).filter(|path| !path.is_empty())
}

/// The yt-dlp to run: the configured one, else TuneForge's own copy (fetched or
/// updated first if needed, reported as [`Event::Fetching`]), else
/// [`DEFAULT_PROGRAM`] where yt-dlp has no build for this system.
fn resolve_program(
    cfg: &DownloaderConfig,
    on_event: &mut impl FnMut(&Event),
) -> Result<PathBuf, DownloadError> {
    if let Some(path) = configured_program(cfg) {
        return Ok(PathBuf::from(path));
    }
    match ensure_tool(Tool::yt_dlp(), "yt-dlp", on_event) {
        Ok((_, program)) => Ok(program),
        Err(InstallError::Unsupported(_)) => Ok(PathBuf::from(DEFAULT_PROGRAM)),
        Err(e) => Err(e.into()),
    }
}

/// ffmpeg for yt-dlp: TuneForge's own copy (fetched or updated first if
/// needed), else an installed one found next to `yt_dlp` or on the PATH.
fn resolve_ffmpeg(yt_dlp: &Path, on_event: &mut impl FnMut(&Event)) -> Ffmpeg {
    match ensure_tool(Tool::ffmpeg(), "ffmpeg", on_event) {
        Ok((copy, _)) => Ffmpeg::At(copy.dir().to_path_buf()),
        Err(e) => {
            eprintln!("[downloader] {e}; looking for an installed ffmpeg");
            if ffmpeg_available(yt_dlp) {
                Ffmpeg::Installed
            } else {
                Ffmpeg::Missing
            }
        }
    }
}

/// TuneForge's copy of `tool` (`None`: no build for this system), made ready;
/// reports [`Event::Fetching`] before a long download.
fn ensure_tool(
    tool: Option<Tool>,
    name: &'static str,
    on_event: &mut impl FnMut(&Event),
) -> Result<(ManagedTool, PathBuf), InstallError> {
    let copy = ManagedTool::in_data_folder(tool.ok_or(InstallError::Unsupported(name))?)?;
    let program = copy.ensure(
        &HttpFetch::with_timeout(tools::DOWNLOAD_TIMEOUT),
        SystemTime::now(),
        || on_event(&Event::Fetching(name)),
    )?;
    Ok((copy, program))
}

/// The folder downloads go to: the configured one, or the user's Downloads
/// folder (the original's default), or the current folder as a last resort.
pub fn folder(cfg: &DownloaderConfig) -> PathBuf {
    match cfg.download_folder.trim() {
        "" => dirs::download_dir().unwrap_or_else(|| PathBuf::from(".")),
        path => PathBuf::from(path),
    }
}

/// One download: what to get, and how it can be saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Audio only, or video and audio.
    pub quality: Quality,
    /// The file type for audio only.
    pub audio_format: AudioFormat,
    /// Where yt-dlp finds ffmpeg, for converting and joining files.
    pub ffmpeg: Ffmpeg,
    /// A cookies.txt with the signed-in session, if the user opted in
    /// (see `cookies`).
    pub cookies: Option<PathBuf>,
    /// A whole album or playlist rather than one song.
    pub playlist: bool,
}

/// Where yt-dlp finds ffmpeg.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ffmpeg {
    /// There is none: no conversions are asked for.
    Missing,
    /// An installed one, which yt-dlp finds itself (PATH or next to it).
    Installed,
    /// TuneForge's own copy in this folder (`--ffmpeg-location`).
    At(PathBuf),
}

impl Ffmpeg {
    /// Whether conversions can be asked for.
    pub fn available(&self) -> bool {
        !matches!(self, Ffmpeg::Missing)
    }
}

/// A finished download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// The files, as yt-dlp reported them (one per song).
    pub files: Vec<PathBuf>,
    /// ffmpeg was found, so the preferred file types were used.
    pub ffmpeg: bool,
}

/// Whether ffmpeg can be found: next to yt-dlp (where yt-dlp looks first)
/// or on the PATH.
pub fn ffmpeg_available(yt_dlp: &Path) -> bool {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let beside = yt_dlp.parent().map(Path::to_path_buf);
    let on_path = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .unwrap_or_default();
    beside
        .into_iter()
        .chain(on_path)
        .any(|dir| dir.join(name).is_file())
}

/// The page address yt-dlp gets for a video.
pub fn video_url(video_id: &str) -> String {
    format!("https://music.youtube.com/watch?v={video_id}")
}

/// With ffmpeg: write the title, artist, album, genre and date into the
/// file, and the cover (as JPEG, which every player and container takes).
/// The video's description is left out: for a song it is usually a wall
/// of links that players show as the song's comment.
const TAG_ARGS: [&str; 8] = [
    "--embed-metadata",
    "--embed-thumbnail",
    "--convert-thumbnails",
    "jpg",
    "--parse-metadata",
    ":(?P<meta_description>)",
    "--parse-metadata",
    ":(?P<meta_synopsis>)",
];

/// With ffmpeg, for audio: crop the cover to a square, the shape of album
/// art (YouTube's thumbnails are often 16:9 video frames).
const SQUARE_COVER_ARGS: [&str; 2] = [
    "--ppa",
    "ThumbnailsConvertor+FFmpeg_o:-c:v mjpeg -vf \
     crop=\"'if(gt(ih,iw),iw,ih)':'if(gt(iw,ih),ih,iw)'\"",
];

/// yt-dlp's arguments for `job`, downloading `url` into `folder`.
///
/// * Audio: `-f ba/b`, the best audio-only stream (or the best file if there
///   is none), sorted to prefer Opus (`-S acodec:opus`), YouTube's best audio
///   codec. With ffmpeg, `-x --audio-format` saves it as `.opus` (only the
///   container changes) or `.mp3` (re-encoded at `--audio-quality 0`, the
///   best variable bit rate).
/// * Video: yt-dlp's default format (best video plus best audio), sorted by
///   resolution, frame rate, video codec, audio codec, and then MP4/M4A as
///   the tie-breaker (`-S res,fps,vcodec,acodec,ext:mp4:m4a`). With ffmpeg,
///   the two are joined into an `.mp4`, or an `.mkv` when the codecs do not
///   fit in an MP4 (`--merge-output-format mp4/mkv`), and a single `.webm`
///   file is repackaged as `.mkv` (`--remux-video webm>mkv`).
/// * With ffmpeg, the song's details and cover are written into the file
///   (`TAG_ARGS`; for audio the cover is cropped square,
///   `SQUARE_COVER_ARGS`).
/// * TuneForge's own ffmpeg is passed with `--ffmpeg-location`. Without any
///   ffmpeg none of the conversions are asked for (yt-dlp would fail on
///   them), so the file stays as YouTube serves it.
/// * Files are named `Title [video id].ext`, videos `Title [video id]
///   (video).ext`: both can come out as `.webm`, and with one name yt-dlp
///   would skip the second download as "already downloaded". Only this
///   song is downloaded, never the playlist the address belongs to.
/// * `--progress-template` and `--print` make yt-dlp print lines
///   [`parse_line`] understands; `--print` silences everything else.
/// * `--encoding utf-8`: into a pipe, yt-dlp on Windows otherwise writes in
///   the old Windows code page, which drops or garbles characters in titles.
pub fn arguments(job: &Job, folder: &Path, url: &str) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::with_capacity(30);
    if let Ffmpeg::At(dir) = &job.ffmpeg {
        args.extend(["--ffmpeg-location".into(), dir.as_os_str().to_owned()]);
    }
    if let Some(cookies) = &job.cookies {
        args.extend(["--cookies".into(), cookies.as_os_str().to_owned()]);
    }
    let name = match job.quality {
        Quality::Audio => {
            args.extend([
                "-f".into(),
                "ba/b".into(),
                "-S".into(),
                "acodec:opus".into(),
            ]);
            if job.ffmpeg.available() {
                args.extend([
                    "-x".into(),
                    "--audio-format".into(),
                    job.audio_format.extension().into(),
                    "--audio-quality".into(),
                    "0".into(),
                ]);
                args.extend(SQUARE_COVER_ARGS.map(OsString::from));
            }
            if job.playlist {
                "%(playlist_title)s/%(playlist_index)02d - %(title)s [%(id)s].%(ext)s"
            } else {
                "%(title)s [%(id)s].%(ext)s"
            }
        }
        Quality::Video => {
            args.extend(["-S".into(), "res,fps,vcodec,acodec,ext:mp4:m4a".into()]);
            if job.ffmpeg.available() {
                args.extend([
                    "--merge-output-format".into(),
                    "mp4/mkv".into(),
                    "--remux-video".into(),
                    "webm>mkv".into(),
                ]);
            }
            if job.playlist {
                "%(playlist_title)s/%(playlist_index)02d - %(title)s [%(id)s] (video).%(ext)s"
            } else {
                "%(title)s [%(id)s] (video).%(ext)s"
            }
        }
    };
    if job.playlist {
        // `-i`: an unavailable song does not stop the rest.
        args.extend(["--yes-playlist".into(), "-i".into()]);
    } else {
        args.push("--no-playlist".into());
    }
    if job.ffmpeg.available() {
        args.extend(TAG_ARGS.map(OsString::from));
    }
    args.extend([
        "--encoding".into(),
        "utf-8".into(),
        "--newline".into(),
        "--progress".into(),
        "--progress-template".into(),
        // The song's number and the count are `NA` outside a playlist.
        format!(
            "download:{PROGRESS_PREFIX}%(progress._percent_str)s \
             %(info.playlist_index)s %(info.n_entries)s"
        )
        .into(),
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

/// Understand one line of yt-dlp's output, if it is one TuneForge asked for.
pub fn parse_line(line: &str) -> Option<Event> {
    let line = line.trim();
    if let Some(progress) = line.strip_prefix(PROGRESS_PREFIX) {
        let mut parts = progress.split_whitespace();
        let percent: f32 = parts.next()?.trim_end_matches('%').parse().ok()?;
        let number = |part: Option<&str>| part.and_then(|p| p.parse::<u32>().ok());
        let item = number(parts.next()).zip(number(parts.next()));
        return Some(Event::Progress {
            percent: percent.clamp(0.0, 100.0),
            item,
        });
    }
    line.strip_prefix(DONE_PREFIX)
        .map(|path| Event::Done(PathBuf::from(path.trim())))
}

/// Download `video_id` in `quality` with the settings in `cfg`, calling
/// `on_event` for each progress line. Blocks until yt-dlp exits.
///
/// # Returns
///
/// The downloaded file (as yt-dlp reported it), and whether ffmpeg was used.
///
/// # Errors
///
/// * [`DownloadError::Install`] if TuneForge's copy of yt-dlp cannot be fetched.
/// * [`DownloadError::NotFound`] if yt-dlp cannot be started.
/// * [`DownloadError::AgeCheck`] if YouTube asks to confirm the user's age.
/// * [`DownloadError::Failed`] with yt-dlp's last error line if it fails.
/// * [`DownloadError::Io`] if its output cannot be read.
pub fn download(
    cfg: &DownloaderConfig,
    request: &Request,
    cookies: Option<&SecretString>,
    cancel: &Canceller,
    mut on_event: impl FnMut(&Event),
) -> Result<Saved, DownloadError> {
    let program = resolve_program(cfg, &mut on_event)?;
    // Kept until the end of this function: dropping it deletes the file.
    let cookie_file = match cookies {
        Some(text) => Some(
            cookies::cookie_dir()
                .ok_or_else(|| io::Error::other("no data folder for the cookie file"))
                .and_then(|dir| CookieFile::write(&dir, text))
                .map_err(DownloadError::Cookies)?,
        ),
        None => None,
    };
    let job = Job {
        quality: request.quality,
        audio_format: cfg.audio_format,
        ffmpeg: resolve_ffmpeg(&program, &mut on_event),
        cookies: cookie_file.as_ref().map(|f| f.path().to_path_buf()),
        playlist: matches!(request.target, Target::Playlist(_)),
    };
    let folder = folder(cfg);
    let url = match &request.target {
        Target::Song(id) => video_url(id),
        Target::Playlist(id) => playlist_url(id),
    };
    let args = arguments(&job, &folder, &url);
    let started = SystemTime::now();
    let files = run(&program, &args, cancel, on_event)
        .inspect_err(|e| {
            if matches!(e, DownloadError::Cancelled) {
                remove_partial(&folder, request, started);
            }
        })
        .map_err(|e| with_age_check(e, job.cookies.is_some()))?;
    Ok(Saved {
        files,
        ffmpeg: job.ffmpeg.available(),
    })
}

/// The page address yt-dlp gets for an album or playlist.
pub fn playlist_url(list_id: &str) -> String {
    format!("https://music.youtube.com/playlist?list={list_id}")
}

/// Whether a file name is one yt-dlp leaves while working: a `.part` (or
/// fragment) download, its `.ytdl` state, a fetched thumbnail.
fn unfinished(name: &str) -> bool {
    name.ends_with(".part")
        || name.ends_with(".ytdl")
        || name.contains(".part-Frag")
        || [".jpg", ".webp", ".png"]
            .iter()
            .any(|ext| name.ends_with(ext))
}

/// Delete what a cancelled download left in `folder`, written since
/// `since` (so earlier downloads are kept):
///
/// * a song: every file of this song and kind (named `... [id].ext` or
///   `... [id] (video).ext`, see [`arguments`]);
/// * an album or playlist: the unfinished files in its folder (the songs
///   already finished stay).
///
/// # Returns
///
/// How many files were removed.
pub fn remove_partial(folder: &Path, request: &Request, since: SystemTime) -> usize {
    let written_since = |entry: &std::fs::DirEntry| {
        entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|modified| modified >= since)
    };
    let files_in = |dir: &Path| -> Vec<std::fs::DirEntry> {
        std::fs::read_dir(dir)
            .map(|entries| entries.filter_map(Result::ok).collect())
            .unwrap_or_default()
    };
    let doomed: Vec<PathBuf> = match &request.target {
        Target::Song(id) => {
            let song = format!("[{id}]");
            let video = format!("[{id}] (video)");
            let ours = |name: &str| match request.quality {
                Quality::Audio => name.contains(&song) && !name.contains(&video),
                Quality::Video => name.contains(&video),
            };
            files_in(folder)
                .into_iter()
                .filter(|e| ours(&e.file_name().to_string_lossy()) && written_since(e))
                .map(|e| e.path())
                .collect()
        }
        // The album's own folder is one of the folders written to since.
        Target::Playlist(_) => files_in(folder)
            .into_iter()
            .filter(|e| e.path().is_dir() && written_since(e))
            .flat_map(|dir| files_in(&dir.path()))
            .filter(|e| unfinished(&e.file_name().to_string_lossy()) && written_since(e))
            .map(|e| e.path())
            .collect(),
    };
    doomed
        .iter()
        .filter(|path| std::fs::remove_file(path).is_ok())
        .count()
}

/// The page notice while TuneForge fetches or updates its copy of `tool`.
pub fn fetching_message(tool: &str) -> String {
    format!("Getting {tool} for downloads (first time or an update; this takes a moment)...")
}

/// The page notice while `title` downloads (`percent` of the current file;
/// for an album, `item` is which song of how many), with how many
/// downloads wait after it.
pub fn progress_message(
    title: &str,
    quality: Quality,
    percent: f32,
    item: Option<(u32, u32)>,
    waiting: usize,
) -> String {
    let song = item.map_or_else(String::new, |(number, count)| {
        format!("song {number} of {count}, ")
    });
    let more = match waiting {
        0 => String::new(),
        n => format!(" ({n} more waiting)"),
    };
    format!(
        "Downloading \"{title}\" ({}): {song}{percent:.0}%{more}",
        quality.label().to_lowercase()
    )
}

/// The page notice when `title` joins the queue at `place` (1 = next).
pub fn queued_message(title: &str, place: usize) -> String {
    format!("\"{title}\" will download after the current one ({place} in line)")
}

/// The page notice when a download has finished.
pub fn result_message(title: &str, result: &Result<Saved, DownloadError>) -> String {
    match result {
        Ok(Saved { files, ffmpeg }) => {
            let name = |path: &Path| {
                path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                )
            };
            let saved = match files.as_slice() {
                [file] => format!("Saved \"{title}\" as {}", name(file)),
                [first, ..] => format!(
                    "Saved {} songs of \"{title}\" in {}",
                    files.len(),
                    first.parent().map_or_else(String::new, name)
                ),
                [] => format!("Saved \"{title}\""),
            };
            let hint = if *ffmpeg {
                ""
            } else {
                " (install ffmpeg to get .opus/.mp3 and .mp4/.mkv files)"
            };
            format!("{saved}{hint}")
        }
        Err(DownloadError::Cancelled) => format!("Stopped downloading \"{title}\""),
        Err(e) => format!("Could not download \"{title}\": {e}"),
    }
}

/// JavaScript that shows `text` in the page notice (src/toast.js);
/// `sticky` keeps it up until the next one. serde_json output is a safe
/// JavaScript string literal, so the text cannot inject code.
pub fn notice_script(text: &str, sticky: bool) -> String {
    format!(
        "window.__tuneforgeToast?.({}, {sticky});",
        serde_json::Value::from(text)
    )
}

/// Stops a running download from another thread ("Cancel downloads").
/// Clones share the same download (`Arc` is a thread-safe shared pointer).
#[derive(Debug, Clone, Default)]
pub struct Canceller(Arc<CancelState>);

#[derive(Debug, Default)]
struct CancelState {
    cancelled: AtomicBool,
    /// The running yt-dlp's process id.
    running: Mutex<Option<u32>>,
}

impl Canceller {
    /// Stop the download: its yt-dlp, with every program yt-dlp started
    /// (its own second process, ffmpeg), ends now; one not started yet
    /// never starts.
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        let running = self
            .0
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(pid) = *running {
            kill_tree(pid);
        }
    }

    /// Whether [`Canceller::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    /// Note the running yt-dlp (kill it at once if already cancelled).
    fn started(&self, pid: u32) {
        let mut running = self
            .0
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *running = Some(pid);
        if self.is_cancelled() {
            kill_tree(pid);
        }
    }

    /// yt-dlp is done: nothing left to stop.
    fn ended(&self) {
        *self
            .0
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// End process `pid` and every process it started.
#[cfg(windows)]
fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let killed = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    if let Err(e) = killed {
        eprintln!("[downloader] cannot stop yt-dlp: {e}");
    }
}

/// End the process group `pid` leads (yt-dlp is started as a group leader,
/// so the programs it starts are in the group).
#[cfg(unix)]
fn kill_tree(pid: u32) {
    let Ok(group) = i32::try_from(pid) else {
        return;
    };
    // SAFETY: `kill` only sends a signal; a negative id addresses the
    // process group, which is yt-dlp's own (see `run`).
    if unsafe { libc::kill(-group, libc::SIGTERM) } == -1 {
        eprintln!(
            "[downloader] cannot stop yt-dlp: {}",
            io::Error::last_os_error()
        );
    }
}

/// Run `program` with `args` and follow its output (see [`download`]).
/// Separate so tests can run a stand-in program.
fn run(
    program: &Path,
    args: &[OsString],
    cancel: &Canceller,
    mut on_event: impl FnMut(&Event),
) -> Result<Vec<PathBuf>, DownloadError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Windows: TuneForge has no console, so a console program would open a
    // black window of its own. CREATE_NO_WINDOW prevents that.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    // Linux: a process group of its own, so cancelling reaches the programs
    // yt-dlp starts (ffmpeg) too.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    if cancel.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let mut child = command.spawn().map_err(|source| DownloadError::NotFound {
        program: program.display().to_string(),
        source,
    })?;
    cancel.started(child.id());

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

    let mut done = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        // Lines are read as bytes and decoded leniently: a stray byte that is
        // not UTF-8 must not end the download.
        for line in BufReader::new(stdout).split(b'\n') {
            if let Some(event) = parse_line(&String::from_utf8_lossy(&line?)) {
                on_event(&event);
                if let Event::Done(path) = event {
                    done.push(path);
                }
            }
        }
    }
    // Output closed: yt-dlp is ending, so there is nothing left to cancel.
    cancel.ended();
    let status = child.wait()?;
    let last_error = stderr.and_then(|thread| thread.join().ok().flatten());

    if cancel.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    // Files saved count as success even if some songs of an album failed.
    match (done.is_empty(), status.success()) {
        (false, _) => Ok(done),
        (true, true) => Err(DownloadError::Failed(
            "it finished without reporting a file".into(),
        )),
        (true, false) => Err(DownloadError::Failed(
            last_error.unwrap_or_else(|| format!("exit status {status}")),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The arguments for a job, as text.
    fn args_for(quality: Quality, audio_format: AudioFormat, ffmpeg: bool) -> Vec<String> {
        let ffmpeg = if ffmpeg {
            Ffmpeg::Installed
        } else {
            Ffmpeg::Missing
        };
        job_args(&Job {
            quality,
            audio_format,
            ffmpeg,
            cookies: None,
            playlist: false,
        })
    }

    /// The arguments for `job`, as text.
    fn job_args(job: &Job) -> Vec<String> {
        arguments(job, Path::new("/music"), "https://x/watch?v=abc")
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    /// Whether `args` has `option` followed by `value`.
    fn has(args: &[String], option: &str, value: &str) -> bool {
        args.windows(2).any(|w| w[0] == option && w[1] == value)
    }

    #[test]
    fn audio_prefers_opus_and_is_saved_as_the_chosen_type() {
        let opus = args_for(Quality::Audio, AudioFormat::Opus, true);
        assert!(has(&opus, "-f", "ba/b") && has(&opus, "-S", "acodec:opus"));
        assert!(opus.contains(&"-x".to_owned()));
        assert!(has(&opus, "--audio-format", "opus"));
        assert!(has(&opus, "--audio-quality", "0"));
        let mp3 = args_for(Quality::Audio, AudioFormat::Mp3, true);
        assert!(has(&mp3, "--audio-format", "mp3"));

        // Without ffmpeg: the best audio as served, no conversion.
        let plain = args_for(Quality::Audio, AudioFormat::Mp3, false);
        assert!(has(&plain, "-S", "acodec:opus"));
        assert!(!plain.contains(&"-x".to_owned()));
        assert!(!plain.contains(&"--audio-format".to_owned()));
    }

    #[test]
    fn video_sorts_by_quality_then_codec_and_prefers_mp4_then_mkv() {
        let video = args_for(Quality::Video, AudioFormat::Opus, true);
        assert!(!video.contains(&"-f".to_owned()));
        assert!(has(&video, "-S", "res,fps,vcodec,acodec,ext:mp4:m4a"));
        assert!(has(&video, "--merge-output-format", "mp4/mkv"));
        assert!(has(&video, "--remux-video", "webm>mkv"));
        assert!(!video.contains(&"-x".to_owned()));

        let plain = args_for(Quality::Video, AudioFormat::Opus, false);
        assert!(has(&plain, "-S", "res,fps,vcodec,acodec,ext:mp4:m4a"));
        assert!(!plain.contains(&"--merge-output-format".to_owned()));
        assert!(!plain.contains(&"--remux-video".to_owned()));
    }

    #[test]
    fn with_ffmpeg_details_and_cover_are_written_into_the_file() {
        let audio = args_for(Quality::Audio, AudioFormat::Opus, true);
        let video = args_for(Quality::Video, AudioFormat::Opus, true);
        for args in [&audio, &video] {
            assert!(args.contains(&"--embed-metadata".to_owned()));
            assert!(args.contains(&"--embed-thumbnail".to_owned()));
            assert!(has(args, "--convert-thumbnails", "jpg"));
            assert!(has(args, "--parse-metadata", ":(?P<meta_description>)"));
        }
        // Only audio gets a square cover.
        assert!(audio.iter().any(|a| a.contains("crop=")));
        assert!(!video.iter().any(|a| a.contains("crop=")));
        // Without ffmpeg none of it (yt-dlp would fail).
        let plain = args_for(Quality::Audio, AudioFormat::Opus, false);
        assert!(!plain.contains(&"--embed-metadata".to_owned()));
        assert!(!plain.iter().any(|a| a.contains("crop=")));
    }

    #[test]
    fn tuneforges_own_ffmpeg_is_passed_to_yt_dlp() {
        let own = job_args(&Job {
            quality: Quality::Video,
            audio_format: AudioFormat::Opus,
            ffmpeg: Ffmpeg::At(PathBuf::from("/data/tuneforge/ffmpeg")),
            cookies: Some(PathBuf::from("/data/tuneforge/cookies-1.txt")),
            playlist: false,
        });
        assert!(has(&own, "--ffmpeg-location", "/data/tuneforge/ffmpeg"));
        assert!(has(&own, "--cookies", "/data/tuneforge/cookies-1.txt"));
        assert!(
            !args_for(Quality::Audio, AudioFormat::Opus, true).contains(&"--cookies".to_owned())
        );
        assert!(has(&own, "--merge-output-format", "mp4/mkv"));
        let installed = args_for(Quality::Video, AudioFormat::Opus, true);
        assert!(!installed.contains(&"--ffmpeg-location".to_owned()));
    }

    #[test]
    fn common_arguments_and_file_names() {
        let audio = args_for(Quality::Audio, AudioFormat::Opus, true);
        let video = args_for(Quality::Video, AudioFormat::Opus, true);
        // Different names, so one never stands in for the other.
        assert!(has(&audio, "-o", "%(title)s [%(id)s].%(ext)s"));
        assert!(has(&video, "-o", "%(title)s [%(id)s] (video).%(ext)s"));
        for args in [&audio, &video] {
            assert!(args.contains(&"--no-playlist".to_owned()));
            assert!(has(args, "--encoding", "utf-8"));
            assert!(has(args, "-P", "/music"));
            assert_eq!(
                args.last().map(String::as_str),
                Some("https://x/watch?v=abc")
            );
        }
    }

    /// Progress without an album position.
    fn progress(percent: f32) -> Event {
        Event::Progress {
            percent,
            item: None,
        }
    }

    #[test]
    fn a_playlist_is_downloaded_whole_into_its_own_folder() {
        let args = job_args(&Job {
            quality: Quality::Audio,
            audio_format: AudioFormat::Opus,
            ffmpeg: Ffmpeg::Installed,
            cookies: None,
            playlist: true,
        });
        assert!(args.contains(&"--yes-playlist".to_owned()));
        assert!(args.contains(&"-i".to_owned()));
        assert!(!args.contains(&"--no-playlist".to_owned()));
        assert!(has(
            &args,
            "-o",
            "%(playlist_title)s/%(playlist_index)02d - %(title)s [%(id)s].%(ext)s"
        ));
        assert_eq!(
            playlist_url("OLAK5uy_x"),
            "https://music.youtube.com/playlist?list=OLAK5uy_x"
        );
    }

    #[test]
    fn progress_and_done_lines_are_understood() {
        assert_eq!(
            parse_line("tuneforge-progress  45.3% NA NA"),
            Some(progress(45.3))
        );
        assert_eq!(
            parse_line("tuneforge-progress 100.0%\r"),
            Some(progress(100.0))
        );
        assert_eq!(
            parse_line("tuneforge-progress  12.0% 3 25"),
            Some(Event::Progress {
                percent: 12.0,
                item: Some((3, 25)),
            })
        );
        assert_eq!(parse_line("tuneforge-progress N/A"), None);
        assert_eq!(
            parse_line("tuneforge-done /music/Song [abc].m4a"),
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
            progress_message("Song", Quality::Audio, 45.6, None, 0),
            "Downloading \"Song\" (best audio only): 46%"
        );
        assert_eq!(
            progress_message("Song", Quality::Video, 3.0, None, 2),
            "Downloading \"Song\" (best video and audio): 3% (2 more waiting)"
        );
        assert_eq!(
            progress_message("Album", Quality::Audio, 50.0, Some((3, 12)), 0),
            "Downloading \"Album\" (best audio only): song 3 of 12, 50%"
        );
        assert_eq!(
            queued_message("Song", 1),
            "\"Song\" will download after the current one (1 in line)"
        );
        assert_eq!(
            result_message("Song", &Err(DownloadError::Cancelled)),
            "Stopped downloading \"Song\""
        );
        let saved = |ffmpeg| {
            Ok(Saved {
                files: vec![PathBuf::from("/music/Song [abc].opus")],
                ffmpeg,
            })
        };
        let album = Ok(Saved {
            files: vec![
                PathBuf::from("/music/Album/01 - A [a].opus"),
                PathBuf::from("/music/Album/02 - B [b].opus"),
            ],
            ffmpeg: true,
        });
        assert_eq!(
            result_message("Album", &album),
            "Saved 2 songs of \"Album\" in Album"
        );
        assert_eq!(
            result_message("Song", &saved(true)),
            "Saved \"Song\" as Song [abc].opus"
        );
        assert!(
            result_message("Song", &saved(false))
                .ends_with("(install ffmpeg to get .opus/.mp3 and .mp4/.mkv files)")
        );
        let failed = Err(DownloadError::Failed("ERROR: Video unavailable".into()));
        assert_eq!(
            result_message("Song", &failed),
            "Could not download \"Song\": yt-dlp failed: ERROR: Video unavailable"
        );
        assert_eq!(
            notice_script("a \"quoted\" </script>", true),
            r#"window.__tuneforgeToast?.("a \"quoted\" </script>", true);"#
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
            "echo tuneforge-progress 50.0%& echo noise& echo tuneforge-done out.m4a"
        } else {
            "echo 'tuneforge-progress 50.0%'; echo noise; echo 'tuneforge-done out.m4a'"
        });
        let mut seen = Vec::new();

        let files = run(program, &args, &Canceller::default(), |e| {
            seen.push(e.clone())
        })
        .expect("success");

        assert_eq!(files, [PathBuf::from("out.m4a")]);
        assert_eq!(
            seen,
            [progress(50.0), Event::Done(PathBuf::from("out.m4a"))]
        );
    }

    #[test]
    fn cancelling_stops_yt_dlp_and_what_it_started() {
        // A stand-in that would run for 30 s, through a child program.
        let (program, args) = shell(if cfg!(windows) {
            "ping -n 30 127.0.0.1 >nul & echo tuneforge-done late.m4a"
        } else {
            "sleep 30; echo 'tuneforge-done late.m4a'"
        });
        let cancel = Canceller::default();
        let remote = cancel.clone();
        let started = std::time::Instant::now();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            remote.cancel();
        });

        let result = run(program, &args, &cancel, |_| {});

        stopper.join().expect("stopper");
        assert!(
            matches!(result, Err(DownloadError::Cancelled)),
            "{result:?}"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        // Cancelled before the start: yt-dlp never runs.
        assert!(matches!(
            run(program, &args, &cancel, |_| {}),
            Err(DownloadError::Cancelled)
        ));
    }

    #[test]
    fn a_cancelled_download_leaves_nothing_behind_but_older_files_stay() {
        let folder = std::env::temp_dir().join(format!("tuneforge-partial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("folder");
        let write = |name: &str| std::fs::write(folder.join(name), b"x").expect("write");
        // Finished earlier.
        write("Song [abc].opus");
        let since = SystemTime::now();
        std::thread::sleep(std::time::Duration::from_millis(50));
        // This (video) download's leftovers, and files that are not its own.
        write("Song [abc] (video).f399.mp4.part");
        write("Song [abc] (video).jpg");
        write("Other [xyz] (video).mp4.part");
        let request = Request {
            title: "Song".into(),
            target: Target::Song("abc".into()),
            quality: Quality::Video,
        };

        assert_eq!(remove_partial(&folder, &request, since), 2);

        let mut left: Vec<String> = std::fs::read_dir(&folder)
            .expect("folder")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["Other [xyz] (video).mp4.part", "Song [abc].opus"]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn the_age_check_points_to_the_sign_in() {
        // Arrange: yt-dlp's last error line for an age-restricted song.
        let age_line = "ERROR: [youtube] abc: Sign in to confirm your age. This video may be \
                        inappropriate for some users.";
        let failed = || DownloadError::Failed(age_line.into());

        // Act
        let without = with_age_check(failed(), false);
        let with = with_age_check(failed(), true);
        let other = with_age_check(
            DownloadError::Failed("ERROR: Video unavailable".into()),
            false,
        );

        // Assert
        assert!(matches!(
            without,
            DownloadError::AgeCheck { signed_in: false }
        ));
        assert!(
            result_message("Song", &Err(without))
                .ends_with("turn on Settings > Downloads > Download with my YouTube Music sign-in")
        );
        assert!(matches!(with, DownloadError::AgeCheck { signed_in: true }));
        assert!(with.to_string().contains("verified as 18 or older"));
        assert!(matches!(other, DownloadError::Failed(m) if m.contains("Video unavailable")));
    }

    #[test]
    fn failures_carry_the_last_error_line() {
        let (program, args) = shell(if cfg!(windows) {
            "echo ERROR: Video unavailable 1>&2& exit 1"
        } else {
            "echo 'ERROR: Video unavailable' >&2; exit 1"
        });
        let error = run(program, &args, &Canceller::default(), |_| {}).expect_err("fails");
        assert!(
            matches!(&error, DownloadError::Failed(m) if m.contains("Video unavailable")),
            "{error}"
        );

        let missing = run(
            Path::new("tuneforge-no-such-program"),
            &[],
            &Canceller::default(),
            |_| {},
        )
        .expect_err("missing");
        assert!(matches!(missing, DownloadError::NotFound { .. }));
    }
}
