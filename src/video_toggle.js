// =============================================================================
// video_toggle.js — choose between the music video and the album art.
//
// ORIGIN
//   The "video-toggle" plugin. Its renderer code is the `Due` plugin object in
//   dist/renderer/youtube-music.iife.js (search for `video-switch-button`).
//   Settings come from Rust as `window.__ytmVideoToggleConfig`
//   (`plugins.video-toggle` in config.json).
//
// MODES
//   "custom"   (default) Adds a "Song | Video" switch on top of the player.
//              Songs that have a music video can show either the video or the
//              album art. The switch position is remembered (`hideVideo`).
//   "native"   Forces YouTube Music's own built-in Song/Video toggle on.
//   "disabled" Forces YouTube Music's own toggle off.
//   forceHide  Removes the video/art panel entirely, so the queue/lyrics
//              panel uses the full width. Overrides the mode.
//
// HOW YOUTUBE MUSIC SHOWS A VIDEO VS ALBUM ART
//   `ytmusic-player` contains two children: `#song-video` (the <video>) and
//   `#song-image` (the art). Its `playback-mode` attribute is
//   "OMV_PREFERRED" (Official Music Video) or "ATV_PREFERRED" (Art Track
//   Video, i.e. a still image). The switch flips that attribute and the two
//   elements' visibility, exactly like the original's `u()` function.
//
// DIFFERENCES FROM THE ORIGINAL
//   * Track changes come from bridge.js's `ytm-bridge:video-changed` event
//     (the original used `peard:src-changed` on the <video> element).
//   * Playing an audio-only track hides the video *without* overwriting your
//     saved choice. The original saved "hide video" whenever an audio-only
//     track played, so music videos stayed hidden afterwards too.
//   * Not ported: the original's one-shot observer that forced
//     `playback-mode` back to ATV_PREFERRED on startup, and nudging the
//     precise-volume overlay's position.
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmVideoToggle) return;
  window.__ytmVideoToggle = true;

  const config = Object.assign(
    { hideVideo: false, mode: 'custom', forceHide: false, align: 'left' },
    window.__ytmVideoToggleConfig,
  );
  const $ = (sel) => document.querySelector(sel);

  // ---------------------------------------------------------------------------
  // Stylesheets, copied from the original (`Cue` and `wue`). They only apply
  // when <body> has the matching class, see applyStyleClass().
  // ---------------------------------------------------------------------------
  const CSS =
    // custom mode: the switch, a pill with a sliding highlight
    '.video-toggle-custom-mode #main-panel.ytmusic-player-page{align-items:unset!important}' +
    '.video-toggle-custom-mode #main-panel{position:relative}' +
    '.video-toggle-custom-mode .video-switch-button{z-index:999;box-sizing:border-box;text-align:center;letter-spacing:1px;color:#fff;background:#21212166;border-radius:30px;width:20rem;margin-top:20px;margin-left:10px;padding:0 10rem 0 0;font-size:18px;position:absolute;overflow:hidden}' +
    '.video-toggle-custom-mode .video-switch-button:before{content:attr(data-video-button-text);z-index:3;pointer-events:none;justify-content:center;align-items:center;width:10rem;display:flex;position:absolute;top:0;bottom:0;right:0}' +
    '.video-toggle-custom-mode .video-switch-button-checkbox{cursor:pointer;opacity:0;z-index:2;width:100%;height:100%;position:absolute;top:0;bottom:0;left:0}' +
    '.video-toggle-custom-mode .video-switch-button-label-span{position:relative}' +
    '.video-toggle-custom-mode .video-switch-button-checkbox:checked+.video-switch-button-label:before{transition:transform .3s linear;transform:translate(10rem)}' +
    '.video-toggle-custom-mode .video-switch-button-checkbox+.video-switch-button-label{user-select:none;pointer-events:none;padding:15px 0;display:block;position:relative}' +
    '.video-toggle-custom-mode .video-switch-button-checkbox+.video-switch-button-label:before{content:"";background:#3c3c3c66;border-radius:30px;width:100%;height:100%;transition:transform .3s;position:absolute;top:0;left:0;transform:translate(0)}' +
    // custom mode hides YouTube Music's own toggle (#av-id), since ours replaces it
    '.video-toggle-custom-mode #av-id{display:none}' +
    // forceHide: no video/art panel at all
    '.video-toggle-force-hide #main-panel{display:none!important}' +
    '.video-toggle-force-hide .side-panel.ytmusic-player-page{width:100%!important;max-width:100%!important;margin:0!important}';

  /** Run `fn` once all `selectors` exist. YouTube Music builds its UI late,
   * so poll every 250 ms (for up to 2 minutes). */
  const whenReady = (selectors, fn) => {
    const started = Date.now();
    const timer = setInterval(() => {
      const els = selectors.map($);
      if (els.every(Boolean)) {
        clearInterval(timer);
        fn(...els);
      } else if (Date.now() - started > 120_000) {
        clearInterval(timer);
      }
    }, 250);
  };

  /** Port of `applyStyleClass`: pick which of the CSS blocks above is active. */
  const applyStyleClass = () => {
    const body = document.body;
    if (config.forceHide) {
      body.classList.add('video-toggle-force-hide');
      body.classList.remove('video-toggle-custom-mode');
    } else if (!config.mode || config.mode === 'custom') {
      body.classList.add('video-toggle-custom-mode');
      body.classList.remove('video-toggle-force-hide');
    }
  };

  // ---------------------------------------------------------------------------
  // "native" / "disabled": just switch YouTube Music's built-in toggle on/off
  // (port of the original `start()`).
  // ---------------------------------------------------------------------------
  const applyNativeMode = (enable) => {
    whenReady(['ytmusic-player-page', 'ytmusic-player'], (page, player) => {
      for (const el of [page, player]) {
        if (enable) el.setAttribute('has-av-switcher', '');
        else el.removeAttribute('has-av-switcher');
      }
      const toggle = $('ytmusic-av-toggle');
      if (enable) toggle?.removeAttribute('toggle-disabled');
      else toggle?.setAttribute('toggle-disabled', '');
    });
  };

  // ---------------------------------------------------------------------------
  // "custom": our own switch.
  // ---------------------------------------------------------------------------
  const startCustomMode = (ytPlayer, movie, video) => {
    // The switch. Same structure and class names as the original Solid
    // component (`Tue`), so the copied CSS applies. Checked = video shown:
    //
    //   <div class="video-switch-button" data-video-button-text="Video">
    //     <input class="video-switch-button-checkbox" type="checkbox" checked>
    //     <label class="video-switch-button-label"><span>Song</span></label>
    //   </div>
    //
    // Built with createElement, NOT innerHTML: YouTube Music enforces
    // "Trusted Types", which makes `el.innerHTML = "<...>"` throw. (The
    // original never hit this because Electron stripped YouTube's security
    // headers.)
    const el = (tag, props = {}, ...children) => {
      const node = Object.assign(document.createElement(tag), props);
      node.append(...children);
      return node;
    };
    const checkboxId = 'video-toggle-video-switch-button-checkbox';
    const checkbox = el('input', { className: 'video-switch-button-checkbox', id: checkboxId, type: 'checkbox', checked: true });
    const label = el(
      'label',
      { className: 'video-switch-button-label', htmlFor: checkboxId },
      el('span', { className: 'video-switch-button-label-span', textContent: 'Song' }),
    );
    const button = el('div', { className: 'video-switch-button' }, checkbox, label);
    button.dataset.videoButtonText = 'Video'; // shown by the CSS `content: attr(...)`

    const container = el('div', { id: 'ytmd-video-toggle-switch-button-container' }, button);
    container.style.display = 'flex';
    container.style.justifyContent = { right: 'flex-end', middle: 'center' }[config.align] ?? 'flex-start';

    // Clicks on the switch must not reach the player (that would pause it).
    container.addEventListener('click', (e) => e.stopPropagation());
    checkbox.addEventListener('change', () => setVideoVisible(checkbox.checked, true));
    $('#player').prepend(container);

    /** The video's largest thumbnail, used as "album art" for music videos. */
    const thumbnailUrl = () =>
      movie.getPlayerResponse?.()?.videoDetails?.thumbnail?.thumbnails?.at(-1)?.url?.split('?')[0];
    const songImage = () => $('#song-image #img.style-scope.yt-img-shadow');

    /** For music videos, YouTube Music leaves the art <img> as a blank 1x1
     * `data:` placeholder, so showing "Song" would show nothing. Put the
     * video's thumbnail there instead. Only for tracks with a video (the
     * switch is visible); real album art (audio tracks) is never touched. */
    const fixArt = () => {
      const img = songImage();
      const url = thumbnailUrl();
      if (img && url && container.style.display !== 'none' && (!img.src || img.src.startsWith('data:'))) {
        img.src = url;
      }
    };

    /**
     * Show the video or the art. Port of the original's `u(e)`.
     * `remember`: also save the choice (only when the user flips the switch).
     */
    const setVideoVisible = (show, remember) => {
      if (remember) {
        config.hideVideo = !show;
        // Ask Rust to store it in config.json (see BridgeMessage::VideoToggleHideVideo).
        window.ipc?.postMessage(JSON.stringify({ type: 'video-toggle-hide-video', hideVideo: !show }));
      }
      checkbox.checked = show;
      ytPlayer.style.margin = show ? '' : 'auto 0px';
      ytPlayer.setAttribute('playback-mode', show ? 'OMV_PREFERRED' : 'ATV_PREFERRED');
      const songVideo = $('#song-video.ytmusic-player');
      const songImageEl = $('#song-image');
      if (songVideo) songVideo.style.display = show ? 'block' : 'none';
      if (songImageEl) songImageEl.style.display = show ? 'none' : 'block';
      if (!show) fixArt();
      // Center the video vertically the first time it is shown.
      if (show && video && !video.style.top) {
        video.style.top = `${(ytPlayer.clientHeight - video.clientHeight) / 2}px`;
      }
    };

    /** A new track started. Port of the original's `d()`. */
    const onTrackChanged = (musicVideoType) => {
      if (musicVideoType === 'MUSIC_VIDEO_TYPE_ATV') {
        // Audio-only track: there is no video, so hide the switch.
        setVideoVisible(false, false);
        container.style.display = 'none';
        return;
      }
      // A track with a video: show the switch and apply the saved choice
      // (setVideoVisible also puts the thumbnail in as the "art").
      container.style.display = 'flex';
      setVideoVisible(!config.hideVideo, false);
    };

    // YouTube Music may reset the art to the blank placeholder later (e.g.
    // on track change); fix it again whenever that happens. The original's
    // `p()` did this only while YouTube's internal `videoMode_` flag was set,
    // which is not reliably set here, so this version checks the image itself.
    const img = songImage();
    if (img) new MutationObserver(fixArt).observe(img, { attributeFilter: ['src'] });

    if (video) video.style.height = 'auto';
    window.addEventListener('ytm-bridge:video-changed', (e) => onTrackChanged(e.detail?.musicVideoType));

    // Initial state, for the track that is already loaded.
    setVideoVisible(!config.hideVideo, false);
    onTrackChanged(movie.getPlayerResponse?.()?.videoDetails?.musicVideoType);
  };

  // ---------------------------------------------------------------------------
  // Boot
  // ---------------------------------------------------------------------------
  const boot = () => {
    const style = document.createElement('style');
    style.id = 'ytm-video-toggle-style';
    style.textContent = CSS;
    document.head.appendChild(style);
    applyStyleClass();

    if (config.forceHide) return;
    switch (config.mode) {
      case 'native':
        return applyNativeMode(true);
      case 'disabled':
        return applyNativeMode(false);
      default:
        whenReady(['ytmusic-player', '#movie_player', '#player'], (ytPlayer, movie) =>
          startCustomMode(ytPlayer, movie, $('video')),
        );
    }
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot, { once: true });
  } else {
    boot();
  }
})();
