// =============================================================================
// scroll_volume.js — scroll the mouse wheel over the video / album art or the
// bottom player bar to change the volume, with a big "NN%" overlay.
//
// ORIGIN
//   The scroll part of the "precise-volume" plugin. Its renderer code is in
//   dist/renderer/youtube-music.iife.js (search for `#volumeHud`):
//
//     #main-panel.addEventListener("wheel", e => { e.preventDefault(); change(e.deltaY < 0) })
//     ytmusic-player-bar.addEventListener("wheel", ...same...)
//     change(up) = setVolume(up ? min(vol + steps, 100) : max(vol - steps, 0))
//     setVolume(v) = player.setVolume(v); sync the sliders; show the HUD
//
//   `#main-panel` is the large area showing the video or album art on the
//   "now playing" page. `ytmusic-player-bar` is the bar at the bottom.
//
// DIFFERENCES FROM THE ORIGINAL
//   * Ctrl + wheel is ignored here so it keeps zooming the page (see the
//     zoom section of README.md). The original swallowed it.
//   * One window-level listener checks *where* the wheel happened, instead
//     of listeners attached once at startup. YouTube Music is a single-page
//     app that creates these elements late, so this works whenever they appear.
//   * Not ported: Arrow Up/Down shortcuts, global volume hotkeys and
//     re-applying a saved volume at startup.
//
// The step size is set by Rust before this script runs, as
// `window.__ytmScrollVolumeSteps` (from `plugins.precise-volume.steps`).
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmScrollVolume) return;
  window.__ytmScrollVolume = true;

  const STEPS = Number(window.__ytmScrollVolumeSteps) || 1;
  const $ = (sel) => document.querySelector(sel);

  // ---------------------------------------------------------------------------
  // The on-screen "NN%" overlay. CSS copied from the original stylesheet.
  // ---------------------------------------------------------------------------
  const HUD_CSS =
    '#volumeHud{z-index:999;pointer-events:none;text-shadow:0 0 12px #00000080;' +
    'padding:10px;transition:opacity .6s;position:absolute;opacity:0}';

  let hideTimer;

  /** Find or create the overlay. Like the original, it sits over the video
   * when the "now playing" page is open, otherwise in the top bar. */
  const getHud = () => {
    let hud = $('#volumeHud');
    const songVideo = $('#song-video');
    const overVideo = songVideo && songVideo.offsetParent !== null; // visible?

    // Rebuild it if the page layout changed since it was created.
    if (hud && hud.dataset.overVideo !== String(overVideo)) {
      hud.remove();
      hud = null;
    }
    if (hud) return hud;

    if (!$('#ytm-volume-hud-style')) {
      const style = document.createElement('style');
      style.id = 'ytm-volume-hud-style';
      style.textContent = HUD_CSS;
      document.head.appendChild(style);
    }
    hud = document.createElement('span');
    hud.id = 'volumeHud';
    hud.dataset.overVideo = String(overVideo);
    if (overVideo) {
      hud.style.cssText = 'top:10px;left:10px;font-size:xxx-large;-webkit-text-stroke:1px black;font-weight:600;';
      songVideo.insertAdjacentElement('afterend', hud);
    } else {
      hud.style.cssText = 'top:18px;right:60px;font-size:xx-large;';
      const navCenter = $('.center-content.ytmusic-nav-bar');
      if (!navCenter) return null;
      navCenter.appendChild(hud);
    }
    return hud;
  };

  /** Show "NN%" and fade it out 2 s after the last change (original: 2000 ms). */
  const showHud = (volume) => {
    const hud = getHud();
    if (!hud) return;
    hud.textContent = `${volume}%`;
    hud.style.opacity = '1';
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => (hud.style.opacity = '0'), 2000);
  };

  // ---------------------------------------------------------------------------
  // Volume change. Port of the original's `f()` / `m()` / `_()` helpers.
  // ---------------------------------------------------------------------------
  const setVolume = (player, volume) => {
    // The player API takes the real 0–100 level, so the change is exactly
    // `STEPS` per notch. (The API server's POST /volume instead moves the
    // slider, which uses a curve; see src/api_server.rs.)
    player.setVolume(volume);

    // YouTube Music's own sliders do not follow `player.setVolume`, so move
    // them by hand. The original shows 1–4% as 5% on the slider (a quirk of
    // the slider), but the real volume is still exact.
    for (const sel of ['#volume-slider', '#expand-volume-slider']) {
      const slider = $(sel);
      if (slider) slider.value = String(volume > 0 && volume < 5 ? 5 : volume);
    }
    // Tooltips on the volume controls show the exact percentage.
    for (const sel of ['#volume-slider', 'tp-yt-paper-icon-button.volume', '#expand-volume-slider', '#expand-volume']) {
      const el = $(sel);
      if (el) el.title = `${volume}%`;
    }
    showHud(volume);
  };

  const onWheel = (event) => {
    if (event.ctrlKey) return; // let Ctrl+wheel zoom the page
    if (event.deltaY === 0) return; // pure sideways scroll

    // Only over the video / album art or the player bar. `composedPath()`
    // also sees through YouTube's shadow-DOM components, where
    // `event.target.closest()` would stop.
    const overPlayer = event
      .composedPath()
      .some((el) => el instanceof Element && (el.id === 'main-panel' || el.localName === 'ytmusic-player-bar'));
    if (!overPlayer) return;

    const player = $('#movie_player');
    if (!player?.getVolume) return;

    event.preventDefault(); // stop the page from scrolling as well
    const up = event.deltaY < 0; // wheel away from you = louder
    const current = Math.round(player.getVolume());
    const next = up ? Math.min(current + STEPS, 100) : Math.max(current - STEPS, 0);
    if (next !== current) setVolume(player, next);
    else showHud(current); // already at 0 or 100: still show where we are
  };

  // `passive: false` is required, otherwise preventDefault() is ignored.
  // `capture: true` lets us see the event before YouTube's own handlers.
  window.addEventListener('wheel', onWheel, { passive: false, capture: true });
})();
