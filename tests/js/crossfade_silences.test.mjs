// Tests for src/crossfade.js and src/skip_silences.js, on a fake audio graph.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { load } from './harness.mjs';

/** A <video> whose state the test sets (jsdom does not play media). */
function fakeVideo(page) {
  const video = page.doc.querySelector('video');
  const state = {
    currentTime: 0,
    duration: 200,
    paused: false,
    ended: false,
    seeking: false,
    readyState: 4,
    playbackRate: 1,
    muted: false,
    volume: 1,
  };
  for (const key of Object.keys(state)) {
    Object.defineProperty(video, key, {
      get: () => state[key],
      set: (value) => {
        state[key] = value;
      },
    });
  }
  const fire = (type) => video.dispatchEvent(new page.win.Event(type));
  return { video, state, fire };
}

/** A fader whose scheduled values are recorded, and an analyser whose
 * loudness the test sets. */
function fakeGraph() {
  const scheduled = [];
  const gain = {
    value: 1,
    cancelScheduledValues: () => {},
    setValueAtTime(value, at) {
      this.value = value;
      scheduled.push({ kind: 'set', value, at });
    },
    linearRampToValueAtTime(value, at) {
      scheduled.push({ kind: 'ramp', value, at });
    },
  };
  const sound = { level: 0 };
  const analyser = {
    fftSize: 0,
    getFloatTimeDomainData: (array) => array.fill(sound.level),
  };
  const connected = [];
  const graph = {
    context: { currentTime: 10, createAnalyser: () => analyser },
    output: { connect: (node) => connected.push(node) },
    fader: { gain },
  };
  return { graph, gain, scheduled, sound, connected };
}

function setup(script, globals = {}) {
  const audio = fakeGraph();
  const page = load([script], {
    html: '<video></video>',
    globals,
    before: (win) => {
      win.__ytmAudio = { onReady: (fn) => fn(audio.graph) };
    },
  });
  return { ...page, ...audio, ...fakeVideo(page) };
}

const last = (scheduled) => scheduled.at(-1);

// ---------------------------------------------------------------------------
// crossfade.js
// ---------------------------------------------------------------------------

test('the volume fades in at the start and out at the end', () => {
  const { win } = setup('crossfade.js');
  const { gainAt } = win.__ytmCrossfade;
  assert.equal(gainAt(0, 200), 0);
  assert.equal(gainAt(0.75, 200), 0.5); // half of the 1.5 s fade-in
  assert.equal(gainAt(100, 200), 1);
  assert.equal(gainAt(197.5, 200), 0.5); // half of the 5 s fade-out
  assert.equal(gainAt(200, 200), 0);
  assert.equal(gainAt(100, Infinity), 1, 'live streams only fade in');
  assert.equal(gainAt(100, Number.NaN), 1);
});

test('the fades follow the settings, logarithmic sounding even', () => {
  const { win } = setup('crossfade.js', {
    __ytmCrossfadeConfig: { fadeInDuration: 0, fadeOutDuration: 10_000, fadeScaling: 'logarithmic' },
  });
  const { gainAt } = win.__ytmCrossfade;
  assert.equal(gainAt(0, 200), 1, 'no fade-in');
  assert.ok(Math.abs(gainAt(195, 200) - 0.001 ** 0.5) < 1e-9, 'halfway is -30 dB');
  assert.equal(gainAt(200, 200), 0);
});

test('playing glides the fader a quarter second ahead', () => {
  const { scheduled, state, fire } = setup('crossfade.js');
  state.currentTime = 196;
  fire('timeupdate');
  // 196.25 s of 200: 3.75 s of the 5 s fade-out left.
  assert.deepEqual(last(scheduled), { kind: 'ramp', value: 0.75, at: 10.25 });

  state.playbackRate = 2; // the glide covers twice as much of the song
  fire('timeupdate');
  assert.deepEqual(last(scheduled), { kind: 'ramp', value: 0.7, at: 10.25 });
});

test('a seek or a paused song sets the level at once', () => {
  const { scheduled, state, fire } = setup('crossfade.js');
  state.currentTime = 199;
  fire('seeked');
  assert.deepEqual(last(scheduled), { kind: 'set', value: 0.2, at: 10 });
  state.currentTime = 50;
  state.paused = true;
  fire('timeupdate');
  assert.deepEqual(last(scheduled), { kind: 'set', value: 1, at: 10 });
});

// ---------------------------------------------------------------------------
// skip_silences.js
// ---------------------------------------------------------------------------

/** Advance the page clock in 50 ms ticks, moving the song along as it plays. */
const play = (page, ms) => {
  for (let t = 0; t < ms; t += 50) {
    if (!page.state.paused && !page.state.seeking) page.state.currentTime += 0.05;
    page.clock.advance(50);
  }
};

test('silence is skipped in steps once it lasts 200 ms', () => {
  const page = setup('skip_silences.js');
  assert.equal(page.connected.length, 1, 'the analyser listens to the graph');
  page.sound.level = 0;
  play(page, 200);
  // 4 ticks of 50 ms playing (0.2 s), then a 0.25 s jump.
  assert.ok(Math.abs(page.state.currentTime - 0.45) < 1e-9, String(page.state.currentTime));
});

test('sound is never skipped', () => {
  const page = setup('skip_silences.js');
  page.sound.level = 0.2;
  play(page, 1000);
  assert.ok(Math.abs(page.state.currentTime - 1) < 1e-9);
});

test('nothing is skipped while paused, buffering or seeking', () => {
  const page = setup('skip_silences.js');
  page.sound.level = 0;
  for (const [key, value] of [
    ['paused', true],
    ['readyState', 2],
    ['seeking', true],
  ]) {
    const before = page.state[key];
    page.state[key] = value;
    const at = page.state.currentTime;
    page.clock.advance(1000);
    assert.equal(page.state.currentTime, at, key);
    page.state[key] = before;
  }
});

test('a muted song plays on normally (the graph hears silence then)', () => {
  const page = setup('skip_silences.js');
  page.sound.level = 0;
  for (const [key, value] of [
    ['muted', true],
    ['volume', 0],
  ]) {
    const before = page.state[key];
    page.state[key] = value;
    const at = page.state.currentTime;
    play(page, 1000);
    assert.ok(Math.abs(page.state.currentTime - (at + 1)) < 1e-9, key);
    page.state[key] = before;
  }
});

test('onlySkipBeginning stops once the song has made a sound', () => {
  const page = setup('skip_silences.js', { __ytmSkipSilencesConfig: { onlySkipBeginning: true } });
  page.sound.level = 0;
  play(page, 200);
  assert.ok(page.state.currentTime > 0.4, 'the lead-in is skipped');

  page.sound.level = 0.2;
  play(page, 100);
  page.sound.level = 0;
  const at = page.state.currentTime;
  play(page, 1000);
  assert.ok(Math.abs(page.state.currentTime - (at + 1)) < 1e-9, 'a later pause is kept');

  page.fire('loadstart'); // the next song: its lead-in is skipped again
  play(page, 200);
  assert.ok(page.state.currentTime - (at + 1) > 0.4);
});

test('the jump stops at the end of the song', () => {
  const page = setup('skip_silences.js');
  page.state.currentTime = 199.8;
  page.sound.level = 0;
  play(page, 200);
  assert.equal(page.state.currentTime, 200);
});
