// Tests for src/bridge.js (page <-> Rust wiring).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { flush, load, plain, spy } from './harness.mjs';

const PAGE = `
  <div id="movie_player"></div>
  <ytmusic-player-bar>
    <button class="previous-button ytmusic-player-bar"></button>
    <button class="next-button ytmusic-player-bar"></button>
    <div id="like-button-renderer" like-status="INDIFFERENT"></div>
  </ytmusic-player-bar>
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
  assert.deepEqual(plain(messages[0]), { type: 'ready' });
  assert.equal(messages[1].type, 'state');
});

test('waits for a player that appears later', async () => {
  const { win, doc, messages } = load(['bridge.js']);
  assert.equal(messages.length, 0);
  const p = doc.createElement('div');
  p.id = 'movie_player';
  p.getPlayerState = () => 1;
  doc.body.append(p);
  await flush();
  assert.deepEqual(plain(messages[0]), { type: 'ready' });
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

test('player state is sent at start and whenever it changes', async () => {
  const { win, api, doc, messages, clock } = setup();
  const states = () => messages.filter((m) => m.type === 'state').map((m) => plain(m.state));
  const bar = doc.querySelector('ytmusic-player-bar');

  assert.deepEqual(states(), [
    { volume: 50, isMuted: false, shuffle: false, repeatMode: 'ALL', likeStatus: 'INDIFFERENT', fullscreen: false },
  ]);

  // Several changes at once: one message.
  bar.setAttribute('shuffle-on', '');
  bar.setAttribute('player-fullscreened', '');
  await flush();
  assert.equal(states().length, 2);
  assert.equal(states()[1].shuffle, true);
  assert.equal(states()[1].fullscreen, true);

  doc.querySelector('#like-button-renderer').setAttribute('like-status', 'LIKE');
  await flush();
  assert.equal(states()[2].likeStatus, 'LIKE');

  api.volume = 20;
  doc.querySelector('video').dispatchEvent(new win.Event('volumechange'));
  await flush();
  assert.equal(states()[3].volume, 20);

  // Unrelated attributes and quiet time send nothing.
  bar.setAttribute('aria-label', 'x');
  await flush();
  clock.advance(5000);
  assert.equal(states().length, 4);
});

test('the safety check catches changes nothing reported', () => {
  const { api, messages, clock } = setup();
  api.volume = 70; // changed without an event
  clock.advance(29_999);
  assert.equal(messages.filter((m) => m.type === 'state').length, 1);
  clock.advance(1);
  assert.equal(messages.filter((m) => m.type === 'state').at(-1).state.volume, 70);
});

// ---- queue and page requests ------------------------------------------------

/** Add a fake `#queue` panel and `ytmusic-app` to a set-up page. */
function fakeQueue(page, items = []) {
  const { doc } = page;
  const queueEl = doc.createElement('div');
  queueEl.id = 'queue';
  const actions = spy(queueEl, 'dispatch');
  const storeActions = [];
  const state = { queue: { items, queueContextParams: 'ctx', nextQueueItemId: 9 } };
  queueEl.queue = {
    getItems: () => items,
    autoPlaying: true,
    continuation: 'more',
    store: { store: { getState: () => state, dispatch: (a) => storeActions.push(a) } },
  };
  const app = doc.createElement('ytmusic-app');
  const fetches = [];
  app.networkManager = {
    fetch: async (path, body) => {
      fetches.push({ path, body: plain(body) });
      return path === '/search' ? { contents: ['hit'] } : { queueDatas: [{ content: { id: 'new' } }, null] };
    },
  };
  const searchBox = doc.createElement('ytmusic-search-box');
  searchBox.getSearchboxStats = () => ({ stats: 1 });
  doc.body.append(queueEl, app, searchBox);
  return { actions, storeActions, fetches };
}

const selected = (id) => ({ playlistPanelVideoRenderer: { videoId: id, selected: true } });
const plainItem = (id) => ({ playlistPanelVideoRenderer: { videoId: id } });

