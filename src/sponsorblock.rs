//! SponsorBlock: skip sponsor messages, intros, outros, non-music parts, ...
//!
//! ORIGIN: `src/plugins/sponsorblock/`. When a song starts, the original asks
//! the SponsorBlock server for the video's segments in the chosen
//! categories, merges overlapping ones (`sortSegments`), and the page jumps
//! over a segment whenever playback enters it.
//!
//! Same split as synced lyrics: the lookup runs in Rust on a background
//! thread ([`fetch`]); main.rs hands the result to src/sponsorblock.js, which
//! does the skipping.

use serde::Deserialize;

/// `[start, end]` in seconds.
pub type Segment = [f64; 2];

/// One entry of the server's `/api/skipSegments` reply (only the field used).
#[derive(Debug, Deserialize)]
struct SkipSegment {
    segment: Segment,
}

/// Why the lookup failed.
#[derive(Debug, thiserror::Error)]
pub enum SponsorBlockError {
    /// The request failed.
    #[error("SponsorBlock request failed: {0}")]
    Request(String),
    /// The server answered with something unexpected.
    #[error("SponsorBlock returned unexpected data: {0}")]
    BadData(#[source] serde_json::Error),
}

/// Something that can GET a URL. [`HttpSegments`] in the app, a fake in tests.
pub trait SegmentSource {
    /// The body at `url`, or `Ok(None)` for "404 Not Found", which is how
    /// the server says "no segments for this video".
    ///
    /// # Errors
    ///
    /// Returns [`SponsorBlockError::Request`] for any other failure.
    fn get(&self, url: &str) -> Result<Option<String>, SponsorBlockError>;
}

/// The real server, via the app's shared HTTP client.
#[derive(Debug, Clone, Copy, Default)]
pub struct HttpSegments;

impl SegmentSource for HttpSegments {
    fn get(&self, url: &str) -> Result<Option<String>, SponsorBlockError> {
        match crate::http::AGENT.get(url).call() {
            Ok(mut response) => response
                .body_mut()
                .read_to_string()
                .map(Some)
                .map_err(|e| SponsorBlockError::Request(e.to_string())),
            Err(ureq::Error::StatusCode(404)) => Ok(None),
            Err(e) => Err(SponsorBlockError::Request(e.to_string())),
        }
    }
}

/// The lookup URL, as the original builds it:
/// `{api}/api/skipSegments?videoID={id}&categories=["sponsor",...]`
/// (query values percent-encoded).
pub fn segments_url(api_url: &str, categories: &[String], video_id: &str) -> String {
    let categories = serde_json::to_string(categories).unwrap_or_else(|_| "[]".into());
    let query: String = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("videoID", video_id)
        .append_pair("categories", &categories)
        .finish();
    format!("{}/api/skipSegments?{query}", api_url.trim_end_matches('/'))
}

/// Sort segments and merge the ones that overlap or touch. Port of
/// `sortSegments`. Segments with an end before their start are dropped.
///
/// # Examples
///
/// ```
/// let merged = tuneforge::sponsorblock::merge_segments(vec![[30.0, 40.0], [0.0, 10.0], [5.0, 12.0]]);
/// assert_eq!(merged, [[0.0, 12.0], [30.0, 40.0]]);
/// ```
pub fn merge_segments(mut segments: Vec<Segment>) -> Vec<Segment> {
    segments.retain(|[start, end]| start.is_finite() && end.is_finite() && start <= end);
    segments.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let mut merged: Vec<Segment> = Vec::with_capacity(segments.len());
    for segment in segments {
        match merged.last_mut() {
            // Same rule as the original: overlap unless current end < next start.
            Some(last) if last[1] >= segment[0] => last[1] = last[1].max(segment[1]),
            _ => merged.push(segment),
        }
    }
    merged
}

/// Look up the segments to skip in `video_id`. **Blocking** (network).
///
/// # Returns
///
/// Merged segments; empty if the video has none.
///
/// # Errors
///
/// Returns a [`SponsorBlockError`] if the request or its JSON fails.
pub fn fetch(
    source: &impl SegmentSource,
    api_url: &str,
    categories: &[String],
    video_id: &str,
) -> Result<Vec<Segment>, SponsorBlockError> {
    let Some(body) = source.get(&segments_url(api_url, categories, video_id))? else {
        return Ok(Vec::new());
    };
    let entries: Vec<SkipSegment> =
        serde_json::from_str(&body).map_err(SponsorBlockError::BadData)?;
    Ok(merge_segments(
        entries.into_iter().map(|e| e.segment).collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn merges_like_the_original() {
        assert_eq!(merge_segments(vec![]), Vec::<Segment>::new());
        assert_eq!(
            merge_segments(vec![
                [10.0, 20.0],
                [0.0, 5.0],
                [15.0, 30.0],
                [30.0, 31.0],
                [40.0, 41.0]
            ]),
            [[0.0, 5.0], [10.0, 31.0], [40.0, 41.0]]
        );
        // Contained segments disappear into the outer one.
        assert_eq!(
            merge_segments(vec![[0.0, 100.0], [10.0, 20.0]]),
            [[0.0, 100.0]]
        );
        // Nonsense is dropped.
        assert_eq!(
            merge_segments(vec![[5.0, 1.0], [f64::NAN, 2.0], [1.0, 2.0]]),
            [[1.0, 2.0]]
        );
    }

    #[test]
    fn url_matches_the_original_and_is_encoded() {
        let categories = vec!["sponsor".to_owned(), "music_offtopic".to_owned()];
        assert_eq!(
            segments_url("https://sponsor.ajay.app/", &categories, "abc&x=1"),
            "https://sponsor.ajay.app/api/skipSegments?videoID=abc%26x%3D1\
             &categories=%5B%22sponsor%22%2C%22music_offtopic%22%5D"
        );
    }

    struct Fake {
        reply: Result<Option<&'static str>, ()>,
        urls: RefCell<Vec<String>>,
    }
    impl SegmentSource for Fake {
        fn get(&self, url: &str) -> Result<Option<String>, SponsorBlockError> {
            self.urls.borrow_mut().push(url.to_owned());
            self.reply
                .map(|body| body.map(str::to_owned))
                .map_err(|()| SponsorBlockError::Request("offline".into()))
        }
    }
    fn fake(reply: Result<Option<&'static str>, ()>) -> Fake {
        Fake {
            reply,
            urls: RefCell::new(Vec::new()),
        }
    }

    #[test]
    fn fetch_parses_and_merges() {
        let source = fake(Ok(Some(
            r#"[{"segment":[20.5,30],"UUID":"a","category":"sponsor"},
                {"segment":[0,10],"UUID":"b","category":"intro"},
                {"segment":[25,35],"UUID":"c","category":"selfpromo"}]"#,
        )));
        let got = fetch(&source, "https://sb", &["sponsor".into()], "vid").expect("ok");
        assert_eq!(got, [[0.0, 10.0], [20.5, 35.0]]);
        assert!(source.urls.borrow()[0].starts_with("https://sb/api/skipSegments?videoID=vid&"));
    }

    #[test]
    fn not_found_means_no_segments_and_errors_propagate() {
        assert!(
            fetch(&fake(Ok(None)), "https://sb", &[], "v")
                .expect("ok")
                .is_empty()
        );
        assert!(fetch(&fake(Err(())), "https://sb", &[], "v").is_err());
        assert!(matches!(
            fetch(&fake(Ok(Some("not json"))), "https://sb", &[], "v"),
            Err(SponsorBlockError::BadData(_))
        ));
    }
}
