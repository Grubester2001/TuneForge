// Tests for src/scroll_volume.js (mouse-wheel volume).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { load } from './harness.mjs';

const PAGE = `
  <div id="main-panel"><div id="song-video"></div><img id="art"></div>
  <ytmusic-player-bar><div id="bar-inner"></div></ytmusic-player-bar>
  <div class="center-content ytmusic-nav-bar"></div>
  <input id="volume-slider"><input id="expand-volume-slider">
  <tp-yt-paper-icon-button class="volume"></tp-yt-paper-icon-button>
  <div id="elsewhere"></div>
  <div id="movie_player"></div>`;

function setup({ steps, volume = 50 } = {}) {
  const state = { volume, sets: [] };
  const page = load(['scroll_volume.js'], {
    html: PAGE,
    globals: steps === undefined ? {} : { __ytmScrollVolumeSteps: steps },
    before: (win) => {
      const p = win.document.querySelector('#movie_player');
      p.getVolume = () => state.volume;
      p.setVolume = (v) => {
        state.sets.push(v);
        state.volume = v;
      };
    },
  });
  /** Scroll over the element matching `sel`; returns the event. */
  const wheel = (sel, deltaY, extra = {}) => {
    const event = new page.win.WheelEvent('wheel', { deltaY, bubbles: true, cancelable: true, ...extra });
    page.doc.querySelector(sel).dispatchEvent(event);
    return event;
  };
  const hud = () => page.doc.querySelector('#volumeHud');
  return { ...page, state, wheel, hud };
}

test('wheel over the art changes the volume by one step and stops page scrolling', () => {
  const { wheel, state } = setup();
  const up = wheel('#art', -100);
  assert.equal(up.defaultPrevented, true);
  wheel('#art', 100);
  wheel('#art', 100);
  assert.deepEqual(state.sets, [51, 50, 49]);
});

test('wheel over the player bar works too, with the configured step', () => {
  const { wheel, state } = setup({ steps: 5 });
  wheel('#bar-inner', -1);
  assert.deepEqual(state.sets, [55]);
});

test('ctrl+wheel, sideways scroll and other areas are left alone', () => {
  const { wheel, state } = setup();
  assert.equal(wheel('#art', -100, { ctrlKey: true }).defaultPrevented, false);
  assert.equal(wheel('#art', 0, { deltaX: 50 }).defaultPrevented, false);
  assert.equal(wheel('#elsewhere', -100).defaultPrevented, false);
  assert.deepEqual(state.sets, []);
});

test('volume is clamped to 0..100 and the HUD still shows the limit', () => {
  const { wheel, state, hud } = setup({ steps: 10, volume: 95 });
  wheel('#art', -1);
  wheel('#art', -1);
  assert.deepEqual(state.sets, [100]);
  assert.equal(hud().textContent, '100%');
});

test('sliders and tooltips follow; 1-4% shows as 5% on the slider', () => {
  const { wheel, doc } = setup({ volume: 4 });
  wheel('#art', 1); // 3%
  assert.equal(doc.querySelector('#volume-slider').value, '5');
  assert.equal(doc.querySelector('#expand-volume-slider').value, '5');
  assert.equal(doc.querySelector('#volume-slider').title, '3%');
  assert.equal(doc.querySelector('tp-yt-paper-icon-button.volume').title, '3%');
});

test('HUD sits in the nav bar and fades 2 s after the last change', () => {
  const { wheel, hud, doc, clock } = setup();
  wheel('#art', -1);
  assert.equal(hud().parentElement, doc.querySelector('.center-content.ytmusic-nav-bar'));
  assert.equal(hud().textContent, '51%');
  assert.equal(hud().style.opacity, '1');
  clock.advance(1500);
  wheel('#art', -1); // restarts the 2 s timer
  clock.advance(1500);
  assert.equal(hud().style.opacity, '1');
  clock.advance(500);
  assert.equal(hud().style.opacity, '0');
});

test('HUD moves over the video when the video is visible', () => {
  const { wheel, hud, doc } = setup();
  wheel('#art', -1);
  // jsdom has no layout, so pretend #song-video is now displayed.
  Object.defineProperty(doc.querySelector('#song-video'), 'offsetParent', { get: () => doc.body });
  wheel('#art', -1);
  assert.equal(doc.querySelectorAll('#volumeHud').length, 1);
  assert.equal(hud().previousElementSibling, doc.querySelector('#song-video'));
  assert.equal(hud().textContent, '52%');
});

test('nothing happens before the player exists', () => {
  const { wheel, doc } = setup();
  doc.querySelector('#movie_player').remove();
  assert.equal(wheel('#art', -1).defaultPrevented, false);
});
