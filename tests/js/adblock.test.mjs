// Tests for src/adblock.js ("In player" ad blocking).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { load, plain } from './harness.mjs';

const AD_FIELDS = { playerAds: [1], adPlacements: [2], adSlots: [3] };

test('JSON.parse strips ad fields from a player response', () => {
  const { win } = load(['adblock.js']);
  const parsed = win.JSON.parse(JSON.stringify({ videoDetails: { videoId: 'v' }, ...AD_FIELDS }));
  assert.deepEqual(plain(Object.keys(parsed)), ['videoDetails']);
  assert.equal(parsed.videoDetails.videoId, 'v');
});

test('JSON.parse strips ad fields from wrapped responses', () => {
  const { win } = load(['adblock.js']);
  const parsed = win.JSON.parse(
    JSON.stringify({ playerResponse: { ...AD_FIELDS, a: 1 }, ytInitialPlayerResponse: { ...AD_FIELDS, b: 2 } }),
  );
  assert.deepEqual(plain(parsed.playerResponse), { a: 1 });
  assert.deepEqual(plain(parsed.ytInitialPlayerResponse), { b: 2 });
});

test('JSON.parse leaves other JSON alone', () => {
  const { win } = load(['adblock.js']);
  assert.equal(win.JSON.parse('42'), 42);
  assert.equal(win.JSON.parse('null'), null);
  assert.deepEqual(plain(win.JSON.parse('[1,"x"]')), [1, 'x']);
  // The Proxy keeps the original function's identity-like properties.
  assert.equal(win.JSON.parse.name, 'parse');
});

test('Response.json strips ad fields', async () => {
  const { win } = load(['adblock.js']);
  const body = await new win.Response(JSON.stringify({ ...AD_FIELDS, keep: true })).json();
  assert.deepEqual(plain(body), { keep: true });
});

test('ytInitialPlayerResponse assigned later never exposes ads', () => {
  const { win } = load(['adblock.js']);
  win.ytInitialPlayerResponse = { ...AD_FIELDS, videoDetails: { videoId: 'v' } };
  const r = win.ytInitialPlayerResponse;
  // All three chains share the same head; each trap must survive the others.
  assert.equal(r.playerAds, undefined);
  assert.equal(r.adPlacements, undefined);
  assert.equal(r.adSlots, undefined);
  assert.equal(r.videoDetails.videoId, 'v');
  // Writes to a trapped field are swallowed.
  r.adSlots = ['again'];
  assert.equal(r.adSlots, undefined);
});

test('playerResponse.adPlacements is trapped too', () => {
  const { win } = load(['adblock.js']);
  win.playerResponse = { adPlacements: [1], other: 2 };
  assert.equal(win.playerResponse.adPlacements, undefined);
  assert.equal(win.playerResponse.other, 2);
});

test('loading the script twice installs it once', () => {
  const { win } = load(['adblock.js', 'adblock.js']);
  const parsed = win.JSON.parse(JSON.stringify(AD_FIELDS));
  assert.deepEqual(plain(parsed), {});
  assert.equal(win.__ytmAdblock, true);
});
