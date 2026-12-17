// Tests for src/mini_player.js on src/mini_player.html (the mini player window).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { load, plain } from './harness.mjs';

/** The page's <body>, without its script tag (the harness runs the script). */
const BODY = readFileSync(new URL('../../src/mini_player.html', import.meta.url), 'utf8')
  .match(/<body>([\s\S]*)<\/body>/)[1]
  .replace(/<script>[\s\S]*<\/script>/, '');

function setup() {
  const page = load(['mini_player.js'], { html: BODY, url: 'about:blank' });
  const $ = (id) => page.doc.getElementById(id);
  const click = (id) => $(id).dispatchEvent(new page.win.MouseEvent('click', { bubbles: true }));
  return { ...page, $, click };
}

const SONG = {
  title: 'Sleigh Ride',
  artist: 'Andy Williams',
  cover: 'https://img.example/cover.jpg',
  paused: false,
  position: 30,
  duration: 120,
};

test('asks for the song once loaded, and starts empty', () => {
  const { messages, $ } = setup();
  assert.deepEqual(plain(messages), [{ command: 'ready' }]);
  assert.equal($('title').textContent, 'Nothing playing');
  assert.ok($('cover').hidden);
  assert.ok(!$('placeholder').hidden);
  assert.ok($('bar').hidden);
});

test('shows the song, its cover and pause while playing', () => {
  const { win, $ } = setup();
  win.__mini.update(SONG);
  assert.equal($('title').textContent, 'Sleigh Ride');
  assert.equal($('artist').textContent, 'Andy Williams');
  assert.equal($('cover').getAttribute('src'), SONG.cover);
  assert.ok(!$('cover').hidden && $('placeholder').hidden);
  assert.equal($('playPause').title, 'Pause');
  assert.equal($('fill').style.width, '25%');

  win.__mini.update({ ...SONG, paused: true });
  assert.equal($('playPause').title, 'Play');

  win.__mini.update(null);
  assert.equal($('title').textContent, 'Nothing playing');
  assert.ok($('cover').hidden);
});

test('the bar moves on while playing and stands still while paused', () => {
  const { win, clock, $ } = setup();
  win.__mini.update(SONG);
  clock.advance(6000);
  assert.equal($('fill').style.width, '30%'); // 36 s of 120

  win.__mini.update({ ...SONG, paused: true });
  clock.advance(6000);
  assert.equal($('fill').style.width, '25%');
});

test('a station (unknown length) has no bar', () => {
  const { win, $ } = setup();
  win.__mini.update({ ...SONG, position: 0, duration: 0 });
  assert.ok($('bar').hidden);
});

test('buttons and the cover send their commands', () => {
  const { messages, click } = setup();
  for (const id of ['previous', 'playPause', 'next', 'art']) click(id);
  assert.deepEqual(
    plain(messages).map((m) => m.command),
    ['ready', 'previous', 'playPause', 'next', 'show'],
  );
});

test('Ctrl+scroll and Ctrl+0 zoom the page', () => {
  const { win, doc } = setup();
  const wheel = (deltaY, ctrlKey = true) => {
    const event = new win.WheelEvent('wheel', { deltaY, ctrlKey, cancelable: true });
    win.dispatchEvent(event);
    return event.defaultPrevented;
  };
  assert.ok(wheel(-100));
  assert.equal(doc.body.style.zoom, '1.1');
  assert.ok(!wheel(-100, false), 'plain scrolling is left alone');
  for (let i = 0; i < 30; i += 1) wheel(100);
  assert.equal(doc.body.style.zoom, '0.5');
  win.dispatchEvent(new win.KeyboardEvent('keydown', { key: '0', ctrlKey: true }));
  assert.equal(doc.body.style.zoom, '1');
});
