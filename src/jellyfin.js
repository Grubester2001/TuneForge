// =============================================================================
// jellyfin.js — the Jellyfin player page (served by src/jellyfin.rs).
//
// A music player of TuneForge's own for the user's Jellyfin server, in the
// spirit of Finamp: albums, artists, playlists, genres, favourites and
// search; album, artist, playlist and genre pages; a play queue with play
// next, add to queue, reordering, shuffle and repeat; instant mixes;
// downloads for listening offline; lyrics; the server's several addresses
// (home and away); the streaming quality; and a player bar. The page calls the
// server's API itself (https://api.jellyfin.org) and plays the audio in its
// own two <audio> elements: one plays while the other loads the next song,
// so songs follow each other without a pause.
//
// To the app it is one of the station tabs (src/tabs.rs):
//
//   JS  -> Rust : window.ipc.postMessage(JSON)  ready, media-changed,
//                 play-state (`StationMessage`), and the sign-in messages
//                 jellyfin-hello, jellyfin-signed-in, jellyfin-sign-out
//                 (`jellyfin::PageMessage`)
//   Rust -> JS  : window.__jellyfin.start({ session, server, userName,
//                 colors, version })   the saved sign-in, after "hello"
//                 window.__stationBridge.run(name, ...args)   media keys,
//                 tray, OS media controls (`tabs::command_js`)
//
// The password only goes to the server; Rust keeps the access token in the
// OS credential store. Text from the server is only ever set as textContent,
// never as HTML.
// =============================================================================
(() => {
  'use strict';

  /** How the app names itself to the server (the server's device list). */
  const CLIENT = 'TuneForge';
  /** Items fetched per page of the long lists. */
  const PAGE_SIZE = 100;
  /** The most songs an instant mix brings. */
  const MIX_SIZE = 200;
  /** Jellyfin counts time in ticks of 100 ns. */
  const TICKS_PER_SECOND = 10_000_000;
  /** How often playback progress is reported to the server. */
  const PROGRESS_EVERY_MS = 10_000;
  /** "Previous" restarts the song when it has played longer than this. */
  const RESTART_AFTER_SECONDS = 3;
  /** Containers and codecs played as they are; others are converted. */
  const DIRECT_CONTAINERS = 'opus,webm|opus,mp3,aac,m4a|aac,m4b|aac,flac,webma,webm|webma,wav,ogg';
  /** Where the queue is kept between starts, and the volume. */
  const QUEUE_KEY = 'tuneforge-jellyfin-queue';
  const VOLUME_KEY = 'tuneforge-jellyfin-volume';
  /** The page's database of downloaded songs (IndexedDB). */
  const DATABASE = 'tuneforge-jellyfin';
  /** The next song starts loading when this little of the current one is left. */
  const PRELOAD_SECONDS = 30;
  /** The size of the covers kept with downloads. */
  const OFFLINE_COVER_SIZE = 512;
  /** The size of the cover on the now-playing screen (sharp on a high-DPI screen). */
  const NOW_PLAYING_COVER_SIZE = 800;
  /** How long one of the server's addresses may take to answer. */
  const ADDRESS_TIMEOUT_MS = 3000;
  /** The most addresses a server may have. */
  const MAX_ADDRESSES = 5;
  /** Where the quality settings are kept (this device only). */
  const QUALITY_KEY = 'tuneforge-jellyfin-quality';
  /** Bit rates to choose from, in kbit/s; 0 is the original file. */
  const BITRATES = [0, 320, 256, 192, 128, 96];
  /** Formats songs may be converted to: the server's container and codec. */
  const FORMATS = {
    mp3: { label: 'MP3', container: 'mp3', codec: 'mp3' },
    aac: { label: 'AAC', container: 'aac', codec: 'aac' },
    opus: { label: 'Opus', container: 'ogg', codec: 'opus' },
  };
  /** "Original": no bit rate is too high to play the file as it is. */
  const ANY_BITRATE = 999_999_999;
  /** The track fields kept in the saved queue. */
  const KEPT_FIELDS = [
    'Id', 'Name', 'Type', 'Artists', 'ArtistItems', 'AlbumArtist', 'AlbumArtists', 'Album',
    'AlbumId', 'AlbumPrimaryImageTag', 'RunTimeTicks', 'IndexNumber', 'ParentIndexNumber', 'UserData',
    'HasLyrics',
  ];
  /** Repeat modes, in the order the repeat button cycles them. */
  const REPEAT_MODES = ['off', 'all', 'one'];

  const $ = (id) => document.getElementById(id);
  /** The playing <audio> (id "audio"), and the one loading the next song. */
  let audio = $('audio');
  let standby = $('audio-next');

  /**
   * The signed-in session ({ server, serverId, addresses, userId, userName,
   * accessToken, deviceId }; `jellyfin::JellyfinConfig` in Rust).
   */
  let session = null;
  /** The address in use: the first of the server's addresses that answered. */
  let base = '';
  let version = '';

  // ---------------------------------------------------------------------------
  // Messages to the app.
  // ---------------------------------------------------------------------------
  const send = (type, payload = {}) => {
    try {
      window.ipc.postMessage(JSON.stringify({ type, ...payload }));
    } catch (err) {
      console.error('[jellyfin] postMessage failed', err);
    }
  };

  /** localStorage, which may be unavailable for the app's own scheme. */
  const storage = {
    get(key) {
      try {
        return localStorage.getItem(key);
      } catch {
        return null;
      }
    },
    set(key, value) {
      try {
        localStorage.setItem(key, value);
      } catch {
        // Not kept between starts; everything else still works.
      }
    },
    remove(key) {
      try {
        localStorage.removeItem(key);
      } catch {
        // As above.
      }
    },
  };

  // ---------------------------------------------------------------------------
  // The server's API.
  // ---------------------------------------------------------------------------

  /** `http://host:8096` from what the user typed (scheme added, trailing / removed). */
  const normaliseServer = (typed) => {
    const trimmed = typed.trim().replace(/\/+$/, '');
    return /^https?:\/\//i.test(trimmed) ? trimmed : `http://${trimmed}`;
  };

  /** The `Authorization` header: who is asking, and the token once signed in. */
  const authorization = (deviceId, token) =>
    `MediaBrowser Client="${CLIENT}", Device="${CLIENT}", DeviceId="${deviceId}", ` +
    `Version="${version}"${token ? `, Token="${token}"` : ''}`;

  /** Raised when the server no longer accepts the token. */
  class SignedOutError extends Error {}

  /**
   * Call the API. `path` includes the query string. Returns the parsed JSON,
   * or null for an empty answer.
   */
  const api = async (path, { method = 'GET', body } = {}) => {
    const headers = { Authorization: authorization(session.deviceId, session.accessToken) };
    if (body) headers['Content-Type'] = 'application/json';
    const reply = await fetch(`${base}${path}`, {
      method,
      headers,
      body: body ? JSON.stringify(body) : undefined,
    });
    if (reply.status === 401) {
      showSignIn('Your sign-in has expired. Please sign in again.');
      send('jellyfin-sign-out');
      throw new SignedOutError('signed out');
    }
    if (!reply.ok) throw Object.assign(new Error(`the server answered ${reply.status}`), { status: reply.status });
    return reply.status === 204 ? null : reply.json().catch(() => null);
  };

  /** A query string from an object, with the user's id first. */
  const query = (params) => new URLSearchParams({ userId: session.userId, ...params }).toString();

  const items = (params) => api(`/Items?${query({ Recursive: 'true', ...params })}`);

  /** A cover picture's address (covers need no sign-in), or null. */
  const imageUrl = (id, tag, size = 300) =>
    id && tag
      ? `${base}/Items/${encodeURIComponent(id)}/Images/Primary?` +
        new URLSearchParams({ maxHeight: size, maxWidth: size, quality: 90, tag })
      : null;

  /** Object URLs of the covers kept with downloads, by album id. */
  const offlineCovers = new Map();

  /**
   * The cover of a track (its album's) or of an album, artist, playlist or
   * genre: the downloaded copy when there is one, so it shows offline.
   */
  const coverOf = (item, size) =>
    item.Type === 'Audio'
      ? offlineCovers.get(item.AlbumId) ?? imageUrl(item.AlbumId, item.AlbumPrimaryImageTag, size)
      : offlineCovers.get(item.Id) ?? imageUrl(item.Id, item.ImageTags?.Primary, size);

  /** The quality settings: { stream, download } bit rates (kbit/s, 0: original) and `format`. */
  const quality = (() => {
    const defaults = { stream: 0, download: 0, format: 'mp3' };
    try {
      const saved = JSON.parse(storage.get(QUALITY_KEY) || '{}');
      return {
        stream: BITRATES.includes(saved.stream) ? saved.stream : defaults.stream,
        download: BITRATES.includes(saved.download) ? saved.download : defaults.download,
        format: Object.hasOwn(FORMATS, saved.format) ? saved.format : defaults.format,
      };
    } catch {
      return defaults;
    }
  })();

  /**
   * The audio address of a track: played as it is when the web view can
   * play its format and it is within `kbps` (0: any bit rate), otherwise
   * converted to the chosen format.
   */
  const streamUrl = (track, playSessionId, kbps = quality.stream) =>
    `${base}/Audio/${encodeURIComponent(track.Id)}/universal?` +
    new URLSearchParams({
      UserId: session.userId,
      DeviceId: session.deviceId,
      ApiKey: session.accessToken,
      PlaySessionId: playSessionId,
      Container: DIRECT_CONTAINERS,
      TranscodingContainer: FORMATS[quality.format].container,
      TranscodingProtocol: 'http',
      AudioCodec: FORMATS[quality.format].codec,
      MaxStreamingBitrate: String(kbps ? kbps * 1000 : ANY_BITRATE),
    });

  /** What downloads and the saved queue are kept under: the server's id, once known. */
  const serverKey = () => session.serverId || session.server;

  const artistsOf = (track) => (track.Artists?.length ? track.Artists.join(', ') : track.AlbumArtist || '');

  /** The artist page a track or album leads to, if the server named one. */
  const artistIdOf = (item) => item.ArtistItems?.[0]?.Id ?? item.AlbumArtists?.[0]?.Id ?? null;

  const formatTime = (seconds) => {
    if (!Number.isFinite(seconds) || seconds < 0) return '0:00';
    const whole = Math.floor(seconds);
    const hours = Math.floor(whole / 3600);
    const minutes = Math.floor((whole % 3600) / 60);
    const secs = String(whole % 60).padStart(2, '0');
    return hours ? `${hours}:${String(minutes).padStart(2, '0')}:${secs}` : `${minutes}:${secs}`;
  };

  const plural = (count, word) => `${count} ${word}${count === 1 ? '' : 's'}`;

  const formatSize = (bytes) => {
    if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
    return bytes >= 1e6 ? `${Math.round(bytes / 1e6)} MB` : `${Math.max(1, Math.round(bytes / 1e3))} KB`;
  };

  // ---------------------------------------------------------------------------
  // Building the page. Server text only ever goes into textContent.
  // ---------------------------------------------------------------------------

  /** An element with attributes, text and children. */
  const el = (tag, { text, cls, attrs = {}, on = {} } = {}, children = []) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    for (const [name, value] of Object.entries(attrs)) node.setAttribute(name, value);
    for (const [event, handler] of Object.entries(on)) node.addEventListener(event, handler);
    node.append(...children);
    return node;
  };

  /** A cover picture, or a placeholder with the name's first letter. */
  const cover = (url, name) =>
    url
      ? el('img', { cls: 'cover', attrs: { src: url, alt: '', loading: 'lazy' } })
      : el('div', { cls: 'cover', text: (name || '?').trim().charAt(0).toUpperCase() });

  const icon = (name) => {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
    use.setAttribute('href', `#i-${name}`);
    svg.append(use);
    return svg;
  };

  /** A round icon button. */
  const iconButton = (name, label, onClick, cls = '') =>
    el('button', { cls, attrs: { type: 'button', title: label, 'aria-label': label }, on: { click: onClick } }, [
      icon(name),
    ]);

  const content = $('content');

  /** Replace the content with `nodes`; returns a token that later renders check. */
  let renderToken = 0;
  const show = (...nodes) => {
    renderToken += 1;
    closeMenu();
    content.replaceChildren(...nodes);
    content.scrollTop = 0;
    return renderToken;
  };

  const message = (text, retry) =>
    el('div', { cls: 'message' }, [
      el('p', { cls: 'dim', text }),
      ...(retry ? [el('button', { cls: 'pill secondary', text: 'Try again', on: { click: retry } })] : []),
    ]);

  /** A short notice at the bottom of the window. */
  let noticeTimer = 0;
  const notice = (text) => {
    const box = $('notice');
    box.textContent = text;
    box.hidden = false;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => {
      box.hidden = true;
    }, 3000);
  };

  /** Explain `error`, unless it was the sign-in running out. */
  const explain = (error) => {
    if (error instanceof SignedOutError) return null;
    console.error('[jellyfin]', error);
    return `Cannot reach the server: ${error.message}`;
  };
  /** Show `error` in the content, with Try again. */
  const failed = (error, retry) => {
    const text = explain(error);
    if (!text) return;
    const box = message(text, retry);
    if (downloads.size) {
      box.append(' ', el('a', { cls: 'pill', text: 'Play downloads', attrs: { href: '#/downloads' } }));
    }
    show(box);
  };
  /** Run an action from a button; a failure is shown as a notice. */
  const attempt = (action) => async (...args) => {
    try {
      await action(...args);
    } catch (error) {
      const text = explain(error);
      if (text) notice(text);
    }
  };

  // ---------------------------------------------------------------------------
  // Favourites.
  // ---------------------------------------------------------------------------
  const isFavourite = (item) => !!item?.UserData?.IsFavorite;

  /** Every heart for `id` on the page shows `on`. */
  const showFavourite = (id, on) => {
    for (const heart of document.querySelectorAll('[data-fav-id]')) {
      if (heart.dataset.favId !== id) continue;
      heart.classList.toggle('on', on);
      heart.setAttribute('aria-pressed', String(on));
      heart.querySelector('use').setAttribute('href', on ? '#i-heart' : '#i-heart-outline');
    }
  };

  /** Mark `item` a favourite (or not) on the server and everywhere it shows. */
  const setFavourite = async (item, on) => {
    const answer = await api(`/UserFavoriteItems/${encodeURIComponent(item.Id)}?${query({})}`, {
      method: on ? 'POST' : 'DELETE',
    });
    const state = answer?.IsFavorite ?? on;
    item.UserData = { ...item.UserData, IsFavorite: state };
    for (const entry of queue) {
      if (entry.Id === item.Id) entry.UserData = { ...entry.UserData, IsFavorite: state };
    }
    showFavourite(item.Id, state);
    saveQueue();
  };

  /** A heart button for `item`. */
  const heart = (item) => {
    const button = iconButton(
      isFavourite(item) ? 'heart' : 'heart-outline',
      'Favourite',
      attempt((event) => {
        event.stopPropagation();
        return setFavourite(item, !isFavourite(item));
      }),
      `heart${isFavourite(item) ? ' on' : ''}`,
    );
    button.dataset.favId = item.Id;
    button.setAttribute('aria-pressed', String(isFavourite(item)));
    return button;
  };

  // ---------------------------------------------------------------------------
  // The pop-up menu (the "more" button and right-click on a song).
  // ---------------------------------------------------------------------------
  const menu = $('menu');

  function closeMenu() {
    menu.hidden = true;
    menu.replaceChildren();
  }

  /** Open the menu with `entries` ([label, action] pairs) at `x`, `y`. */
  const openMenu = (entries, x, y) => {
    menu.replaceChildren(
      ...entries.map(([label, action]) =>
        el('button', {
          text: label,
          attrs: { type: 'button', role: 'menuitem' },
          on: {
            click: (event) => {
              event.stopPropagation();
              closeMenu();
              attempt(action)();
            },
          },
        }),
      ),
    );
    menu.hidden = false;
    // Kept inside the window.
    const { width, height } = menu.getBoundingClientRect();
    menu.style.left = `${Math.max(4, Math.min(x, window.innerWidth - width - 4))}px`;
    menu.style.top = `${Math.max(4, Math.min(y, window.innerHeight - height - 4))}px`;
    menu.querySelector('button')?.focus();
  };
  document.addEventListener('click', (event) => {
    if (!menu.hidden && !menu.contains(event.target)) closeMenu();
  });
  // Escape closes the menu or the dialog; with neither open, the now-playing screen.
  document.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape') return;
    if (menu.hidden && dialog.hidden) {
      if (location.hash.startsWith('#/playing')) toggleView('#/playing');
      return;
    }
    closeMenu();
    closeDialog();
  });

  /** The menu entries for a list of songs (one song, an album, a playlist...). */
  const songsMenu = (getTracks, { item, track } = {}) => {
    const entries = [
      ['Play next', async () => {
        const tracks = await getTracks();
        playNext(tracks);
        notice(`${plural(tracks.length, 'song')} will play next`);
      }],
      ['Add to queue', async () => {
        const tracks = await getTracks();
        addToQueue(tracks);
        notice(`Added ${plural(tracks.length, 'song')} to the queue`);
      }],
    ];
    if (item) entries.push(['Instant mix', () => playInstantMix(item)]);
    entries.push(['Add to playlist...', async () => openPlaylistPicker(await getTracks())]);
    if (database) {
      if (track && downloads.has(track.Id)) {
        entries.push(['Remove download', () => removeDownloads([track.Id])]);
      } else {
        entries.push(['Download', async () => download(await getTracks())]);
      }
    }
    if (track?.AlbumId) entries.push(['Go to album', () => { location.hash = `#/album/${track.AlbumId}`; }]);
    const artist = item && artistIdOf(item);
    if (artist && item.Type !== 'MusicArtist') entries.push(['Go to artist', () => { location.hash = `#/artist/${artist}`; }]);
    if (item) {
      entries.push([
        isFavourite(item) ? 'Remove from favourites' : 'Add to favourites',
        () => setFavourite(item, !isFavourite(item)),
      ]);
    }
    return entries;
  };

  /** A "more" button that opens `entries()` below itself. */
  const moreButton = (entries) =>
    iconButton('more', 'More', (event) => {
      event.stopPropagation();
      const box = event.currentTarget.getBoundingClientRect();
      openMenu(entries(), box.left, box.bottom);
    });

  // ---------------------------------------------------------------------------
  // The add-to-playlist dialog.
  // ---------------------------------------------------------------------------
  const dialog = $('dialog');

  function closeDialog() {
    dialog.hidden = true;
    dialog.replaceChildren();
  }

  const openPlaylistPicker = async (tracks) => {
    const ids = tracks.map((t) => t.Id);
    const playlists = await items({ IncludeItemTypes: 'Playlist', MediaTypes: 'Audio', SortBy: 'SortName' });
    const add = attempt(async (playlist) => {
      await api(`/Playlists/${encodeURIComponent(playlist.Id)}/Items?${query({ ids: ids.join(',') })}`, {
        method: 'POST',
      });
      closeDialog();
      notice(`Added ${plural(ids.length, 'song')} to ${playlist.Name}`);
    });
    const name = el('input', { attrs: { type: 'text', placeholder: 'New playlist name', 'aria-label': 'New playlist name' } });
    const create = attempt(async (event) => {
      event.preventDefault();
      const title = name.value.trim();
      if (!title) return;
      await api('/Playlists', {
        method: 'POST',
        body: { Name: title, Ids: ids, UserId: session.userId, MediaType: 'Audio' },
      });
      closeDialog();
      notice(`Made the playlist ${title} with ${plural(ids.length, 'song')}`);
    });
    dialog.replaceChildren(
      el('div', { cls: 'card', attrs: { role: 'dialog', 'aria-label': 'Add to playlist' } }, [
        el('h1', { text: 'Add to playlist' }),
        el(
          'div',
          { cls: 'picker' },
          playlists.Items.map((playlist) =>
            el('button', { cls: 'pick', text: playlist.Name, attrs: { type: 'button' }, on: { click: () => add(playlist) } }),
          ),
        ),
        el('form', { cls: 'new-playlist', on: { submit: create } }, [
          name,
          el('button', { cls: 'pill', text: 'Make', attrs: { type: 'submit' } }),
        ]),
        el('button', { cls: 'link', text: 'Cancel', attrs: { type: 'button' }, on: { click: closeDialog } }),
      ]),
    );
    dialog.hidden = false;
    (dialog.querySelector('.pick') ?? name).focus();
  };

  // ---------------------------------------------------------------------------
  // Downloads, for listening offline.
  //
  // Downloaded songs are kept in the page's IndexedDB database, so they play
  // when the server cannot be reached: "tracks" holds each song's details
  // (with the server and user it came from), "files" its audio and "covers"
  // its album's cover. Songs are fetched one at a time through the playback
  // address, so a format the web view cannot play arrives as MP3.
  // ---------------------------------------------------------------------------

  /** A copy of `track` with only the fields the page keeps. */
  const trimmed = (track) => {
    const copy = {};
    for (const field of KEPT_FIELDS) if (track[field] !== undefined) copy[field] = track[field];
    return copy;
  };

  /** Resolve with what an IndexedDB request produces. */
  const result = (request) =>
    new Promise((resolve, reject) => {
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });

  const openDatabase = () => {
    const request = indexedDB.open(DATABASE, 1);
    request.onupgradeneeded = () => {
      const db = request.result;
      db.createObjectStore('tracks', { keyPath: 'Id' });
      db.createObjectStore('files', { keyPath: 'Id' });
      db.createObjectStore('covers', { keyPath: 'AlbumId' });
    };
    return result(request);
  };

  /** The database (a promise), or null where the web view cannot keep one. */
  let database = globalThis.indexedDB ? openDatabase() : null;
  database?.catch((error) => {
    console.warn('[jellyfin] downloads are unavailable', error?.message);
    database = null;
  });

  /**
   * Run `work` with the stores `names` in one transaction. Resolves with what
   * `work` returns once everything is written.
   */
  const transaction = async (names, mode, work) => {
    const tx = (await database).transaction(names, mode);
    const value = work(...names.map((name) => tx.objectStore(name)));
    await new Promise((resolve, reject) => {
      tx.oncomplete = resolve;
      tx.onerror = () => reject(tx.error);
      tx.onabort = () => reject(tx.error);
    });
    return value;
  };

  /** The downloaded songs of the signed-in server and user, by id. */
  const downloads = new Map();
  /** Songs waiting to download, and how far the current run has got. */
  let downloadQueue = [];
  let downloadRun = null;

  /** Read the downloads of this server and user, and make their covers ready. */
  const loadDownloads = async () => {
    downloads.clear();
    for (const url of offlineCovers.values()) URL.revokeObjectURL(url);
    offlineCovers.clear();
    if (!database) return;
    const [records, covers] = await transaction(['tracks', 'covers'], 'readonly', (tracks, coverStore) =>
      Promise.all([result(tracks.getAll()), result(coverStore.getAll())]),
    );
    for (const record of records) {
      if (record.server === serverKey() && record.userId === session.userId) downloads.set(record.Id, record);
    }
    const albums = new Set([...downloads.values()].map((record) => record.AlbumId));
    for (const cover of covers) {
      if (albums.has(cover.AlbumId)) offlineCovers.set(cover.AlbumId, URL.createObjectURL(cover.blob));
    }
  };

  /** The mark a downloaded song shows in a list. */
  const offlineMark = (id) => {
    const mark = el('span', { cls: 'offline', attrs: { title: 'Downloaded', 'data-offline-id': id } }, [icon('downloaded')]);
    mark.hidden = !downloads.has(id);
    return mark;
  };

  /** The downloads changed: update the marks and the Downloads page. */
  const showDownloaded = () => {
    for (const mark of document.querySelectorAll('[data-offline-id]')) {
      mark.hidden = !downloads.has(mark.dataset.offlineId);
    }
    if (location.hash.startsWith('#/downloads')) {
      const scroll = content.scrollTop;
      content.replaceChildren(downloadsView());
      content.scrollTop = scroll;
    }
  };

  /** Fetch one song (and its album's cover) and keep them. */
  const downloadOne = async (track) => {
    const reply = await fetch(streamUrl(track, newId(), quality.download));
    if (!reply.ok) throw new Error(`the server answered ${reply.status}`);
    const blob = await reply.blob();
    let cover = null;
    if (track.AlbumPrimaryImageTag && !offlineCovers.has(track.AlbumId)) {
      cover = await fetch(imageUrl(track.AlbumId, track.AlbumPrimaryImageTag, OFFLINE_COVER_SIZE))
        .then((answer) => (answer.ok ? answer.blob() : null))
        .catch(() => null);
    }
    const lyrics = await fetchLyrics(track).catch(() => null);
    const record = { ...track, lyrics, server: serverKey(), userId: session.userId, size: blob.size, added: Date.now() };
    await transaction(['tracks', 'files', 'covers'], 'readwrite', (tracks, files, covers) => {
      tracks.put(record);
      files.put({ Id: track.Id, blob });
      if (cover) covers.put({ AlbumId: track.AlbumId, blob: cover });
    });
    downloads.set(track.Id, record);
    if (cover) offlineCovers.set(track.AlbumId, URL.createObjectURL(cover));
  };

  /** Download what is queued, one song at a time. */
  const runDownloads = async () => {
    downloadRun = { done: 0, total: downloadQueue.length, name: '' };
    let failures = 0;
    while (downloadQueue.length && session) {
      const [track] = downloadQueue;
      downloadRun.name = track.Name;
      showDownloaded();
      try {
        await downloadOne(track);
      } catch (error) {
        if (error?.name === 'QuotaExceededError') {
          downloadQueue = [];
          downloadRun = null;
          showDownloaded();
          notice('There is no room left for downloads');
          return;
        }
        failures += 1;
        console.warn('[jellyfin] cannot download a song', error?.message);
      }
      downloadQueue.shift();
      downloadRun.done += 1;
    }
    const done = downloadRun.done - failures;
    downloadRun = null;
    showDownloaded();
    notice(failures ? `Downloaded ${plural(done, 'song')}; ${failures} could not be downloaded` : `Downloaded ${plural(done, 'song')}`);
  };

  /** Queue `tracks` for download (those not downloaded or queued yet). */
  const download = (tracks) => {
    const waiting = new Set(downloadQueue.map((track) => track.Id));
    const fresh = tracks.filter((track) => !downloads.has(track.Id) && !waiting.has(track.Id));
    if (!fresh.length) {
      notice(tracks.length === 1 ? 'This song is downloaded already' : 'These songs are downloaded already');
      return;
    }
    downloadQueue.push(...fresh.map(trimmed));
    // Asks the web view not to clear the downloads when space runs low.
    navigator.storage?.persist?.()?.catch?.(() => {});
    notice(`Downloading ${plural(fresh.length, 'song')}`);
    if (downloadRun) {
      downloadRun.total += fresh.length;
      showDownloaded();
    } else {
      runDownloads();
    }
  };

  /** Delete the downloads `ids`, and the covers no download needs any more. */
  const removeDownloads = async (ids) => {
    const gone = new Set(ids);
    const keptAlbums = new Set([...downloads.values()].filter((r) => !gone.has(r.Id)).map((r) => r.AlbumId));
    const unusedCovers = [...new Set(ids.map((id) => downloads.get(id)?.AlbumId))].filter(
      (album) => album && !keptAlbums.has(album),
    );
    await transaction(['tracks', 'files', 'covers'], 'readwrite', (tracks, files, covers) => {
      for (const id of ids) {
        tracks.delete(id);
        files.delete(id);
      }
      for (const album of unusedCovers) covers.delete(album);
    });
    for (const id of ids) downloads.delete(id);
    for (const album of unusedCovers) {
      URL.revokeObjectURL(offlineCovers.get(album));
      offlineCovers.delete(album);
    }
    showDownloaded();
    notice(`Removed ${plural(ids.length, 'download')}`);
  };

  /** An address the <audio> can play a downloaded song from. */
  const fileUrl = async (id) => {
    const file = await transaction(['files'], 'readonly', (files) => result(files.get(id)));
    if (!file) throw new Error('the download is missing');
    return URL.createObjectURL(file.blob);
  };

  /** The Downloads page: what is kept, what is downloading, and Remove all. */
  const downloadsView = () => {
    const tracks = [...downloads.values()].sort(
      (a, b) =>
        (a.Album || '').localeCompare(b.Album || '') ||
        (a.ParentIndexNumber ?? 1) - (b.ParentIndexNumber ?? 1) ||
        (a.IndexNumber ?? 0) - (b.IndexNumber ?? 0),
    );
    const head = [el('h2', { text: 'Downloads' })];
    if (tracks.length) {
      // Asks once more before deleting everything.
      const removeAll = el('button', { cls: 'pill secondary', text: 'Remove all', attrs: { type: 'button' } });
      removeAll.addEventListener('click', () => {
        if (removeAll.dataset.sure) {
          attempt(() => removeDownloads(tracks.map((t) => t.Id)))();
        } else {
          removeAll.dataset.sure = 'yes';
          removeAll.textContent = `Remove ${plural(tracks.length, 'song')}?`;
        }
      });
      head.push(removeAll);
    }
    const parts = [el('div', { cls: 'section-head' }, head)];
    if (downloadRun) {
      parts.push(
        el('p', { cls: 'dim', text: `Downloading ${Math.min(downloadRun.done + 1, downloadRun.total)} of ${downloadRun.total}: ${downloadRun.name}` }),
      );
    }
    if (!tracks.length) {
      parts.push(message('No downloads yet. Choose Download in the menu of a song, an album or a playlist to play it without the server.'));
      return el('div', {}, parts);
    }
    const size = tracks.reduce((sum, track) => sum + (track.size || 0), 0);
    parts.push(
      el('p', { cls: 'dim', text: `${plural(tracks.length, 'song')} - ${formatSize(size)}` }),
      actions(async () => tracks),
      trackList(tracks, { numbered: false }),
    );
    return el('div', {}, parts);
  };

  // ---------------------------------------------------------------------------
  // Tiles and lists.
  // ---------------------------------------------------------------------------
  const tile = (item, href, sub = '') =>
    el('a', { cls: `tile${item.Type === 'MusicArtist' ? ' artist' : ''}`, attrs: { href } }, [
      cover(coverOf(item), item.Name),
      el('div', { cls: 'name', text: item.Name, attrs: { title: item.Name } }),
      el('div', { cls: 'sub dim', text: sub }),
    ]);
  const albumTile = (album) => tile(album, `#/album/${album.Id}`, album.AlbumArtist || '');
  const artistTile = (artist) => tile(artist, `#/artist/${artist.Id}`);
  const playlistTile = (playlist) =>
    tile(playlist, `#/playlist/${playlist.Id}`, playlist.ChildCount ? plural(playlist.ChildCount, 'song') : '');
  const genreTile = (genre) => tile(genre, `#/genre/${genre.Id}`);

  /**
   * A list of tracks; clicking one plays the list from it. `numbered` shows
   * track numbers (an album) instead of covers.
   */
  const trackList = (tracks, { numbered }) => {
    const list = el('div', { cls: 'tracks' });
    let disc = null;
    const discs = new Set(tracks.map((t) => t.ParentIndexNumber ?? 1));
    tracks.forEach((track, index) => {
      if (numbered && discs.size > 1 && track.ParentIndexNumber !== disc) {
        disc = track.ParentIndexNumber;
        list.append(el('div', { cls: 'disc', text: `Disc ${disc ?? 1}` }));
      }
      list.append(trackRow(track, { numbered, play: () => playQueue(tracks, index) }));
    });
    markPlaying(list);
    return list;
  };

  /** One song: click to `play`, a heart, and a menu (also on right-click). */
  const trackRow = (track, { numbered, play, extra = [] }) => {
    const lead = numbered
      ? el('span', { cls: 'number', text: track.IndexNumber ?? '' })
      : cover(coverOf(track, 80), track.Name);
    const entries = () => songsMenu(async () => [track], { item: track, track });
    return el(
      'div',
      {
        cls: numbered ? 'row' : 'row with-cover',
        attrs: { role: 'button', tabindex: '0', 'data-id': track.Id, ...(track.QueueKey ? { 'data-key': track.QueueKey } : {}) },
        on: {
          click: play,
          keydown: (event) => {
            if (event.key === 'Enter') play();
          },
          contextmenu: (event) => {
            event.preventDefault();
            openMenu(entries(), event.clientX, event.clientY);
          },
        },
      },
      [
        lead,
        el('div', { cls: 'text' }, [
          el('div', { cls: 'name', text: track.Name }),
          el('div', { cls: 'sub', text: numbered ? artistsOf(track) : `${artistsOf(track)} - ${track.Album || ''}` }),
        ]),
        el('span', { cls: 'dim time', text: formatTime(track.RunTimeTicks / TICKS_PER_SECOND) }),
        el('span', { cls: 'tools' }, [offlineMark(track.Id), ...extra, heart(track), moreButton(entries)]),
      ],
    );
  };

  /** Highlight the row of the playing track. */
  const markPlaying = (root = content) => {
    const entry = queue[current];
    for (const row of root.querySelectorAll('.row')) {
      const playing = row.dataset.key ? row.dataset.key === entry?.QueueKey : row.dataset.id === entry?.Id;
      row.classList.toggle('playing', playing);
    }
  };

  /** Play, Shuffle and (when `item` is given) Instant mix, a heart and a menu. */
  const actions = (getTracks, item) => {
    const start = attempt(async (shuffle) => {
      const tracks = await getTracks();
      if (tracks.length) playQueue(tracks, 0, { shuffle });
    });
    return el('div', { cls: 'actions' }, [
      el('button', { cls: 'pill', on: { click: () => start(false) } }, [icon('play'), 'Play']),
      el('button', { cls: 'pill secondary', on: { click: () => start(true) } }, [icon('shuffle'), 'Shuffle']),
      ...(item && item.Type !== 'Playlist'
        ? [el('button', { cls: 'pill secondary', on: { click: attempt(() => playInstantMix(item)) } }, [icon('mix'), 'Instant mix'])]
        : []),
      ...(item ? [heart(item)] : []),
      moreButton(() => songsMenu(getTracks, { item })),
    ]);
  };

  const hero = (kind, item, facts, getTracks, round = false) =>
    el('section', { cls: `hero${round ? ' artist' : ''}` }, [
      cover(coverOf(item, 400), item.Name),
      el('div', {}, [
        el('div', { cls: 'dim', text: kind }),
        el('h1', { text: item.Name }),
        facts,
        actions(getTracks, item),
      ]),
    ]);

  // ---------------------------------------------------------------------------
  // Views (the address's #fragment, so Back and Forward work).
  // ---------------------------------------------------------------------------

  /**
   * A grid that loads `fetchPage(startIndex)` in pages as it is scrolled.
   * `makeTile` builds each item.
   */
  const pagedGrid = async (title, fetchPage, makeTile) => {
    const grid = el('div', { cls: 'grid' });
    const token = show(el('h2', { text: title }), grid);
    let loaded = 0;
    let total = Infinity;
    let busy = false;
    const more = async () => {
      if (busy || loaded >= total || token !== renderToken) return;
      busy = true;
      try {
        const page = await fetchPage(loaded);
        if (token !== renderToken) return;
        total = page.TotalRecordCount ?? page.Items.length;
        loaded += page.Items.length;
        grid.append(...page.Items.map(makeTile));
        if (!total) grid.replaceWith(message('Nothing here yet.'));
        // Keep going until the window is full or everything is shown.
        if (loaded < total && page.Items.length && content.scrollHeight <= content.clientHeight + 600) {
          busy = false;
          await more();
        }
      } finally {
        busy = false;
      }
    };
    content.onscroll = () => {
      if (content.scrollTop + content.clientHeight >= content.scrollHeight - 600) {
        more().catch((error) => failed(error));
      }
    };
    await more();
  };

  const page = (start) => ({ StartIndex: start, Limit: PAGE_SIZE });

  /** An item and its songs, loaded together for a page. */
  const loadPage = async (id, tracksParams) => {
    const token = show(message('Loading...'));
    const [item, tracks] = await Promise.all([api(`/Items/${encodeURIComponent(id)}?${query({})}`), tracksParams()]);
    return { token, item, tracks: tracks.Items };
  };

  const totalTime = (tracks) =>
    formatTime(tracks.reduce((sum, t) => sum + (t.RunTimeTicks || 0), 0) / TICKS_PER_SECOND);

  const views = {
    albums: () =>
      pagedGrid('Albums', (start) => items({ IncludeItemTypes: 'MusicAlbum', SortBy: 'SortName', ...page(start) }), albumTile),

    artists: () =>
      pagedGrid('Artists', (start) => api(`/Artists/AlbumArtists?${query({ SortBy: 'SortName', ...page(start) })}`), artistTile),

    playlists: () =>
      pagedGrid(
        'Playlists',
        (start) => items({ IncludeItemTypes: 'Playlist', MediaTypes: 'Audio', SortBy: 'SortName', ...page(start) }),
        playlistTile,
      ),

    genres: () => pagedGrid('Genres', (start) => api(`/MusicGenres?${query({ SortBy: 'SortName', ...page(start) })}`), genreTile),

    favourites: async () => {
      const token = show(message('Loading...'));
      const favourite = (type) => items({ IncludeItemTypes: type, Filters: 'IsFavorite', SortBy: 'SortName' });
      const [songs, albums, artists] = await Promise.all([favourite('Audio'), favourite('MusicAlbum'), favourite('MusicArtist')]);
      if (token !== renderToken) return;
      const sections = [];
      if (songs.Items.length) {
        sections.push(
          el('div', { cls: 'section-head' }, [el('h2', { text: 'Songs' }), actions(async () => songs.Items)]),
          trackList(songs.Items, { numbered: false }),
        );
      }
      if (albums.Items.length) sections.push(el('h2', { text: 'Albums' }), el('div', { cls: 'grid' }, albums.Items.map(albumTile)));
      if (artists.Items.length) sections.push(el('h2', { text: 'Artists' }), el('div', { cls: 'grid' }, artists.Items.map(artistTile)));
      show(...(sections.length ? sections : [message('No favourites yet. Use the heart on a song, album or artist.')]));
    },

    album: async (id) => {
      const { token, item: album, tracks } = await loadPage(id, () =>
        items({ ParentId: id, IncludeItemTypes: 'Audio', SortBy: 'ParentIndexNumber,IndexNumber,SortName' }),
      );
      if (token !== renderToken) return;
      const facts = [album.ProductionYear, plural(tracks.length, 'song'), totalTime(tracks)].filter(Boolean);
      const artistLink = artistIdOf(album)
        ? el('a', { text: album.AlbumArtist, attrs: { href: `#/artist/${artistIdOf(album)}` } })
        : el('span', { text: album.AlbumArtist || '' });
      show(
        hero('Album', album, el('div', {}, [artistLink, el('span', { cls: 'dim', text: ` - ${facts.join(' - ')}` })]), async () => tracks),
        trackList(tracks, { numbered: true }),
      );
    },

    artist: async (id) => {
      const token = show(message('Loading...'));
      const [artist, albums] = await Promise.all([
        api(`/Items/${encodeURIComponent(id)}?${query({})}`),
        items({ IncludeItemTypes: 'MusicAlbum', AlbumArtistIds: id, SortBy: 'ProductionYear,SortName', SortOrder: 'Descending' }),
      ]);
      if (token !== renderToken) return;
      const allTracks = async () =>
        (await items({ IncludeItemTypes: 'Audio', ArtistIds: id, SortBy: 'Album,ParentIndexNumber,IndexNumber' })).Items;
      show(
        hero('Artist', artist, el('div', { cls: 'dim', text: plural(albums.Items.length, 'album') }), allTracks, true),
        el('h2', { text: 'Albums' }),
        el('div', { cls: 'grid' }, albums.Items.map(albumTile)),
      );
    },

    playlist: async (id) => {
      const { token, item: playlist, tracks } = await loadPage(id, () =>
        api(`/Playlists/${encodeURIComponent(id)}/Items?${query({})}`),
      );
      if (token !== renderToken) return;
      show(
        hero('Playlist', playlist, el('div', { cls: 'dim', text: `${plural(tracks.length, 'song')} - ${totalTime(tracks)}` }), async () => tracks),
        tracks.length ? trackList(tracks, { numbered: false }) : message('This playlist is empty.'),
      );
    },

    genre: async (id) => {
      const token = show(message('Loading...'));
      const [genre, albums] = await Promise.all([
        api(`/Items/${encodeURIComponent(id)}?${query({})}`),
        items({ IncludeItemTypes: 'MusicAlbum', GenreIds: id, SortBy: 'SortName' }),
      ]);
      if (token !== renderToken) return;
      const allTracks = async () => (await items({ IncludeItemTypes: 'Audio', GenreIds: id, SortBy: 'Random', Limit: MIX_SIZE })).Items;
      show(
        hero('Genre', genre, el('div', { cls: 'dim', text: plural(albums.Items.length, 'album') }), allTracks),
        el('div', { cls: 'grid' }, albums.Items.map(albumTile)),
      );
    },

    queue: async () => {
      show(queueView());
    },

    downloads: async () => {
      show(downloadsView());
    },

    // The player bar, laid out to fill the window (the `full` styles).
    playing: async () => {
      if (!queue[current]) return void show(message('Play a song to see it here.'));
      $('app').classList.add('full');
      show();
    },

    lyrics: async () => {
      const track = queue[current];
      lyricTimes = null;
      if (!track) return void show(message('Play a song to see its lyrics.'));
      const token = show(message('Loading...'));
      const lines = await lyricsOf(track);
      if (token !== renderToken) return;
      const title = el('h2', { text: `${track.Name} - ${artistsOf(track)}` });
      if (!lines?.length) return void show(title, message('There are no lyrics for this song.'));
      // Synced lyrics give each line its start; a click plays from there.
      const synced = lines.every((line) => Number.isFinite(line.Start));
      const box = el(
        'div',
        { cls: `lyrics${synced ? ' synced' : ''}` },
        lines.map((line) =>
          synced
            ? el('button', { cls: 'line', text: line.Text || ' ', attrs: { type: 'button' }, on: { click: () => seekTo(line.Start / TICKS_PER_SECOND) } })
            : el('p', { cls: 'line', text: line.Text || ' ' }),
        ),
      );
      show(title, box);
      if (synced) {
        lyricTimes = lines.map((line) => line.Start / TICKS_PER_SECOND);
        lyricIndex = -1;
        showLyricLine();
      }
    },

    search: async (term) => {
      if (!term) return views.albums();
      const token = show(message('Searching...'));
      const [artists, albums, playlists, tracks] = await Promise.all([
        api(`/Artists?${query({ searchTerm: term, Limit: 12 })}`),
        items({ searchTerm: term, IncludeItemTypes: 'MusicAlbum', Limit: 24 }),
        items({ searchTerm: term, IncludeItemTypes: 'Playlist', MediaTypes: 'Audio', Limit: 12 }),
        items({ searchTerm: term, IncludeItemTypes: 'Audio', Limit: 50 }),
      ]);
      if (token !== renderToken) return;
      const sections = [];
      const grid = (title, list, make) => {
        if (list.length) sections.push(el('h2', { text: title }), el('div', { cls: 'grid' }, list.map(make)));
      };
      grid('Artists', artists.Items, artistTile);
      grid('Albums', albums.Items, albumTile);
      grid('Playlists', playlists.Items, playlistTile);
      if (tracks.Items.length) sections.push(el('h2', { text: 'Songs' }), trackList(tracks.Items, { numbered: false }));
      show(...(sections.length ? sections : [message(`Nothing found for "${term}".`)]));
    },
  };

  // ---------------------------------------------------------------------------
  // Lyrics.
  // ---------------------------------------------------------------------------
  /** The start (seconds) of each line of the synced lyrics shown, or null. */
  let lyricTimes = null;
  let lyricIndex = -1;

  /** A song's lyrics from the server ([{ Text, Start }]), or null when it has none. */
  const fetchLyrics = async (track) => {
    if (track.HasLyrics === false) return null;
    try {
      return (await api(`/Audio/${encodeURIComponent(track.Id)}/Lyrics`))?.Lyrics ?? null;
    } catch (error) {
      if (error.status === 404) return null;
      throw error;
    }
  };

  /** A song's lyrics: the ones kept with its download, or the server's. */
  const lyricsOf = (track) => {
    const kept = downloads.get(track.Id)?.lyrics;
    return kept !== undefined ? Promise.resolve(kept) : fetchLyrics(track);
  };

  /** Highlight the line being sung, and keep it in view. */
  const showLyricLine = () => {
    if (!lyricTimes) return;
    let index = -1;
    for (const [i, start] of lyricTimes.entries()) {
      if (start > audio.currentTime) break;
      index = i;
    }
    if (index === lyricIndex) return;
    lyricIndex = index;
    const lines = content.querySelectorAll('.lyrics .line');
    lines.forEach((line, i) => line.classList.toggle('current', i === index));
    lines[index]?.scrollIntoView?.({ block: 'center', behavior: 'smooth' });
  };

  /** Which nav link a view belongs to. */
  const NAV_OF = { album: 'albums', artist: 'artists', playlist: 'playlists', genre: 'genres' };

  /** The views about the song playing, opened and closed from the player bar. */
  const PLAYER_VIEWS = new Set(['playing', 'lyrics', 'queue']);

  /** The last library view shown: where closing a player view goes back to. */
  let libraryView = '#/albums';

  /** Open the player view `hash`, or go back to the library if it is open. */
  const toggleView = (hash) => {
    location.hash = location.hash.startsWith(hash) ? libraryView : hash;
  };

  /** Show the view the address names (#/albums, #/album/<id>, #/search/<term>, ...). */
  const route = () => {
    if (!session) return;
    content.onscroll = null;
    const [, view = 'albums', arg = ''] = location.hash.split('/');
    const name = Object.hasOwn(views, view) ? view : 'albums';
    if (!PLAYER_VIEWS.has(name)) libraryView = location.hash || '#/albums';
    $('app').classList.remove('full');
    for (const link of document.querySelectorAll('nav a')) {
      link.classList.toggle('active', link.dataset.view === (NAV_OF[name] ?? name));
    }
    $('queue-button').classList.toggle('on', name === 'queue');
    $('lyrics-button').classList.toggle('on', name === 'lyrics');
    if (name !== 'search' && document.activeElement !== $('search')) $('search').value = '';
    const run = () => views[name](decodeURIComponent(arg)).catch((error) => failed(error, run));
    run();
  };
  window.addEventListener('hashchange', route);

  let searchTimer = 0;
  $('search').addEventListener('input', (event) => {
    clearTimeout(searchTimer);
    const term = event.target.value.trim();
    searchTimer = setTimeout(() => {
      location.hash = term ? `#/search/${encodeURIComponent(term)}` : '#/albums';
    }, 300);
  });

  // ---------------------------------------------------------------------------
  // The queue.
  //
  // `queue` holds copies of the tracks, each with its own `QueueKey`, so the
  // same song can be queued twice and still be told apart. With shuffle on,
  // `unshuffled` keeps the order to go back to.
  // ---------------------------------------------------------------------------
  let queue = [];
  let unshuffled = null;
  let current = -1;
  let repeat = 'off';
  let nextKey = 1;

  /** Queue entries for `tracks`: their kept fields and a new key each. */
  const queueEntries = (tracks) => tracks.map((track) => ({ ...trimmed(track), QueueKey: `q${nextKey++}` }));

  /** Fisher-Yates shuffle of a copy. */
  const shuffled = (list) => {
    const copy = [...list];
    for (let i = copy.length - 1; i > 0; i -= 1) {
      const j = Math.floor(Math.random() * (i + 1));
      [copy[i], copy[j]] = [copy[j], copy[i]];
    }
    return copy;
  };

  /** Keep the queue for the next start, with the playing position. */
  const saveQueue = () => {
    if (!session) return;
    if (!queue.length) {
      storage.remove(QUEUE_KEY);
      return;
    }
    storage.set(
      QUEUE_KEY,
      JSON.stringify({
        server: serverKey(),
        userId: session.userId,
        queue,
        unshuffled,
        current,
        repeat,
        position: audio.currentTime || 0,
      }),
    );
  };

  /** The queue changed: redraw what shows it. */
  const queueChanged = () => {
    if (preloaded && (repeat === 'one' || queue[following()]?.QueueKey !== preloaded.key)) dropPreload();
    saveQueue();
    showModes();
    if (location.hash.startsWith('#/queue')) {
      const scroll = content.scrollTop;
      content.replaceChildren(queueView());
      content.scrollTop = scroll;
    } else {
      markPlaying();
    }
  };

  /** Replace the queue with `tracks` and play entry `start` (or all of them shuffled). */
  const playQueue = (tracks, start, { shuffle = false } = {}) => {
    const list = queueEntries(tracks);
    if (shuffle) {
      unshuffled = list;
      queue = shuffled(list);
      load(0);
    } else {
      unshuffled = null;
      queue = list;
      load(start);
    }
    queueChanged();
  };

  /** Put `tracks` right after the playing one (or start them). */
  const playNext = (tracks) => {
    if (!queue.length) return playQueue(tracks, 0);
    const list = queueEntries(tracks);
    queue.splice(current + 1, 0, ...list);
    if (unshuffled) {
      const at = unshuffled.findIndex((e) => e.QueueKey === queue[current].QueueKey);
      unshuffled.splice(at + 1, 0, ...list);
    }
    queueChanged();
  };

  /** Put `tracks` at the end of the queue (or start them). */
  const addToQueue = (tracks) => {
    if (!queue.length) return playQueue(tracks, 0);
    const list = queueEntries(tracks);
    queue.push(...list);
    unshuffled?.push(...list);
    queueChanged();
  };

  /** Take entry `index` out of the queue. */
  const removeAt = (index) => {
    if (index === current) return;
    const [gone] = queue.splice(index, 1);
    if (index < current) current -= 1;
    if (unshuffled) unshuffled = unshuffled.filter((e) => e.QueueKey !== gone.QueueKey);
    queueChanged();
  };

  /** Move entry `from` to place `to` (an index in the queue as it was). */
  const move = (from, to) => {
    if (from === to || from < 0 || from >= queue.length) return;
    const playing = queue[current];
    const [entry] = queue.splice(from, 1);
    queue.splice(Math.max(0, Math.min(to, queue.length)), 0, entry);
    current = queue.indexOf(playing);
    queueChanged();
  };

  /** Drop everything after the playing song. */
  const clearUpcoming = () => {
    const kept = new Set(queue.slice(0, current + 1).map((e) => e.QueueKey));
    queue = queue.slice(0, current + 1);
    if (unshuffled) unshuffled = unshuffled.filter((e) => kept.has(e.QueueKey));
    queueChanged();
  };

  /** Shuffle the songs after the playing one, or put them back in order. */
  const toggleShuffle = () => {
    if (current < 0) return;
    const playing = queue[current];
    if (unshuffled) {
      queue = unshuffled;
      unshuffled = null;
    } else {
      unshuffled = [...queue];
      queue = [playing, ...shuffled(queue.filter((e) => e !== playing))];
    }
    current = queue.indexOf(playing);
    queueChanged();
  };

  /** Repeat off, then all, then this song, then off again. */
  const cycleRepeat = () => {
    repeat = REPEAT_MODES[(REPEAT_MODES.indexOf(repeat) + 1) % REPEAT_MODES.length];
    queueChanged();
  };

  /** Show the shuffle and repeat buttons' state. */
  const showModes = () => {
    const shuffleOn = !!unshuffled;
    $('shuffle').classList.toggle('on', shuffleOn);
    $('shuffle').setAttribute('aria-pressed', String(shuffleOn));
    $('repeat').classList.toggle('on', repeat !== 'off');
    $('repeat').querySelector('use').setAttribute('href', repeat === 'one' ? '#i-repeat-one' : '#i-repeat');
    const label = { off: 'Repeat: off', all: 'Repeat: all', one: 'Repeat: this song' }[repeat];
    $('repeat').title = label;
    $('repeat').setAttribute('aria-label', label);
  };

  /** The queue page: the playing song, then what comes next. */
  const queueView = () => {
    if (!queue.length) return message('The queue is empty. Play an album, a playlist or a song.');
    const upcoming = queue.slice(current + 1);
    const list = el('div', { cls: 'tracks' });
    upcoming.forEach((entry, offset) => {
      const index = current + 1 + offset;
      const row = trackRow(entry, {
        numbered: false,
        play: () => {
          load(index);
          queueChanged();
        },
        extra: [iconButton('close', 'Remove from queue', (event) => {
          event.stopPropagation();
          removeAt(index);
        })],
      });
      row.draggable = true;
      row.addEventListener('dragstart', (event) => {
        event.dataTransfer?.setData('text/plain', String(index));
        row.classList.add('dragging');
      });
      row.addEventListener('dragend', () => row.classList.remove('dragging'));
      row.addEventListener('dragover', (event) => event.preventDefault());
      row.addEventListener('drop', (event) => {
        event.preventDefault();
        move(Number(event.dataTransfer?.getData('text/plain')), index);
      });
      list.append(row);
    });
    const playing = queue[current];
    const now = playing
      ? [el('h2', { text: 'Now playing' }), trackRow(playing, { numbered: false, play: () => play() })]
      : [];
    const next = [
      el('div', { cls: 'section-head' }, [
        el('h2', { text: upcoming.length ? `Next up (${plural(upcoming.length, 'song')})` : 'Next up' }),
        ...(upcoming.length ? [el('button', { cls: 'pill secondary', text: 'Clear', on: { click: clearUpcoming } })] : []),
      ]),
      upcoming.length ? list : el('p', { cls: 'dim', text: 'Nothing after this song.' }),
    ];
    const view = el('div', {}, [...now, ...next]);
    markPlaying(view);
    return view;
  };

  // ---------------------------------------------------------------------------
  // Playback.
  //
  // Two <audio> elements take turns: `audio` plays the current song while
  // `standby` loads the next one, from PRELOAD_SECONDS before the end. When
  // the song ends, the two swap, so the next song starts at once instead of
  // after it has loaded. The playing one always has the id "audio".
  // ---------------------------------------------------------------------------
  /** The server's id for this playback of the current track. */
  let playSessionId = '';
  let lastProgress = 0;
  /** What `standby` has loaded: { key, sessionId } of a queue entry, or null. */
  let preloaded = null;

  const newId = () =>
    globalThis.crypto?.randomUUID?.() ?? `${Date.now().toString(16)}${Math.random().toString(16).slice(2)}`;

  /** Tell the server how the current track is going (`event`: '', 'Progress', 'Stopped'). */
  const report = (event) => {
    const track = queue[current];
    if (!track || !session || !playSessionId) return;
    const body = {
      ItemId: track.Id,
      PlaySessionId: playSessionId,
      PositionTicks: Math.round((audio.currentTime || 0) * TICKS_PER_SECOND),
      IsPaused: audio.paused,
      CanSeek: true,
      PlayMethod: 'DirectPlay',
    };
    api(`/Sessions/Playing${event ? `/${event}` : ''}`, { method: 'POST', body }).catch((error) => {
      if (!(error instanceof SignedOutError)) console.warn('[jellyfin] cannot report playback', error.message);
    });
  };

  /** What plays, for the app's tray, media keys and scrobbler (`StationMedia`). */
  const describe = (track) => ({
    id: track.Id,
    title: track.Name,
    channel: artistsOf(track),
    // No address to share: the page is the app's own.
    url: '',
    durationSeconds: track.RunTimeTicks ? track.RunTimeTicks / TICKS_PER_SECOND : null,
    artwork: coverOf(track, 512),
    isTrack: true,
    isLive: false,
  });

  /** Show `track` in the player bar. */
  const showTrack = (track) => {
    $('player').hidden = false;
    $('now-title').textContent = track.Name;
    const artist = artistIdOf(track);
    link($('now-artist'), artistsOf(track), artist && `#/artist/${artist}`);
    link($('now-album'), track.Album || '', track.AlbumId && `#/album/${track.AlbumId}`);
    const art = coverOf(track, 160);
    $('now-cover').hidden = !art;
    if (art) $('now-cover').src = art;
    // The now-playing screen's cover, and its blurred copy behind the screen.
    const large = coverOf(track, NOW_PLAYING_COVER_SIZE);
    $('now-art').hidden = !large;
    if (large) $('now-art').src = large;
    $('player').style.setProperty('--art', large ? `url("${large}")` : 'none');
    $('now-heart').replaceChildren(heart(track));
    $('now-more').replaceChildren(moreButton(() => songsMenu(async () => [track], { item: track, track })));
  };

  /** Show `text` in the link `node`, going to `href` (plain text without one). */
  const link = (node, text, href) => {
    node.textContent = text;
    if (href) node.href = href;
    else node.removeAttribute('href');
  };

  /** Empty `player`, freeing the download it played from, if any. */
  const unload = (player) => {
    if (player.src.startsWith('blob:')) URL.revokeObjectURL(player.src);
    player.removeAttribute('src');
    player.load?.();
  };

  /**
   * Give `player` the audio of `track`: the download when there is one,
   * otherwise the server's stream. `then` runs once it is set (at once for
   * a stream; a download is read from the database first), unless `player`
   * has been given another song meanwhile.
   */
  const setSource = (player, track, sessionId, then = () => {}) => {
    unload(player);
    const ticket = newId();
    player.dataset.ticket = ticket;
    const use = (url) => {
      if (player.dataset.ticket !== ticket) return;
      player.src = url;
      then();
    };
    if (!downloads.has(track.Id)) return use(streamUrl(track, sessionId));
    fileUrl(track.Id).then(use, (error) => {
      console.warn('[jellyfin] cannot read a download', error?.message);
      use(streamUrl(track, sessionId));
    });
  };

  /** Show the song's length (the server's, until the player knows it). */
  function showDuration() {
    const known = Number.isFinite(audio.duration) ? audio.duration : (queue[current]?.RunTimeTicks ?? 0) / TICKS_PER_SECOND;
    $('position').max = Math.floor(known);
    $('duration').textContent = formatTime(known);
  }

  /** Swap the players: `standby` (with the next song loaded) starts playing. */
  const swapPlayers = () => {
    [audio, standby] = [standby, audio];
    audio.id = 'audio';
    standby.id = 'audio-next';
    standby.pause();
    unload(standby);
    playSessionId = preloaded.sessionId;
    preloaded = null;
  };

  /** Stop loading the next song ahead (the queue changed). */
  const dropPreload = () => {
    preloaded = null;
    delete standby.dataset.ticket;
    unload(standby);
  };

  /** Load the next song in `standby` once the current one is close to its end. */
  const preloadNext = () => {
    const entry = queue[following()];
    const left = audio.duration - audio.currentTime;
    if (!entry || entry === queue[current] || repeat === 'one' || !(left <= PRELOAD_SECONDS)) return;
    if (preloaded?.key === entry.QueueKey) return;
    preloaded = { key: entry.QueueKey, sessionId: newId() };
    setSource(standby, entry, preloaded.sessionId);
  };

  /**
   * Make queue entry `index` the current one: from the start and playing,
   * or (`resume`) paused at `resume.position`, as left at the last start.
   */
  const load = (index, resume = null) => {
    // Paused before the current entry changes, so the pause is the old song's.
    audio.pause();
    if (current >= 0 && queue[current] && playSessionId) report('Stopped');
    current = index;
    const track = queue[index];
    lastProgress = Date.now();
    if (!resume && preloaded?.key === track.QueueKey && standby.src && !standby.error) {
      swapPlayers();
      audio.play()?.catch?.((error) => console.warn('[jellyfin] cannot play', error.message));
      report('');
    } else {
      playSessionId = newId();
      setSource(audio, track, playSessionId, () => {
        if (resume) {
          const { src } = audio;
          audio.addEventListener('loadedmetadata', () => {
            // Only if the user has not moved on to another song meanwhile.
            if (audio.src === src) audio.currentTime = resume.position;
          }, { once: true });
        } else {
          audio.play()?.catch?.((error) => console.warn('[jellyfin] cannot play', error.message));
          report('');
        }
      });
    }
    showTrack(track);
    // The preloaded player learnt its length while it was not the one shown.
    showDuration();
    if (location.hash.startsWith('#/lyrics')) route();
    send('media-changed', { media: describe(track) });
    markPlaying();
  };

  /** The next entry to play after the current one, or -1 at the end. */
  function following() {
    if (current + 1 < queue.length) return current + 1;
    return repeat === 'all' && queue.length ? 0 : -1;
  }

  const next = () => {
    const index = following();
    if (index >= 0) {
      load(index);
      queueChanged();
    }
  };
  const previous = () => {
    if (audio.currentTime > RESTART_AFTER_SECONDS || current <= 0) {
      audio.currentTime = 0;
    } else {
      load(current - 1);
      queueChanged();
    }
  };
  const play = () => {
    if (!queue[current] || !audio.paused) return;
    // A queue restored from the last start has not been reported yet.
    const fresh = !playSessionId || audio.ended;
    if (fresh) playSessionId = newId();
    audio.play()?.catch?.(() => {});
    if (fresh) report('');
  };
  const pause = () => {
    if (!audio.paused) audio.pause();
  };
  const seekTo = (seconds) => {
    if (queue[current] && Number.isFinite(seconds)) {
      audio.currentTime = Math.max(0, Math.min(seconds, audio.duration || seconds));
    }
  };

  /** Listen to `name` on both players, but act only on the playing one. */
  const onPlayer = (name, handler) => {
    for (const player of [audio, standby]) {
      player.addEventListener(name, (event) => {
        if (event.target === audio) handler(event);
      });
    }
  };

  onPlayer('ended', () => {
    report('Stopped');
    if (repeat === 'one') {
      playSessionId = newId();
      audio.currentTime = 0;
      audio.play()?.catch?.(() => {});
      report('');
      return;
    }
    const index = following();
    if (index >= 0) {
      load(index);
      queueChanged();
    } else {
      // The end of the queue: the last track stays shown, ready to play again.
      playSessionId = '';
      send('play-state', { paused: true });
    }
  });
  const playState = () => {
    send('play-state', { paused: audio.paused });
    $('play').setAttribute('aria-label', audio.paused ? 'Play' : 'Pause');
    $('play').title = audio.paused ? 'Play' : 'Pause';
    $('play').querySelector('use').setAttribute('href', audio.paused ? '#i-play' : '#i-pause');
  };
  onPlayer('play', () => {
    playState();
    report('Progress');
  });
  onPlayer('pause', () => {
    playState();
    if (!audio.ended) report('Progress');
    saveQueue();
  });
  onPlayer('timeupdate', () => {
    const position = $('position');
    if (!position.matches(':active')) position.value = Math.floor(audio.currentTime);
    $('elapsed').textContent = formatTime(audio.currentTime);
    showLyricLine();
    preloadNext();
    if (!audio.paused && Date.now() - lastProgress >= PROGRESS_EVERY_MS) {
      lastProgress = Date.now();
      report('Progress');
      saveQueue();
    }
  });
  onPlayer('durationchange', showDuration);
  onPlayer('error', () => {
    console.warn('[jellyfin] the track cannot be played', audio.error?.message || '');
    if (current + 1 < queue.length) next();
  });

  $('play').addEventListener('click', () => (audio.paused ? play() : pause()));
  $('next').addEventListener('click', next);
  $('previous').addEventListener('click', previous);
  $('shuffle').addEventListener('click', toggleShuffle);
  $('repeat').addEventListener('click', cycleRepeat);
  $('queue-button').addEventListener('click', () => toggleView('#/queue'));
  $('lyrics-button').addEventListener('click', () => toggleView('#/lyrics'));
  $('collapse').addEventListener('click', () => toggleView('#/playing'));
  // The bar's cover and title open the now-playing screen.
  for (const id of ['now-cover', 'now-title']) {
    $(id).addEventListener('click', () => {
      if (!location.hash.startsWith('#/playing')) location.hash = '#/playing';
    });
  }
  $('position').addEventListener('change', (event) => seekTo(Number(event.target.value)));

  // Volume, remembered on this page; both players follow it.
  const showVolume = () => {
    $('mute').querySelector('use').setAttribute('href', audio.muted || audio.volume === 0 ? '#i-muted' : '#i-volume');
  };
  const setVolume = (percent) => {
    const value = Math.max(0, Math.min(100, Number(percent) || 0));
    for (const player of [audio, standby]) {
      player.volume = value / 100;
      if (value > 0) player.muted = false;
    }
    $('volume').value = value;
    storage.set(VOLUME_KEY, String(value));
    showVolume();
  };
  const toggleMute = () => {
    const muted = !audio.muted;
    for (const player of [audio, standby]) player.muted = muted;
    showVolume();
  };
  $('volume').addEventListener('input', (event) => setVolume(event.target.value));
  $('mute').addEventListener('click', toggleMute);
  const savedVolume = storage.get(VOLUME_KEY);
  if (savedVolume !== null) setVolume(savedVolume);

  // Space plays and pauses, except while typing or on a button.
  document.addEventListener('keydown', (event) => {
    if (event.key !== ' ' || event.target.closest?.('input, textarea, button, [role="button"]')) return;
    event.preventDefault();
    if (audio.paused) play();
    else pause();
  });

  /** Play an instant mix: songs like `item` (a song, album, artist or genre). */
  const playInstantMix = async (item) => {
    const mix = await api(`/Items/${encodeURIComponent(item.Id)}/InstantMix?${query({ Limit: MIX_SIZE })}`);
    if (!mix.Items.length) {
      notice(`No instant mix for ${item.Name}`);
      return;
    }
    playQueue(mix.Items, 0);
    notice(`Playing an instant mix of ${item.Name}`);
  };

  // Commands from the app (names fixed by `command_js` in src/tabs.rs).
  const commands = {
    play,
    pause,
    togglePlay: () => (audio.paused ? play() : pause()),
    next,
    previous,
    seekTo,
    seekBy: (seconds) => seekTo(audio.currentTime + Number(seconds)),
    setVolume,
    toggleMute,
  };
  window.__stationBridge = {
    run(name, ...args) {
      const command = commands[name];
      if (!command) return console.warn('[jellyfin] unknown command', name);
      try {
        command(...args);
      } catch (err) {
        console.error('[jellyfin] command failed', name, err);
      }
    },
  };

  // ---------------------------------------------------------------------------
  // Signing in and out.
  // ---------------------------------------------------------------------------
  /** Forget the queue (signing out, or another server or user). */
  const resetQueue = () => {
    queue = [];
    unshuffled = null;
    current = -1;
    playSessionId = '';
    preloaded = null;
    for (const player of [audio, standby]) {
      delete player.dataset.ticket;
      player.pause();
      unload(player);
    }
    $('player').hidden = true;
    // Nothing left to show on the now-playing screen.
    if (location.hash.startsWith('#/playing')) route();
  };

  /** Bring back the queue of the last start, paused where it was. */
  const restoreQueue = () => {
    let saved = null;
    try {
      saved = JSON.parse(storage.get(QUEUE_KEY) || 'null');
    } catch {
      saved = null;
    }
    if (!saved || saved.server !== serverKey() || saved.userId !== session.userId) return;
    if (!Array.isArray(saved.queue) || !saved.queue[saved.current]) return;
    queue = saved.queue;
    unshuffled = Array.isArray(saved.unshuffled) ? saved.unshuffled : null;
    repeat = REPEAT_MODES.includes(saved.repeat) ? saved.repeat : 'off';
    // Keys stay unique when more songs are queued later.
    nextKey = Math.max(nextKey, ...queue.map((e) => Number(String(e.QueueKey).slice(1)) + 1 || 0));
    playSessionId = '';
    load(saved.current, { position: Number(saved.position) || 0 });
    playSessionId = '';
    showModes();
  };

  const showSignIn = (error = '') => {
    session = null;
    pause();
    closeMenu();
    closeDialog();
    $('loading').hidden = true;
    $('app').hidden = true;
    $('signin').hidden = false;
    $('signin-error').hidden = !error;
    $('signin-error').textContent = error;
    $('signin-button').disabled = false;
    ($('signin-server').value ? $('signin-user') : $('signin-server')).focus();
  };

  /** The server's addresses in the order they are tried. */
  const addressesOf = (s) => [...new Set([...(s.addresses ?? []), s.server].filter(Boolean))];

  /** The id of the server that answers at `address`, or null. */
  const serverIdAt = async (address) => {
    try {
      const reply = await fetch(`${address}/System/Info/Public`, {
        signal: AbortSignal.timeout?.(ADDRESS_TIMEOUT_MS),
      });
      return reply.ok ? ((await reply.json())?.Id ?? null) : null;
    } catch {
      return null;
    }
  };

  /**
   * Choose the address to use. Every address is asked at once, so one that
   * cannot be reached (the home address away from home) costs at most one
   * timeout; the first in the user's order whose server answers as this
   * server wins. A server id not known yet is learnt from the signed-in
   * address and saved. With no answer, the signed-in address stays, and the
   * library says the server cannot be reached.
   */
  const connect = async () => {
    const addresses = addressesOf(session);
    const answers = addresses.map(serverIdAt);
    for (const [index, answer] of answers.entries()) {
      const id = await answer;
      const ours = session.serverId ? id === session.serverId : !!id && addresses[index] === session.server;
      if (!ours) continue;
      base = addresses[index];
      if (!session.serverId) {
        session.serverId = id;
        send('jellyfin-session', session);
      }
      return;
    }
    base = session.server;
  };

  const showLibrary = async () => {
    $('loading').hidden = true;
    $('signin').hidden = true;
    $('app').hidden = false;
    $('user').textContent = session.userName;
    base = session.server;
    await connect();
    // The downloads first: a restored queue plays from them when it can.
    await loadDownloads().catch((error) => console.warn('[jellyfin] cannot read the downloads', error?.message));
    // Known by now: a database that failed to open has been set to null.
    $('downloads-link').hidden = !database;
    if (!queue.length) restoreQueue();
    route();
  };

  $('signin-form').addEventListener('submit', async (event) => {
    event.preventDefault();
    const server = normaliseServer($('signin-server').value);
    const userName = $('signin-user').value.trim();
    const deviceId = newId();
    $('signin-button').disabled = true;
    $('signin-error').hidden = true;
    try {
      const info = await fetch(`${server}/System/Info/Public`).then((reply) => {
        if (!reply.ok) throw new Error(`the server answered ${reply.status}`);
        return reply.json();
      });
      if (!info?.Id) throw new Error('this is not a Jellyfin server');
      const reply = await fetch(`${server}/Users/AuthenticateByName`, {
        method: 'POST',
        headers: { Authorization: authorization(deviceId), 'Content-Type': 'application/json' },
        body: JSON.stringify({ Username: userName, Pw: $('signin-password').value }),
      });
      if (reply.status === 401) throw new Error('the user name or password is wrong');
      if (!reply.ok) throw new Error(`the server answered ${reply.status}`);
      const signedIn = await reply.json();
      $('signin-password').value = '';
      // The app saves it and answers with `start` (src/jellyfin.rs). The
      // app keeps the addresses entered before for the same server.
      send('jellyfin-signed-in', {
        server,
        serverId: info.Id,
        addresses: [],
        userId: signedIn.User.Id,
        userName: signedIn.User.Name,
        accessToken: signedIn.AccessToken,
        deviceId,
      });
    } catch (error) {
      // fetch fails with a TypeError when the server cannot be reached at all.
      const reason = error?.name === 'TypeError' ? 'the server cannot be reached' : error.message;
      showSignIn(`Cannot sign in: ${reason}.`);
    }
  });

  $('signout').addEventListener('click', async () => {
    if (current >= 0) report('Stopped');
    // Ends the session on the server too; signed out here even if it fails.
    await api('/Sessions/Logout', { method: 'POST' }).catch(() => {});
    resetQueue();
    storage.remove(QUEUE_KEY);
    send('media-changed', { media: null });
    send('jellyfin-sign-out');
  });

  // ---------------------------------------------------------------------------
  // Settings (the user name in the header): the server's addresses and the
  // quality. The addresses are saved by the app; the quality on this page.
  // ---------------------------------------------------------------------------
  /** Read the addresses typed one per line: cleaned up, without repeats. */
  const parseAddresses = (text) => {
    const addresses = [...new Set(text.split('\n').map((line) => line.trim()).filter(Boolean).map(normaliseServer))];
    if (!addresses.length) throw new Error('Enter at least one address.');
    if (addresses.length > MAX_ADDRESSES) throw new Error(`Enter at most ${MAX_ADDRESSES} addresses.`);
    for (const address of addresses) {
      let url = null;
      try {
        url = new URL(address);
      } catch {
        url = null;
      }
      if (!url?.hostname) throw new Error(`"${address}" is not an address like http://192.168.1.20:8096.`);
    }
    return addresses;
  };

  /** A <select> of `options` ([value, label] pairs) showing `value`. */
  const select = (label, options, value) =>
    el(
      'select',
      { attrs: { 'aria-label': label } },
      options.map(([optionValue, text]) => {
        const option = el('option', { text, attrs: { value: String(optionValue) } });
        option.selected = optionValue === value;
        return option;
      }),
    );

  const openSettings = () => {
    const bitrateOptions = BITRATES.map((kbps) => [kbps, kbps ? `${kbps} kbit/s` : 'Original']);
    const addresses = el('textarea', {
      attrs: { rows: '4', spellcheck: 'false', 'aria-label': 'Server addresses' },
    });
    addresses.value = addressesOf(session).join('\n');
    const stream = select('Streaming quality', bitrateOptions, quality.stream);
    const downloadQuality = select('Download quality', bitrateOptions, quality.download);
    const format = select('Convert to', Object.entries(FORMATS).map(([key, f]) => [key, f.label]), quality.format);
    const error = el('p', { cls: 'error', attrs: { role: 'alert' } });
    error.hidden = true;
    const save = attempt(async (event) => {
      event.preventDefault();
      let list = null;
      try {
        list = parseAddresses(addresses.value);
      } catch (problem) {
        error.textContent = problem.message;
        error.hidden = false;
        return;
      }
      Object.assign(quality, { stream: Number(stream.value), download: Number(downloadQuality.value), format: format.value });
      storage.set(QUALITY_KEY, JSON.stringify(quality));
      closeDialog();
      if (list.join('\n') !== addressesOf(session).join('\n')) {
        session.addresses = list;
        send('jellyfin-session', session);
        await connect();
        route();
      }
      notice('Settings saved');
    });
    dialog.replaceChildren(
      el('form', { cls: 'card settings', attrs: { role: 'dialog', 'aria-label': 'Settings' }, on: { submit: save } }, [
        el('h1', { text: 'Settings' }),
        el('label', {}, [
          'Server addresses, one per line, in the order to try them',
          addresses,
          el('span', { cls: 'dim', text: `For example the home network address, then a Tailscale address. In use: ${base}` }),
        ]),
        el('label', {}, ['Streaming quality', stream]),
        el('label', {}, ['Download quality', downloadQuality]),
        el('label', {}, [
          'Convert to',
          format,
          el('span', { cls: 'dim', text: 'Songs above the chosen quality, or in a format the player cannot play, are converted.' }),
        ]),
        error,
        el('div', { cls: 'actions' }, [
          el('button', { cls: 'pill', text: 'Save', attrs: { type: 'submit' } }),
          el('button', { cls: 'link', text: 'Cancel', attrs: { type: 'button' }, on: { click: closeDialog } }),
        ]),
      ]),
    );
    dialog.hidden = false;
    addresses.focus();
  };
  $('user').addEventListener('click', openSettings);

  window.__jellyfin = {
    /** Called by the app with the saved sign-in (src/jellyfin.rs, `start_script`). */
    start(start) {
      if (!start) return;
      document.documentElement.style.cssText = start.colors || '';
      version = start.version || '';
      if (!$('signin-server').value) $('signin-server').value = start.server || '';
      if (!$('signin-user').value) $('signin-user').value = start.userName || '';
      // Sent again when the colour theme changes: then only the colours change.
      const unchanged =
        !!session && session.accessToken === start.session?.accessToken && session.server === start.session?.server;
      if (unchanged) return;
      if (session && start.session && (session.server !== start.session.server || session.userId !== start.session.userId)) {
        resetQueue();
      }
      session = start.session;
      if (session) showLibrary();
      else showSignIn();
    },
  };

  showModes();
  send('ready');
  send('jellyfin-hello');
})();
