// Tests for src/video_toggle.js (Song | Video switch).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { flush, load } from './harness.mjs';

const BLANK = 'data:image/gif;base64,R0lGODlhAQABAAAAACw=';

const PAGE = `
  <ytmusic-player-page>
    <ytmusic-player>
      <div id="song-video" class="ytmusic-player"><video></video></div>
      <div id="song-image"><img id="img" class="style-scope yt-img-shadow" src="${BLANK}"></div>
    </ytmusic-player>
    <ytmusic-av-toggle></ytmusic-av-toggle>
  </ytmusic-player-page>
  <div id="player"><span id="existing"></span></div>
  <div id="movie_player"></div>`;

const OMV = 'MUSIC_VIDEO_TYPE_OMV';
const ATV = 'MUSIC_VIDEO_TYPE_ATV';

/** Load the script with a fake player reporting `musicVideoType`. */
function setup(config = {}, musicVideoType = OMV) {
  const page = load(['video_toggle.js'], {
    html: PAGE,
    globals: { __ytmVideoToggleConfig: config },
    before: (win) => {
      win.document.querySelector('#movie_player').getPlayerResponse = () => ({
        videoDetails: {
          musicVideoType,
          thumbnail: { thumbnails: [{ url: 'small' }, { url: 'https://i.ytimg.com/vi/x/max.jpg?sqp=1' }] },
        },
      });
    },
  });
  page.clock.advance(250); // whenReady() polls every 250 ms
  const $ = (sel) => page.doc.querySelector(sel);
  const trackChanged = (type) =>
    page.win.dispatchEvent(new page.win.CustomEvent('ytm-bridge:video-changed', { detail: { musicVideoType: type } }));
  const flip = (checked) => {
    const box = $('.video-switch-button-checkbox');
    box.checked = checked;
    box.dispatchEvent(new page.win.Event('change'));
  };
  return { ...page, $, trackChanged, flip };
}

test('custom mode adds the switch at the top of #player', () => {
  const { $, doc } = setup();
  const container = $('#player').firstElementChild;
  assert.equal(container.id, 'ytmd-video-toggle-switch-button-container');
  assert.equal(container.style.justifyContent, 'flex-start');
  assert.equal($('.video-switch-button').dataset.videoButtonText, 'Video');
  assert.equal($('.video-switch-button-label').textContent, 'Song');
  assert.ok(doc.body.classList.contains('video-toggle-custom-mode'));
  assert.ok(doc.getElementById('ytm-video-toggle-style'));
});

test('align moves the switch', () => {
  assert.equal(setup({ align: 'right' }).$('#ytmd-video-toggle-switch-button-container').style.justifyContent, 'flex-end');
  assert.equal(setup({ align: 'middle' }).$('#ytmd-video-toggle-switch-button-container').style.justifyContent, 'center');
});

test('a music video starts with the video shown', () => {
  const { $ } = setup();
  assert.equal($('.video-switch-button-checkbox').checked, true);
  assert.equal($('ytmusic-player').getAttribute('playback-mode'), 'OMV_PREFERRED');
  assert.equal($('#song-video').style.display, 'block');
  assert.equal($('#song-image').style.display, 'none');
});

test('flipping to Song shows the art, uses the thumbnail and saves the choice', () => {
  const { $, flip, messages } = setup();
  flip(false);
  assert.equal($('ytmusic-player').getAttribute('playback-mode'), 'ATV_PREFERRED');
  assert.equal($('#song-video').style.display, 'none');
  assert.equal($('#song-image').style.display, 'block');
  // The blank placeholder is replaced by the video's thumbnail, query dropped.
  assert.equal($('#img').src, 'https://i.ytimg.com/vi/x/max.jpg');
  assert.deepEqual(messages, [{ type: 'video-toggle-hide-video', hideVideo: true }]);

  flip(true);
  assert.deepEqual(messages.at(-1), { type: 'video-toggle-hide-video', hideVideo: false });
});

test('the saved choice applies to the next music video', () => {
  const { $, trackChanged } = setup({ hideVideo: true });
  assert.equal($('.video-switch-button-checkbox').checked, false);
  trackChanged(OMV);
  assert.equal($('#song-image').style.display, 'block');
});

test('audio-only tracks hide the switch without changing the saved choice', () => {
  const { $, trackChanged, messages } = setup();
  trackChanged(ATV);
  assert.equal($('#ytmd-video-toggle-switch-button-container').style.display, 'none');
  assert.equal($('#song-image').style.display, 'block');
  assert.deepEqual(messages, []); // the original wrongly saved hideVideo here

  trackChanged(OMV); // the video comes back for the next music video
  assert.equal($('#ytmd-video-toggle-switch-button-container').style.display, 'flex');
  assert.equal($('#song-video').style.display, 'block');
});

test('real album art is never replaced', () => {
  const { $, trackChanged } = setup({}, ATV);
  $('#img').src = 'https://lh3.googleusercontent.com/album-art';
  trackChanged(ATV);
  assert.equal($('#img').src, 'https://lh3.googleusercontent.com/album-art');
});

test('art reset to the placeholder later is fixed again', async () => {
  const { $, flip } = setup();
  flip(false);
  $('#img').src = BLANK;
  await flush();
  assert.equal($('#img').src, 'https://i.ytimg.com/vi/x/max.jpg');
});

test('clicks on the switch do not reach the player', () => {
  const { $, win } = setup();
  let reached = false;
  $('#player').addEventListener('click', () => (reached = true));
  $('.video-switch-button').dispatchEvent(new win.Event('click', { bubbles: true }));
  assert.equal(reached, false);
});

test('native mode forces YouTube Music toggle on, disabled forces it off', () => {
  const native = setup({ mode: 'native' });
  assert.ok(native.$('ytmusic-player').hasAttribute('has-av-switcher'));
  assert.ok(native.$('ytmusic-player-page').hasAttribute('has-av-switcher'));
  assert.equal(native.$('ytmusic-av-toggle').hasAttribute('toggle-disabled'), false);
  assert.equal(native.$('#ytmd-video-toggle-switch-button-container'), null);

  const disabled = setup({ mode: 'disabled' });
  assert.equal(disabled.$('ytmusic-player').hasAttribute('has-av-switcher'), false);
  assert.ok(disabled.$('ytmusic-av-toggle').hasAttribute('toggle-disabled'));
});

test('forceHide removes the panel and adds no switch', () => {
  const { $, doc } = setup({ forceHide: true });
  assert.ok(doc.body.classList.contains('video-toggle-force-hide'));
  assert.equal(doc.body.classList.contains('video-toggle-custom-mode'), false);
  assert.equal($('#ytmd-video-toggle-switch-button-container'), null);
});

test('waits for the player UI, and gives up after 2 minutes', () => {
  const { doc, clock } = load(['video_toggle.js'], { globals: { __ytmVideoToggleConfig: {} } });
  clock.advance(121_000);
  // Too late: the poll has stopped, so adding the UI now changes nothing.
  doc.body.insertAdjacentHTML('beforeend', PAGE);
  clock.advance(1000);
  assert.equal(doc.querySelector('#ytmd-video-toggle-switch-button-container'), null);
});
