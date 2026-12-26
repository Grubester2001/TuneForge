// Tests for src/jellyfin.js (the Jellyfin player page), against a fake server.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { flush, load } from './harness.mjs';

const PAGE = 'http://tuneforge.localhost/jellyfin/';
const SERVER = 'http://music.local:8096';
const SESSION = {
  server: SERVER,
  userId: 'u1',
  userName: 'me',
  accessToken: 'tok',
  deviceId: 'dev',
};

// The page's body, without its own <script> tag (the harness runs the script).
const BODY = readFileSync(new URL('../../src/jellyfin.html', import.meta.url), 'utf8')
  .split('<body>')[1]
  .split('<script')[0];

const album = (id, name, artist = 'Artist A') => ({
  Id: id,
  Name: name,
  Type: 'MusicAlbum',
  AlbumArtist: artist,
  AlbumArtists: [{ Id: 'ar1', Name: artist }],
  ProductionYear: 2021,
  ImageTags: { Primary: `tag-${id}` },
});
const track = (id, name, index) => ({
  Id: id,
  Name: name,
  Type: 'Audio',
  IndexNumber: index,
  RunTimeTicks: 30 * 10_000_000,
  Artists: ['Artist A'],
  AlbumArtist: 'Artist A',
  Album: 'Album One',
  AlbumId: 'al1',
  AlbumPrimaryImageTag: 'tag-al1',
});
const TRACKS = [track('t1', 'Song 1', 1), track('t2', 'Song 2', 2), track('t3', 'Song 3', 3)];
const PLAYLIST = { Id: 'pl1', Name: 'Road trip', Type: 'Playlist', ChildCount: 2, ImageTags: {} };
const GENRE = { Id: 'g1', Name: 'Ambient', Type: 'MusicGenre', ImageTags: {} };
const MIX = [track('m1', 'Mix 1', 1), track('m2', 'Mix 2', 2)];

/**
 * A fake server: answers by path, records every request. `routes` maps a
 * path (without the query) to a JSON body, a status number, or a function
 * of the URL and the request's options.
 */
const fakeServer = (routes = {}) => {
  const requests = [];
  const defaults = {
    '/System/Info/Public': { Id: 'server-1', ProductName: 'Jellyfin Server' },
    '/Users/AuthenticateByName': { AccessToken: 'tok', User: { Id: 'u1', Name: 'me' } },
    '/Items': (url) => {
      const types = url.searchParams.get('IncludeItemTypes');
      if (url.searchParams.get('Filters') === 'IsFavorite') {
        const favourite = { Audio: [TRACKS[0]], MusicAlbum: [album('al1', 'Album One')], MusicArtist: [] }[types];
        return { Items: favourite, TotalRecordCount: favourite.length };
      }
      if (types === 'Playlist') return { Items: [PLAYLIST], TotalRecordCount: 1 };
      if (types === 'MusicAlbum') {
        return { Items: [album('al1', 'Album One'), album('al2', '<img src=x onerror=alert(1)>')], TotalRecordCount: 2 };
      }
      return { Items: TRACKS, TotalRecordCount: TRACKS.length };
    },
    '/Items/al1': album('al1', 'Album One'),
    '/Items/pl1': PLAYLIST,
    '/Items/g1': GENRE,
    '/Playlists/pl1/Items': (url, options) =>
      options.method === 'POST' ? 204 : { Items: TRACKS.slice(0, 2), TotalRecordCount: 2 },
    '/Playlists': { Id: 'pl2' },
    '/MusicGenres': { Items: [GENRE], TotalRecordCount: 1 },
    '/Items/t1/InstantMix': { Items: MIX, TotalRecordCount: MIX.length },
    '/UserFavoriteItems/t1': (url, options) => ({ IsFavorite: options.method === 'POST' }),
    '/Sessions/Playing': 204,
    '/Sessions/Playing/Progress': 204,
    '/Sessions/Playing/Stopped': 204,
    '/Sessions/Logout': 204,
  };
  const all = { ...defaults, ...routes };
  const fetch = async (address, options = {}) => {
    const url = new URL(address);
    requests.push({ url, method: options.method || 'GET', headers: options.headers || {}, body: options.body });
    let answer = all[url.pathname];
    if (typeof answer === 'function') answer = answer(url, options);
    if (answer === undefined) answer = 404;
    const status = typeof answer === 'number' ? answer : 200;
    return {
      ok: status >= 200 && status < 300,
      status,
      json: async () => answer,
    };
  };
  return { fetch, requests };
};

