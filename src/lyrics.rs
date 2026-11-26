//! Synced lyrics: finding them (LRCLib) and parsing them (LRC format).
//!
//! ORIGIN: the "synced-lyrics" plugin. Its search code runs in the
//! renderer bundle (`dist/renderer/youtube-music.iife.js`, class `j_e` =
//! the LRCLib provider, object `A_e` = the LRC parser). Its main-process part
//! (`dist/main/synced-lyrics-*.js`) only proxies `fetch` so the page can
//! reach other websites without CORS errors.
//!
//! DESIGN CHOICE: here the search runs in **Rust**, on a background thread,
//! instead of in the page. Rust is not subject to CORS, so no proxy is needed,
//! and the matching logic can be unit-tested (see the tests at the bottom). The
//! page script (src/synced_lyrics.js) only *displays* the result. main.rs
//! starts a search whenever the song changes and hands the result to the page.
//!
//! PROVIDERS: only LRCLib (<https://lrclib.net>, a free, open lyrics database
//! with time-synced lyrics) is ported. The original also had:
//! * "YTMusic": sends requests through a third-party proxy server
//!   (`ytmbrowseproxy.zvz.be`), which would share your listening with that
//!   server. Not ported. Instead, when LRCLib has nothing, YouTube Music's own
//!   lyrics stay visible in the Lyrics tab.
//! * "MusixMatch": relies on an unofficial desktop-app token scheme. Not ported.
//! * "LyricsGenius": scrapes genius.com pages, and has no time sync. Not ported.
//!
//! TESTING: [`search`] talks to LRCLib through the [`LrcLibClient`] trait.
//! The app passes [`HttpLrcLib`]; the tests pass a fake that returns canned
//! results, so the search strategy is tested offline.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use std::time::Duration;

/// One line of lyrics with its timing.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    /// When the line starts, in milliseconds from the start of the song.
    /// Signed because an LRC `[offset:...]` tag can push it below zero.
    pub time_ms: i64,
    /// How long until the next line. `None` for the last line (the
    /// original uses `Infinity`).
    pub duration_ms: Option<i64>,
    /// The words. Empty for instrumental gaps; the page shows a placeholder
    /// (`defaultTextString`, "♪" by default) instead.
    pub text: String,
}

/// Lyrics found for a song, as sent to the page.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    /// Which provider found them (always "LRCLib" in this port).
    pub source: &'static str,
    /// Title of the *matched* entry, which may differ slightly from what
    /// is playing. The page shows it so you can spot a mismatch.
    pub title: String,
    /// Artists of the matched entry, split on `&` and `,`.
    pub artists: Vec<String>,
    /// Time-synced lines, if the provider has them.
    pub lines: Option<Vec<LyricLine>>,
    /// Plain (unsynced) text, used when there are no synced lines.
    pub plain: Option<String>,
}

/// What to search for. Built from [`crate::song_info::SongInfo`].
#[derive(Debug, Clone)]
pub struct LyricsQuery {
    /// Cleaned-up song title.
    pub title: String,
    /// Another title YouTube lists for the song (e.g. in another language).
    pub alternative_title: Option<String>,
    /// Cleaned-up artist name (may name several artists).
    pub artist: String,
    /// Album name, when YouTube knows it.
    pub album: Option<String>,
    /// Song length in seconds, used to pick the right version of a song.
    pub duration_secs: f64,
    /// YouTube's tags for the video. Used as a fallback when the artist name
    /// does not match (e.g. a channel name vs. the real artist).
    pub tags: Vec<String>,
}

// =============================================================================
// LRC parser — port of `A_e.parse` from the renderer bundle.
//
// The LRC format looks like this:
//
//   [ar: Daft Punk]          <- a "tag" (metadata), ignored except [offset:]
//   [offset: +250]           <- shift every line by 250 ms
//   [00:12.34]Some words     <- line starting at 0 min 12.34 s
//   [00:15.00][01:15.00]Chorus line   <- one line used at two times
//   [00:20.00]<00:20.00> word <00:20.50> by <00:21.00> word   <- "enhanced" LRC
// =============================================================================

// `LazyLock` compiles each regex once, on first use (like a module-level
// `re.compile(...)` in Python, but deferred until it is needed).

