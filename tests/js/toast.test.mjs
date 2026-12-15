// Tests for src/toast.js (TuneForge's notices in the page).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { load } from './harness.mjs';

const notice = (doc) => doc.getElementById('tuneforge-toast');

test('shows text and hides it after a while', () => {
  const { win, doc, clock } = load(['toast.js']);
  win.__tuneforgeToast('Downloaded Song.m4a', false);
  assert.equal(notice(doc).textContent, 'Downloaded Song.m4a');
  assert.equal(notice(doc).style.display, 'block');
  assert.equal(notice(doc).getAttribute('role'), 'status');

  clock.advance(5999);
  assert.equal(notice(doc).style.display, 'block');
  clock.advance(1);
  assert.equal(notice(doc).style.display, 'none');
});

test('sticky notices stay until the next one, which replaces them', () => {
  const { win, doc, clock } = load(['toast.js']);
  win.__tuneforgeToast('Downloading: 10%', true);
  clock.advance(60_000);
  assert.equal(notice(doc).style.display, 'block');

  win.__tuneforgeToast('Downloading: 50%', true);
  win.__tuneforgeToast('Done', false);
  assert.equal(doc.querySelectorAll('#tuneforge-toast').length, 1);
  assert.equal(notice(doc).textContent, 'Done');
  clock.advance(6000);
  assert.equal(notice(doc).style.display, 'none');
});

test('text is shown as text, and a removed notice is made again', () => {
  const { win, doc } = load(['toast.js']);
  win.__tuneforgeToast('<b>not bold</b>', false);
  assert.equal(notice(doc).querySelector('b'), null);
  assert.equal(notice(doc).textContent, '<b>not bold</b>');

  notice(doc).remove();
  win.__tuneforgeToast('again', false);
  assert.equal(notice(doc).textContent, 'again');
});