/** Stand-ins for what jsdom's <audio> lacks: play/pause and their state. */
const mediaStubs = (win) => {
  const proto = win.HTMLMediaElement.prototype;
  Object.defineProperty(proto, 'paused', { configurable: true, get() { return this.isPaused ?? true; } });
  proto.play = function play() {
    this.isPaused = false;
    this.dispatchEvent(new win.Event('play'));
    return Promise.resolve();
  };
  proto.pause = function pause() {
    this.isPaused = true;
    this.dispatchEvent(new win.Event('pause'));
  };
  proto.load = function reload() {};
};

/** Let the fake server's promises and the page's awaits run. */
const settle = async () => {
  for (let i = 0; i < 20; i += 1) await flush();
};

/** Open the page; `saved` fills its localStorage first (a later start). */
const openPage = (server = fakeServer(), url = PAGE, saved = {}) => {
  const before = (win) => {
    mediaStubs(win);
    for (const [key, value] of Object.entries(saved)) win.localStorage.setItem(key, value);
  };
  const page = load(['jellyfin.js'], { html: BODY, url, globals: { fetch: server.fetch }, before });
  return { ...page, server };
};

const start = (win, session = SESSION) =>
  win.__jellyfin.start({ session, server: SERVER, userName: 'me', colors: '--bg:#123456;', version: '9.9.9' });

test('asks the app for the sign-in, and shows the form when there is none', () => {
  const { win, doc, messages } = openPage();
  assert.deepEqual(messages.map((m) => m.type), ['ready', 'jellyfin-hello']);
  assert.equal(doc.getElementById('loading').hidden, false);

  win.__jellyfin.start({ session: null, server: SERVER, userName: 'me', colors: '--bg:#fff;', version: '1' });

  assert.equal(doc.getElementById('signin').hidden, false);
  assert.equal(doc.getElementById('app').hidden, true);
  assert.equal(doc.getElementById('signin-server').value, SERVER);
  assert.equal(doc.getElementById('signin-user').value, 'me');
  assert.equal(doc.documentElement.style.getPropertyValue('--bg'), '#fff');
});

test('signing in sends the password only to the server, and the token to the app', async () => {
  // Arrange
  const { win, doc, messages, server } = openPage();
  win.__jellyfin.start({ session: null, server: '', userName: '', colors: '', version: '2.1.0' });
  doc.getElementById('signin-server').value = 'music.local:8096/';
  doc.getElementById('signin-user').value = ' me ';
  doc.getElementById('signin-password').value = 'secret';

  // Act
  doc.getElementById('signin-form').dispatchEvent(new win.Event('submit', { cancelable: true }));
  await settle();

  // Assert
  const auth = server.requests.find((r) => r.url.pathname === '/Users/AuthenticateByName');
  assert.equal(auth.url.origin, SERVER, 'the scheme is added and the trailing slash dropped');
  assert.deepEqual(JSON.parse(auth.body), { Username: 'me', Pw: 'secret' });
  assert.match(auth.headers.Authorization, /^MediaBrowser Client="TuneForge", Device="TuneForge", DeviceId="[^"]+", Version="2\.1\.0"$/);
  const signedIn = messages.find((m) => m.type === 'jellyfin-signed-in');
  assert.deepEqual(
    { ...signedIn, deviceId: undefined },
    { type: 'jellyfin-signed-in', server: SERVER, userId: 'u1', userName: 'me', accessToken: 'tok', deviceId: undefined },
  );
  assert.ok(signedIn.deviceId);
  assert.ok(!JSON.stringify(messages).includes('secret'), 'the password never goes to the app');
  assert.equal(doc.getElementById('signin-password').value, '');
});