/// `[mm:ss.xx]` at the start of a line.
static TIMESTAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[(\d+):(\d+)\.(\d+)\]").expect("static regex is valid"));
/// `[tag: value]` metadata line.
static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[(\w+):\s*(.+?)\s*\]$").expect("static regex is valid"));
/// `<mm:ss.xx> word` inside an enhanced-LRC line.
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(\d+):(\d+)\.(\d+)> *(\w+)").expect("static regex is valid"));

/// Convert the three captured numbers to milliseconds.
///
/// The fraction is read as milliseconds after padding to 3 digits, like the
/// original (`"34".padEnd(3, "0")` → 340 ms). DIFFERENCE: digits beyond the
/// third are dropped; the original would read "1234" as 1234 ms.
fn to_ms(minutes: &str, seconds: &str, fraction: &str) -> i64 {
    let frac: String = fraction.chars().chain("000".chars()).take(3).collect();
    let n = |s: &str| s.parse::<i64>().unwrap_or(0);
    n(minutes) * 60_000 + n(seconds) * 1_000 + n(&frac)
}

/// Parse LRC text into time-sorted lines.
///
/// # Arguments
///
/// * `text` - LRC file contents
///
/// # Returns
///
/// The lines sorted by start time, each with its duration until the next
/// line. If the first line starts after 0.3 s, an empty intro line at 0 is
/// added. Lines that are not lyrics (metadata tags, junk) are skipped.
///
/// # Examples
///
/// ```
/// let lines = perry::lyrics::parse_lrc("[00:00.10]Hello\n[00:01.00]World");
/// assert_eq!(lines[0].text, "Hello");
/// assert_eq!(lines[0].duration_ms, Some(900));
/// assert_eq!(lines[1].duration_ms, None);
/// ```
pub fn parse_lrc(text: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    let mut offset_ms = 0_i64;

    for raw in text.lines() {
        let mut line = raw.trim();
        if !line.starts_with('[') {
            continue;
        }

        // Collect every leading timestamp: "[00:15.00][01:15.00]text".
        let mut times = Vec::new();
        while let Some(c) = TIMESTAMP.captures(line) {
            times.push(to_ms(&c[1], &c[2], &c[3]));
            line = &line[c[0].len()..];
        }

        if times.is_empty() {
            // Not a lyric line: maybe a "[tag: value]" metadata line.
            if let Some(c) = TAG.captures(line)
                && &c[1] == "offset"
            {
                offset_ms = c[2].trim_start_matches('+').parse().unwrap_or(0);
            }
            continue;
        }

        // Enhanced LRC: keep just the words, drop the per-word timestamps.
        let mut text = line.trim().to_owned();
        let words: Vec<&str> = WORD
            .captures_iter(&text)
            .filter_map(|c| c.get(4).map(|m| m.as_str()))
            .collect();
        if !words.is_empty() {
            text = words.join(" ");
        }

        for time_ms in times {
            lines.push(LyricLine {
                time_ms,
                duration_ms: None,
                text: text.clone(),
            });
        }
    }

    lines.sort_by_key(|l| l.time_ms);

    // Apply the offset to every line, then compute durations.
    // DIFFERENCE: the original applied the offset while computing durations,
    // so every duration came out short by the offset.
    for l in &mut lines {
        l.time_ms += offset_ms;
    }
    for i in 0..lines.len().saturating_sub(1) {
        lines[i].duration_ms = Some(lines[i + 1].time_ms - lines[i].time_ms);
    }

    // Original: if the first line starts after 0.3 s, add an empty line at
    // 0 so the intro shows the placeholder ("♪") instead of nothing.
    if let Some(first) = lines.first()
        && first.time_ms > 300
    {
        let gap = first.time_ms;
        lines.insert(
            0,
            LyricLine {
                time_ms: 0,
                duration_ms: Some(gap),
                text: String::new(),
            },
        );
    }
    lines
}

// =============================================================================
// LRCLib search — port of the `j_e` class.
// =============================================================================

const LRCLIB_SEARCH: &str = "https://lrclib.net/api/search";

