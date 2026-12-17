// Tests for src/audio.js (audio graph + equalizer) and src/visualizer.js.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { load } from './harness.mjs';

/** A fake Web Audio API that records the graph. */
function fakeAudio() {
  const contexts = [];
  class Node {
    constructor(kind) {
      this.kind = kind;
      this.out = [];
    }
    connect(node) {
      this.out.push(node);
      return node;
    }
  }
  class AudioContext {
    constructor() {
      this.state = 'suspended';
      this.resumes = 0;
      this.destination = new Node('destination');
      contexts.push(this);
    }
    createMediaElementSource(video) {
      this.source = new Node('source');
      this.source.video = video;
      return this.source;
    }
    createBiquadFilter() {
      return Object.assign(new Node('biquad'), { type: '', frequency: { value: 0 }, Q: { value: 0 }, gain: { value: 0 } });
    }
    createGain() {
      return Object.assign(new Node('gain'), { gain: { value: 1 } });
    }
    createAnalyser() {
      return Object.assign(new Node('analyser'), {
        fftSize: 0,
        frequencyBinCount: 4,
        getByteFrequencyData: (a) => a.fill(255),
        getByteTimeDomainData: (a) => a.fill(128),
      });
    }
    resume() {
      this.resumes++;
      this.state = 'running';
      return Promise.resolve();
    }
  }
  return { AudioContext, contexts };
}

/** Follow `out[0]` from `node` and list the kinds on the way. */
const chain = (node) => {
  const kinds = [];
  for (let n = node; n; n = n.out.find((o) => o.kind !== 'analyser')) kinds.push(n.kind);
  return kinds;
};

function setup(scripts, globals = {}) {
  const audio = fakeAudio();
  const frames = [];
  const drawn = [];
  const page = load(scripts, {
    html: '<div id="player"></div><video></video>',
    globals: {
      AudioContext: audio.AudioContext,
      ResizeObserver: class {
        observe() {}
      },
      requestAnimationFrame: (fn) => frames.push(fn),
      ...globals,
    },
    before: (win) => {
      win.HTMLCanvasElement.prototype.getContext = () => ({
        clearRect: () => drawn.push('clear'),
        fillRect: () => drawn.push('bar'),
        beginPath() {},
        moveTo() {},
        lineTo() {},
        stroke: () => drawn.push('wave'),
      });
    },
  });
  const video = page.doc.querySelector('video');
  Object.defineProperty(video, 'paused', { value: false, writable: true });
  // jsdom has no visible window: pretend there is one.
  Object.defineProperty(page.doc, 'hidden', { value: false, writable: true });
  const play = () => video.dispatchEvent(new page.win.Event('playing'));
  const nextFrame = () => frames.splice(0).forEach((fn) => fn());
  return { ...page, ...audio, video, play, nextFrame, frames, drawn };
}

test('no graph until playback starts, then source -> destination', () => {
  const page = setup(['audio.js']);
  assert.equal(page.contexts.length, 0);
  page.play();
  const [ctx] = page.contexts;
  assert.deepEqual(chain(ctx.source), ['source', 'gain', 'destination']);
  assert.equal(ctx.source.video, page.video);
});

test('equalizer filters are chained in order, with their settings', () => {
  const page = setup(['audio.js'], {
    __ytmEqualizerConfig: {
      filters: [
        { type: 'peaking', frequency: 1000, Q: 2, gain: -3 },
        { type: 'nonsense' },
        { type: 'lowshelf', frequency: 80, Q: 100, gain: 12 },
      ],
    },
  });
  page.play();
  const [ctx] = page.contexts;
  assert.deepEqual(chain(ctx.source), ['source', 'biquad', 'biquad', 'gain', 'destination']);
  const first = ctx.source.out[0];
  assert.deepEqual([first.type, first.frequency.value, first.Q.value, first.gain.value], ['peaking', 1000, 2, -3]);
  assert.equal(first.out[0].type, 'lowshelf');
  assert.ok(page.logs.some((l) => l.text.includes('unknown type')));
});

test('the context is resumed on every play and built once', () => {
  const page = setup(['audio.js']);
  page.play();
  page.contexts[0].state = 'suspended';
  page.play();
  assert.equal(page.contexts.length, 1);
  assert.equal(page.contexts[0].resumes, 2);
});

test('a failing graph leaves playback alone', () => {
  class Broken {
    createMediaElementSource() {
      throw new Error('nope');
    }
  }
  const page = setup(['audio.js'], { AudioContext: Broken });
  page.play();
  page.play();
  assert.equal(page.logs.filter((l) => l.level === 'error').length, 1);
});

test('visualizer taps the output and draws bars while playing', () => {
  const page = setup(['audio.js', 'visualizer.js']);
  page.play();
  const output = page.contexts[0].source;
  assert.ok(output.out.some((n) => n.kind === 'analyser'));
  assert.deepEqual(chain(output), ['source', 'gain', 'destination']); // sound unchanged

  page.nextFrame();
  assert.ok(page.doc.querySelector('#player > canvas#visualizer'));
  assert.ok(page.drawn.includes('bar'));
  assert.equal(page.frames.length, 1); // keeps going

  page.video.paused = true;
  page.drawn.length = 0;
  page.nextFrame();
  assert.deepEqual(page.drawn, []);
  assert.equal(page.frames.length, 0); // stopped until the next play
  page.video.paused = false;
  page.play();
  assert.equal(page.frames.length, 1);
});

test('drawing stops while the window is hidden', () => {
  const page = setup(['audio.js', 'visualizer.js']);
  page.play();
  page.doc.hidden = true;
  page.nextFrame();
  assert.equal(page.frames.length, 0);
  page.doc.hidden = false;
  page.doc.dispatchEvent(new page.win.Event('visibilitychange'));
  assert.equal(page.frames.length, 1);
});

test('wave mode draws a line; butterchurn falls back to bars', () => {
  const wave = setup(['audio.js', 'visualizer.js'], { __ytmVisualizerConfig: { type: 'wave' } });
  wave.play();
  wave.nextFrame();
  assert.ok(wave.drawn.includes('wave'));

  const butter = setup(['audio.js', 'visualizer.js'], { __ytmVisualizerConfig: { type: 'butterchurn' } });
  butter.play();
  butter.nextFrame();
  assert.ok(butter.drawn.includes('bar'));
  assert.ok(butter.logs.some((l) => l.text.includes('not included')));
});