test('a wrong password or an unreachable server is explained on the form', async () => {
  const { win, doc, messages } = openPage(fakeServer({ '/Users/AuthenticateByName': 401 }));
  win.__jellyfin.start({ session: null, server: SERVER, userName: 'me', colors: '', version: '1' });
  doc.getElementById('signin-form').dispatchEvent(new win.Event('submit', { cancelable: true }));
  await settle();
  assert.equal(doc.getElementById('signin-error').textContent, 'Cannot sign in: the user name or password is wrong.');
  assert.ok(!messages.some((m) => m.type === 'jellyfin-signed-in'));

  const offline = openPage({ fetch: async () => { throw new TypeError('Failed to fetch'); }, requests: [] });
  offline.win.__jellyfin.start({ session: null, server: SERVER, userName: 'me', colors: '', version: '1' });
  offline.doc.getElementById('signin-form').dispatchEvent(new offline.win.Event('submit', { cancelable: true }));
  await settle();
  assert.equal(offline.doc.getElementById('signin-error').textContent, 'Cannot sign in: the server cannot be reached.');
});

test('the albums show with covers, and server text stays text', async () => {
  const { win, doc, server } = openPage();
  start(win);
  await settle();

  const tiles = [...doc.querySelectorAll('#content .tile')];
  assert.deepEqual(tiles.map((t) => t.querySelector('.name').textContent), ['Album One', '<img src=x onerror=alert(1)>']);
  assert.equal(doc.querySelectorAll('#content img[onerror]').length, 0, 'never parsed as HTML');
  assert.equal(tiles[0].getAttribute('href'), '#/album/al1');
  assert.match(tiles[0].querySelector('img').src, /^http:\/\/music\.local:8096\/Items\/al1\/Images\/Primary\?.*tag=tag-al1/);
  const list = server.requests.find((r) => r.url.pathname === '/Items');
  assert.equal(list.url.searchParams.get('userId'), 'u1');
  assert.equal(list.headers.Authorization.endsWith(', Token="tok"'), true);
});

test('playing an album: the stream, the app message and the server report', async () => {
  // Arrange
  const { win, doc, messages, server } = openPage(fakeServer(), `${PAGE}#/album/al1`);
  start(win);
  await settle();
  const rows = [...doc.querySelectorAll('#content .row')];
  assert.deepEqual(rows.map((r) => r.querySelector('.name').textContent), ['Song 1', 'Song 2', 'Song 3']);

  // Act
  rows[1].click();
  await settle();

  // Assert
  const audio = doc.getElementById('audio');
  const stream = new URL(audio.src);
  assert.equal(stream.pathname, '/Audio/t2/universal');
  assert.equal(stream.searchParams.get('ApiKey'), 'tok');
  assert.equal(stream.searchParams.get('UserId'), 'u1');
  const media = messages.findLast((m) => m.type === 'media-changed').media;
  assert.deepEqual(
    { ...media, artwork: undefined },
    { id: 't2', title: 'Song 2', channel: 'Artist A', url: '', durationSeconds: 30, artwork: undefined, isTrack: true, isLive: false },
  );
  assert.ok(!media.artwork.includes('tok'), 'the cover address carries no token');
  assert.equal(messages.findLast((m) => m.type === 'play-state').paused, false);
  const started = server.requests.find((r) => r.url.pathname === '/Sessions/Playing');
  assert.equal(JSON.parse(started.body).ItemId, 't2');
  assert.equal(doc.getElementById('now-title').textContent, 'Song 2');
  assert.ok(rows[1].classList.contains('playing'));
});