/// A search result from LRCLib's `/api/search` (only the fields we use).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LrcLibEntry {
    /// Song title.
    pub track_name: String,
    /// Artist(s), e.g. `"Daft Punk & Pharrell Williams"`.
    pub artist_name: String,
    /// Length in seconds.
    #[serde(default)]
    pub duration: f64,
    /// LRCLib marks songs without words as instrumental.
    #[serde(default)]
    pub instrumental: bool,
    /// Time-synced lyrics in LRC format.
    pub synced_lyrics: Option<String>,
    /// Lyrics without timing.
    pub plain_lyrics: Option<String>,
}

/// Why a lyrics search failed.
#[derive(Debug, thiserror::Error)]
pub enum LyricsError {
    /// The HTTP request failed (network, timeout or an error status).
    #[error("LRCLib request failed: {0}")]
    Request(#[source] ureq::Error),
    /// LRCLib answered, but not with the JSON we expect.
    #[error("LRCLib returned unexpected data: {0}")]
    BadData(#[source] ureq::Error),
}

/// Something that can run an LRCLib `/api/search` query.
///
/// [`HttpLrcLib`] is the real client; tests use a fake. A trait is Rust's
/// version of a Python protocol / abstract base class.
pub trait LrcLibClient {
    /// Run one search with these query-string parameters.
    ///
    /// # Errors
    ///
    /// Returns a [`LyricsError`] when the request or its decoding fails.
    fn search(&self, params: &[(&str, &str)]) -> Result<Vec<LrcLibEntry>, LyricsError>;
}

/// Split "A & B, C" into ["A", "B", "C"], like the original's `split(/[&,]/g)`.
fn split_artists(s: &str) -> Vec<String> {
    s.split(['&', ','])
        .map(|a| a.trim().to_lowercase())
        .collect()
}

/// Best Jaro-Winkler similarity (0.0–1.0) between any name in `a` and any in `b`.
///
/// The original uses the `@skyra/jaro-winkler` package. `strsim::jaro_winkler`
/// is the same standard algorithm. The original compares both orders
/// (a,b) and (b,a); the measure is symmetric, so one order is enough.
fn best_similarity(a: &[String], b: &[String]) -> f64 {
    a.iter()
        .flat_map(|x| b.iter().map(move |y| strsim::jaro_winkler(x, y)))
        .fold(0.0, f64::max)
}

/// Pick the right entry from LRCLib's results. Pure logic, no network, so
/// it can be tested. Port of the second half of `j_e.search`.
///
/// Returns `None` when no entry is a close enough match.
///
/// 1. Keep entries whose **artist** is more than 90% similar to ours. If not,
///    try YouTube's **tags** instead of our artist name (e.g. the uploader is a
///    label channel, but a tag names the real artist).
/// 2. Of those, take the one whose **length** is closest to the song's.
/// 3. Reject it if the lengths differ by more than **15 s** (probably a
///    different version) or it is marked **instrumental**.
pub fn choose_best(results: &[LrcLibEntry], q: &LyricsQuery) -> Option<Lyrics> {
    const MIN_SIMILARITY: f64 = 0.9;
    const MAX_DURATION_DIFF_SECS: f64 = 15.0;

    let our_artists = split_artists(&q.artist);
    // Tags other than the artist name itself.
    let tags: Vec<String> = q
        .tags
        .iter()
        .map(|t| t.to_lowercase())
        .filter(|t| *t != q.artist.to_lowercase())
        .collect();

    let mut matches: Vec<&LrcLibEntry> = results
        .iter()
        .filter(|entry| {
            let their_artists = split_artists(&entry.artist_name);
            let mut score = best_similarity(&our_artists, &their_artists);
            if score <= MIN_SIMILARITY && !tags.is_empty() {
                score = score.max(best_similarity(&tags, &their_artists));
            }
            score > MIN_SIMILARITY
        })
        .collect();

    let diff = |e: &LrcLibEntry| (e.duration - q.duration_secs).abs();
    matches.sort_by(|a, b| diff(a).total_cmp(&diff(b)));

    let best = matches.first()?;
    if diff(best) > MAX_DURATION_DIFF_SECS || best.instrumental {
        return None;
    }
    // Treat empty strings like missing lyrics.
    let synced = best
        .synced_lyrics
        .as_deref()
        .filter(|s| !s.trim().is_empty());
    let plain = best
        .plain_lyrics
        .as_deref()
        .filter(|s| !s.trim().is_empty());
    if synced.is_none() && plain.is_none() {
        return None;
    }
    Some(Lyrics {
        source: "LRCLib",
        title: best.track_name.clone(),
        artists: best
            .artist_name
            .split(['&', ','])
            .map(|a| a.trim().to_owned())
            .collect(),
        lines: synced.map(parse_lrc),
        plain: plain.map(str::to_owned),
    })
}

/// HTTP client shared by all searches: 10 s timeout and a User-Agent naming
/// this app, which LRCLib asks API clients to send.
static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION"),
            " (desktop YouTube Music client)"
        ))
        .build()
        .into()
});