test('queue commands dispatch the web app actions', () => {
  const page = setup();
  const { actions, storeActions } = fakeQueue(page);
  const run = (...args) => page.win.__ytmBridge.run(...args);
  run('moveInQueue', 3, 0);
  run('removeFromQueue', 2);
  run('setQueueIndex', 4);
  run('clearQueue');
  assert.deepEqual(plain(actions), [
    [{ type: 'MOVE_ITEM', payload: { fromIndex: 3, toIndex: 0 } }],
    [{ type: 'REMOVE_ITEM', payload: 2 }],
    [{ type: 'SET_INDEX', payload: 4 }],
    [{ type: 'CLEAR' }],
  ]);
  assert.deepEqual(plain(storeActions), [{ type: 'SET_PLAYER_PAGE_INFO', payload: { open: false } }]);
});

test('addToQueue fetches the entry and inserts it after the playing song', async () => {
  const page = setup();
  const { actions, fetches } = fakeQueue(page, [plainItem('a'), selected('b'), plainItem('c')]);
  page.win.__ytmBridge.run('addToQueue', 'new', 'INSERT_AFTER_CURRENT_VIDEO');
  await flush();
  assert.deepEqual(fetches, [
    {
      path: '/music/get_queue',
      body: { queueContextParams: 'ctx', queueInsertPosition: 'INSERT_AFTER_CURRENT_VIDEO', videoIds: ['new'] },
    },
  ]);
  const [[action]] = plain(actions);
  assert.equal(action.type, 'ADD_ITEMS');
  assert.equal(action.payload.index, 2);
  assert.deepEqual(action.payload.items, [{ id: 'new' }]);
  assert.equal(action.payload.nextQueueItemId, 9);
});

test('addToQueue appends at the end by default, or when nothing is selected', async () => {
  const page = setup();
  const { actions } = fakeQueue(page, [plainItem('a'), plainItem('b')]);
  page.win.__ytmBridge.run('addToQueue', 'new');
  page.win.__ytmBridge.run('addToQueue', 'new', 'INSERT_AFTER_CURRENT_VIDEO');
  await flush();
  assert.deepEqual(plain(actions).map(([a]) => a.payload.index), [2, 2]);
});

test('getQueue answers with the items and paging info', async () => {
  const page = setup();
  fakeQueue(page, [plainItem('a')]);
  await page.win.__ytmBridge.request(7, 'getQueue');
  const reply = page.messages.at(-1);
  assert.deepEqual(reply, {
    type: 'response',
    id: 7,
    data: { items: [plainItem('a')], autoPlaying: true, continuation: 'more' },
  });
});

test('search goes through the web app with the search box stats', async () => {
  const page = setup();
  const { fetches } = fakeQueue(page);
  await page.win.__ytmBridge.request(8, 'search', 'daft punk', null, 'next-page');
  assert.deepEqual(fetches, [
    { path: '/search', body: { query: 'daft punk', continuation: 'next-page', suggestStats: { stats: 1 } } },
  ]);
  assert.deepEqual(page.messages.at(-1), { type: 'response', id: 8, data: { contents: ['hit'] } });
});

test('requests that cannot be answered still reply, with null', async () => {
  const page = setup(); // no #queue, no ytmusic-app
  await page.win.__ytmBridge.request(1, 'search', 'x');
  await page.win.__ytmBridge.request(2, 'nope');
  const replies = page.messages.filter((m) => m.type === 'response');
  assert.deepEqual(replies, [
    { type: 'response', id: 1, data: null },
    { type: 'response', id: 2, data: null },
  ]);
  assert.ok(page.logs.some((l) => l.text.includes('unknown request')));
});

test('a failing async command is logged', async () => {
  const page = setup();
  const { doc } = page;
  fakeQueue(page);
  doc.querySelector('ytmusic-app').networkManager.fetch = async () => {
    throw new Error('offline');
  };
  page.win.__ytmBridge.run('addToQueue', 'new');
  await flush();
  assert.ok(page.logs.some((l) => l.level === 'error' && l.text.includes('command failed')));
});

test('changeVolume hands the step to the precise-volume script', () => {
  const page = setup();
  const calls = [];
  page.win.__ytmScrollVolume = { change: (up) => calls.push(up) };
  page.win.__ytmBridge.run('changeVolume', true);
  page.win.__ytmBridge.run('changeVolume', false);
  assert.deepEqual(calls, [true, false]);
});
