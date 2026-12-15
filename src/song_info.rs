//! Information about the currently playing track.
//!
//! ORIGIN: `src/providers/song-info.ts` (bundled as `dist/main/song-info-*.js`).
//!
//! The page sends YouTube's internal "player response" object whenever the
//! track changes (see `reportVideoChanged` in src/bridge.js). This module
//! turns that big, loosely-typed JSON blob into a small [`SongInfo`] struct,
//! exactly like the original's `handleData()` function (`m` in the bundle).
//!
//! It also contains the title clean-up regexes (`- Topic`, `(Official
//! Video)`, ...) that the original applies to titles and artist names.

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::sync::LazyLock;

/// What kind of item is playing. Port of the `MediaType` enum.
/// Serialises to the same strings the original API returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MediaType {
    /// "Art track" — a plain song (`MUSIC_VIDEO_TYPE_ATV`).
    #[default]
    Audio,
    /// An official music video (`MUSIC_VIDEO_TYPE_OMV`).
    OriginalMusicVideo,
    /// A user upload (`MUSIC_VIDEO_TYPE_UGC`).
    UserGeneratedContent,
    /// A podcast episode (`MUSIC_VIDEO_TYPE_PODCAST_EPISODE`).
    PodcastEpisode,
    /// Anything else.
    OtherVideo,
}

/// The current track. Field names (camelCase) match the JSON returned by
/// the original `GET /api/v1/song` endpoint, minus the `image` field which
/// the original also strips before replying.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongInfo {
    /// Cleaned-up title (see [`clean_title`]).
    pub title: String,
    /// Another title YouTube lists for the video, if any.
    pub alternative_title: Option<String>,
    /// Cleaned-up artist (or channel, for podcasts and other videos).
    pub artist: String,
    /// `https://music.youtube.com/channel/<id>`, or empty.
    pub artist_url: String,
    /// View count.
    pub views: u64,
    /// Upload date as YouTube gives it (e.g. `"2013-04-19"`).
    pub upload_date: String,
    /// URL of the largest thumbnail.
    pub image_src: Option<String>,
    /// `None` until the first play/pause event (the original uses `undefined`).
    pub is_paused: Option<bool>,
    /// Track length in seconds.
    pub song_duration: f64,
    /// Position in the track, in seconds.
    pub elapsed_seconds: f64,
    /// Canonical watch URL without extra parameters.
    pub url: String,
    /// Album name, when YouTube knows it.
    pub album: Option<String>,
    /// YouTube video id.
    pub video_id: String,
    /// Playlist id from the canonical URL, or empty.
    pub playlist_id: String,
    /// What kind of item this is.
    pub media_type: MediaType,
    /// YouTube's tags for the video.
    pub tags: Vec<String>,
}

/// Small helper: get a string at a JSON pointer, or "".
fn str_at<'a>(v: &'a Value, pointer: &str) -> &'a str {
    v.pointer(pointer).and_then(Value::as_str).unwrap_or("")
}