/// Whether a failed request is worth retrying: a server error (5xx;
/// LRCLib sometimes answers 503 under load) or a network problem. Client
/// errors (4xx) and bad data would just fail again.
fn is_temporary(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::StatusCode(code) => *code >= 500,
        ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::ConnectionFailed => true,
        _ => false,
    }
}

/// The real LRCLib client: HTTPS to lrclib.net. Each request is retried
/// once after a short pause if it fails in a temporary way.
#[derive(Debug, Clone, Copy, Default)]
pub struct HttpLrcLib;

impl LrcLibClient for HttpLrcLib {
    fn search(&self, params: &[(&str, &str)]) -> Result<Vec<LrcLibEntry>, LyricsError> {
        const ATTEMPTS: u32 = 2;
        const RETRY_DELAY: Duration = Duration::from_millis(1500);

        let mut attempt = 1;
        loop {
            let result = AGENT
                .get(LRCLIB_SEARCH)
                .query_pairs(params.iter().copied())
                .call();
            match result {
                Ok(mut response) => {
                    return response
                        .body_mut()
                        .read_json::<Vec<LrcLibEntry>>()
                        .map_err(LyricsError::BadData);
                }
                Err(e) if is_temporary(&e) && attempt < ATTEMPTS => {
                    attempt += 1;
                    std::thread::sleep(RETRY_DELAY);
                }
                Err(e) => return Err(LyricsError::Request(e)),
            }
        }
    }
}