test('the app controls the queue: next, previous, seeking, the end of the queue', async () => {
  const { win, doc, messages, server } = openPage(fakeServer(), `${PAGE}#/album/al1`);
  start(win);
  await settle();
  doc.querySelectorAll('#content .row')[0].click();
  const audio = doc.getElementById('audio');
  const playing = () => new URL(audio.src).pathname.split('/')[2];

  win.__stationBridge.run('next');
  assert.equal(playing(), 't2');
  win.__stationBridge.run('previous');
  assert.equal(playing(), 't1', 'at the start of a song, Previous goes back one');

  audio.currentTime = 10;
  win.__stationBridge.run('previous');
  assert.equal(playing(), 't1');
  assert.equal(audio.currentTime, 0, 'later in a song, Previous restarts it');

  win.__stationBridge.run('seekTo', 12);
  win.__stationBridge.run('seekBy', 5);
  assert.equal(audio.currentTime, 17);

  win.__stationBridge.run('togglePlay');
  assert.equal(messages.at(-1).paused, true);

  win.__stationBridge.run('next');
  win.__stationBridge.run('next');
  assert.equal(playing(), 't3');
  audio.dispatchEvent(new win.Event('ended'));
  assert.equal(playing(), 't3', 'the last song stays');
  assert.equal(messages.at(-1).paused, true);
  await settle();
  const stopped = server.requests.filter((r) => r.url.pathname === '/Sessions/Playing/Stopped');
  assert.ok(stopped.length >= 3, 'each song that ends or is left is reported stopped');
});

test('volume and mute', async () => {
  const { win, doc } = openPage(fakeServer(), `${PAGE}#/album/al1`);
  start(win);
  await settle();
  const audio = doc.getElementById('audio');
  win.__stationBridge.run('setVolume', 40);
  assert.equal(audio.volume, 0.4);
  assert.equal(doc.getElementById('volume').value, '40');
  win.__stationBridge.run('toggleMute');
  assert.equal(audio.muted, true);
});

test('a token the server no longer accepts signs the page out', async () => {
  const { win, doc, messages } = openPage(fakeServer({ '/Items': 401 }));
  start(win);
  await settle();
  assert.equal(doc.getElementById('signin').hidden, false);
  assert.match(doc.getElementById('signin-error').textContent, /sign-in has expired/);
  assert.equal(messages.at(-1).type, 'jellyfin-sign-out');
});

test('signing out ends the session on the server and clears what plays', async () => {
  const { win, doc, messages, server } = openPage(fakeServer(), `${PAGE}#/album/al1`);
  start(win);
  await settle();
  doc.querySelectorAll('#content .row')[0].click();

  doc.getElementById('signout').click();
  await settle();

  assert.ok(server.requests.some((r) => r.url.pathname === '/Sessions/Logout' && r.method === 'POST'));
  assert.deepEqual(messages.slice(-2), [{ type: 'media-changed', media: null }, { type: 'jellyfin-sign-out' }]);
  assert.equal(doc.getElementById('player').hidden, true);
});

test('a theme change only recolours the page', async () => {
  const { win, doc, server } = openPage();
  start(win);
  await settle();
  const before = server.requests.length;
  win.__jellyfin.start({ session: SESSION, server: SERVER, userName: 'me', colors: '--bg:#000;', version: '1' });
  await settle();
  assert.equal(server.requests.length, before, 'the library is not loaded again');
  assert.equal(doc.documentElement.style.getPropertyValue('--bg'), '#000');
});