/// YouTube sends some numbers as strings ("viewCount": "12345").
fn num_at(v: &Value, pointer: &str) -> f64 {
    match v.pointer(pointer) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

impl SongInfo {
    /// Build a `SongInfo` from YouTube's player response.
    /// Line-by-line port of `handleData` in song-info.ts.
    ///
    /// `use_podcast_participant_as_artist` is `options.usePodcastParticipantAsArtist`.
    ///
    /// Returns `None` if there is no `videoDetails` (the original also only
    /// emits an update in that case).
    pub fn from_player_response(
        resp: &Value,
        use_podcast_participant_as_artist: bool,
    ) -> Option<Self> {
        let mut info = SongInfo::default();

        // --- microformat: upload date, canonical URL, channel, tags -------------
        if let Some(mf) = resp.pointer("/microformat/microformatDataRenderer") {
            info.upload_date = str_at(mf, "/uploadDate").to_owned();

            let canonical = str_at(mf, "/urlCanonical");
            // Original: `urlCanonical?.split("&")[0]`
            info.url = canonical.split('&').next().unwrap_or("").to_owned();
            // Original: `URL.parse(urlCanonical)?.searchParams?.get("list") ?? ""`
            info.playlist_id = url::Url::parse(canonical)
                .ok()
                .and_then(|u| {
                    u.query_pairs()
                        .find(|(k, _)| k == "list")
                        .map(|(_, v)| v.into_owned())
                })
                .unwrap_or_default();

            let channel = str_at(mf, "/pageOwnerDetails/externalChannelId");
            if !channel.is_empty() {
                info.artist_url = format!("https://music.youtube.com/channel/{channel}");
            }

            // Original: `linkAlternates.find(e => e.title)?.title`
            info.alternative_title = mf
                .pointer("/linkAlternates")
                .and_then(Value::as_array)
                .and_then(|alts| alts.iter().find_map(|a| a.get("title")?.as_str()))
                .map(str::to_owned);

            info.tags = mf
                .get("tags")
                .and_then(Value::as_array)
                .map(|t| {
                    t.iter()
                        .filter_map(|s| s.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
        }

        // --- videoDetails: title, artist, duration, ... -------------------------
        let details = resp.get("videoDetails")?;
        info.title = clean_title(str_at(details, "/title"));
        info.artist = clean_title(str_at(details, "/author"));
        info.views = num_at(details, "/viewCount") as u64;
        info.song_duration = num_at(details, "/lengthSeconds");
        info.elapsed_seconds = num_at(details, "/elapsedSeconds");
        info.is_paused = details.get("isPaused").and_then(Value::as_bool);
        info.video_id = str_at(details, "/videoId").to_owned();
        info.album = details
            .get("album")
            .and_then(Value::as_str)
            .map(str::to_owned);

        // The artist of a podcast / generic video is the channel ("page owner")
        // name unless the user asked to keep the uploader.
        let owner_name = || {
            clean_title(str_at(
                resp,
                "/microformat/microformatDataRenderer/pageOwnerDetails/name",
            ))
        };

        info.media_type = match str_at(details, "/musicVideoType") {
            "MUSIC_VIDEO_TYPE_ATV" => MediaType::Audio,
            "MUSIC_VIDEO_TYPE_OMV" => MediaType::OriginalMusicVideo,
            "MUSIC_VIDEO_TYPE_UGC" => MediaType::UserGeneratedContent,
            "MUSIC_VIDEO_TYPE_PODCAST_EPISODE" => {
                if !use_podcast_participant_as_artist {
                    info.artist = owner_name();
                }
                MediaType::PodcastEpisode
            }
            _ => {
                // Original: only swap the artist when the tracking param
                // "ipcc" is not "0" (defaults to "1" when missing).
                let ipcc = resp
                    .pointer("/responseContext/serviceTrackingParams/0/params")
                    .and_then(Value::as_array)
                    .and_then(|ps| {
                        ps.iter()
                            .find(|p| p.get("key").and_then(Value::as_str) == Some("ipcc"))
                    })
                    .and_then(|p| p.get("value")?.as_str())
                    .unwrap_or("1");
                if !use_podcast_participant_as_artist && ipcc != "0" {
                    info.artist = owner_name();
                }
                MediaType::OtherVideo
            }
        };

        // --- thumbnail ----------------------------------------------------------
        // SIMPLIFICATION: the original strips the query string from the largest
        // thumbnail URL, sends an HTTP HEAD to check it still works, and falls
        // back to the full URL if not; it then downloads the image for the tray
        // and notifications. We keep the full URL, which always works, and do
        // not download it.
        info.image_src = details
            .pointer("/thumbnail/thumbnails")
            .and_then(Value::as_array)
            .and_then(|t| t.last())
            .and_then(|t| t.get("url")?.as_str())
            .map(str::to_owned);

        Some(info)
    }
}

/// The title / artist clean-up patterns from song-info.ts (`y` in the bundle).
/// `(?i)` = case-insensitive, matching the JS `/.../i` flag.
static SUFFIX_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)\s*(- topic)$",                // "Artist - Topic"
        r"(?i)\s*vevo$",                     // "ArtistVEVO"
        r"(?i)\s*[(|\[]official(.*?)[)|\]]", // "(Official Video)"
        r"(?i)\s*[(|\[]((lyrics?|visualizer|audio)\s*(video)?)[)|\]]", // "(Lyric Video)"
        r"(?i)\s*[(|\[](performance video)[)|\]]",
        r"(?i)\s*[(|\[](clip official)[)|\]]",
        r"(?i)\s*[(|\[](video version)[)|\]]",
        r"(?i)\s*[(|\[](HD|HQ)\s*?(?:audio)?[)|\]]$", // "[HD]"
        r"(?i)\s*[(|\[](live)[)|\]]$",
        r"(?i)\s*[(|\[]4K\s*?(?:upgrade)?[)|\]]$",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("static regex is valid"))
    .collect()
});

