// =============================================================================
// playback_speed.js — play faster or slower, keeping the pitch.
//
// ORIGIN
//   The "playback-speed" plugin, which put a speed slider in the song's menu.
//   Here it is a button in the player bar, left of the volume:
//     * click        the next speed of 0.5x, 0.75x, 1x, 1.25x, 1.5x, 1.75x, 2x
//     * mouse wheel  0.05x faster (up) or slower (down), from 0.25x to 4x
//     * right-click  back to 1x
//   As in the original, the speed lasts until TuneForge closes and is kept
//   from song to song; the pitch stays the same (the browser's default
//   `preservesPitch`).
//
// KEEPING THE SPEED
//   YouTube Music sets the speed back to 1x when a new song loads. A speed
//   change within SETTLE_MS of a load is undone; any other change (YouTube
//   Music's own speed menu on podcasts) becomes the new speed, so the two
//   never fight. The listeners sit on `document` in the capture phase
//   (media events do not bubble), so they keep working if YouTube Music
//   replaces the <video> element.
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmPlaybackSpeed) return;
  window.__ytmPlaybackSpeed = true;

  const PRESETS = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2];
  const MIN = 0.25;
  const MAX = 4;
  const WHEEL_STEP = 0.05;
  /** How long after a song loads a speed change counts as YouTube Music's reset. */
  const SETTLE_MS = 2000;
  const BUTTON_ID = 'tuneforge-playback-speed';

  let speed = 1;
  let loadedAt = -Infinity;

  /** `rate` kept within MIN..MAX, rounded to hundredths (no 1.2500000001x). */
  const clamp = (rate) => Math.round(Math.min(Math.max(rate, MIN), MAX) * 100) / 100;
  const label = () => `${speed}x`;

  const isMedia = (target) => target instanceof HTMLMediaElement;

  /** Set every media element on the page to the chosen speed. */
  const apply = () => {
    for (const media of document.querySelectorAll('video, audio')) {
      if (media.playbackRate !== speed) media.playbackRate = speed;
    }
  };

  const render = () => {
    const button = document.getElementById(BUTTON_ID);
    if (!button) return;
    button.textContent = label();
    button.setAttribute('aria-label', `Playback speed ${label()}`);
    button.classList.toggle('changed', speed !== 1);
  };

  const setSpeed = (rate) => {
    speed = clamp(rate);
    apply();
    render();
  };

  // ---------------------------------------------------------------------------
  // Keep the speed across songs.
  // ---------------------------------------------------------------------------
  const onLoad = (event) => {
    if (!isMedia(event.target)) return;
    loadedAt = Date.now();
    apply();
  };
  document.addEventListener('loadstart', onLoad, true);
  document.addEventListener('loadedmetadata', onLoad, true);
  document.addEventListener(
    'ratechange',
    (event) => {
      const media = event.target;
      if (!isMedia(media) || media.playbackRate === speed) return;
      if (Date.now() - loadedAt < SETTLE_MS) {
        media.playbackRate = speed; // YouTube Music's reset for the new song
      } else {
        speed = clamp(media.playbackRate); // changed on purpose elsewhere
        render();
      }
    },
    true,
  );

  // ---------------------------------------------------------------------------
  // The button.
  // ---------------------------------------------------------------------------
  const CSS =
    `#${BUTTON_ID}{background:none;border:0;cursor:pointer;min-width:48px;height:40px;` +
    'padding:0 8px;font:500 14px Roboto,Noto Naskh Arabic UI,Arial,sans-serif;' +
    'color:var(--ytmusic-text-secondary,#aaa)}' +
    `#${BUTTON_ID}:hover,#${BUTTON_ID}.changed{color:var(--ytmusic-text-primary,#fff)}`;

  const makeButton = () => {
    const button = document.createElement('button');
    button.id = BUTTON_ID;
    button.type = 'button';
    button.title =
      'Playback speed: click for the next speed, scroll to fine-tune, right-click for normal speed';
    button.addEventListener('click', () => {
      setSpeed(PRESETS.find((preset) => preset > speed + 0.001) ?? PRESETS[0]);
    });
    button.addEventListener('contextmenu', (event) => {
      event.preventDefault();
      setSpeed(1);
    });
    button.addEventListener(
      'wheel',
      (event) => {
        event.preventDefault();
        setSpeed(speed + (event.deltaY < 0 ? WHEEL_STEP : -WHEEL_STEP));
      },
      { passive: false },
    );
    return button;
  };

  /** Put the button in the player bar if it is not there (YouTube Music
   * builds the bar late, and may rebuild it). */
  const place = () => {
    if (document.getElementById(BUTTON_ID)) return true;
    const controls = document.querySelector('ytmusic-player-bar .right-controls-buttons');
    if (!controls) return false;
    if (!document.getElementById(`${BUTTON_ID}-style`)) {
      const style = document.createElement('style');
      style.id = `${BUTTON_ID}-style`;
      style.textContent = CSS;
      document.head.append(style);
    }
    controls.prepend(makeButton());
    render();
    return true;
  };

  // Poll every 500 ms until the player bar exists (up to 2 minutes), then
  // check again whenever a new song starts.
  const started = Date.now();
  const timer = setInterval(() => {
    if (place() || Date.now() - started > 120_000) clearInterval(timer);
  }, 500);
  window.addEventListener('ytm-bridge:video-changed', place);
})();
