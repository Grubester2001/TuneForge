// =============================================================================
// mini_player.js — the mini player window's page (see src/mini_player.rs).
//
// Rust shows the song with `window.__mini.update(song)` (`null`: nothing
// playing); song = { title, artist, cover, paused, position, duration }.
// Between updates the progress bar moves on by itself while playing.
// The buttons and a click on the cover send `{ command }` through
// `window.ipc` (wry's channel to Rust); "ready" asks for the song when the
// page has loaded. Ctrl+scroll and Ctrl+= / Ctrl+- / Ctrl+0 zoom the page.
// =============================================================================
(() => {
  'use strict';

  const $ = (id) => document.getElementById(id);
  const PLAY = 'M8 5v14l11-7z';
  const PAUSE = 'M6 5h4v14H6zm8 0h4v14h-4z';
  const MIN_ZOOM = 0.5;
  const MAX_ZOOM = 3;
  const ZOOM_STEP = 1.1;

  const send = (command) => window.ipc?.postMessage(JSON.stringify({ command }));

  /** The song's timing when Rust last told it; the bar is drawn from it. */
  let timing = { position: 0, duration: 0, paused: true, at: 0 };

  const drawProgress = () => {
    const { position, duration, paused, at } = timing;
    $('bar').hidden = !(duration > 0);
    if (!(duration > 0)) return;
    const now = paused ? position : position + (Date.now() - at) / 1000;
    $('fill').style.width = `${Math.min(100, Math.max(0, (now / duration) * 100))}%`;
  };

  const update = (song) => {
    const cover = $('cover');
    if (song?.cover) {
      if (cover.getAttribute('src') !== song.cover) cover.src = song.cover;
      cover.hidden = false;
    } else {
      cover.removeAttribute('src');
      cover.hidden = true;
    }
    $('placeholder').hidden = !cover.hidden;
    $('title').textContent = song?.title || 'Nothing playing';
    $('artist').textContent = song?.artist || '';
    const paused = song ? song.paused !== false : true;
    $('playIcon').setAttribute('d', paused ? PLAY : PAUSE);
    $('playPause').title = paused ? 'Play' : 'Pause';
    $('playPause').setAttribute('aria-label', $('playPause').title);
    timing = {
      position: Number(song?.position) || 0,
      duration: Number(song?.duration) || 0,
      paused,
      at: Date.now(),
    };
    drawProgress();
  };

  for (const id of ['previous', 'playPause', 'next']) {
    $(id).addEventListener('click', () => send(id));
  }
  $('art').addEventListener('click', () => send('show'));

  // ---- zoom ---------------------------------------------------------------
  let zoom = 1;
  const setZoom = (value) => {
    zoom = Math.round(Math.min(Math.max(value, MIN_ZOOM), MAX_ZOOM) * 100) / 100;
    document.body.style.zoom = String(zoom);
  };
  window.addEventListener(
    'wheel',
    (event) => {
      if (!event.ctrlKey) return;
      event.preventDefault(); // not the browser's own page zoom
      setZoom(event.deltaY < 0 ? zoom * ZOOM_STEP : zoom / ZOOM_STEP);
    },
    { passive: false },
  );
  window.addEventListener('keydown', (event) => {
    if (!event.ctrlKey) return;
    const next = { '=': zoom * ZOOM_STEP, '+': zoom * ZOOM_STEP, '-': zoom / ZOOM_STEP, 0: 1 }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    setZoom(next);
  });

  window.__mini = { update };
  setInterval(drawProgress, 500);
  send('ready');
})();
