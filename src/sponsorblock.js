// =============================================================================
// sponsorblock.js — jump over SponsorBlock segments (sponsor messages,
// intros, non-music parts, ...).
//
// ORIGIN
//   The renderer half of the "sponsorblock" plugin
//   (src/plugins/sponsorblock/index.ts: `timeUpdateListener`,
//   `resetSegments`). The segments are looked up in Rust (src/sponsorblock.rs);
//   main.rs hands them over with
//
//     window.__ytmSponsorBlock.set(videoId, [[start, end], ...])
//
// DIFFERENCES FROM THE ORIGINAL
//   * The listeners sit on `document` (capture phase), so they keep working
//     if YouTube Music replaces the <video> element.
//   * Segments are tied to their video id and dropped when another video
//     starts (bridge.js's `ytm-bridge:video-changed`), so a late answer for
//     the previous song can never skip parts of the next one.
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmSponsorBlock) return;

  let videoId = null;
  let segments = []; // sorted, non-overlapping [start, end] pairs (seconds)

  const reset = () => {
    videoId = null;
    segments = [];
  };

  // `timeupdate` does not bubble, so listen in the capture phase.
  document.addEventListener(
    'timeupdate',
    (event) => {
      const video = event.target;
      if (!(video instanceof HTMLVideoElement) || !segments.length) return;
      const now = video.currentTime;
      const inside = segments.find(([start, end]) => now >= start && now < end);
      if (inside) video.currentTime = inside[1];
    },
    true,
  );
  // The original's "reset segments on song end".
  document.addEventListener('emptied', reset, true);
  window.addEventListener('ytm-bridge:video-changed', (event) => {
    if (event.detail?.videoId !== videoId) reset();
  });

  window.__ytmSponsorBlock = {
    set(id, list) {
      videoId = id;
      segments = Array.isArray(list) ? list : [];
    },
  };
})();
