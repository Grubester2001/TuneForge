// Tests for src/stations.js (the Pandora, iHeartRadio and Seeburg 1000 tabs).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { flush, load, plain } from './harness.mjs';

const PANDORA_BAR = `
  <div data-qa="mini_track_title">Song A</div>
  <div data-qa="mini_track_artist_name">Artist A</div>
  <button data-qa="play_button"></button>
  <button data-qa="skip_button"></button>
  <button data-qa="replay_button"></button>
  <audio></audio>`;

const pandora = (html = PANDORA_BAR) =>
  load(['stations.js'], { html, url: 'https://www.pandora.com/station/play/1', siteId: 'pandora' });

/** Count clicks on the element matching `selector`. */
const clicks = (doc, selector) => {
  const counter = { count: 0 };
  doc.querySelector(selector).addEventListener('click', () => counter.count++);
  return counter;
};

test('reports the track and play state from the player bar', () => {
  const { messages, clock } = pandora();
  clock.advance(1000);
  assert.deepEqual(messages.map((m) => m.type), ['ready', 'media-changed', 'play-state']);
  assert.deepEqual(plain(messages[1].media), {
    id: 'Artist A\nSong A',
    title: 'Song A',
    channel: 'Artist A',
    url: 'https://www.pandora.com/station/play/1',
    durationSeconds: null,
    artwork: null,
    isTrack: true,
    isLive: false,
  });
  // Only the play button shows: paused.
  assert.equal(messages[2].paused, true);

  clock.advance(5000);
  assert.equal(messages.length, 3, 'nothing is sent while nothing changes');
});

test('commands press the player buttons', () => {
  const { win, doc } = pandora();
  const play = clicks(doc, '[data-qa="play_button"]');
  const skip = clicks(doc, '[data-qa="skip_button"]');
  const replay = clicks(doc, '[data-qa="replay_button"]');
  win.__stationBridge.run('togglePlay');
  win.__stationBridge.run('next');
  win.__stationBridge.run('previous');
  assert.deepEqual([play.count, skip.count, replay.count], [1, 1, 1]);

  // Playing (the pause button shows): play does nothing, pause presses it.
  doc.querySelector('[data-qa="play_button"]').remove();
  doc.body.insertAdjacentHTML('beforeend', '<button data-qa="pause_button"></button>');
  const pause = clicks(doc, '[data-qa="pause_button"]');
  win.__stationBridge.run('play');
  win.__stationBridge.run('pause');
  assert.equal(pause.count, 1);
});

test('volume and mute act on the audio element', () => {
  const { win, doc } = pandora();
  const audio = doc.querySelector('audio');
  win.__stationBridge.run('setVolume', 40);
  assert.equal(audio.volume, 0.4);
  win.__stationBridge.run('toggleMute');
  assert.equal(audio.muted, true);
});

test('does nothing on another site', () => {
  const { win, messages, clock } = load(['stations.js'], {
    html: PANDORA_BAR,
    url: 'https://www.iheart.com/',
    siteId: 'pandora',
  });
  clock.advance(2000);
  assert.equal(win.__stationBridge, undefined);
  assert.deepEqual(messages, []);
});

test('iHeartRadio: the station stands in for the artist, its link for the page', () => {
  const html = `
    <div data-test="player-container">
      <a data-test="title-link">Morning Show</a>
      <a data-test="subtitle-link" href="https://www.iheart.com/live/z100-1469/">Z100</a>
    </div>
    <button data-test="player-play-button"></button>
    <audio></audio>`;
  const { messages, clock } = load(['stations.js'], {
    html,
    url: 'https://www.iheart.com/live/z100-1469/',
    siteId: 'iheartradio',
  });
  clock.advance(1000);
  const media = messages.find((m) => m.type === 'media-changed').media;
  assert.equal(media.channel, 'Z100');
  assert.equal(media.url, 'https://www.iheart.com/live/z100-1469/');
  assert.equal(media.isLive, true);
  assert.equal(media.isTrack, false, "a station's own name is not a song");
});

test("iHeartRadio: the station's own name between songs is not a song", () => {
  const bar = (title, artist) => `
    <div data-test="player-container">
      <a data-test="title-link">${title}</a>
      <a data-test="description-link">${artist}</a>
      <a data-test="subtitle-link" href="https://www.iheart.com/live/x/">iHeart Christmas Classics</a>
    </div>
    <button data-test="player-play-button"></button>
    <audio></audio>`;
  const { messages, clock, doc } = load(['stations.js'], {
    html: bar('Sleigh Ride', 'Andy Williams'),
    url: 'https://www.iheart.com/live/x/',
    siteId: 'iheartradio',
  });
  clock.advance(1000);
  doc.body.innerHTML = bar('iHeart Christmas Classics', 'Christmas Classics, Commercial-Free');
  clock.advance(1000);
  const flags = messages
    .filter((m) => m.type === 'media-changed')
    .map((m) => [m.media.title, m.media.isTrack]);
  assert.deepEqual(flags, [
    ['Sleigh Ride', true],
    ['iHeart Christmas Classics', false],
  ]);
});

test('the cover comes from the media session, and a late one is sent too', () => {
  const session = { metadata: null };
  const { messages, clock } = load(['stations.js'], {
    html: PANDORA_BAR,
    url: 'https://www.pandora.com/station/play/1',
    siteId: 'pandora',
    before: (win) => Object.defineProperty(win.navigator, 'mediaSession', { value: session }),
  });
  clock.advance(1000);
  session.metadata = {
    title: 'Song A',
    artwork: [
      { src: 'https://img.example/small.jpg', sizes: '96x96' },
      { src: 'https://img.example/big.jpg', sizes: '512x512' },
    ],
  };
  clock.advance(1000);
  const covers = messages.filter((m) => m.type === 'media-changed').map((m) => m.media.artwork);
  assert.deepEqual(covers, [null, 'https://img.example/big.jpg']);
});

test('without the player-bar markers, the media session names the track', () => {
  const html = `
    <div data-test="player-container"><span>88.3 The Journey</span></div>
    <button data-test="player-play-button"></button>
    <audio></audio>`;
  const { messages, clock } = load(['stations.js'], {
    html,
    url: 'https://www.iheart.com/',
    siteId: 'iheartradio',
    before: (win) => {
      Object.defineProperty(win.navigator, 'mediaSession', {
        value: { metadata: { title: '88.3 The Journey', artist: '', album: 'KJRN' } },
      });
    },
  });
  clock.advance(1000);
  const media = messages.find((m) => m.type === 'media-changed').media;
  assert.equal(media.title, '88.3 The Journey');
  assert.equal(media.channel, 'KJRN');
  assert.equal(media.isTrack, false, 'the media session may name the station');
});

test('Seeburg 1000: the stream server names the song, else the fixed title shows', async () => {
  let reply = { data: [{ track: { title: 'Moon River', artist: 'Orchestra' } }] };
  const fetch = async () => ({ json: async () => reply });
  const { messages, clock } = load(['stations.js'], {
    html: '<audio></audio>',
    url: 'https://seeburg1000.com/player/',
    siteId: 'seeburg',
    globals: { fetch },
  });
  await flush();
  clock.advance(1000);
  const changes = () => messages.filter((m) => m.type === 'media-changed');
  const songs = () => changes().map((m) => m.media.title);
  assert.deepEqual(songs(), ['Moon River']);
  assert.equal(changes()[0].media.isTrack, true);

  reply = {};
  clock.advance(30_000);
  await flush();
  clock.advance(1000);
  assert.deepEqual(songs(), ['Moon River', 'Background music, 24/7']);
  assert.equal(changes()[1].media.isTrack, false);
});
