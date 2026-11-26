// Tests for src/synced_lyrics.js (lyrics display).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { load, spy } from './harness.mjs';

const PAGE = `
  <div id="tabsContent">
    <div class="tab-header">Up next</div>
    <div class="tab-header" disabled>Lyrics</div>
  </div>
  <div id="tab-renderer" page-type="MUSIC_PAGE_TYPE_TRACK_LYRICS"><div class="ytm-own-lyrics"></div></div>
  <div id="movie_player"></div>`;

const LINES = [
  { timeMs: 0, durationMs: 1500, text: '' },
  { timeMs: 1500, durationMs: 2500, text: 'First' },
  { timeMs: 4000, durationMs: 20000, text: 'Second' },
  { timeMs: 24000, durationMs: null, text: 'Last' },
];

const done = (lyrics) => ({ videoId: 'v', state: 'done', lyrics, error: null });
const synced = (lines = LINES) =>
  done({ source: 'LRCLib', title: 'Song', artists: ['A', 'B'], lines, plain: null });

/** Load the script with a fake player whose position the test controls. */
function setup(config) {
  let player;
  const page = load(['synced_lyrics.js'], {
    html: PAGE,
    globals: config ? { __ytmLyricsConfig: config } : {},
    before: (win) => {
      const el = win.document.querySelector('#movie_player');
      player = { timeSec: 0, seeks: spy(el, 'seekTo') };
      el.getCurrentTime = () => player.timeSec;
    },
  });
  const rows = () => [...page.doc.querySelectorAll('#synced-lyrics-container .synced-line')];
  const texts = () => rows().map((r) => r.querySelector('.text-lyrics').textContent);
  const classesAt = (sec) => {
    player.timeSec = sec;
    page.clock.advance(100);
    return rows().map((r) => ['previous', 'current', 'upcoming'].find((c) => r.classList.contains(c)));
  };
  return { ...page, player, rows, texts, classesAt };
}

test('renders synced lines with a source header', () => {
  const { win, doc, texts } = setup();
  win.__ytmLyrics.set(synced());
  assert.deepEqual(texts(), ['♪', 'First', 'Second', 'Last']);
  assert.equal(
    doc.querySelector('#synced-lyrics-container .warning-lyrics').textContent,
    'Lyrics from LRCLib: Song — A, B',
  );
  assert.ok(doc.body.classList.contains('ytm-has-synced-lyrics'));
  assert.equal(doc.querySelector('#tabsContent > .tab-header:nth-of-type(2)').hasAttribute('disabled'), false);
});

test('loading, errors and "nothing found" keep YouTube Music lyrics visible', () => {
  const { win, doc, rows } = setup();
  win.__ytmLyrics.set(synced());
  for (const payload of [
    { videoId: 'v', state: 'loading', lyrics: null, error: null },
    { videoId: 'v', state: 'error', lyrics: null, error: 'LRCLib request failed' },
    done(null),
  ]) {
    win.__ytmLyrics.set(payload);
    assert.equal(doc.body.classList.contains('ytm-has-synced-lyrics'), false, payload.state);
    assert.equal(rows().length, 0, payload.state);
  }
});

test('plain lyrics are shown unsynced', () => {
  const { win, doc } = setup();
  win.__ytmLyrics.set(done({ source: 'LRCLib', title: 'Song', artists: ['A'], lines: null, plain: 'one\ntwo' }));
  assert.equal(doc.querySelector('.synced-lyrics-plain').textContent, 'one\ntwo');
  assert.match(doc.querySelector('.warning-lyrics').textContent, /\(not synced\)$/);
});

test('the current line follows the play position', () => {
  const { win, classesAt } = setup();
  win.__ytmLyrics.set(synced());
  assert.deepEqual(classesAt(0), ['current', 'upcoming', 'upcoming', 'upcoming']);
  assert.deepEqual(classesAt(2), ['previous', 'current', 'upcoming', 'upcoming']);
  assert.deepEqual(classesAt(30), ['previous', 'previous', 'previous', 'current']);
  assert.deepEqual(classesAt(4.5), ['previous', 'previous', 'current', 'upcoming']);
});

test('glow duration follows the line, capped at 8 s', () => {
  const { win, rows, classesAt } = setup();
  win.__ytmLyrics.set(synced());
  classesAt(2);
  assert.equal(rows()[1].style.getPropertyValue('--lyrics-duration'), '2500ms');
  classesAt(5);
  assert.equal(rows()[2].style.getPropertyValue('--lyrics-duration'), '8000ms');
});

test('auto-scroll backs off for 3 s after the user scrolls', () => {
  const { win, doc, scrolled, classesAt, clock, player } = setup();
  win.__ytmLyrics.set(synced());
  // Let the clock move past the start with the playhead before line 0,
  // so the first line change happens below.
  player.timeSec = -1;
  clock.advance(5000);
  classesAt(0);
  assert.equal(scrolled.length, 1);
  assert.deepEqual({ ...scrolled[0].opts }, { block: 'center', behavior: 'smooth' });

  doc.querySelector('#tab-renderer').dispatchEvent(new win.Event('wheel'));
  classesAt(2);
  assert.equal(scrolled.length, 1);
  clock.advance(3000);
  classesAt(5);
  assert.equal(scrolled.length, 2);
});

test('clicking a line seeks just past its start', () => {
  const { win, rows, player } = setup();
  win.__ytmLyrics.set(synced());
  rows()[2].querySelector('.text-lyrics').click();
  assert.deepEqual(player.seeks, [[4.01, true]]);
});

test('time codes are shown when enabled', () => {
  const { win, doc } = setup({ showTimeCodes: true });
  win.__ytmLyrics.set(synced([{ timeMs: 83450, durationMs: null, text: 'x' }]));
  assert.equal(doc.querySelector('.synced-lyrics-time').textContent, '[01:23.45] ');
});

test('list placeholders animate on the current empty line', () => {
  const { win, rows, classesAt } = setup({ defaultTextString: ['.', '..', '...'] });
  win.__ytmLyrics.set(synced());
  const intro = () => rows()[0].querySelector('.text-lyrics').textContent;
  assert.equal(intro(), '.');
  classesAt(0.6); // frame 1
  assert.equal(intro(), '..');
  classesAt(1.1); // frame 2
  assert.equal(intro(), '...');
});

test('a container dropped by YouTube Music is rebuilt', () => {
  const { win, doc, rows, clock } = setup();
  win.__ytmLyrics.set(synced());
  doc.querySelector('#synced-lyrics-container').remove();
  clock.advance(100);
  assert.equal(rows().length, 4);
});

test('lyrics arriving before the tab panel exists are shown once it does', () => {
  const { win, doc, rows, clock } = setup();
  doc.querySelector('#tab-renderer').remove();
  win.__ytmLyrics.set(synced());
  assert.equal(rows().length, 0);
  const panel = doc.createElement('div');
  panel.id = 'tab-renderer';
  doc.body.append(panel);
  clock.advance(100);
  assert.equal(rows().length, 4);
});

test('line effect presets set CSS variables, unknown falls back to fancy', () => {
  const scale = setup({ lineEffect: 'scale' });
  assert.equal(scale.doc.documentElement.style.getPropertyValue('--lyrics-active-scale'), '1.2');
  const unknown = setup({ lineEffect: 'nope' });
  assert.equal(unknown.doc.documentElement.style.getPropertyValue('--lyrics-padding'), '2rem');
  assert.ok(unknown.doc.getElementById('ytm-synced-lyrics-style'));
});
