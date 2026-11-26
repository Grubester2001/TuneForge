// =============================================================================
// synced_lyrics.js — show time-synced lyrics in YouTube Music's "Lyrics" tab.
//
// ORIGIN
//   The display half of the "synced-lyrics" plugin (renderer bundle: the
//   `sNs` selectors, `cNs` mount logic, the line-effect `switch` and the
//   Solid components around `#synced-lyrics-container`). The *search* half
//   is in Rust: src/lyrics.rs. main.rs pushes results here by calling
//   `window.__ytmLyrics.set(payload)`, with payload =
//
//     { videoId, state: "loading" | "done" | "error", lyrics: Lyrics | null, error: string | null }
//     Lyrics = { source, title, artists, lines: [{timeMs, durationMs, text}] | null, plain: string | null }
//
// WHAT IT DOES
//   * Adds `#synced-lyrics-container` to the Lyrics tab, and hides YouTube
//     Music's own lyrics while it has something to show.
//   * Every 100 ms reads the play position (`player.getCurrentTime()`, as
//     the original does) and highlights the current line, dimming the others.
//   * Scrolls the current line to the middle, unless you scrolled the
//     lyrics yourself in the last 3 seconds.
//   * Clicking a line seeks the song to it.
//   * Re-enables the Lyrics tab, which YouTube Music greys out for songs it
//     has no lyrics for (the original does the same).
//
// DIFFERENCES FROM THE ORIGINAL
//   * If no lyrics are found, YouTube Music's own lyrics stay visible
//     (the original replaced them with its own "YTMusic" provider).
//   * A plain list instead of a virtualised list, and no provider picker
//     (there is only one provider).
//   * No romanization or Chinese conversion.
//
// Settings come from Rust as `window.__ytmLyricsConfig`.
// =============================================================================
(() => {
  'use strict';

  if (window.top !== window || location.hostname !== 'music.youtube.com') return;
  if (window.__ytmLyrics) return;

  const config = Object.assign(
    { showTimeCodes: false, defaultTextString: '♪', lineEffect: 'fancy' },
    window.__ytmLyricsConfig,
  );
  const $ = (sel) => document.querySelector(sel);

  // Selectors from the original (`sNs`).
  const TAB_HEADER = '#tabsContent > .tab-header:nth-of-type(2)'; // the "Lyrics" tab button
  const TAB_RENDERER = '#tab-renderer'; // the panel under the tabs

  // ---------------------------------------------------------------------------
  // Styles: the original stylesheet, with one change. The rule hiding YouTube
  // Music's own lyrics now also requires `body.ytm-has-synced-lyrics`, so it
  // only applies while we actually have lyrics to show.
  // ---------------------------------------------------------------------------
  const ON = 'body.ytm-has-synced-lyrics #tab-renderer[page-type=MUSIC_PAGE_TYPE_TRACK_LYRICS]';
  const CSS =
    `${ON}>*{display:none!important}` +
    `${ON}>#synced-lyrics-container{height:100%;display:block!important}` +
    `${ON}{scrollbar-width:none}` +
    '#synced-lyrics-container{display:none}' +
    '@property --lyrics-duration{syntax:"<time>";inherits:false;initial-value:2s}' +
    ':root{--global-margin:.7rem;--lyrics-padding:0;--lyrics-font-family:Satoshi,Avenir,-apple-system,BlinkMacSystemFont,Segoe UI,Roboto,Oxygen,Ubuntu,Cantarell,Open Sans,Helvetica Neue,sans-serif;--lyrics-font-size:clamp(1.4rem,1.1vmax,3rem);--lyrics-line-height:var(--ytmusic-body-line-height);--lyrics-width:100%;--lyrics-inactive-font-weight:400;--lyrics-inactive-opacity:.33;--lyrics-inactive-scale:1;--lyrics-inactive-offset:0;--lyrics-active-font-weight:700;--lyrics-active-opacity:1;--lyrics-active-scale:1;--lyrics-active-offset:0;--lyrics-duration:2s;--lyrics-animations:lyrics-glow var(--lyrics-glow-duration) forwards,lyrics-wobble var(--lyrics-wobble-duration) forwards;--lyrics-scale-duration:.166s;--lyrics-opacity-transition:.33s;--lyrics-glow-duration:var(--lyrics-duration);--lyrics-wobble-duration:calc(var(--lyrics-duration) / 2);--glow-color:#ffffff80}' +
    '.synced-line{width:var(--lyrics-width,100%)}' +
    '.synced-line .text-lyrics{cursor:pointer;padding-left:1.5rem}' +
    '.warning-lyrics{font-style:italic;color:var(--ytmusic-text-secondary)!important;padding:1rem 1.5rem;font-size:1.4rem}' +
    '.text-lyrics{padding-top:var(--lyrics-padding);padding-bottom:var(--lyrics-padding);scale:var(--lyrics-inactive-scale);translate:var(--lyrics-inactive-offset);transition:scale var(--lyrics-scale-duration),translate .3s ease-in-out;text-align:left;margin:var(--global-margin) 0;transform-origin:0;display:block;font-family:var(--lyrics-font-family)!important;font-size:var(--lyrics-font-size)!important;font-weight:var(--lyrics-inactive-font-weight)!important;line-height:var(--lyrics-line-height)!important;color:var(--ytmusic-text-primary,#fff)}' +
    '.text-lyrics>span>span{white-space:pre-wrap;opacity:var(--lyrics-inactive-opacity);transition:opacity var(--lyrics-opacity-transition);display:inline-block}' +
    '.current .text-lyrics{scale:var(--lyrics-active-scale);translate:var(--lyrics-active-offset);font-weight:var(--lyrics-active-font-weight)!important}' +
    '.current .text-lyrics>span>span{opacity:var(--lyrics-active-opacity);animation:var(--lyrics-animations)}' +
    '.synced-lyrics-plain{white-space:pre-wrap;padding:0 1.5rem;font-size:clamp(1.4rem,1.1vmax,3rem);line-height:1.5;color:var(--ytmusic-text-primary,#fff)}' +
    '.synced-lyrics-time{opacity:.6;font-variant-numeric:tabular-nums}' +
    '@keyframes lyrics-wobble{0%{transform:translateY(0)}33.33%{transform:translateY(1.75px)}66.66%{transform:translateY(-1.75px)}to{transform:translateY(0)}}' +
    '@keyframes lyrics-glow{0%{text-shadow:0 0 1.5rem var(--glow-color)}to{text-shadow:0 0 0 var(--glow-color)}}';

  // The four `lineEffect` presets, copied from the original's `switch`.
  // Each one is just a set of CSS variables on <html>.
  const NONE_ANIM = 'none';
  const EFFECTS = {
    fancy: {
      '--lyrics-font-size': '3rem', '--lyrics-line-height': '1.333', '--lyrics-width': '100%',
      '--lyrics-padding': '2rem',
      '--lyrics-animations': 'lyrics-glow var(--lyrics-glow-duration) forwards, lyrics-wobble var(--lyrics-wobble-duration) forwards',
      '--lyrics-inactive-font-weight': '700', '--lyrics-inactive-opacity': '0.33', '--lyrics-inactive-scale': '0.95',
      '--lyrics-inactive-offset': '0', '--lyrics-active-font-weight': '700', '--lyrics-active-opacity': '1',
      '--lyrics-active-scale': '1', '--lyrics-active-offset': '0',
    },
    scale: {
      '--lyrics-font-size': 'clamp(1.4rem, 1.1vmax, 3rem)', '--lyrics-line-height': 'var(--ytmusic-body-line-height)',
      '--lyrics-width': '83%', '--lyrics-padding': '0', '--lyrics-animations': NONE_ANIM,
      '--lyrics-inactive-font-weight': '400', '--lyrics-inactive-opacity': '0.33', '--lyrics-inactive-scale': '1',
      '--lyrics-inactive-offset': '0', '--lyrics-active-font-weight': '700', '--lyrics-active-opacity': '1',
      '--lyrics-active-scale': '1.2', '--lyrics-active-offset': '0',
    },
    offset: {
      '--lyrics-font-size': 'clamp(1.4rem, 1.1vmax, 3rem)', '--lyrics-line-height': 'var(--ytmusic-body-line-height)',
      '--lyrics-width': '100%', '--lyrics-padding': '0', '--lyrics-animations': NONE_ANIM,
      '--lyrics-inactive-font-weight': '400', '--lyrics-inactive-opacity': '0.33', '--lyrics-inactive-scale': '1',
      '--lyrics-inactive-offset': '0', '--lyrics-active-font-weight': '700', '--lyrics-active-opacity': '1',
      '--lyrics-active-scale': '1', '--lyrics-active-offset': '5%',
    },
    focus: {
      '--lyrics-font-size': 'clamp(1.4rem, 1.1vmax, 3rem)', '--lyrics-line-height': 'var(--ytmusic-body-line-height)',
      '--lyrics-width': '100%', '--lyrics-padding': '0', '--lyrics-animations': NONE_ANIM,
      '--lyrics-inactive-font-weight': '400', '--lyrics-inactive-opacity': '0.33', '--lyrics-inactive-scale': '1',
      '--lyrics-inactive-offset': '0', '--lyrics-active-font-weight': '700', '--lyrics-active-opacity': '1',
      '--lyrics-active-scale': '1', '--lyrics-active-offset': '0',
    },
  };

  // ---------------------------------------------------------------------------
  // State
  // ---------------------------------------------------------------------------
  let current = null; // the latest payload from Rust
  let lineEls = []; // one element per synced line, same order as current.lyrics.lines
  let activeIndex = -1;
  let lastUserScroll = 0; // when the user last scrolled the lyrics (ms)
  let placeholderFrame = 0; // animation frame for list-style placeholders

  /** "01:23.45" from milliseconds, for `showTimeCodes`. */
  const formatTime = (ms) => {
    const t = Math.max(0, ms);
    const m = Math.floor(t / 60000);
    const s = Math.floor((t % 60000) / 1000);
    const cs = Math.floor((t % 1000) / 10);
    return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}.${String(cs).padStart(2, '0')}`;
  };

  /** Text for an empty (instrumental) line. A list placeholder like
   * [".", "..", "..."] is animated by cycling through it. */
  const placeholder = (animated) => {
    const p = config.defaultTextString;
    if (Array.isArray(p)) return p.length ? String(p[animated ? placeholderFrame % p.length : 0]) : '';
    return String(p ?? '♪');
  };

  /** Find or create our container inside the tab panel. */
  const getContainer = () => {
    const panel = $(TAB_RENDERER);
    if (!panel) return null;
    let box = panel.querySelector(':scope > #synced-lyrics-container');
    if (!box) {
      box = document.createElement('div');
      box.id = 'synced-lyrics-container';
      // Remember when the user scrolls, so auto-scroll backs off for a while.
      for (const ev of ['wheel', 'touchmove']) {
        panel.addEventListener(ev, () => (lastUserScroll = Date.now()), { passive: true });
      }
      panel.appendChild(box);
    }
    return box;
  };

  /** Let the user open the Lyrics tab even if YouTube Music disabled it. */
  const enableLyricsTab = () => $(TAB_HEADER)?.removeAttribute('disabled');

  const message = (text) => {
    const el = document.createElement('div');
    el.className = 'warning-lyrics';
    el.textContent = text;
    return el;
  };

  // ---------------------------------------------------------------------------
  // Rendering: rebuild the container from `current`.
  // ---------------------------------------------------------------------------
  const render = () => {
    const box = getContainer();
    if (!box) return false; // tab panel not built yet; tick() retries
    box.replaceChildren();
    lineEls = [];
    activeIndex = -1;

    const lyrics = current?.state === 'done' ? current.lyrics : null;
    // Only hide YouTube Music's own lyrics when we have something to show.
    document.body.classList.toggle('ytm-has-synced-lyrics', !!lyrics);
    if (!lyrics) return true;
    enableLyricsTab();

    // Small header: where the lyrics came from and what they matched.
    box.appendChild(
      message(`Lyrics from ${lyrics.source}: ${lyrics.title} — ${lyrics.artists.join(', ')}` +
        (lyrics.lines ? '' : ' (not synced)')),
    );

    if (!lyrics.lines) {
      const plain = document.createElement('div');
      plain.className = 'synced-lyrics-plain';
      plain.textContent = lyrics.plain ?? '';
      box.appendChild(plain);
      return true;
    }

    // One row per line: div.synced-line > span.text-lyrics > span > span,
    // the same structure the original CSS targets.
    lyrics.lines.forEach((line) => {
      const row = document.createElement('div');
      row.className = 'synced-line';
      const text = document.createElement('span');
      text.className = 'text-lyrics';
      const outer = document.createElement('span');
      const inner = document.createElement('span');
      inner.textContent = line.text || placeholder(false);
      if (config.showTimeCodes) {
        const t = document.createElement('span');
        t.className = 'synced-lyrics-time';
        t.textContent = `[${formatTime(line.timeMs)}] `;
        outer.appendChild(t);
      }
      outer.appendChild(inner);
      text.appendChild(outer);
      row.appendChild(text);
      // Click a line to jump there. +10 ms so rounding lands *on* the line.
      text.addEventListener('click', () => $('#movie_player')?.seekTo((line.timeMs + 10) / 1000, true));
      box.appendChild(row);
      lineEls.push({ row, inner, line });
    });
    return true;
  };

  // ---------------------------------------------------------------------------
  // Sync: called every 100 ms (the original's interval).
  // ---------------------------------------------------------------------------
  let rendered = false;
  const tick = () => {
    // YouTube Music sometimes rebuilds the tab panel, dropping our container;
    // if so, build it again.
    if (rendered && current && !document.getElementById('synced-lyrics-container')) rendered = false;
    if (!rendered && current) rendered = render();
    // It may also grey the Lyrics tab out again after a track change.
    if (current?.state === 'done' && current.lyrics) enableLyricsTab();
    if (!lineEls.length) return;

    const player = $('#movie_player');
    if (!player?.getCurrentTime) return;
    const nowMs = player.getCurrentTime() * 1000;

    // The current line is the last one that has started.
    let idx = -1;
    for (let i = 0; i < lineEls.length; i++) {
      if (lineEls[i].line.timeMs <= nowMs) idx = i;
      else break;
    }

    if (idx !== activeIndex) {
      lineEls.forEach(({ row }, i) => {
        row.classList.toggle('current', i === idx);
        row.classList.toggle('previous', i < idx);
        row.classList.toggle('upcoming', i > idx);
      });
      const cur = lineEls[idx];
      if (cur) {
        // The glow lasts as long as the line (capped), via --lyrics-duration.
        const dur = Math.min(cur.line.durationMs ?? 2000, 8000);
        cur.row.style.setProperty('--lyrics-duration', `${dur}ms`);
        if (Date.now() - lastUserScroll > 3000) {
          cur.row.scrollIntoView({ block: 'center', behavior: 'smooth' });
        }
      }
      activeIndex = idx;
    }

    // Animate a list placeholder ("." -> ".." -> "...") on the current empty line.
    const cur = lineEls[activeIndex];
    if (cur && !cur.line.text && Array.isArray(config.defaultTextString)) {
      placeholderFrame = Math.floor(nowMs / 500);
      cur.inner.textContent = placeholder(true);
    }
  };

  // ---------------------------------------------------------------------------
  // API for Rust
  // ---------------------------------------------------------------------------
  window.__ytmLyrics = {
    set(payload) {
      current = payload;
      rendered = render();
    },
  };

  const boot = () => {
    const style = document.createElement('style');
    style.id = 'ytm-synced-lyrics-style';
    style.textContent = CSS;
    document.head.appendChild(style);
    const vars = EFFECTS[config.lineEffect] ?? EFFECTS.fancy;
    for (const [k, v] of Object.entries(vars)) document.documentElement.style.setProperty(k, v);
    setInterval(tick, 100);
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot, { once: true });
  } else {
    boot();
  }
})();
