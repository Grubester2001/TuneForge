//! YouTube Music's own lyrics, as a second lyrics provider after LRCLib.
//!
//! ORIGIN: the "YTMusic" provider of the synced-lyrics plugin
//! (`providers/YTMusic.ts`). It asks YouTube Music for the song's "Lyrics"
//! tab (`/next`), then for that tab's contents (`/browse`) as the Android
//! YouTube Music app does (client 26), which is the client that gets
//! time-synced lyrics. Many songs only have plain text; that is shown then.
//!
//! DIFFERENCE: the original sent the `/browse` request through a
//! third-party proxy server (`ytmbrowseproxy.zvz.be`), which saw every song
//! you looked up. Here both requests go straight to `music.youtube.com`
//! from Rust, anonymously (no cookies), so no one else is involved.
//!
//! [`search_all`] combines both providers: LRCLib first; YouTube Music
//! when LRCLib has nothing, or has only plain text while YouTube Music has
//! synced lyrics.

use crate::lyrics::{self, LrcLibClient, LyricLine, Lyrics, LyricsError, LyricsQuery};
use serde_json::{Value, json};

/// YouTube Music's internal API.
const API: &str = "https://music.youtube.com/youtubei/v1/";
/// The Android YouTube Music app's client name and version (from the
/// original): the client that gets time-synced lyrics.
const CLIENT_NAME: &str = "26";
const CLIENT_VERSION: &str = "7.01.05";

/// Something that can call YouTube Music's API. [`HttpYouTube`] in the app,
/// a fake in the tests.
pub trait YouTubeClient {
    /// POST `body` to the `endpoint` (`"next"`, `"browse"`).
    ///
    /// # Errors
    ///
    /// Returns a [`LyricsError`] when the request or its JSON fails.
    fn post(&self, endpoint: &str, body: &Value) -> Result<Value, LyricsError>;
}

/// The real API, via the app's shared HTTP client (no cookies).
#[derive(Debug, Clone, Copy, Default)]
pub struct HttpYouTube;

impl YouTubeClient for HttpYouTube {
    fn post(&self, endpoint: &str, body: &Value) -> Result<Value, LyricsError> {
        crate::http::AGENT
            .post(format!("{API}{endpoint}?prettyPrint=false"))
            .send_json(body)
            .map_err(LyricsError::Request)?
            .body_mut()
            .read_json()
            .map_err(LyricsError::BadData)
    }
}

fn context() -> Value {
    json!({ "client": { "clientName": CLIENT_NAME, "clientVersion": CLIENT_VERSION } })
}