test('search shows artists, albums, playlists and songs', async () => {
  const server = fakeServer({
    '/Artists': { Items: [{ Id: 'ar1', Name: 'Artist A', Type: 'MusicArtist', ImageTags: {} }] },
  });
  const { win, doc } = openPage(server, `${PAGE}#/search/song`);
  start(win);
  await settle();
  const headings = [...doc.querySelectorAll('#content h2')].map((h) => h.textContent);
  assert.deepEqual(headings, ['Artists', 'Albums', 'Playlists', 'Songs']);
  const query = server.requests.find((r) => r.url.pathname === '/Artists');
  assert.equal(query.url.searchParams.get('searchTerm'), 'song');
});

// --- Stage 2: the queue, favourites, playlists, genres and instant mixes. ---

/** The track ids of the queue, in order, as the queue page shows them. */
const queueIds = (doc) => [...doc.querySelectorAll('#content .row')].map((r) => r.dataset.id);

/** The song menu of `row`, opened by right-click; returns its entries by label. */
const songMenu = (win, doc, row) => {
  row.dispatchEvent(new win.MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
  return Object.fromEntries([...doc.querySelectorAll('#menu button')].map((b) => [b.textContent, b]));
};

/** Open an album page and play its first song. */
const playAlbum = async (server = fakeServer()) => {
  const page = openPage(server, `${PAGE}#/album/al1`);
  start(page.win);
  await settle();
  page.doc.querySelectorAll('#content .row')[0].click();
  return page;
};

const goTo = async (win, hash) => {
  win.location.hash = hash;
  win.dispatchEvent(new win.HashChangeEvent('hashchange'));
  await settle();
};

test('play next and add to queue, and the queue page shows them in order', async () => {
  // Arrange
  const { win, doc } = await playAlbum();
  const rows = [...doc.querySelectorAll('#content .row')];

  // Act
  songMenu(win, doc, rows[2])['Play next'].click();
  await settle();
  songMenu(win, doc, rows[1])['Add to queue'].click();
  await settle();
  await goTo(win, '#/queue');

  // Assert
  assert.equal(doc.getElementById('notice').textContent, 'Added 1 song to the queue');
  assert.deepEqual(queueIds(doc), ['t1', 't3', 't2', 't3', 't2'], 'now playing, then the inserted songs');
  const headings = [...doc.querySelectorAll('#content h2')].map((h) => h.textContent);
  assert.deepEqual(headings, ['Now playing', 'Next up (4 songs)']);
  assert.ok(doc.getElementById('queue-button').classList.contains('on'));
  assert.equal(doc.getElementById('menu').hidden, true, 'the menu closes after a choice');
});

test('the queue page removes, reorders, jumps to and clears songs', async () => {
  const { win, doc } = await playAlbum();
  await goTo(win, '#/queue');
  const audio = doc.getElementById('audio');
  const rows = () => [...doc.querySelectorAll('#content .row')];

  rows()[2].querySelector('[aria-label="Remove from queue"]').click();
  assert.deepEqual(queueIds(doc), ['t1', 't2']);

  win.__stationBridge.run('next');
  win.__stationBridge.run('previous');
  const drop = new win.Event('drop', { cancelable: true });
  drop.dataTransfer = { getData: () => '1' };
  // Moving the only upcoming song onto itself changes nothing.
  rows()[1].dispatchEvent(drop);
  assert.deepEqual(queueIds(doc), ['t1', 't2']);

  rows()[1].click();
  assert.equal(new URL(audio.src).pathname, '/Audio/t2/universal', 'a click jumps to the song');
  assert.deepEqual(queueIds(doc), ['t2'], 'played songs leave Next up');

  win.__stationBridge.run('previous');
  [...doc.querySelectorAll('#content button')].find((b) => b.textContent === 'Clear').click();
  assert.deepEqual(queueIds(doc), ['t1']);
});

test('dragging a song in Next up moves it', async () => {
  const { win, doc } = await playAlbum();
  await goTo(win, '#/queue');
  const rows = [...doc.querySelectorAll('#content .row')];
  const drop = new win.Event('drop', { cancelable: true });
  drop.dataTransfer = { getData: () => '2' };
  rows[1].dispatchEvent(drop);
  assert.deepEqual(queueIds(doc), ['t1', 't3', 't2']);
});

test('shuffle keeps the playing song and puts the order back when turned off', async () => {
  const { win, doc } = await playAlbum();
  await goTo(win, '#/queue');
  const shuffle = doc.getElementById('shuffle');

  shuffle.click();
  assert.equal(shuffle.getAttribute('aria-pressed'), 'true');
  assert.equal(queueIds(doc)[0], 't1');
  assert.deepEqual([...queueIds(doc)].sort(), ['t1', 't2', 't3']);

  shuffle.click();
  assert.equal(shuffle.getAttribute('aria-pressed'), 'false');
  assert.deepEqual(queueIds(doc), ['t1', 't2', 't3']);
});

test('repeat all wraps to the start; repeat one plays the song again', async () => {
  const { win, doc } = await playAlbum();
  const audio = doc.getElementById('audio');
  const repeat = doc.getElementById('repeat');
  const playing = () => new URL(audio.src).pathname.split('/')[2];

  repeat.click();
  assert.equal(repeat.getAttribute('aria-label'), 'Repeat: all');
  win.__stationBridge.run('next');
  win.__stationBridge.run('next');
  audio.dispatchEvent(new win.Event('ended'));
  assert.equal(playing(), 't1', 'after the last song comes the first');

  repeat.click();
  assert.equal(repeat.getAttribute('aria-label'), 'Repeat: this song');
  assert.equal(repeat.querySelector('use').getAttribute('href'), '#i-repeat-one');
  audio.currentTime = 25;
  audio.dispatchEvent(new win.Event('ended'));
  assert.equal(playing(), 't1');
  assert.equal(audio.currentTime, 0);

  repeat.click();
  assert.equal(repeat.getAttribute('aria-label'), 'Repeat: off', 'after "this song" comes "off"');
});

test('the heart favourites a song everywhere it shows, and takes it back', async () => {
  // Arrange
  const { win, doc, server } = await playAlbum();
  const hearts = () => [...doc.querySelectorAll('[data-fav-id="t1"]')];
  assert.equal(hearts().length, 2, 'the row and the player bar');

  // Act
  hearts()[0].click();
  await settle();

  // Assert
  const added = server.requests.findLast((r) => r.url.pathname === '/UserFavoriteItems/t1');
  assert.equal(added.method, 'POST');
  assert.equal(added.url.searchParams.get('userId'), 'u1');
  assert.ok(hearts().every((h) => h.classList.contains('on')));

  hearts()[1].click();
  await settle();
  assert.equal(server.requests.findLast((r) => r.url.pathname === '/UserFavoriteItems/t1').method, 'DELETE');
  assert.ok(hearts().every((h) => !h.classList.contains('on')));
});

test('add to playlist: to a playlist there, or to a new one', async () => {
  const { win, doc, server } = await playAlbum();
  const row = () => doc.querySelectorAll('#content .row')[0];

  songMenu(win, doc, row())['Add to playlist...'].click();
  await settle();
  const pick = doc.querySelector('#dialog .pick');
  assert.equal(pick.textContent, 'Road trip');
  pick.click();
  await settle();
  const added = server.requests.findLast((r) => r.url.pathname === '/Playlists/pl1/Items');
  assert.equal(added.method, 'POST');
  assert.equal(added.url.searchParams.get('ids'), 't1');
  assert.equal(doc.getElementById('dialog').hidden, true);
  assert.equal(doc.getElementById('notice').textContent, 'Added 1 song to Road trip');

  songMenu(win, doc, row())['Add to playlist...'].click();
  await settle();
  doc.querySelector('#dialog input').value = ' Night drive ';
  doc.querySelector('#dialog form').dispatchEvent(new win.Event('submit', { cancelable: true }));
  await settle();
  const made = server.requests.findLast((r) => r.url.pathname === '/Playlists');
  assert.deepEqual(JSON.parse(made.body), { Name: 'Night drive', Ids: ['t1'], UserId: 'u1', MediaType: 'Audio' });
});

test('an instant mix replaces the queue with songs like the one chosen', async () => {
  const { win, doc, server } = await playAlbum();
  songMenu(win, doc, doc.querySelectorAll('#content .row')[0])['Instant mix'].click();
  await settle();
  const mix = server.requests.find((r) => r.url.pathname === '/Items/t1/InstantMix');
  assert.equal(mix.url.searchParams.get('Limit'), '200');
  assert.equal(new URL(doc.getElementById('audio').src).pathname, '/Audio/m1/universal');
  await goTo(win, '#/queue');
  assert.deepEqual(queueIds(doc), ['m1', 'm2']);
});

test('the playlists, a playlist, the genres, a genre and the favourites', async () => {
  const { win, doc, server } = openPage(fakeServer(), `${PAGE}#/playlists`);
  start(win);
  await settle();
  const names = () => [...doc.querySelectorAll('#content .tile .name')].map((n) => n.textContent);
  assert.deepEqual(names(), ['Road trip']);
  assert.ok(doc.querySelector('nav a[data-view="playlists"]').classList.contains('active'));

  await goTo(win, '#/playlist/pl1');
  assert.equal(doc.querySelector('#content h1').textContent, 'Road trip');
  assert.deepEqual(queueIds(doc), ['t1', 't2']);
  assert.ok(doc.querySelector('nav a[data-view="playlists"]').classList.contains('active'));

  await goTo(win, '#/genres');
  assert.deepEqual(names(), ['Ambient']);
  await goTo(win, '#/genre/g1');
  assert.equal(doc.querySelector('#content h1').textContent, 'Ambient');
  const genreAlbums = server.requests.findLast((r) => r.url.searchParams.get('GenreIds') === 'g1');
  assert.equal(genreAlbums.url.searchParams.get('IncludeItemTypes'), 'MusicAlbum');

  await goTo(win, '#/favourites');
  const headings = [...doc.querySelectorAll('#content h2')].map((h) => h.textContent);
  assert.deepEqual(headings, ['Songs', 'Albums'], 'sections with nothing in them are left out');
});

test('the queue is kept for the next start, paused where it was', async () => {
  // Arrange: play the second song, then repeat all, and leave.
  const first = await playAlbum();
  first.win.__stationBridge.run('next');
  first.doc.getElementById('repeat').click();
  first.doc.getElementById('audio').currentTime = 12;
  first.win.__stationBridge.run('pause');
  const saved = first.win.localStorage.getItem('tuneforge-jellyfin-queue');

  // Act
  const { win, doc, server, messages } = openPage(fakeServer(), PAGE, { 'tuneforge-jellyfin-queue': saved });
  start(win);
  await settle();

  // Assert
  const audio = doc.getElementById('audio');
  assert.equal(new URL(audio.src).pathname, '/Audio/t2/universal');
  assert.equal(audio.paused, true, 'not playing by itself');
  assert.equal(doc.getElementById('now-title').textContent, 'Song 2');
  assert.equal(doc.getElementById('repeat').getAttribute('aria-label'), 'Repeat: all');
  assert.equal(messages.findLast((m) => m.type === 'media-changed').media.id, 't2');
  assert.ok(!server.requests.some((r) => r.url.pathname.startsWith('/Sessions/Playing')), 'nothing reported until it plays');

  win.__stationBridge.run('play');
  await settle();
  assert.ok(server.requests.some((r) => r.url.pathname === '/Sessions/Playing'));

  // Another user's queue is not brought back.
  const other = openPage(fakeServer(), PAGE, { 'tuneforge-jellyfin-queue': saved });
  start(other.win, { ...SESSION, userId: 'u2' });
  await settle();
  assert.equal(other.doc.getElementById('player').hidden, true);
});
