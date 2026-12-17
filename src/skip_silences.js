// =============================================================================
// skip_silences.js — jump over silent parts of songs.
//
// ORIGIN
//   The "skip-silences" plugin: it listens to the sound and moves the song
//   forward while it is silent. With `onlySkipBeginning` only the silence
//   before a song's first sound is skipped.
//
// HOW
//   An AnalyserNode on the audio graph (src/audio.js), before the crossfade
//   fader, so a fade is never taken for silence. Every TICK_MS while the song
//   really plays, the loudness (RMS) of the last samples is measured. After
//   SILENT_MS of sound below THRESHOLD the song moves STEP seconds forward,
//   so at most STEP seconds of music are skipped where the silence ends.
//   Nothing is measured while the song is paused, loading or seeking, or its
//   position does not move (silence while buffering is not the song's), or
//   while it is muted or at volume 0 (the graph then hears silence too).
//
// Settings come from Rust as `window.__ytmSkipSilencesConfig`
// (`plugins.skip-silences`: onlySkipBeginning).
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmSkipSilences) return;
  window.__ytmSkipSilences = true;

  const config = Object.assign({ onlySkipBeginning: false }, window.__ytmSkipSilencesConfig);
  const TICK_MS = 50;
  const SILENT_MS = 200;
  const STEP = 0.25; // seconds
  const THRESHOLD = 0.001; // RMS, about -60 dB below full scale
  const HAVE_FUTURE_DATA = 3; // HTMLMediaElement.readyState: can play on

  let analyser = null;
  let samples = null;
  let silentMs = 0;
  let lastPosition = -1;
  /** Whether this song has made a sound yet (for onlySkipBeginning). */
  let heard = false;

  const newSong = () => {
    heard = false;
    silentMs = 0;
  };

  /** The loudness of the latest samples, 0 (silent) to 1 (full scale). */
  const loudness = () => {
    analyser.getFloatTimeDomainData(samples);
    let sum = 0;
    for (const sample of samples) sum += sample * sample;
    return Math.sqrt(sum / samples.length);
  };

  const tick = () => {
    const video = document.querySelector('video');
    const moving = video && video.currentTime !== lastPosition;
    lastPosition = video ? video.currentTime : -1;
    if (
      !video ||
      !moving ||
      video.paused ||
      video.ended ||
      video.seeking ||
      video.muted ||
      video.volume === 0 ||
      video.readyState < HAVE_FUTURE_DATA
    ) {
      silentMs = 0;
      return;
    }
    if (loudness() >= THRESHOLD) {
      heard = true;
      silentMs = 0;
      return;
    }
    if (config.onlySkipBeginning && heard) return;
    silentMs += TICK_MS;
    if (silentMs < SILENT_MS) return;
    silentMs = 0;
    const end = Number.isFinite(video.duration) ? video.duration : Infinity;
    video.currentTime = Math.min(video.currentTime + STEP, end);
  };

  document.addEventListener(
    'loadstart',
    (event) => {
      if (event.target instanceof HTMLVideoElement) newSong();
    },
    true,
  );
  window.addEventListener('ytm-bridge:video-changed', newSong);

  window.__ytmAudio?.onReady(({ context, output }) => {
    analyser = context.createAnalyser();
    analyser.fftSize = 2048;
    samples = new Float32Array(analyser.fftSize);
    output.connect(analyser);
    setInterval(tick, TICK_MS);
  });
})();