/// The `browseId` of the "Lyrics" tab in a `/next` reply, if the song has one.
fn lyrics_browse_id(next: &Value) -> Option<&str> {
    next.pointer("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs")?
        .as_array()?
        .iter()
        .filter_map(|tab| tab.pointer("/tabRenderer/endpoint/browseEndpoint"))
        .find(|endpoint| {
            endpoint
                .pointer("/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
                == Some(&json!("MUSIC_PAGE_TYPE_TRACK_LYRICS"))
        })?
        .get("browseId")?
        .as_str()
}

/// Join the `text` of every run in `runs`.
fn runs_text(runs: Option<&Value>) -> Option<String> {
    let runs = runs?.as_array()?;
    Some(
        runs.iter()
            .filter_map(|r| r["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// A millisecond value, sent by YouTube as a string.
fn millis(value: &Value) -> Option<i64> {
    value.as_str()?.parse().ok()
}

/// The lyrics in a `/browse` reply for the "Lyrics" tab. Port of the
/// parsing in `YTMusic.search` (the reply has several possible shapes).
fn parse_lyrics(browse: &Value, title: &str, artist: &str) -> Option<Lyrics> {
    let contents = browse.get("contents")?;
    let timed = contents
        .pointer("/elementRenderer/newElement/type/componentType/model/timedLyricsModel/lyricsData/timedLyricsData")
        .and_then(Value::as_array)
        .filter(|lines| !lines.is_empty());

    // Synced only if the lines carry times.
    let synced: Option<Vec<LyricLine>> = timed
        .filter(|lines| lines[0].get("cueRange").is_some())
        .map(|lines| {
            lines
                .iter()
                .filter_map(|line| {
                    let start = millis(&line["cueRange"]["startTimeMilliseconds"])?;
                    let end = millis(&line["cueRange"]["endTimeMilliseconds"])?;
                    let text = line["lyricLine"].as_str().unwrap_or_default().trim();
                    Some(LyricLine {
                        time_ms: start,
                        duration_ms: Some(end - start),
                        // A lone note symbol marks an instrumental gap.
                        text: if text == "♪" {
                            String::new()
                        } else {
                            text.to_owned()
                        },
                    })
                })
                .collect()
        });

    let plain = if synced.is_some() {
        None
    } else if let Some(lines) = timed {
        Some(
            lines
                .iter()
                .filter_map(|l| l["lyricLine"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    } else {
        runs_text(contents.pointer("/messageRenderer/text/runs")).or_else(|| {
            runs_text(contents.pointer(
                "/sectionListRenderer/contents/0/musicDescriptionShelfRenderer/description/runs",
            ))
        })
    };
    if plain
        .as_deref()
        .is_some_and(|p| p == "Lyrics not available" || p.trim().is_empty())
    {
        return None;
    }

    let lines = synced.filter(|l| !l.is_empty()).map(|mut lines| {
        // Same as the LRC parser: an empty intro line for a late start.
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
    });
    if lines.is_none() && plain.is_none() {
        return None;
    }
    Some(Lyrics {
        source: "YTMusic",
        title: title.to_owned(),
        artists: vec![artist.to_owned()],
        lines,
        plain,
    })
}

/// Look up YouTube Music's lyrics for `video_id`. **Blocking** (network).
///
/// # Errors
///
/// Returns a [`LyricsError`] if a request fails.
pub fn search(
    client: &impl YouTubeClient,
    video_id: &str,
    title: &str,
    artist: &str,
) -> Result<Option<Lyrics>, LyricsError> {
    let next = client.post(
        "next",
        &json!({ "videoId": video_id, "context": context() }),
    )?;
    let Some(browse_id) = lyrics_browse_id(&next) else {
        return Ok(None);
    };
    let browse = client.post(
        "browse",
        &json!({ "browseId": browse_id, "context": context() }),
    )?;
    Ok(parse_lyrics(&browse, title, artist))
}

/// Both providers: LRCLib first, then YouTube Music when LRCLib found
/// nothing, or only plain text (synced lyrics from YouTube Music win then).
///
/// # Errors
///
/// Returns LRCLib's error only if YouTube Music found nothing either.
pub fn search_all(
    lrclib: &impl LrcLibClient,
    youtube: &impl YouTubeClient,
    query: &LyricsQuery,
    video_id: &str,
    show_inexact: bool,
) -> Result<Option<Lyrics>, LyricsError> {
    let from_lrclib = lyrics::search(lrclib, query, show_inexact);
    if let Ok(Some(found)) = &from_lrclib
        && found.lines.is_some()
    {
        return from_lrclib;
    }
    let from_youtube = if video_id.is_empty() {
        Ok(None)
    } else {
        search(youtube, video_id, &query.title, &query.artist)
    };
    match (from_lrclib, from_youtube) {
        // YouTube Music has synced lyrics: better than LRCLib's plain text.
        (_, Ok(Some(yt))) if yt.lines.is_some() => Ok(Some(yt)),
        (Ok(Some(plain)), _) => Ok(Some(plain)),
        (_, Ok(Some(yt))) => Ok(Some(yt)),
        (Err(e), _) => Err(e),
        (Ok(None), Err(e)) => {
            eprintln!("[lyrics] YouTube Music: {e}");
            Ok(None)
        }
        (Ok(None), Ok(None)) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::LrcLibEntry;
    use std::cell::RefCell;

    fn next_with_lyrics_tab(browse_id: &str) -> Value {
        json!({ "contents": { "singleColumnMusicWatchNextResultsRenderer": { "tabbedRenderer": {
            "watchNextTabbedResultsRenderer": { "tabs": [
                { "tabRenderer": { "endpoint": { "browseEndpoint": { "browseId": "MPUP",
                    "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
                        "pageType": "MUSIC_PAGE_TYPE_TRACK_RELATED" } } } } } },
                { "tabRenderer": { "endpoint": { "browseEndpoint": { "browseId": browse_id,
                    "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
                        "pageType": "MUSIC_PAGE_TYPE_TRACK_LYRICS" } } } } } }
            ] } } } } })
    }

    fn timed(lines: Value) -> Value {
        json!({ "contents": { "elementRenderer": { "newElement": { "type": { "componentType": {
            "model": { "timedLyricsModel": { "lyricsData": { "timedLyricsData": lines } } } } } } } } })
    }

    #[test]
    fn finds_the_lyrics_tab() {
        assert_eq!(
            lyrics_browse_id(&next_with_lyrics_tab("MPLYx")),
            Some("MPLYx")
        );
        assert_eq!(lyrics_browse_id(&json!({})), None);
    }

    #[test]
    fn parses_synced_lyrics() {
        let browse = timed(json!([
            { "lyricLine": "First ", "cueRange": { "startTimeMilliseconds": "1500", "endTimeMilliseconds": "4000" } },
            { "lyricLine": "♪", "cueRange": { "startTimeMilliseconds": "4000", "endTimeMilliseconds": "9000" } }
        ]));
        let lyrics = parse_lyrics(&browse, "Song", "Artist").expect("lyrics");
        assert_eq!(lyrics.source, "YTMusic");
        let lines = lyrics.lines.expect("synced");
        assert_eq!(
            lines,
            [
                LyricLine {
                    time_ms: 0,
                    duration_ms: Some(1500),
                    text: String::new()
                },
                LyricLine {
                    time_ms: 1500,
                    duration_ms: Some(2500),
                    text: "First".into()
                },
                LyricLine {
                    time_ms: 4000,
                    duration_ms: Some(5000),
                    text: String::new()
                },
            ]
        );
        assert!(lyrics.plain.is_none());
    }

    #[test]
    fn parses_plain_lyrics_in_each_shape() {
        let untimed = timed(json!([{ "lyricLine": "a" }, { "lyricLine": "b" }]));
        assert_eq!(
            parse_lyrics(&untimed, "S", "A")
                .and_then(|l| l.plain)
                .as_deref(),
            Some("a\nb")
        );

        let shelf = json!({ "contents": { "sectionListRenderer": { "contents": [
            { "musicDescriptionShelfRenderer": { "description": { "runs": [ { "text": "words" } ] } } } ] } } });
        assert_eq!(
            parse_lyrics(&shelf, "S", "A")
                .and_then(|l| l.plain)
                .as_deref(),
            Some("words")
        );

        let missing = json!({ "contents": { "messageRenderer": { "text": { "runs": [ { "text": "Lyrics not available" } ] } } } });
        assert!(parse_lyrics(&missing, "S", "A").is_none());
        assert!(parse_lyrics(&json!({}), "S", "A").is_none());
    }

    /// Answers `next` and `browse` with fixed replies.
    struct FakeYouTube {
        next: Value,
        browse: Value,
        calls: RefCell<Vec<(String, Value)>>,
    }
    impl YouTubeClient for FakeYouTube {
        fn post(&self, endpoint: &str, body: &Value) -> Result<Value, LyricsError> {
            self.calls
                .borrow_mut()
                .push((endpoint.to_owned(), body.clone()));
            Ok(if endpoint == "next" {
                self.next.clone()
            } else {
                self.browse.clone()
            })
        }
    }

    fn youtube(browse: Value) -> FakeYouTube {
        FakeYouTube {
            next: next_with_lyrics_tab("MPLYx"),
            browse,
            calls: RefCell::new(Vec::new()),
        }
    }

    #[test]
    fn search_sends_the_android_client() {
        let yt = youtube(timed(json!([{ "lyricLine": "a" }])));
        assert!(search(&yt, "vid", "S", "A").expect("ok").is_some());
        let calls = yt.calls.borrow();
        assert_eq!(calls[0].0, "next");
        assert_eq!(calls[0].1["videoId"], "vid");
        assert_eq!(calls[0].1["context"]["client"]["clientName"], "26");
        assert_eq!(calls[1].1["browseId"], "MPLYx");
    }

    /// LRCLib fake: one fixed result list for every search.
    struct FakeLrcLib(Vec<LrcLibEntry>);
    impl LrcLibClient for FakeLrcLib {
        fn search(&self, _: &[(&str, &str)]) -> Result<Vec<LrcLibEntry>, LyricsError> {
            Ok(self.0.clone())
        }
    }

    fn entry(synced: Option<&str>) -> LrcLibEntry {
        LrcLibEntry {
            track_name: "Song".into(),
            artist_name: "Artist".into(),
            duration: 200.0,
            instrumental: false,
            synced_lyrics: synced.map(Into::into),
            plain_lyrics: Some("plain words".into()),
        }
    }

    fn query() -> LyricsQuery {
        LyricsQuery {
            title: "Song".into(),
            alternative_title: None,
            artist: "Artist".into(),
            album: None,
            duration_secs: 200.0,
            tags: vec![],
        }
    }

    fn synced_browse() -> Value {
        timed(
            json!([{ "lyricLine": "x", "cueRange": { "startTimeMilliseconds": "0", "endTimeMilliseconds": "1" } }]),
        )
    }

    #[test]
    fn lrclib_synced_lyrics_win_without_asking_youtube() {
        let yt = youtube(synced_browse());
        let got = search_all(
            &FakeLrcLib(vec![entry(Some("[00:01.00]x"))]),
            &yt,
            &query(),
            "vid",
            true,
        )
        .expect("ok")
        .expect("found");
        assert_eq!(got.source, "LRCLib");
        assert!(yt.calls.borrow().is_empty());
    }

    #[test]
    fn youtube_synced_beats_lrclib_plain() {
        let got = search_all(
            &FakeLrcLib(vec![entry(None)]),
            &youtube(synced_browse()),
            &query(),
            "vid",
            true,
        )
        .expect("ok")
        .expect("found");
        assert_eq!(got.source, "YTMusic");
    }

    #[test]
    fn lrclib_plain_beats_youtube_plain_and_youtube_fills_gaps() {
        let yt_plain = || youtube(timed(json!([{ "lyricLine": "yt words" }])));
        let got = search_all(
            &FakeLrcLib(vec![entry(None)]),
            &yt_plain(),
            &query(),
            "vid",
            true,
        )
        .expect("ok")
        .expect("found");
        assert_eq!(got.plain.as_deref(), Some("plain words"));

        let got = search_all(&FakeLrcLib(vec![]), &yt_plain(), &query(), "vid", true)
            .expect("ok")
            .expect("found");
        assert_eq!(got.source, "YTMusic");
        assert!(
            search_all(&FakeLrcLib(vec![]), &yt_plain(), &query(), "", true)
                .expect("ok")
                .is_none()
        );
    }

    /// Real requests to YouTube Music. Skipped by `cargo test`; run with
    /// `cargo test -- --ignored` to check the API still answers.
    #[test]
    #[ignore = "needs network access"]
    fn live_youtube_lyrics() {
        let found = search(&HttpYouTube, "5NV6Rdv1a3I", "Get Lucky", "Daft Punk")
            .expect("request failed")
            .expect("no lyrics found");
        assert_eq!(found.source, "YTMusic");
        assert!(found.lines.is_some() || found.plain.as_deref().is_some_and(|p| p.len() > 100));
    }
}
