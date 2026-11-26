// Tests for src/bridge.js (page <-> Rust wiring).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { flush, load, plain, spy } from './harness.mjs';

const PAGE = `
  <div id="movie_player"></div>
  <ytmusic-player-bar>
    <button class="previous-button ytmusic-player-bar"></button>
    <button class="next-button ytmusic-player-bar"></button>
  </ytmusic-player-bar>
  <div id="like-button-renderer" like-status="INDIFFERENT"></div>
  <button class="fullscreen-button"></button>
  <button class="exit-fullscreen-button"></button>
  <div id="progress-bar"></div>
  <video></video>`;

const PLAYER_RESPONSE = {
  videoDetails: { videoId: 'abc', title: 'Get Lucky', musicVideoType: 'MUSIC_VIDEO_TYPE_ATV' },
  microformat: { microformatDataRenderer: { urlCanonical: 'https://music.youtube.com/watch?v=abc' } },
  responseContext: { serviceTrackingParams: [{ params: [] }], other: 'dropped' },
  streamingData: { formats: ['huge'] },
};

/** Album metadata as YouTube nests it in the "watch next" response. */
const watchNext = (album) => ({
  playerOverlays: {
    playerOverlayRenderer: {
      browserMediaSession: { browserMediaSessionRenderer: { album: { runs: [{ text: album }] } } },
    },
  },
});

/**
 * Give the fake `#movie_player` the API bridge.js uses, and capture the
 * `videodatachange` listener (YouTube calls it as `fn(name, data)`, not
 * with a DOM event).
 */
function fakePlayer(win, { state = 1, volume = 50 } = {}) {
  const p = win.document.querySelector('#movie_player');
  const api = {
    calls: {},
    onData: null,
    state,
    volume,
  };
  for (const name of ['playVideo', 'pauseVideo', 'seekTo', 'seekBy']) api.calls[name] = spy(p, name);
  p.getPlayerState = () => api.state;
  p.getVolume = () => api.volume;
  p.isMuted = () => false;
  p.getPlayerResponse = () => structuredClone(PLAYER_RESPONSE);
  const addEventListener = p.addEventListener.bind(p);
  p.addEventListener = (type, fn, opts) => {
    if (type === 'videodatachange') api.onData = fn;
    else addEventListener(type, fn, opts);
  };
  return api;
}

/** Load bridge.js on the standard page, with a fake player and player bar. */
function setup(opts) {
  let api;
  let bar;
  const page = load(['bridge.js'], {
    html: PAGE,
    before: (win) => {
      api = fakePlayer(win, opts);
      const el = win.document.querySelector('ytmusic-player-bar');
      bar = {
        repeat: spy(el, 'onRepeatButtonClick'),
        volume: spy(el, 'updateVolume'),
        mute: spy(el, 'onVolumeClick'),
        shuffle: [],
      };
      el.queue = { shuffle: () => bar.shuffle.push(true) };
      el.getState = () => ({ queue: { repeatMode: 'ALL' } });
      // jsdom never loads media, so duration is NaN: no "already playing" report.
    },
  });
  return { ...page, api, bar };
}

test('does nothing outside the top YouTube Music document', () => {
  const { win } = load(['bridge.js'], { url: 'https://accounts.google.com/' });
  assert.equal(win.__ytmBridge, undefined);
});

test('announces itself once the player exists', () => {
  const { messages } = setup();
  assert.deepEqual(plain(messages), [{ type: 'ready' }]);
});

test('waits for a player that appears later', async () => {
  const { win, doc, messages } = load(['bridge.js']);
  assert.equal(messages.length, 0);
  const p = doc.createElement('div');
  p.id = 'movie_player';
  p.getPlayerState = () => 1;
  doc.body.append(p);
  await flush();
  assert.deepEqual(plain(messages), [{ type: 'ready' }]);
  assert.equal(typeof win.__ytmBridge.run, 'function');
});

test('player commands call the player API', () => {
  const { win, api } = setup();
  const run = (...args) => win.__ytmBridge.run(...args);
  run('play');
  run('pause');
  run('seekTo', 30);
  run('seekBy', -10);
  assert.equal(api.calls.playVideo.length, 1);
  assert.equal(api.calls.pauseVideo.length, 1);
  assert.deepEqual(api.calls.seekTo, [[30]]);
  assert.deepEqual(api.calls.seekBy, [[-10]]);
});

test('togglePlay plays only when paused (state 2)', () => {
  const { win, api } = setup({ state: 2 });
  win.__ytmBridge.run('togglePlay');
  assert.equal(api.calls.playVideo.length, 1);
  api.state = 1;
  win.__ytmBridge.run('togglePlay');
  assert.equal(api.calls.pauseVideo.length, 1);
});

test('next/previous click the on-screen buttons', () => {
  const { win, doc } = setup();
  const clicks = [];
  for (const sel of ['.next-button', '.previous-button']) {
    doc.querySelector(sel).addEventListener('click', () => clicks.push(sel));
  }
  win.__ytmBridge.run('next');
  win.__ytmBridge.run('previous');
  assert.deepEqual(clicks, ['.next-button', '.previous-button']);
});

test('player bar commands', () => {
  const { win, bar } = setup();
  win.__ytmBridge.run('switchRepeat', 3);
  win.__ytmBridge.run('setVolume', 40);
  win.__ytmBridge.run('toggleMute');
  win.__ytmBridge.run('shuffle');
  assert.equal(bar.repeat.length, 3);
  assert.deepEqual(bar.volume, [[40]]);
  assert.equal(bar.mute.length, 1);
  assert.equal(bar.shuffle.length, 1);
});

