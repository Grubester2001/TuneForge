// =============================================================================
// audio.js — the page's Web Audio graph, plus the "equalizer" plugin.
//
// ORIGIN
//   renderer.ts builds `AudioContext -> createMediaElementSource(<video>) ->
//   destination` and announces it with the `peard:audio-can-play` event; the
//   "equalizer" plugin (src/plugins/equalizer) adds BiquadFilter nodes, and
//   the "visualizer" plugin reads the sound. This file is that graph:
//
//     <video> -> source -> filter 1 -> filter 2 -> ... -> output -> fader -> speakers
//                                                          \-> visualizer, skip silences
//
//   The fader (a GainNode, normally at 1) is what the crossfade plugin turns
//   down; the visualizer and skip silences listen before it.
//
// DIFFERENCES FROM THE ORIGINAL
//   * Filters are chained one after another, as an equalizer works. The
//     original connected each filter *next to* the unfiltered sound, so with a
//     preset on the song played twice (louder, and only partly filtered).
//   * The graph is only built once playback has started, and the context is
//     resumed on every play. A suspended context would silence the music.
//
// Settings come from Rust as `window.__ytmEqualizerConfig = { filters: [...] }`
// (`plugins.equalizer`, presets already expanded into filters).
// Other scripts get the graph with `window.__ytmAudio.onReady(fn)`; `fn`
// receives `{ context, output, fader }`.
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmAudio) return;

  const FILTER_TYPES = ['lowpass', 'highpass', 'bandpass', 'lowshelf', 'highshelf', 'peaking', 'notch', 'allpass'];
  const config = Object.assign({ filters: [] }, window.__ytmEqualizerConfig);

  let graph = null; // { context, output, fader } once built
  const waiting = [];

  /** Build source -> filters -> destination for `video` (once). */
  const build = (video) => {
    const context = new AudioContext();
    const source = context.createMediaElementSource(video);
    let output = source;
    for (const f of Array.isArray(config.filters) ? config.filters : []) {
      if (!FILTER_TYPES.includes(f?.type)) {
        console.warn('[ytm-audio] skipping a filter with unknown type', f?.type);
        continue;
      }
      const filter = context.createBiquadFilter();
      filter.type = f.type;
      filter.frequency.value = Number(f.frequency) || 350; // Hz
      filter.Q.value = Number(f.Q) || 1;
      filter.gain.value = Number(f.gain) || 0; // dB
      output.connect(filter);
      output = filter;
    }
    const fader = context.createGain();
    output.connect(fader);
    fader.connect(context.destination);
    return { context, output, fader };
  };

  // `play` / `playing` do not bubble: listen in the capture phase. The
  // first one builds the graph; every one resumes the context.
  const onPlay = (event) => {
    const video = event.target;
    if (!(video instanceof HTMLVideoElement)) return;
    if (!graph) {
      try {
        graph = build(video);
      } catch (err) {
        // Without a graph the video simply keeps playing straight to the speakers.
        console.error('[ytm-audio] cannot build the audio graph', err);
        document.removeEventListener('playing', onPlay, true);
        document.removeEventListener('play', onPlay, true);
        return;
      }
      for (const fn of waiting.splice(0)) fn(graph);
    }
    if (graph.context.state === 'suspended') graph.context.resume();
  };
  document.addEventListener('playing', onPlay, true);
  document.addEventListener('play', onPlay, true);

  window.__ytmAudio = {
    /** Run `fn({ context, output, fader })` once the graph exists. */
    onReady(fn) {
      if (graph) fn(graph);
      else waiting.push(fn);
    },
  };
})();