/// Search LRCLib for `q`. **Blocking** (network), so call it from a
/// background thread.
///
/// # Arguments
///
/// * `client` - How to reach LRCLib ([`HttpLrcLib`] in the app)
/// * `q` - The song to find
/// * `show_inexact` - `showLyricsEvenIfInexact`: when the exact artist +
///   title search finds nothing, also try a looser free-text search
///
/// # Returns
///
/// `Ok(Some(..))` with the best match, or `Ok(None)` when the search worked
/// but nothing suitable was found.
///
/// # Errors
///
/// Returns the first [`LyricsError`] from `client`.
pub fn search(
    client: &impl LrcLibClient,
    q: &LyricsQuery,
    show_inexact: bool,
) -> Result<Option<Lyrics>, LyricsError> {
    // 1. Exact search by artist + title (+ album when known).
    let mut params = vec![
        ("artist_name", q.artist.as_str()),
        ("track_name", q.title.as_str()),
    ];
    if let Some(album) = q.album.as_deref().filter(|a| !a.is_empty()) {
        params.push(("album_name", album));
    }
    let mut results = client.search(&params)?;

    if results.is_empty() {
        if !show_inexact {
            return Ok(None);
        }
        // 2. Free-text search for the alternative title (or the title).
        let first = q
            .alternative_title
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or(&q.title);
        results = client.search(&[("q", first)])?;
        // 3. If that was the alternative title and found nothing, try the title.
        if results.is_empty() && first != q.title {
            results = client.search(&[("q", q.title.as_str())])?;
        }
    }
    Ok(choose_best(&results, q))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn line(time_ms: i64, duration_ms: Option<i64>, text: &str) -> LyricLine {
        LyricLine {
            time_ms,
            duration_ms,
            text: text.into(),
        }
    }

    #[test]
    fn parses_basic_lrc() {
        let lrc = "[ar: Someone]\n[00:01.50]First\n[00:04.00]Second\n";
        assert_eq!(
            parse_lrc(lrc),
            vec![
                line(0, Some(1500), ""),
                line(1500, Some(2500), "First"),
                line(4000, None, "Second")
            ]
        );
    }

    #[test]
    fn no_intro_line_when_lyrics_start_immediately() {
        assert_eq!(parse_lrc("[00:00.20]Go")[0], line(200, None, "Go"));
    }

    #[test]
    fn repeated_timestamps_and_sorting() {
        let lines = parse_lrc("[00:00.10]A\n[00:00.30][00:00.20]Chorus");
        let texts: Vec<_> = lines.iter().map(|l| (l.time_ms, l.text.as_str())).collect();
        assert_eq!(texts, vec![(100, "A"), (200, "Chorus"), (300, "Chorus")]);
    }

    #[test]
    fn offset_tag_shifts_lines() {
        let lines = parse_lrc("[offset:+100]\n[00:00.10]A\n[00:00.20]B");
        assert_eq!(lines, vec![line(200, Some(100), "A"), line(300, None, "B")]);
    }

    #[test]
    fn fraction_digits() {
        assert_eq!(to_ms("01", "02", "5"), 62_500);
        assert_eq!(to_ms("00", "00", "34"), 340);
        assert_eq!(to_ms("00", "00", "345"), 345);
        assert_eq!(to_ms("00", "00", "3456"), 345);
    }

    #[test]
    fn enhanced_lrc_keeps_words_only() {
        let lines = parse_lrc("[00:00.10]<00:00.10> hello <00:00.50> world");
        assert_eq!(lines[0].text, "hello world");
    }

    fn entry(artist: &str, duration: f64, synced: Option<&str>) -> LrcLibEntry {
        LrcLibEntry {
            track_name: "Song".into(),
            artist_name: artist.into(),
            duration,
            instrumental: false,
            synced_lyrics: synced.map(Into::into),
            plain_lyrics: Some("plain".into()),
        }
    }

    fn query(artist: &str, duration: f64) -> LyricsQuery {
        LyricsQuery {
            title: "Song".into(),
            alternative_title: None,
            artist: artist.into(),
            album: None,
            duration_secs: duration,
            tags: vec![],
        }
    }

    #[test]
    fn picks_closest_duration_among_matching_artists() {
        let results = [
            entry("Daft Punk", 300.0, Some("[00:01.00]long")),
            entry("Daft Punk", 245.0, Some("[00:01.00]right")),
            entry("Someone Else", 244.0, Some("[00:01.00]wrong artist")),
        ];
        let got = choose_best(&results, &query("Daft Punk", 244.0)).unwrap();
        assert_eq!(got.lines.unwrap().last().unwrap().text, "right");
    }

    #[test]
    fn rejects_far_durations_and_instrumentals() {
        assert!(
            choose_best(
                &[entry("Daft Punk", 200.0, None)],
                &query("Daft Punk", 244.0)
            )
            .is_none()
        );
        let mut inst = entry("Daft Punk", 244.0, None);
        inst.instrumental = true;
        assert!(choose_best(&[inst], &query("Daft Punk", 244.0)).is_none());
    }

    #[test]
    fn matches_featured_artists_and_falls_back_to_tags() {
        // "A & B" on LRCLib vs "A" on YouTube: one name matches.
        assert!(
            choose_best(
                &[entry("Daft Punk & Pharrell", 244.0, None)],
                &query("Daft Punk", 244.0)
            )
            .is_some()
        );
        // Uploader is a label channel, but a tag names the artist.
        let mut q = query("Big Label Records", 244.0);
        q.tags = vec!["Daft Punk".into()];
        assert!(choose_best(&[entry("Daft Punk", 244.0, None)], &q).is_some());
    }

    /// Real request to lrclib.net. Skipped by `cargo test`; run it with
    /// `cargo test -- --ignored` to check the API still works.
    #[test]
    #[ignore = "needs network access"]
    fn live_lrclib_search() {
        let q = LyricsQuery {
            title: "Get Lucky".into(),
            alternative_title: None,
            artist: "Daft Punk".into(),
            album: None,
            duration_secs: 369.0,
            tags: vec![],
        };
        let found = search(&HttpLrcLib, &q, true)
            .expect("request failed")
            .expect("no lyrics found");
        let lines = found.lines.expect("expected synced lyrics");
        assert!(lines.len() > 10, "suspiciously few lines: {}", lines.len());
        assert!(lines.windows(2).all(|w| w[0].time_ms <= w[1].time_ms));
    }

    /// Fake LRCLib: answers each call with the next canned result and
    /// records the parameters it was called with.
    struct FakeLrcLib {
        replies: RefCell<Vec<Result<Vec<LrcLibEntry>, LyricsError>>>,
        calls: RefCell<Vec<Vec<(String, String)>>>,
    }

    impl FakeLrcLib {
        fn new(mut replies: Vec<Result<Vec<LrcLibEntry>, LyricsError>>) -> Self {
            replies.reverse(); // so `pop()` returns them in order
            Self {
                replies: RefCell::new(replies),
                calls: RefCell::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<Vec<(String, String)>> {
            self.calls.borrow().clone()
        }
    }

    impl LrcLibClient for FakeLrcLib {
        fn search(&self, params: &[(&str, &str)]) -> Result<Vec<LrcLibEntry>, LyricsError> {
            self.calls.borrow_mut().push(pairs(params));
            self.replies
                .borrow_mut()
                .pop()
                .expect("test made more LRCLib calls than it set up")
        }
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn exact_search_sends_artist_title_and_album() {
        let fake = FakeLrcLib::new(vec![Ok(vec![entry(
            "Daft Punk",
            244.0,
            Some("[00:01.00]x"),
        )])]);
        let mut q = query("Daft Punk", 244.0);
        q.album = Some("RAM".into());

        let found = search(&fake, &q, true).expect("search ok");

        assert!(found.is_some());
        assert_eq!(
            fake.calls(),
            vec![pairs(&[
                ("artist_name", "Daft Punk"),
                ("track_name", "Song"),
                ("album_name", "RAM")
            ])]
        );
    }

    #[test]
    fn no_exact_hit_and_no_inexact_stops_after_one_call() {
        let fake = FakeLrcLib::new(vec![Ok(vec![])]);

        let found = search(&fake, &query("Daft Punk", 244.0), false).expect("search ok");

        assert!(found.is_none());
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn inexact_tries_alternative_title_then_title() {
        let fake = FakeLrcLib::new(vec![
            Ok(vec![]),
            Ok(vec![]),
            Ok(vec![entry("Daft Punk", 244.0, Some("[00:01.00]x"))]),
        ]);
        let mut q = query("Daft Punk", 244.0);
        q.alternative_title = Some("Alt".into());

        let found = search(&fake, &q, true).expect("search ok");

        assert!(found.is_some());
        let calls = fake.calls();
        assert_eq!(calls[1], pairs(&[("q", "Alt")]));
        assert_eq!(calls[2], pairs(&[("q", "Song")]));
    }

    #[test]
    fn inexact_without_alternative_title_searches_title_once() {
        let fake = FakeLrcLib::new(vec![Ok(vec![]), Ok(vec![])]);

        let found = search(&fake, &query("Daft Punk", 244.0), true).expect("search ok");

        assert!(found.is_none());
        let calls = fake.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1], pairs(&[("q", "Song")]));
    }

    #[test]
    fn client_errors_are_returned() {
        let fake = FakeLrcLib::new(vec![Err(LyricsError::Request(
            ureq::Error::ConnectionFailed,
        ))]);

        let err = search(&fake, &query("Daft Punk", 244.0), true).expect_err("should fail");

        assert!(err.to_string().starts_with("LRCLib request failed"));
    }

    #[test]
    fn temporary_errors_are_classified() {
        assert!(is_temporary(&ureq::Error::StatusCode(503)));
        assert!(is_temporary(&ureq::Error::ConnectionFailed));
        assert!(!is_temporary(&ureq::Error::StatusCode(404)));
    }

    #[test]
    fn plain_only_result() {
        let got = choose_best(
            &[entry("Daft Punk", 244.0, None)],
            &query("Daft Punk", 244.0),
        )
        .unwrap();
        assert!(got.lines.is_none());
        assert_eq!(got.plain.as_deref(), Some("plain"));
    }
}
