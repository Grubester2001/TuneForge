// =============================================================================
// stations.js — injected into every page of the stations web view.
//
// Connects a music or radio site (Pandora, iHeartRadio, Seeburg 1000, Spotify,
// Amazon Music) to the
// Rust app over wry's IPC (see src/tabs.rs):
//
//   JS  -> Rust : window.ipc.postMessage(JSON string)       (`StationMessage`)
//   Rust -> JS  : window.__stationBridge.run(name, ...args)  (`command_js`)
//
// From StreamForge (src/platform/music/bridge.js), the sister app; keep the
// two in step when a site changes its player.
//
// One script serves every such site: these sites all have a player bar with
// a title, an artist and play / pause / skip buttons, so the bridge reads
// that bar and presses those buttons, as a listener would. Only the CSS
// selectors differ; they are in SITES below. Rust registers one copy per
// site and writes that site's key into the SITES lookup below
// (`tabs::bridge_script`).
//
// Selectors as of 2026-12. Each site marks its player elements with test
// attributes (`data-qa`, `data-test`), which change less often than class
// names; when one stops matching, the tray just shows less.
//
// Spotify and Amazon Music are read through the page's media session
// instead (`session` below): what they tell the browser for the OS media
// flyout, and the play / pause / skip handlers they register for it. That
// does not depend on their markup or language, which change often.
// =============================================================================
(() => {
  'use strict';

  /**
   * Per site:
   *   domain      the site's registrable domain
   *   title       the playing track's title
   *   artist      its artist
   *   station     (optional) the station, used as the artist when there is none
   *   play/pause  separate buttons (shown one at a time), or
   *   toggle      one play/pause button
   *   next / previous (optional) skip buttons
   *   (neither)   no buttons: the <audio> element itself is played and paused
   *   media       the <audio> / <video> element, for volume and paused state
   *   resume      (optional) a link whose address reopens what is playing
   *   live        (optional) true when the page's path matches this pattern,
   *               or always when `true`
   *   fixedTitle  (optional, instead of `title`) what the station plays,
   *               shown while no song name is known
   *   centova     (optional) a Centova Cast `streaminfo.get` address; when the
   *               stream server names the song, it is shown as the title
   *   session     (instead of `title` and the buttons) true: the track, the
   *               play state and the commands go through the media session
   */
  const SITES = {
    pandora: {
      domain: 'pandora.com',
      title: '[data-qa="mini_track_title"]',
      artist: '[data-qa="mini_track_artist_name"]',
      play: '[data-qa="play_button"]',
      pause: '[data-qa="pause_button"]',
      next: '[data-qa="skip_button"]',
      previous: '[data-qa="replay_button"]',
      media: 'audio',
    },
    iheartradio: {
      domain: 'iheart.com',
      title: '[data-test="player-container"] [data-test="title-link"]',
      artist: '[data-test="player-container"] [data-test="description-link"]',
      station: '[data-test="player-container"] [data-test="subtitle-link"]',
      toggle: '[data-test="player-play-button"]',
      media: 'video.jw-video, audio',
      resume: '[data-test="player-container"] [data-test="subtitle-link"]',
      live: '^/live/',
    },
    seeburg: {
      domain: 'seeburg1000.com',
      fixedTitle: 'Background music, 24/7',
      media: 'audio',
      live: true,
      centova: 'https://server10.reliastream.com/rpc/seeburg/streaminfo.get',
    },
    spotify: {
      domain: 'spotify.com',
      session: true,
      media: 'video, audio',
    },
    'amazon-music': {
      domain: 'amazon.com',
      session: true,
      media: 'audio, video',
    },
  };

  const SITE = SITES['__SITE_ID__'];
  if (!SITE) return;
  // Only in the site's top-level document, not in iframes (ads, embeds).
  if (window.top !== window) return;
  const host = location.hostname;
  if (host !== SITE.domain && !host.endsWith(`.${SITE.domain}`)) return;
  if (window.__stationBridge) return; // already installed for this document

  /** Send a typed message to Rust. Shape must match `StationMessage` in src/tabs.rs. */
  const send = (type, payload = {}) => {
    try {
      window.ipc.postMessage(JSON.stringify({ type, ...payload }));
    } catch (err) {
      console.error('[station-bridge] postMessage failed', err);
    }
  };

  const find = (selector) => (selector ? document.querySelector(selector) : null);
  const text = (selector) => find(selector)?.textContent?.replace(/\s+/g, ' ').trim() ?? '';
  const click = (selector) => find(selector)?.click();
  const media = () => find(SITE.media);

  // The media session handlers the site registers ({ play: fn, ... }). This
  // script runs before the site's own (wry adds it at document creation), so
  // wrapping `setActionHandler` sees every registration.
  const sessionHandlers = {};
  if (SITE.session && navigator.mediaSession) {
    const session = navigator.mediaSession;
    // `bind` keeps `this` pointing at the session when the copy is called.
    const register = session.setActionHandler.bind(session);
    session.setActionHandler = (action, handler) => {
      register(action, handler); // throws for an action the browser lacks
      sessionHandlers[action] = handler;
    };
  }
  /** Run the site's handler for a media session `action`, if it has one. */
  const runSession = (action) => sessionHandlers[action]?.({ action });

  /**
   * Separate buttons: paused while the play button shows. A media session
   * site: what it last told the session. Else the media element.
   */
  const isPaused = () => {
    if (SITE.play && SITE.pause) return !find(SITE.pause);
    const state = SITE.session ? navigator.mediaSession?.playbackState : 'none';
    if (state === 'playing' || state === 'paused') return state === 'paused';
    return media()?.paused ?? true;
  };

  // ---------------------------------------------------------------------------
  // Commands Rust can invoke (names fixed by `command_js` in src/tabs.rs).
  // ---------------------------------------------------------------------------
  const play = () => {
    if (!isPaused()) return;
    if (SITE.session) runSession('play');
    else if (SITE.play) click(SITE.play);
    else if (SITE.toggle) click(SITE.toggle);
    // play() returns a promise that rejects when autoplay is refused;
    // there is nothing to do about it here.
    else media()?.play()?.catch(() => {});
  };
  const pause = () => {
    if (isPaused()) return;
    if (SITE.session) runSession('pause');
    else if (SITE.pause) click(SITE.pause);
    else if (SITE.toggle) click(SITE.toggle);
    else media()?.pause();
  };

  const commands = {
    play,
    pause,
    togglePlay: () => (isPaused() ? play() : pause()),
    next: () => (SITE.session ? runSession('nexttrack') : click(SITE.next)),
    previous: () => (SITE.session ? runSession('previoustrack') : click(SITE.previous)),
    // Radio and these players' tracks are not seekable from outside.
    seekBy: () => {},
    seekTo: () => {},
    setVolume: (volume) => {
      const el = media();
      if (!el) return;
      el.volume = Math.min(1, Math.max(0, volume / 100));
      if (volume > 0) el.muted = false;
    },
    toggleMute: () => {
      const el = media();
      if (el) el.muted = !el.muted;
    },
  };

  window.__stationBridge = {
    run(name, ...args) {
      const fn = commands[name];
      if (!fn) return console.warn('[station-bridge] unknown command', name);
      try {
        fn(...args);
      } catch (err) {
        console.error('[station-bridge] command failed', name, err);
      }
    },
  };

  // ---------------------------------------------------------------------------
  // What is playing. Checked once a second; a message is only sent when
  // something changed.
  // ---------------------------------------------------------------------------
  // The song the stream server reports, if it names one ({ title, artist }).
  let streamSong = null;
  const CENTOVA_EVERY_MS = 30000;
  const fetchStreamSong = async () => {
    try {
      const reply = await fetch(SITE.centova, { cache: 'no-store' });
      const track = (await reply.json())?.data?.[0]?.track;
      streamSong = track?.title ? { title: track.title, artist: track.artist || '' } : null;
    } catch (err) {
      streamSong = null; // the fixed title is shown instead
    }
  };
  if (SITE.centova) {
    fetchStreamSong();
    setInterval(fetchStreamSong, CENTOVA_EVERY_MS);
  }

  /** What the page told the browser's media session (the OS media flyout). */
  const sessionMeta = () => navigator.mediaSession?.metadata ?? null;

  /** The media session's largest picture (the last one listed), if any. */
  const sessionArtwork = () => {
    const art = sessionMeta()?.artwork;
    return art?.length ? art[art.length - 1].src || null : null;
  };

  /**
   * `[title, channel, isTrack]`: from the player bar, the media session, or
   * the stream / fixed title. `isTrack` is true only when a song and its
   * artist are named, so a station's name is never taken for a song.
   * Between songs iHeartRadio puts the station's name in the title (and its
   * description where the artist goes), so on a site with a station link a
   * title equal to the station's name, there or in the media session's
   * album, is not a song either.
   */
  const describe = () => {
    if (SITE.session) {
      const meta = sessionMeta();
      if (!meta?.title) return ['', '', false];
      return [meta.title, meta.artist || meta.album || '', !!meta.artist];
    }
    if (SITE.title) {
      const title = text(SITE.title);
      if (title) {
        const artist = text(SITE.artist);
        const station = text(SITE.station);
        const isStationName =
          !!SITE.station && (title === station || title === sessionMeta()?.album);
        return [title, artist || station, !!artist && !isStationName];
      }
      // The player bar's markers are missing (iHeartRadio shows a plain title
      // when it has no page to link to): use the media session instead. It
      // can name the station as well as a song, so it is not a track.
      const meta = sessionMeta();
      return meta?.title ? [meta.title, meta.artist || meta.album || '', false] : ['', '', false];
    }
    // A fixed-title station counts as playing media once its player exists.
    if (!SITE.fixedTitle || !media()) return ['', '', false];
    if (streamSong) return [streamSong.title, streamSong.artist, !!streamSong.artist];
    return [SITE.fixedTitle, '', false];
  };

  const currentMedia = () => {
    const [title, channel, isTrack] = describe();
    if (!title) return null;
    // The station's address when the site shows one, so resuming reopens
    // the station rather than a page about one song.
    const link = find(SITE.resume)?.href;
    return {
      id: `${channel}\n${title}`,
      title,
      channel,
      url: link || location.href,
      durationSeconds: null,
      artwork: sessionArtwork(),
      isTrack,
      isLive:
        SITE.live === true || (!!SITE.live && new RegExp(SITE.live).test(location.pathname)),
    };
  };

  let lastMediaKey = null;
  let lastPaused = null;
  const check = () => {
    const media = currentMedia();
    // The picture often arrives after the title, so it is part of the key.
    const key = media ? `${media.id}\n${media.artwork}` : '';
    if (key !== lastMediaKey) {
      lastMediaKey = key;
      send('media-changed', { media });
    }
    if (media) {
      const paused = isPaused();
      if (paused !== lastPaused) {
        lastPaused = paused;
        send('play-state', { paused });
      }
    }
  };

  // `play` / `pause` do not bubble; listen in the capture phase.
  document.addEventListener('play', check, true);
  document.addEventListener('pause', check, true);

  setInterval(check, 1000);
  send('ready');
})();