test('updateLike calls the like button', () => {
  const { win, doc } = setup();
  const calls = spy(doc.querySelector('#like-button-renderer'), 'updateLikeStatus');
  win.__ytmBridge.run('updateLike', 'DISLIKE');
  assert.deepEqual(calls, [['DISLIKE']]);
});

test('setFullscreenUi only clicks when the state differs', () => {
  const { win, doc } = setup();
  const clicks = [];
  for (const sel of ['.fullscreen-button', '.exit-fullscreen-button']) {
    doc.querySelector(sel).addEventListener('click', () => clicks.push(sel));
  }
  win.__ytmBridge.run('setFullscreenUi', false); // already not fullscreen
  win.__ytmBridge.run('setFullscreenUi', true);
  doc.querySelector('ytmusic-player-bar').setAttribute('player-fullscreened', '');
  win.__ytmBridge.run('setFullscreenUi', false);
  assert.deepEqual(clicks, ['.fullscreen-button', '.exit-fullscreen-button']);
});

test('unknown and failing commands are logged, not thrown', () => {
  const { win, logs, api } = setup();
  win.__ytmBridge.run('rm -rf');
  api.calls.playVideo.length = 0;
  win.document.querySelector('#movie_player').playVideo = () => {
    throw new Error('boom');
  };
  win.__ytmBridge.run('play');
  assert.ok(logs.some((l) => l.level === 'warn' && l.text.includes('unknown command')));
  assert.ok(logs.some((l) => l.level === 'error' && l.text.includes('command failed')));
});

test('dataloaded + dataupdated reports the track once, trimmed', () => {
  const { win, api, messages } = setup();
  const changed = [];
  win.addEventListener('ytm-bridge:video-changed', (e) => changed.push(plain(e.detail)));

  api.onData('dataloaded', { videoId: 'abc' });
  api.onData('dataupdated', { videoId: 'abc', ytmdWatchNextResponse: watchNext('RAM') });
  api.onData('dataupdated', { videoId: 'abc' }); // a second update is not a new track

  const reports = messages.filter((m) => m.type === 'video-src-changed');
  assert.equal(reports.length, 1);
  const sent = reports[0].playerResponse;
  assert.deepEqual(Object.keys(sent).sort(), ['microformat', 'responseContext', 'videoDetails']);
  assert.equal(sent.videoDetails.album, 'RAM');
  assert.equal(sent.videoDetails.isPaused, false);
  assert.equal(sent.videoDetails.elapsedSeconds, 0);
  assert.deepEqual(sent.responseContext, { serviceTrackingParams: [{ params: [] }] });
  assert.deepEqual(changed, [{ videoId: 'abc', musicVideoType: 'MUSIC_VIDEO_TYPE_ATV' }]);
});

test('dataloaded alone reports after 1.5 s', () => {
  const { api, messages, clock } = setup();
  api.onData('dataloaded', { videoId: 'abc' });
  clock.advance(1499);
  assert.equal(messages.filter((m) => m.type === 'video-src-changed').length, 0);
  clock.advance(1);
  assert.equal(messages.filter((m) => m.type === 'video-src-changed').length, 1);
});

test('play and pause on the <video> are reported after the start', () => {
  const { win, doc, messages } = setup();
  const video = doc.querySelector('video');
  let time = 0;
  Object.defineProperty(video, 'currentTime', { get: () => time });

  video.dispatchEvent(new win.Event('playing')); // at 0 s: ignored
  time = 12.7;
  video.dispatchEvent(new win.Event('pause'));
  video.dispatchEvent(new win.Event('playing'));

  const reports = plain(messages.filter((m) => m.type === 'play-or-paused'));
  assert.deepEqual(reports, [
    { type: 'play-or-paused', isPaused: true, elapsedSeconds: 12 },
    { type: 'play-or-paused', isPaused: false, elapsedSeconds: 12 },
  ]);
});

test('progress bar changes become time-changed messages', async () => {
  const { doc, messages } = setup();
  const bar = doc.querySelector('#progress-bar');
  Object.defineProperty(bar, 'value', { get: () => bar.getAttribute('value') });
  bar.setAttribute('value', '42');
  await flush();
  bar.setAttribute('value', 'not a number');
  await flush();
  assert.deepEqual(plain(messages.filter((m) => m.type === 'time-changed')), [
    { type: 'time-changed', seconds: 42 },
  ]);
});

test('player state is polled each second and sent only when it changes', () => {
  const { api, doc, messages, clock } = setup();
  const states = () => messages.filter((m) => m.type === 'state').map((m) => plain(m.state));

  clock.advance(1000);
  assert.deepEqual(states(), [
    { volume: 50, isMuted: false, shuffle: false, repeatMode: 'ALL', likeStatus: 'INDIFFERENT', fullscreen: false },
  ]);
  clock.advance(3000);
  assert.equal(states().length, 1);

  api.volume = 20;
  doc.querySelector('ytmusic-player-bar').setAttribute('shuffle-on', '');
  clock.advance(1000);
  assert.equal(states().length, 2);
  assert.equal(states()[1].volume, 20);
  assert.equal(states()[1].shuffle, true);
});