/// Remove noise like " - Topic" or "(Official Video)" from a title or artist.
/// Port of `cleanupName()`. Like JS `String.replace` with a non-global regex,
/// each pattern removes only its **first** match.
///
/// # Examples
///
/// ```
/// use tuneforge::song_info::clean_title;
/// assert_eq!(clean_title("Daft Punk - Topic"), "Daft Punk");
/// assert_eq!(clean_title("Get Lucky (Official Video)"), "Get Lucky");
/// ```
pub fn clean_title(name: &str) -> String {
    let mut s = name.to_owned();
    for re in SUFFIX_PATTERNS.iter() {
        // `replace` returns a `Cow`: borrowed when nothing matched, so only
        // a pattern that actually matches allocates a new string.
        if let std::borrow::Cow::Owned(changed) = re.replace(&s, "") {
            s = changed;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cleans_common_suffixes() {
        assert_eq!(clean_title("Daft Punk - Topic"), "Daft Punk");
        assert_eq!(clean_title("Song (Official Music Video)"), "Song");
        assert_eq!(clean_title("Song [Lyric Video]"), "Song");
        assert_eq!(clean_title("Song (HD Audio)"), "Song");
        assert_eq!(clean_title("RickAstleyVEVO"), "RickAstley");
        assert_eq!(clean_title("Plain Title"), "Plain Title");
    }

    #[test]
    fn parses_a_player_response() {
        let resp = json!({
            "videoDetails": {
                "title": "Get Lucky (Official Audio)",
                "author": "Daft Punk - Topic",
                "viewCount": "1234",
                "lengthSeconds": "369",
                "videoId": "abc123",
                "musicVideoType": "MUSIC_VIDEO_TYPE_ATV",
                "album": "Random Access Memories",
                "thumbnail": { "thumbnails": [ { "url": "small" }, { "url": "https://img/big.jpg?x=1" } ] }
            },
            "microformat": { "microformatDataRenderer": {
                "urlCanonical": "https://music.youtube.com/watch?v=abc123&list=PL1",
                "pageOwnerDetails": { "externalChannelId": "UC1", "name": "Daft Punk" }
            }}
        });
        let s = SongInfo::from_player_response(&resp, false).unwrap();
        assert_eq!(s.title, "Get Lucky");
        assert_eq!(s.artist, "Daft Punk");
        assert_eq!(s.views, 1234);
        assert_eq!(s.song_duration, 369.0);
        assert_eq!(s.url, "https://music.youtube.com/watch?v=abc123");
        assert_eq!(s.playlist_id, "PL1");
        assert_eq!(s.artist_url, "https://music.youtube.com/channel/UC1");
        assert_eq!(s.media_type, MediaType::Audio);
        assert_eq!(s.image_src.as_deref(), Some("https://img/big.jpg?x=1"));
    }

    #[test]
    fn podcast_artist_becomes_channel_name() {
        let resp = json!({
            "videoDetails": { "title": "Ep 1", "author": "Host", "musicVideoType": "MUSIC_VIDEO_TYPE_PODCAST_EPISODE" },
            "microformat": { "microformatDataRenderer": { "pageOwnerDetails": { "name": "The Show" } } }
        });
        assert_eq!(
            SongInfo::from_player_response(&resp, false).unwrap().artist,
            "The Show"
        );
        assert_eq!(
            SongInfo::from_player_response(&resp, true).unwrap().artist,
            "Host"
        );
    }
}
