// =============================================================================
// crossfade.js — fade songs in and out, so one runs smoothly into the next.
//
// ORIGIN
//   The "crossfade" plugin. The original faded the next song in while the
//   current one faded out. YouTube Music plays one song at a time, so here
//   the current song fades out over its last `fadeOutDuration` ms and the
//   next fades in over its first `fadeInDuration` ms.
//
// HOW
//   The volume follows the song's position, not a timer: gainAt(position)
//   is the lower of the fade-in and fade-out levels. Each `timeupdate`
//   glides the fader of the audio graph (src/audio.js) to the level a
//   quarter of a second ahead, so the fade is smooth. Pausing, seeking and a
//   different playback speed simply move the position, and the volume
//   follows. Songs of unknown length (live streams) only fade in. The page's
//   own volume setting is never touched.
//
// Settings come from Rust as `window.__ytmCrossfadeConfig` (`plugins.crossfade`:
// fadeInDuration and fadeOutDuration in ms, fadeScaling "linear" or
// "logarithmic").
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmCrossfade) return;

  const config = Object.assign(
    { fadeInDuration: 1500, fadeOutDuration: 5000, fadeScaling: 'linear' },
    window.__ytmCrossfadeConfig,
  );
  const seconds = (ms) => Math.max(0, Number(ms) || 0) / 1000;
  const fadeIn = seconds(config.fadeInDuration);
  const fadeOut = seconds(config.fadeOutDuration);
  /** How far ahead each glide aims, in seconds of playback. */
  const GLIDE = 0.25;
  /** The range a logarithmic fade covers (60 dB: from 0.001 to 1). */
  const LOG_RANGE_DB = 60;

  /** The gain for `level` (0 = silent, 1 = full) on the chosen scale. A
   * logarithmic fade changes by the same number of decibels each second,
   * which sounds even to the ear. */
  const scaled = (level) => {
    if (level >= 1) return 1;
    if (level <= 0) return 0;
    if (config.fadeScaling !== 'logarithmic') return level;
    return 10 ** (((level - 1) * LOG_RANGE_DB) / 20);
  };

  /** The gain at `position` seconds into a song `duration` seconds long. */
  const gainAt = (position, duration) => {
    let level = 1;
    if (fadeIn > 0 && position < fadeIn) level = Math.min(level, Math.max(position, 0) / fadeIn);
    if (fadeOut > 0 && Number.isFinite(duration) && duration > 0) {
      const remaining = duration - position;
      if (remaining < fadeOut) level = Math.min(level, Math.max(remaining, 0) / fadeOut);
    }
    return scaled(level);
  };

  let graph = null;

  /** Move the fader to the level for `video`: gliding while it plays,
   * at once otherwise (a seek, a new song). */
  const follow = (video, glide) => {
    if (!graph) return;
    const gain = graph.fader.gain;
    const now = graph.context.currentTime;
    const ahead = glide ? GLIDE * (video.playbackRate || 1) : 0;
    const target = gainAt(video.currentTime + ahead, video.duration);
    gain.cancelScheduledValues(now);
    if (glide) {
      gain.setValueAtTime(gain.value, now);
      gain.linearRampToValueAtTime(target, now + GLIDE);
    } else {
      gain.setValueAtTime(target, now);
    }
  };

  // Media events do not bubble: listen in the capture phase, on `document`,
  // so a replaced <video> keeps working.
  const on = (type, glide) =>
    document.addEventListener(
      type,
      (event) => {
        if (event.target instanceof HTMLVideoElement) follow(event.target, glide && !event.target.paused);
      },
      true,
    );
  on('timeupdate', true);
  on('seeked', false);
  on('loadedmetadata', false);
  on('emptied', false);

  window.__ytmCrossfade = { gainAt };
  window.__ytmAudio?.onReady((built) => {
    graph = built;
    const video = document.querySelector('video');
    if (video) follow(video, false);
  });
})();
