// =============================================================================
// jellyfin.js — the Jellyfin player page (served by src/jellyfin.rs).
//
// A music player of TuneForge's own for the user's Jellyfin server, in the
// spirit of Finamp: albums, artists and search, an album or artist page, a
// play queue and a player bar. The page calls the server's API itself
// (https://api.jellyfin.org) and plays the audio in its own <audio> element.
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
  /** Items fetched per page of the album and artist lists. */
  const PAGE_SIZE = 100;
  /** Jellyfin counts time in ticks of 100 ns. */
  const TICKS_PER_SECOND = 10_000_000;
  /** How often playback progress is reported to the server. */
  const PROGRESS_EVERY_MS = 10_000;
  /** "Previous" restarts the song when it has played longer than this. */
  const RESTART_AFTER_SECONDS = 3;
  /** Containers and codecs played as they are; others are converted. */
  const DIRECT_CONTAINERS = 'opus,webm|opus,mp3,aac,m4a|aac,m4b|aac,flac,webma,webm|webma,wav,ogg';

  const $ = (id) => document.getElementById(id);
  const audio = $('audio');

  /** The signed-in session ({ server, userId, userName, accessToken, deviceId }). */
  let session = null;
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
    const reply = await fetch(`${session.server}${path}`, {
      method,
      headers,
      body: body ? JSON.stringify(body) : undefined,
    });
    if (reply.status === 401) {
      showSignIn('Your sign-in has expired. Please sign in again.');
      send('jellyfin-sign-out');
      throw new SignedOutError('signed out');
    }
    if (!reply.ok) throw new Error(`the server answered ${reply.status}`);
    return reply.status === 204 ? null : reply.json();
  };

  /** A query string from an object, with the user's id first. */
  const query = (params) => new URLSearchParams({ userId: session.userId, ...params }).toString();

  const items = (params) => api(`/Items?${query({ Recursive: 'true', ...params })}`);

  /** A cover picture's address (covers need no sign-in), or null. */
  const imageUrl = (id, tag, size = 300) =>
    id && tag
      ? `${session.server}/Items/${encodeURIComponent(id)}/Images/Primary?` +
        new URLSearchParams({ maxHeight: size, maxWidth: size, quality: 90, tag })
      : null;

  /** The cover of a track (its album's) or of an album or artist. */
  const coverOf = (item, size) =>
    item.Type === 'Audio'
      ? imageUrl(item.AlbumId, item.AlbumPrimaryImageTag, size)
      : imageUrl(item.Id, item.ImageTags?.Primary, size);

  /** The audio address of a track: played as it is when the web view can, else converted. */
  const streamUrl = (track, playSessionId) =>
    `${session.server}/Audio/${encodeURIComponent(track.Id)}/universal?` +
    new URLSearchParams({
      UserId: session.userId,
      DeviceId: session.deviceId,
      ApiKey: session.accessToken,
      PlaySessionId: playSessionId,
      Container: DIRECT_CONTAINERS,
      TranscodingContainer: 'mp3',
      TranscodingProtocol: 'http',
      AudioCodec: 'mp3',
      MaxStreamingBitrate: '320000',
    });

  const artistsOf = (track) => (track.Artists?.length ? track.Artists.join(', ') : track.AlbumArtist || '');

  const formatTime = (seconds) => {
    if (!Number.isFinite(seconds) || seconds < 0) return '0:00';
    const whole = Math.floor(seconds);
    const hours = Math.floor(whole / 3600);
    const minutes = Math.floor((whole % 3600) / 60);
    const secs = String(whole % 60).padStart(2, '0');
    return hours ? `${hours}:${String(minutes).padStart(2, '0')}:${secs}` : `${minutes}:${secs}`;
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

  const content = $('content');

  /** Replace the content with `nodes`; returns a token that later renders check. */
  let renderToken = 0;
  const show = (...nodes) => {
    renderToken += 1;
    content.replaceChildren(...nodes);
    content.scrollTop = 0;
    return renderToken;
  };

  const message = (text, retry) =>
    el('div', { cls: 'message' }, [
      el('p', { cls: 'dim', text }),
      ...(retry ? [el('button', { cls: 'pill secondary', text: 'Try again', on: { click: retry } })] : []),
    ]);

  /** Show `error` in the content, unless it was the sign-in running out. */
  const failed = (error, retry) => {
    if (error instanceof SignedOutError) return;
    console.error('[jellyfin]', error);
    show(message(`Cannot reach the server: ${error.message}`, retry));
  };

  const albumTile = (album) =>
    el('a', { cls: 'tile', attrs: { href: `#/album/${album.Id}` } }, [
      cover(coverOf(album), album.Name),
      el('div', { cls: 'name', text: album.Name, attrs: { title: album.Name } }),
      el('div', { cls: 'sub dim', text: album.AlbumArtist || '' }),
    ]);

  const artistTile = (artist) =>
    el('a', { cls: 'tile artist', attrs: { href: `#/artist/${artist.Id}` } }, [
      cover(coverOf(artist), artist.Name),
      el('div', { cls: 'name', text: artist.Name, attrs: { title: artist.Name } }),
    ]);

  /**
   * A list of tracks; clicking one plays the list from it. `numbered` shows
   * track numbers (an album) instead of covers (search, artist).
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
      const lead = numbered
        ? el('span', { cls: 'number', text: track.IndexNumber ?? '' })
        : cover(coverOf(track, 80), track.Name);
      const row = el(
        'div',
        {
          cls: numbered ? 'row' : 'row with-cover',
          attrs: { role: 'button', tabindex: '0', 'data-id': track.Id },
          on: {
            click: () => playQueue(tracks, index),
            keydown: (event) => {
              if (event.key === 'Enter') playQueue(tracks, index);
            },
          },
        },
        [
          lead,
          el('div', {}, [
            el('div', { cls: 'name', text: track.Name }),
            el('div', { cls: 'sub', text: numbered ? artistsOf(track) : `${artistsOf(track)} - ${track.Album || ''}` }),
          ]),
          el('span', { cls: 'dim', text: formatTime(track.RunTimeTicks / TICKS_PER_SECOND) }),
        ],
      );
      list.append(row);
    });
    markPlaying(list);
    return list;
  };

  /** Highlight the row of the playing track. */
  const markPlaying = (root = content) => {
    const id = queue[current]?.Id;
    for (const row of root.querySelectorAll('.row')) {
      row.classList.toggle('playing', row.dataset.id === id);
    }
  };

  const playButtons = (tracksPromise) => {
    const start = async (shuffle) => {
      try {
        const tracks = await tracksPromise();
        if (tracks.length) playQueue(tracks, 0, { shuffle });
      } catch (error) {
        failed(error);
      }
    };
    return el('div', { cls: 'actions' }, [
      el('button', { cls: 'pill', on: { click: () => start(false) } }, [icon('play'), 'Play']),
      el('button', { cls: 'pill secondary', on: { click: () => start(true) } }, [icon('shuffle'), 'Shuffle']),
    ]);
  };

  // ---------------------------------------------------------------------------
  // Views (the address's #fragment, so Back and Forward work).
  // ---------------------------------------------------------------------------

  /**
   * A grid that loads `fetchPage(startIndex)` in pages as it is scrolled.
   * `tile` builds each item.
   */
  const pagedGrid = async (title, fetchPage, tile) => {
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
        grid.append(...page.Items.map(tile));
        if (!total) grid.replaceWith(message('Nothing here yet.'));
        // Keep going until the window is full or everything is shown.
        if (loaded < total && content.scrollHeight <= content.clientHeight + 600) {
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

  const views = {
    albums: () =>
      pagedGrid(
        'Albums',
        (start) =>
          items({
            IncludeItemTypes: 'MusicAlbum',
            SortBy: 'SortName',
            StartIndex: start,
            Limit: PAGE_SIZE,
            Fields: 'PrimaryImageAspectRatio',
          }),
        albumTile,
      ),

    artists: () =>
      pagedGrid(
        'Artists',
        (start) =>
          api(`/Artists/AlbumArtists?${query({ SortBy: 'SortName', StartIndex: start, Limit: PAGE_SIZE })}`),
        artistTile,
      ),

    album: async (id) => {
      const token = show(message('Loading...'));
      const [album, tracks] = await Promise.all([
        api(`/Items/${encodeURIComponent(id)}?${query({})}`),
        items({ ParentId: id, IncludeItemTypes: 'Audio', SortBy: 'ParentIndexNumber,IndexNumber,SortName' }),
      ]);
      if (token !== renderToken) return;
      const seconds = tracks.Items.reduce((sum, t) => sum + (t.RunTimeTicks || 0), 0) / TICKS_PER_SECOND;
      const facts = [album.ProductionYear, `${tracks.Items.length} songs`, formatTime(seconds)].filter(Boolean);
      const artistLink = album.AlbumArtists?.[0]
        ? el('a', { text: album.AlbumArtist, attrs: { href: `#/artist/${album.AlbumArtists[0].Id}` } })
        : el('span', { text: album.AlbumArtist || '' });
      show(
        el('section', { cls: 'hero' }, [
          cover(coverOf(album, 400), album.Name),
          el('div', {}, [
            el('div', { cls: 'dim', text: 'Album' }),
            el('h1', { text: album.Name }),
            el('div', {}, [artistLink, el('span', { cls: 'dim', text: ` - ${facts.join(' - ')}` })]),
            playButtons(async () => tracks.Items),
          ]),
        ]),
        trackList(tracks.Items, { numbered: true }),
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
        el('section', { cls: 'hero artist' }, [
          cover(coverOf(artist, 400), artist.Name),
          el('div', {}, [
            el('div', { cls: 'dim', text: 'Artist' }),
            el('h1', { text: artist.Name }),
            el('div', { cls: 'dim', text: `${albums.Items.length} albums` }),
            playButtons(allTracks),
          ]),
        ]),
        el('h2', { text: 'Albums' }),
        el('div', { cls: 'grid' }, albums.Items.map(albumTile)),
      );
    },

    search: async (term) => {
      if (!term) return views.albums();
      const token = show(message('Searching...'));
      const [artists, albums, tracks] = await Promise.all([
        api(`/Artists?${query({ searchTerm: term, Limit: 12 })}`),
        items({ searchTerm: term, IncludeItemTypes: 'MusicAlbum', Limit: 24 }),
        items({ searchTerm: term, IncludeItemTypes: 'Audio', Limit: 50 }),
      ]);
      if (token !== renderToken) return;
      const sections = [];
      if (artists.Items.length) {
        sections.push(el('h2', { text: 'Artists' }), el('div', { cls: 'grid' }, artists.Items.map(artistTile)));
      }
      if (albums.Items.length) {
        sections.push(el('h2', { text: 'Albums' }), el('div', { cls: 'grid' }, albums.Items.map(albumTile)));
      }
      if (tracks.Items.length) {
        sections.push(el('h2', { text: 'Songs' }), trackList(tracks.Items, { numbered: false }));
      }
      show(...(sections.length ? sections : [message(`Nothing found for "${term}".`)]));
    },
  };

  /** Show the view the address names (#/albums, #/album/<id>, #/search/<term>, ...). */
  const route = () => {
    if (!session) return;
    content.onscroll = null;
    const [, view = 'albums', arg = ''] = location.hash.split('/');
    const name = Object.hasOwn(views, view) ? view : 'albums';
    for (const link of document.querySelectorAll('nav a')) {
      link.classList.toggle('active', link.dataset.view === name);
    }
    const term = name === 'search' ? decodeURIComponent(arg) : '';
    if (name !== 'search' && document.activeElement !== $('search')) $('search').value = '';
    const run = () => views[name](name === 'search' ? term : decodeURIComponent(arg)).catch((error) => failed(error, run));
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
  // The queue and playback.
  // ---------------------------------------------------------------------------
  let queue = [];
  let current = -1;
  /** The server's id for this playback of the current track. */
  let playSessionId = '';
  let lastProgress = 0;

  const newId = () =>
    globalThis.crypto?.randomUUID?.() ?? `${Date.now().toString(16)}${Math.random().toString(16).slice(2)}`;

  /** Tell the server how the current track is going (`event`: '', 'Progress', 'Stopped'). */
  const report = (event) => {
    const track = queue[current];
    if (!track || !session) return;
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

  /** Play queue entry `index`, from the start. */
  const load = (index) => {
    if (current >= 0 && queue[current]) report('Stopped');
    current = index;
    const track = queue[index];
    playSessionId = newId();
    lastProgress = Date.now();
    audio.src = streamUrl(track, playSessionId);
    audio.play()?.catch?.((error) => console.warn('[jellyfin] cannot play', error.message));
    report('');
    $('player').hidden = false;
    $('now-title').textContent = track.Name;
    $('now-artist').textContent = artistsOf(track);
    const art = coverOf(track, 160);
    $('now-cover').hidden = !art;
    if (art) $('now-cover').src = art;
    send('media-changed', { media: describe(track) });
    markPlaying();
  };

  /** Fisher-Yates shuffle of a copy. */
  const shuffled = (list) => {
    const copy = [...list];
    for (let i = copy.length - 1; i > 0; i -= 1) {
      const j = Math.floor(Math.random() * (i + 1));
      [copy[i], copy[j]] = [copy[j], copy[i]];
    }
    return copy;
  };

  /** Replace the queue with `tracks` and play entry `start` (or shuffle them all). */
  const playQueue = (tracks, start, { shuffle = false } = {}) => {
    queue = shuffle ? shuffled(tracks) : [...tracks];
    load(shuffle ? 0 : start);
  };

  const next = () => {
    if (current + 1 < queue.length) load(current + 1);
  };
  const previous = () => {
    if (audio.currentTime > RESTART_AFTER_SECONDS || current <= 0) {
      audio.currentTime = 0;
    } else {
      load(current - 1);
    }
  };
  const play = () => {
    if (queue[current] && audio.paused) audio.play()?.catch?.(() => {});
  };
  const pause = () => {
    if (!audio.paused) audio.pause();
  };
  const seekTo = (seconds) => {
    if (queue[current] && Number.isFinite(seconds)) {
      audio.currentTime = Math.max(0, Math.min(seconds, audio.duration || seconds));
    }
  };

  audio.addEventListener('ended', () => {
    report('Stopped');
    if (current + 1 < queue.length) {
      load(current + 1);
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
  audio.addEventListener('play', () => {
    playState();
    report('Progress');
  });
  audio.addEventListener('pause', () => {
    playState();
    if (!audio.ended) report('Progress');
  });
  audio.addEventListener('timeupdate', () => {
    const position = $('position');
    if (!position.matches(':active')) position.value = Math.floor(audio.currentTime);
    $('elapsed').textContent = formatTime(audio.currentTime);
    if (!audio.paused && Date.now() - lastProgress >= PROGRESS_EVERY_MS) {
      lastProgress = Date.now();
      report('Progress');
    }
  });
  audio.addEventListener('durationchange', () => {
    const known = Number.isFinite(audio.duration) ? audio.duration : (queue[current]?.RunTimeTicks ?? 0) / TICKS_PER_SECOND;
    $('position').max = Math.floor(known);
    $('duration').textContent = formatTime(known);
  });
  audio.addEventListener('error', () => {
    console.warn('[jellyfin] the track cannot be played', audio.error?.message || '');
    next();
  });

  $('play').addEventListener('click', () => (audio.paused ? play() : pause()));
  $('next').addEventListener('click', next);
  $('previous').addEventListener('click', previous);
  $('position').addEventListener('change', (event) => seekTo(Number(event.target.value)));

  // Volume, remembered on this page.
  const VOLUME_KEY = 'tuneforge-jellyfin-volume';
  const setVolume = (percent) => {
    const value = Math.max(0, Math.min(100, Number(percent) || 0));
    audio.volume = value / 100;
    if (value > 0) audio.muted = false;
    $('volume').value = value;
    try {
      localStorage.setItem(VOLUME_KEY, String(value));
    } catch {
      // Storage may be unavailable for the app's own scheme; the volume still applies.
    }
  };
  const toggleMute = () => {
    audio.muted = !audio.muted;
  };
  audio.addEventListener('volumechange', () => {
    $('mute').querySelector('use').setAttribute('href', audio.muted || audio.volume === 0 ? '#i-muted' : '#i-volume');
  });
  $('volume').addEventListener('input', (event) => setVolume(event.target.value));
  $('mute').addEventListener('click', toggleMute);
  try {
    const saved = localStorage.getItem(VOLUME_KEY);
    if (saved !== null) setVolume(saved);
  } catch {
    // As above: no stored volume.
  }

  // Space plays and pauses, except while typing.
  document.addEventListener('keydown', (event) => {
    if (event.key !== ' ' || event.target.closest?.('input, textarea, button, [role="button"]')) return;
    event.preventDefault();
    if (audio.paused) play();
    else pause();
  });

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
  const showSignIn = (error = '') => {
    session = null;
    pause();
    $('loading').hidden = true;
    $('app').hidden = true;
    $('signin').hidden = false;
    $('signin-error').hidden = !error;
    $('signin-error').textContent = error;
    $('signin-button').disabled = false;
    ($('signin-server').value ? $('signin-user') : $('signin-server')).focus();
  };

  const showLibrary = () => {
    $('loading').hidden = true;
    $('signin').hidden = true;
    $('app').hidden = false;
    $('user').textContent = session.userName;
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
      const result = await reply.json();
      $('signin-password').value = '';
      // The app saves it and answers with `start` (src/jellyfin.rs).
      send('jellyfin-signed-in', {
        server,
        userId: result.User.Id,
        userName: result.User.Name,
        accessToken: result.AccessToken,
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
    queue = [];
    current = -1;
    audio.removeAttribute('src');
    audio.load?.();
    $('player').hidden = true;
    send('media-changed', { media: null });
    send('jellyfin-sign-out');
  });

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
      session = start.session;
      if (session) showLibrary();
      else showSignIn();
    },
  };

  send('ready');
  send('jellyfin-hello');
})();
