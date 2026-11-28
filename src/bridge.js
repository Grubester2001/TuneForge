// =============================================================================
// bridge.js — injected into every page the web view loads.
//
// ORIGIN
//   This is a hand-port of the player wiring found in the original app's
//   renderer bundle (`dist/renderer/youtube-music.iife.js` inside app.asar).
//   In the Electron app the renderer talks to the main process with
//   `window.ipcRenderer.send(...)` / `.on(...)` over channels named
//   `peard:*`. Here there is no Electron, so we use wry's IPC instead:
//
//     JS  -> Rust : window.ipc.postMessage(JSON string)   (see src/bridge.rs)
//     Rust -> JS  : webview.evaluate_script("window.__ytmBridge.run(...)")
//                                                         (see src/player.rs)
//
// WHAT IT DOES
//   1. Waits for YouTube Music's `#movie_player` element to exist. That
//      element is YouTube's own player object and exposes methods such as
//      playVideo(), pauseVideo(), seekTo(), getPlayerResponse(), ...
//   2. Listens for track changes / play / pause / progress and reports them
//      to Rust.
//   3. Exposes `window.__ytmBridge.run(command, ...args)` so Rust can drive
//      the player (play, next, like, volume, ...).
//
// NOTE: wry runs this script with "AddScriptToExecuteOnDocumentCreated",
// which executes regardless of the page's Content-Security-Policy. The
// Electron app had to strip CSP response headers (see `vc()` in
// dist/main/index.js) to inject its scripts; we do not need to.
// =============================================================================
(() => {
  'use strict';

  // Only run in the top-level YouTube Music document — not in iframes
  // (ads, Google login pages, etc.).
  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmBridge) return; // already installed for this document

  /** Send a typed message to Rust. Shape must match `BridgeMessage` in src/bridge.rs. */
  const send = (type, payload = {}) => {
    try {
      window.ipc.postMessage(JSON.stringify({ type, ...payload }));
    } catch (err) {
      console.error('[ytm-bridge] postMessage failed', err);
    }
  };

  /** YouTube's player API object (`#movie_player`). Set once the DOM has it. */
  let player = null;

  const playerBar = () => document.querySelector('ytmusic-player-bar');
  /** The queue panel. Its `dispatch()` takes the web app's own Redux actions. */
  const queueEl = () => document.querySelector('#queue');

  /** A queue item's video renderer: plain, or inside the wrapper YouTube
   * uses for songs that have both an audio and a video version. */
  const videoRenderer = (item) =>
    item?.playlistPanelVideoRenderer ??
    item?.playlistPanelVideoWrapperRenderer?.primaryRenderer?.playlistPanelVideoRenderer;

  // ---------------------------------------------------------------------------
  // Commands Rust can invoke. Every entry mirrors one
  // `window.ipcRenderer.on('peard:<name>', ...)` handler in the original
  // renderer; the original channel name is noted next to each one.
  // ---------------------------------------------------------------------------
  const commands = {
    // peard:previous-video / peard:next-video — the original clicks the
    // on-screen buttons rather than calling the player API, so the queue
    // logic of the web app is respected.
    previous: () => document.querySelector('.previous-button.ytmusic-player-bar')?.click(),
    next: () => document.querySelector('.next-button.ytmusic-player-bar')?.click(),

    // peard:play / peard:pause
    play: () => player?.playVideo(),
    pause: () => player?.pauseVideo(),

    // peard:toggle-play — player state 2 == PAUSED in YouTube's player API.
    // (Faithful to the original: any other state results in pauseVideo().)
    togglePlay: () => (player?.getPlayerState() === 2 ? player?.playVideo() : player?.pauseVideo()),

    // peard:seek-to / peard:seek-by
    seekTo: (seconds) => player?.seekTo(seconds),
    seekBy: (seconds) => player?.seekBy(seconds),

    // peard:shuffle
    shuffle: () => playerBar()?.queue.shuffle(),

    // peard:update-like — status is 'LIKE' | 'DISLIKE' | 'INDIFFERENT'
    updateLike: (status = 'LIKE') =>
      document.querySelector('#like-button-renderer')?.updateLikeStatus(status),

    // peard:switch-repeat — clicks the repeat button `times` times
    // (NONE -> ALL -> ONE -> NONE ...).
    switchRepeat: (times = 1) => {
      for (let i = 0; i < times; i++) playerBar()?.onRepeatButtonClick();
    },

    // peard:update-volume — 0..100
    setVolume: (volume) => playerBar()?.updateVolume(volume),

    // peard:toggle-mute — same as clicking the speaker icon
    toggleMute: () => playerBar()?.onVolumeClick(),

    // peard:click-fullscreen-button — toggles YouTube Music's own
    // "fullscreen player" UI so it matches the native window state.
    setFullscreenUi: (wanted) => {
      const isFs = playerBar()?.hasAttribute('player-fullscreened') ?? false;
      if (wanted === isFs) return;
      document.querySelector(isFs ? '.exit-fullscreen-button' : '.fullscreen-button')?.click();
    },

    // precise-volume's `changeVolume`: one step, done by scroll_volume.js
    // (a no-op if that plugin is off).
    changeVolume: (up) => window.__ytmScrollVolume?.change(up),

    // ---- Queue: ports of the `peard:*-queue` handlers in renderer.ts ----

    // peard:add-to-queue — ask YouTube for the song's queue entry, then add
    // it at the end or right after the playing song.
    addToQueue: async (videoId, insertPosition = 'INSERT_AT_END') => {
      const queue = queueEl();
      const app = document.querySelector('ytmusic-app');
      const store = queue?.queue?.store?.store;
      if (!app || !store) return;
      const result = await app.networkManager.fetch('/music/get_queue', {
        queueContextParams: store.getState().queue.queueContextParams,
        queueInsertPosition: insertPosition,
        videoIds: [videoId],
      });
      if (!Array.isArray(result?.queueDatas)) return;
      const items = store.getState().queue.items;
      const afterCurrent = items.findIndex((it) => videoRenderer(it)?.selected) + 1;
      queue.dispatch({
        type: 'ADD_ITEMS',
        payload: {
          nextQueueItemId: store.getState().queue.nextQueueItemId,
          // `|| length`: nothing selected (0) also appends.
          index: insertPosition === 'INSERT_AFTER_CURRENT_VIDEO' ? afterCurrent || items.length : items.length,
          items: result.queueDatas.map((it) => it?.content ?? null).filter(Boolean),
          shuffleEnabled: false,
          shouldAssignIds: true,
        },
      });
    },

    // peard:move-in-queue / peard:remove-from-queue / peard:set-queue-index
    moveInQueue: (fromIndex, toIndex) =>
      queueEl()?.dispatch({ type: 'MOVE_ITEM', payload: { fromIndex, toIndex } }),
    removeFromQueue: (index) => queueEl()?.dispatch({ type: 'REMOVE_ITEM', payload: index }),
    setQueueIndex: (index) => queueEl()?.dispatch({ type: 'SET_INDEX', payload: index }),

    // peard:clear-queue — also closes the player page, as the original does.
    clearQueue: () => {
      const queue = queueEl();
      queue?.queue?.store?.store?.dispatch({ type: 'SET_PLAYER_PAGE_INFO', payload: { open: false } });
      queue?.dispatch({ type: 'CLEAR' });
    },
  };

  // ---------------------------------------------------------------------------
  // Requests: like commands, but Rust waits for the answer (the HTTP API's
  // GET /queue and POST /search). Replaces the original's request/response
  // IPC pairs (`peard:get-queue` -> `peard:get-queue-response`,
  // `peard:search` -> `peard:search-results`).
  // ---------------------------------------------------------------------------
  const requests = {
    getQueue: () => {
      const queue = queueEl()?.queue;
      return { items: queue?.getItems(), autoPlaying: queue?.autoPlaying, continuation: queue?.continuation };
    },
    search: async (query, params, continuation) => {
      const app = document.querySelector('ytmusic-app');
      const searchBox = document.querySelector('ytmusic-search-box');
      if (!app || !searchBox) return null;
      return app.networkManager.fetch('/search', {
        query,
        params: params ?? undefined,
        continuation: continuation ?? undefined,
        suggestStats: searchBox.getSearchboxStats(),
      });
    },
  };

  window.__ytmBridge = {
    run(name, ...args) {
      const fn = commands[name];
      if (!fn) return console.warn('[ytm-bridge] unknown command', name);
      try {
        // Async commands (addToQueue) report failures through the promise.
        Promise.resolve(fn(...args)).catch((err) => console.error('[ytm-bridge] command failed', name, err));
      } catch (err) {
        console.error('[ytm-bridge] command failed', name, err);
      }
    },

    /** Answer request `id`. Always replies, with `null` if it could not. */
    async request(id, name, ...args) {
      let data = null;
      try {
        const fn = requests[name];
        if (fn) data = (await fn(...args)) ?? null;
        else console.warn('[ytm-bridge] unknown request', name);
      } catch (err) {
        console.error('[ytm-bridge] request failed', name, err);
      }
      send('response', { id, data });
    },
  };

  // ---------------------------------------------------------------------------
  // Track-change detection.
  //
  // Port of the `videodatachange` logic in the original renderer:
  //   * 'dataloaded'  fires when a new video starts loading. Metadata (album
  //                   etc.) may not be ready yet, so the original waits up to
  //                   1500 ms (`Ede=1500`) for a 'dataupdated' event.
  //   * 'dataupdated' fires when the metadata is complete -> report now.
  // ---------------------------------------------------------------------------
  const DATA_UPDATE_TIMEOUT_MS = 1500;
  const waitingForUpdate = new Set(); // videoIds still waiting for 'dataupdated'
  const timers = new Map(); // videoId -> timeout handle

  const clearTimer = (videoId) => {
    const t = timers.get(videoId);
    if (t) {
      clearTimeout(t);
      timers.delete(videoId);
    }
  };

  /**
   * Collect the current track's data and send it to Rust.
   * Mirrors function `c(t)` in the original: it takes YouTube's own
   * `getPlayerResponse()` object, adds the album name (taken from the
   * "watch next" response) and resets elapsed/paused.
   */
  const reportVideoChanged = (videoData) => {
    const response = player.getPlayerResponse();
    if (!response?.videoDetails) return;

    const overlays = videoData?.ytmdWatchNextResponse
      ? videoData.ytmdWatchNextResponse.playerOverlays
      : Object.values(videoData ?? {}).find((v) => v && Object.hasOwn(v, 'playerOverlays'))
          ?.playerOverlays;

    response.videoDetails.album =
      overlays?.playerOverlayRenderer?.browserMediaSession?.browserMediaSessionRenderer?.album
        ?.runs?.at(0)?.text;
    response.videoDetails.elapsedSeconds = 0;
    response.videoDetails.isPaused = false;

    // The full player response is very large (streaming formats, ads, ...).
    // Rust only reads these three sub-objects, so send just those.
    send('video-src-changed', {
      playerResponse: {
        videoDetails: response.videoDetails,
        microformat: response.microformat,
        responseContext: { serviceTrackingParams: response.responseContext?.serviceTrackingParams },
      },
    });

    // Also announce the change inside the page, for other injected scripts
    // (video_toggle.js). Replaces the original's `peard:src-changed` event,
    // which the renderer fired on the <video> element.
    window.dispatchEvent(
      new CustomEvent('ytm-bridge:video-changed', {
        detail: {
          videoId: response.videoDetails.videoId,
          musicVideoType: response.videoDetails.musicVideoType,
        },
      }),
    );
  };

  // play/pause listener on the <video> element -> 'peard:play-or-paused'
  const onPlayPause = (event, kind) => {
    const video = event.target;
    if (video instanceof HTMLVideoElement && Math.round(video.currentTime) > 0) {
      send('play-or-paused', {
        isPaused: kind === 'pause',
        elapsedSeconds: Math.floor(video.currentTime),
      });
    }
  };
  const videoListeners = {
    playing: (e) => onPlayPause(e, 'playing'),
    pause: (e) => onPlayPause(e, 'pause'),
  };
  const attachVideoListeners = () => {
    const video = document.querySelector('video');
    if (!video || video.__ytmBridgeHooked) return;
    video.__ytmBridgeHooked = true;
    for (const [name, fn] of Object.entries(videoListeners)) video.addEventListener(name, fn);
  };

  const onVideoDataChange = (name, videoData) => {
    if (name === 'dataupdated' && waitingForUpdate.has(videoData.videoId)) {
      waitingForUpdate.delete(videoData.videoId);
      clearTimer(videoData.videoId);
      reportVideoChanged(videoData);
    } else if (name === 'dataloaded') {
      attachVideoListeners();
      clearTimer(videoData.videoId);
      waitingForUpdate.add(videoData.videoId);
      timers.set(
        videoData.videoId,
        setTimeout(() => {
          if (waitingForUpdate.has(videoData.videoId)) {
            waitingForUpdate.delete(videoData.videoId);
            timers.delete(videoData.videoId);
            reportVideoChanged(videoData);
          }
        }, DATA_UPDATE_TIMEOUT_MS),
      );
    }
  };

  // ---------------------------------------------------------------------------
  // Progress: the original observes the `value` attribute of #progress-bar
  // and sends 'peard:time-changed' each time it changes (about once a second).
  // ---------------------------------------------------------------------------
  const watchProgress = () => {
    const bar = document.querySelector('#progress-bar');
    if (!bar) return false;
    new MutationObserver(() => {
      const seconds = Number(bar.value);
      if (!Number.isNaN(seconds)) send('time-changed', { seconds });
    }).observe(bar, { attributeFilter: ['value'] });
    return true;
  };

  // ---------------------------------------------------------------------------
  // Misc player state (volume, shuffle, repeat, like, fullscreen UI).
  //
  // Like the original, changes are noticed as they happen: one
  // MutationObserver on the player bar's attributes (shuffle-on, repeat-mode,
  // player-fullscreened, and the like button's like-status inside it), plus
  // the <video>'s `volumechange`. A snapshot goes to Rust only when something
  // changed, so the Rust side (tray, HTTP API) can answer from a cache.
  // DIFFERENCE: the original answers GET requests with request/response IPC
  // round-trips instead of a cache. A slow safety check (every 30 s) catches
  // anything YouTube Music changes in a way these do not report.
  // ---------------------------------------------------------------------------
  const STATE_ATTRIBUTES = ['shuffle-on', 'repeat-mode', 'player-fullscreened', 'like-status'];
  const SAFETY_CHECK_MS = 30_000;
  let lastState = '';
  let stateQueued = false;
  const pollState = () => {
    if (!player) return;
    const bar = playerBar();
    const state = {
      volume: player.getVolume?.() ?? 0,
      isMuted: player.isMuted?.() ?? false,
      shuffle: bar?.hasAttribute('shuffle-on') ?? false,
      repeatMode: bar?.getState?.()?.queue?.repeatMode ?? null,
      likeStatus: document.querySelector('#like-button-renderer')?.getAttribute('like-status') ?? null,
      fullscreen: bar?.hasAttribute('player-fullscreened') ?? false,
    };
    const json = JSON.stringify(state);
    if (json !== lastState) {
      lastState = json;
      send('state', { state });
    }
  };
  /** Report the state once, after the current burst of changes. */
  const queueState = () => {
    if (stateQueued) return;
    stateQueued = true;
    queueMicrotask(() => {
      stateQueued = false;
      pollState();
    });
  };
  /** Watch the player bar (it may appear after the player). */
  const watchState = () => {
    const bar = playerBar();
    if (!bar) return false;
    new MutationObserver(queueState).observe(bar, {
      subtree: true,
      attributeFilter: STATE_ATTRIBUTES,
    });
    return true;
  };
  // `volumechange` does not bubble: listen in the capture phase.
  document.addEventListener('volumechange', queueState, true);

  // ---------------------------------------------------------------------------
  // Boot: wait for the DOM, then for #movie_player (it is created lazily by
  // the web app). Same MutationObserver approach as the original.
  // ---------------------------------------------------------------------------
  const onPlayerReady = (p) => {
    player = p;
    p.addEventListener('videodatachange', onVideoDataChange);
    attachVideoListeners();

    // If a track is already loaded (e.g. resumed), report it immediately —
    // mirrors the `!isNaN(s.duration)` branch of the original.
    const video = document.querySelector('video');
    if (video && !Number.isNaN(video.duration)) {
      reportVideoChanged({ ytmdWatchNextResponse: p.getWatchNextResponse?.() });
    }

    // #progress-bar may appear slightly after the player.
    if (!watchProgress()) {
      const retry = setInterval(() => watchProgress() && clearInterval(retry), 1000);
    }
    if (!watchState()) {
      const retry = setInterval(() => watchState() && clearInterval(retry), 1000);
    }
    setInterval(pollState, SAFETY_CHECK_MS);
    send('ready');
    pollState(); // the initial snapshot, right after `ready`
  };

  const boot = () => {
    const existing = document.querySelector('#movie_player');
    if (existing) return onPlayerReady(existing);
    const observer = new MutationObserver(() => {
      const p = document.querySelector('#movie_player');
      if (p) {
        observer.disconnect();
        onPlayerReady(p);
      }
    });
    observer.observe(document.documentElement, { childList: true, subtree: true });
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot, { once: true });
  } else {
    boot();
  }
})();
