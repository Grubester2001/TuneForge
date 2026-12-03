//! The queue of downloads: the one running and the ones waiting.
//!
//! NEW IN THIS PORT. Asking for a download while another runs adds it to
//! the queue instead of refusing it; downloads run one at a time, in the
//! order asked (yt-dlp and the network do better that way). The same song
//! in the same quality is only queued once. main.rs starts the next one
//! when one finishes, and "Cancel downloads" stops the running one and
//! empties the queue.

use crate::downloader::Quality;
use std::collections::VecDeque;

/// What a download gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// One song (its video id).
    Song(String),
    /// Every song of an album or playlist (its list id).
    Playlist(String),
}

impl Target {
    /// The video or list id.
    pub fn id(&self) -> &str {
        match self {
            Target::Song(id) | Target::Playlist(id) => id,
        }
    }
}

/// One download to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The song's (or album's) title, for messages.
    pub title: String,
    /// The song, or the album or playlist.
    pub target: Target,
    /// Audio only, or video and audio.
    pub quality: Quality,
}

/// The album or playlist a page address plays from (its `list=`), if it is
/// one that can be downloaded: radios and mixes (ids starting with `RD`)
/// are endless lists YouTube makes up as they play, so they are refused.
pub fn playlist_of(page_url: &str) -> Option<String> {
    let url = url::Url::parse(page_url).ok()?;
    let (_, list) = url.query_pairs().find(|(key, _)| key == "list")?;
    (!list.is_empty() && !list.starts_with("RD")).then(|| list.into_owned())
}

/// What [`DownloadQueue::add`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Added {
    /// Nothing was running: start this one now.
    Start(Request),
    /// Another is running: it waits, at this place in line (1 = next).
    Queued(usize),
    /// It is already running or waiting.
    Duplicate,
}

/// The running download and the waiting ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadQueue {
    current: Option<Request>,
    waiting: VecDeque<Request>,
}

impl DownloadQueue {
    /// Ask for a download.
    pub fn add(&mut self, request: Request) -> Added {
        let same = |r: &Request| r.target == request.target && r.quality == request.quality;
        if self.current.iter().chain(&self.waiting).any(same) {
            return Added::Duplicate;
        }
        if self.current.is_none() {
            self.current = Some(request.clone());
            return Added::Start(request);
        }
        self.waiting.push_back(request);
        Added::Queued(self.waiting.len())
    }

    /// The running download finished (or failed, or was cancelled).
    ///
    /// # Returns
    ///
    /// The next download to start, if one is waiting (it is now running).
    pub fn finish(&mut self) -> Option<Request> {
        self.current = self.waiting.pop_front();
        self.current.clone()
    }

    /// Forget the waiting downloads (the running one is cancelled
    /// separately and ends through [`DownloadQueue::finish`]).
    ///
    /// # Returns
    ///
    /// How many were waiting.
    pub fn clear_waiting(&mut self) -> usize {
        let count = self.waiting.len();
        self.waiting.clear();
        count
    }

    /// The running download.
    pub fn current(&self) -> Option<&Request> {
        self.current.as_ref()
    }

    /// How many are waiting.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(video_id: &str, quality: Quality) -> Request {
        Request {
            title: format!("Song {video_id}"),
            target: Target::Song(video_id.into()),
            quality,
        }
    }

    #[test]
    fn only_real_albums_and_playlists_can_be_downloaded_whole() {
        let page = |list: &str| format!("https://music.youtube.com/watch?v=abc&list={list}");
        assert_eq!(
            playlist_of(&page("OLAK5uy_album")).as_deref(),
            Some("OLAK5uy_album")
        );
        assert_eq!(playlist_of(&page("PLmine")).as_deref(), Some("PLmine"));
        assert_eq!(playlist_of(&page("RDAMVMabc")), None, "a radio");
        assert_eq!(playlist_of("https://music.youtube.com/watch?v=abc"), None);
        assert_eq!(playlist_of("not a url"), None);
        // A song and its album are different downloads.
        let mut queue = DownloadQueue::default();
        queue.add(request("abc", Quality::Audio));
        let album = Request {
            title: "Album".into(),
            target: Target::Playlist("abc".into()),
            quality: Quality::Audio,
        };
        assert_eq!(queue.add(album), Added::Queued(1));
    }

    #[test]
    fn downloads_run_one_at_a_time_in_order() {
        let mut queue = DownloadQueue::default();
        let a = request("a", Quality::Audio);

        assert_eq!(queue.add(a.clone()), Added::Start(a.clone()));
        assert_eq!(queue.add(request("b", Quality::Audio)), Added::Queued(1));
        assert_eq!(queue.add(request("c", Quality::Video)), Added::Queued(2));
        assert_eq!(queue.current(), Some(&a));
        assert_eq!(queue.waiting(), 2);

        assert_eq!(queue.finish(), Some(request("b", Quality::Audio)));
        assert_eq!(queue.finish(), Some(request("c", Quality::Video)));
        assert_eq!(queue.finish(), None);
        assert_eq!(queue.current(), None);
        // Free again: the next one starts at once.
        assert!(matches!(
            queue.add(request("d", Quality::Audio)),
            Added::Start(_)
        ));
    }

    #[test]
    fn the_same_song_and_quality_is_queued_once() {
        let mut queue = DownloadQueue::default();
        queue.add(request("a", Quality::Audio));
        queue.add(request("b", Quality::Audio));

        assert_eq!(queue.add(request("a", Quality::Audio)), Added::Duplicate);
        assert_eq!(queue.add(request("b", Quality::Audio)), Added::Duplicate);
        // The same song as video is a different download.
        assert_eq!(queue.add(request("a", Quality::Video)), Added::Queued(2));
    }

    #[test]
    fn cancelling_clears_the_waiting_ones() {
        let mut queue = DownloadQueue::default();
        queue.add(request("a", Quality::Audio));
        queue.add(request("b", Quality::Audio));
        queue.add(request("c", Quality::Audio));

        assert_eq!(queue.clear_waiting(), 2);
        // The running one ends as usual; nothing follows it.
        assert_eq!(queue.finish(), None);
        assert_eq!(queue.waiting(), 0);
    }
}
