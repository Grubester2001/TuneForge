//! Benchmarks for the hot parsing paths (`cargo bench`).
//!
//! * `song_info/from_player_response`: runs on every track change.
//! * `song_info/clean_title`: ten regexes, run on every title and artist.
//! * `lyrics/parse_lrc`: a full song of LRC text.
//! * `lyrics/choose_best`: picking the match out of a typical result page.
//!
//! Criterion prints the time per call and how it changed since the last
//! run, so a slowdown shows up as a regression in its report.

use criterion::{Criterion, criterion_group, criterion_main};
use serde_json::json;
use std::fmt::Write;
use tuneforge::lyrics::{LrcLibEntry, LyricsQuery, choose_best, parse_lrc};
use tuneforge::song_info::{SongInfo, clean_title};
// `black_box` stops the compiler from optimising the benchmarked call away.
use std::hint::black_box;

/// A realistic LRC file: metadata tags plus 80 timed lines, some repeated.
fn sample_lrc() -> String {
    let mut lrc = String::from("[ar: Daft Punk]\n[ti: Get Lucky]\n[offset: +100]\n");
    for i in 0..80_u32 {
        let (min, sec) = (i * 4 / 60, i * 4 % 60);
        // `writeln!` into a String cannot fail, so the Result is ignored.
        let _ = writeln!(
            lrc,
            "[{min:02}:{sec:02}.50]We're up all night to get lucky {i}"
        );
    }
    lrc.push_str("[01:00.00][02:00.00]Chorus line\n");
    lrc
}

/// A result page like LRCLib returns: 20 entries, a few by the right artist.
fn sample_results() -> Vec<LrcLibEntry> {
    (0..20_u32)
        .map(|i| LrcLibEntry {
            track_name: format!("Get Lucky {i}"),
            artist_name: if i % 4 == 0 {
                "Daft Punk & Pharrell Williams".into()
            } else {
                format!("Cover Band {i}")
            },
            duration: 360.0 + f64::from(i),
            instrumental: false,
            synced_lyrics: Some("[00:01.00]line\n[00:02.00]line".into()),
            plain_lyrics: Some("line\nline".into()),
        })
        .collect()
}

fn bench_song_info(c: &mut Criterion) {
    let resp = json!({
        "videoDetails": {
            "title": "Get Lucky (Official Audio)",
            "author": "Daft Punk - Topic",
            "viewCount": "123456789",
            "lengthSeconds": "369",
            "videoId": "abc123",
            "musicVideoType": "MUSIC_VIDEO_TYPE_ATV",
            "album": "Random Access Memories",
            "thumbnail": { "thumbnails": [ { "url": "small" }, { "url": "https://img/big.jpg" } ] }
        },
        "microformat": { "microformatDataRenderer": {
            "urlCanonical": "https://music.youtube.com/watch?v=abc123&list=PL1",
            "uploadDate": "2013-04-19",
            "tags": ["Daft Punk", "Get Lucky", "Pharrell"],
            "pageOwnerDetails": { "externalChannelId": "UC1", "name": "Daft Punk" }
        }}
    });
    c.bench_function("song_info/from_player_response", |b| {
        b.iter(|| SongInfo::from_player_response(black_box(&resp), false))
    });
    c.bench_function("song_info/clean_title", |b| {
        b.iter(|| clean_title(black_box("Get Lucky (Official Music Video) [HD]")))
    });
}

fn bench_lyrics(c: &mut Criterion) {
    let lrc = sample_lrc();
    c.bench_function("lyrics/parse_lrc", |b| {
        b.iter(|| parse_lrc(black_box(&lrc)))
    });

    let results = sample_results();
    let query = LyricsQuery {
        title: "Get Lucky".into(),
        alternative_title: None,
        artist: "Daft Punk".into(),
        album: None,
        duration_secs: 369.0,
        tags: vec!["Pharrell".into()],
    };
    c.bench_function("lyrics/choose_best", |b| {
        b.iter(|| choose_best(black_box(&results), black_box(&query)))
    });
}

criterion_group!(benches, bench_song_info, bench_lyrics);
criterion_main!(benches);
