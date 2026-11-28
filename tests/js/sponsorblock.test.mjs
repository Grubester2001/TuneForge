// Tests for src/sponsorblock.js (segment skipping).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { load } from './harness.mjs';

/** A page with a <video> whose position the test controls. */
function setup() {
  const page = load(['sponsorblock.js'], { html: '<video></video>' });
  const video = page.doc.querySelector('video');
  let time = 0;
  Object.defineProperty(video, 'currentTime', {
    get: () => time,
    set: (t) => {
      time = t;
    },
  });
  /** Move to `t` and fire `timeupdate` like a playing video does. */
  const playAt = (t) => {
    time = t;
    video.dispatchEvent(new page.win.Event('timeupdate'));
    return time;
  };
  const changeVideo = (videoId) =>
    page.win.dispatchEvent(new page.win.CustomEvent('ytm-bridge:video-changed', { detail: { videoId } }));
  return { ...page, video, playAt, changeVideo };
}

test('jumps to the end of a segment it enters', () => {
  const { win, playAt } = setup();
  win.__ytmSponsorBlock.set('v', [
    [0, 10],
    [30, 45.5],
  ]);
  assert.equal(playAt(0), 10);
  assert.equal(playAt(12), 12);
  assert.equal(playAt(30), 45.5);
  assert.equal(playAt(44.9), 45.5);
  assert.equal(playAt(45.5), 45.5); // the end itself is outside
});

test('nothing happens without segments', () => {
  const { win, playAt } = setup();
  assert.equal(playAt(5), 5);
  win.__ytmSponsorBlock.set('v', null);
  assert.equal(playAt(5), 5);
});

test('segments are dropped when the video empties or another video starts', () => {
  const { win, video, playAt, changeVideo } = setup();
  win.__ytmSponsorBlock.set('a', [[0, 10]]);
  changeVideo('a'); // same video: kept
  assert.equal(playAt(1), 10);

  changeVideo('b');
  assert.equal(playAt(1), 1);

  win.__ytmSponsorBlock.set('b', [[0, 10]]);
  video.dispatchEvent(new win.Event('emptied'));
  assert.equal(playAt(1), 1);
});

test('does nothing outside YouTube Music', () => {
  const { win } = load(['sponsorblock.js'], { url: 'https://accounts.google.com/' });
  assert.equal(win.__ytmSponsorBlock, undefined);
});
