// Tests for src/playback_speed.js (the speed button).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { load } from './harness.mjs';

const BAR =
  '<ytmusic-player-bar><div class="right-controls-buttons"><span id="volume"></span></div>' +
  '</ytmusic-player-bar><video></video>';

/** A page with a player bar and a <video> whose speed the test controls. */
function setup({ html = BAR } = {}) {
  const page = load(['playback_speed.js'], { html });
  const video = page.doc.querySelector('video');
  let rate = 1;
  // jsdom does not play media: keep the rate in a plain property, and fire
  // `ratechange` when the page script changes it, like a browser does.
  Object.defineProperty(video, 'playbackRate', {
    get: () => rate,
    set: (value) => {
      rate = value;
      video.dispatchEvent(new page.win.Event('ratechange'));
    },
  });
  /** Change the rate from outside the script (YouTube Music). */
  const changeRateBehindItsBack = (value) => {
    rate = value;
    video.dispatchEvent(new page.win.Event('ratechange'));
  };
  const fire = (type) => video.dispatchEvent(new page.win.Event(type));
  page.clock.advance(500);
  const button = () => page.doc.getElementById('tuneforge-playback-speed');
  return { ...page, video, rate: () => rate, changeRateBehindItsBack, fire, button };
}

const click = (page, el) => el.dispatchEvent(new page.win.MouseEvent('click', { bubbles: true }));
const wheel = (page, el, deltaY) =>
  el.dispatchEvent(new page.win.WheelEvent('wheel', { deltaY, cancelable: true }));

test('the button sits first in the player bar and shows 1x', () => {
  const page = setup();
  const controls = page.doc.querySelector('.right-controls-buttons');
  assert.equal(controls.firstElementChild, page.button());
  assert.equal(page.button().textContent, '1x');
  assert.equal(page.doc.querySelectorAll('#tuneforge-playback-speed').length, 1);
});

test('a click steps through the presets and wraps around', () => {
  const page = setup();
  const seen = [];
  for (let i = 0; i < 7; i += 1) {
    click(page, page.button());
    seen.push(page.button().textContent);
  }
  assert.deepEqual(seen, ['1.25x', '1.5x', '1.75x', '2x', '0.5x', '0.75x', '1x']);
  assert.equal(page.rate(), 1);
});

test('the wheel fine-tunes within 0.25x to 4x, and right-click resets', () => {
  const page = setup();
  wheel(page, page.button(), -100);
  wheel(page, page.button(), -100);
  assert.equal(page.rate(), 1.1);
  assert.equal(page.button().textContent, '1.1x');
  assert.ok(page.button().classList.contains('changed'));

  for (let i = 0; i < 40; i += 1) wheel(page, page.button(), 100);
  assert.equal(page.rate(), 0.25);

  const menu = new page.win.MouseEvent('contextmenu', { cancelable: true });
  page.button().dispatchEvent(menu);
  assert.ok(menu.defaultPrevented, 'no browser menu');
  assert.equal(page.rate(), 1);
  assert.ok(!page.button().classList.contains('changed'));
});

test("YouTube Music's reset on a new song is undone", () => {
  const page = setup();
  click(page, page.button()); // 1.25x
  page.clock.advance(10_000);

  page.fire('loadstart');
  page.changeRateBehindItsBack(1);
  assert.equal(page.rate(), 1.25);
  assert.equal(page.button().textContent, '1.25x');
});

test('a change made elsewhere later becomes the speed', () => {
  const page = setup();
  page.fire('loadstart');
  page.clock.advance(10_000);

  page.changeRateBehindItsBack(1.5);
  assert.equal(page.rate(), 1.5);
  assert.equal(page.button().textContent, '1.5x');
});

test('the button comes back when YouTube Music rebuilds the bar', () => {
  const page = setup();
  page.button().remove();
  page.win.dispatchEvent(new page.win.CustomEvent('ytm-bridge:video-changed'));
  assert.ok(page.button());
});

test('waits for a player bar that is built late', () => {
  const page = setup({ html: '<video></video>' });
  assert.equal(page.button(), null);
  page.doc.body.insertAdjacentHTML(
    'afterbegin',
    '<ytmusic-player-bar><div class="right-controls-buttons"></div></ytmusic-player-bar>',
  );
  page.clock.advance(500);
  assert.ok(page.button());
});
