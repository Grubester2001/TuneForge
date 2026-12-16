// Test harness for the page scripts in src/*.js.
//
// Each test gets a fresh jsdom window at https://music.youtube.com/ with:
//   * a fake clock (setTimeout / setInterval / Date.now) advanced by hand,
//     so polling and debounce logic runs instantly and deterministically;
//   * `window.ipc.postMessage` captured into `messages` (parsed JSON), the
//     same channel wry gives the real page;
//   * console output captured into `logs` instead of printed;
//   * stubs for what jsdom lacks but WebView2 has (`Response`,
//     `Element.scrollIntoView`).
// Then the requested scripts are evaluated in order, exactly as wry injects
// them: as plain scripts in the page's own JS world.

import { readFileSync } from 'node:fs';
import { JSDOM, VirtualConsole } from 'jsdom';

const SRC = new URL('../../src/', import.meta.url);

/** A clock that only moves when `advance(ms)` is called. */
function installClock(win) {
  let now = 0;
  let nextId = 1;
  const timers = new Map(); // id -> { fn, at, every }
  const add = (fn, ms, repeat) => {
    const delay = Math.max(0, Number(ms) || 0);
    const id = nextId++;
    timers.set(id, { fn, at: now + delay, every: repeat ? Math.max(1, delay) : 0 });
    return id;
  };
  win.setTimeout = (fn, ms) => add(fn, ms, false);
  win.setInterval = (fn, ms) => add(fn, ms, true);
  win.clearTimeout = (id) => timers.delete(id);
  win.clearInterval = (id) => timers.delete(id);
  win.Date.now = () => now;

  return {
    get now() {
      return now;
    },
    /** Move time forward, running every timer that falls due, in order. */
    advance(ms) {
      const end = now + ms;
      for (;;) {
        let due = null;
        for (const [id, t] of timers) {
          if (t.at <= end && (!due || t.at < due.t.at)) due = { id, t };
        }
        if (!due) break;
        now = due.t.at;
        if (due.t.every) due.t.at += due.t.every;
        else timers.delete(due.id);
        due.t.fn();
      }
      now = end;
    },
  };
}

/**
 * Load page scripts into a fresh page.
 *
 * @param {string[]} scripts  file names under src/, evaluated in order
 * @param {object} [opts]
 * @param {string} [opts.html]     body HTML present before the scripts run
 * @param {string} [opts.url]      page URL (default: YouTube Music)
 * @param {object} [opts.globals]  extra window globals (e.g. script settings)
 * @param {(win: Window) => void} [opts.before]  runs just before the scripts
 * @param {string} [opts.siteId]   fills in `__SITE_ID__`, as `tabs::bridge_script` does
 */
export function load(
  scripts,
  { html = '', url = 'https://music.youtube.com/', globals = {}, before, siteId } = {},
) {
  const logs = [];
  const virtualConsole = new VirtualConsole();
  for (const level of ['log', 'warn', 'error']) {
    virtualConsole.on(level, (...args) => logs.push({ level, text: args.map(String).join(' ') }));
  }
  const dom = new JSDOM(`<!doctype html><html><head></head><body>${html}</body></html>`, {
    url,
    runScripts: 'outside-only',
    virtualConsole,
  });
  const win = dom.window;
  const clock = installClock(win);

  const messages = [];
  win.ipc = { postMessage: (s) => messages.push(JSON.parse(s)) };
  // A subclass, so the ad blocker's patch of `Response.prototype.json`
  // stays inside this page instead of changing Node's own Response.
  win.Response = class PageResponse extends Response {};
  const scrolled = [];
  win.Element.prototype.scrollIntoView = function scrollIntoView(opts) {
    scrolled.push({ el: this, opts });
  };
  Object.assign(win, globals);
  before?.(win);

  for (const name of scripts) {
    const source = readFileSync(new URL(name, SRC), 'utf8');
    win.eval(siteId ? source.replaceAll('__SITE_ID__', siteId) : source);
  }
  return { win, doc: win.document, clock, messages, logs, scrolled };
}

/** Copy a JSON-like value out of the page. Page objects have the page's
 * own `Object.prototype`, so strict deep-equality against test literals
 * would fail on prototype alone. */
export const plain = (value) => JSON.parse(JSON.stringify(value));

/** Let pending MutationObserver callbacks and promise callbacks run. */
export const flush = () => new Promise((resolve) => setImmediate(resolve));

/** Record every call to `obj[name]` (arguments) and return the list. */
export function spy(obj, name, impl = () => undefined) {
  const calls = [];
  obj[name] = (...args) => {
    calls.push(args);
    return impl(...args);
  };
  return calls;
}
