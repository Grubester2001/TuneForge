// =============================================================================
// adblock.js — "In player" ad blocking. Injected before the page's own scripts.
//
// ORIGIN
//   The "do-not-track" plugin (called "adblocker" before v3.12.0; a config
//   migration in dist/main/config-*.js renames the key). Its default mode,
//   `blocker: "In player"`, lives in dist/preload/preload.cjs:
//
//     start() {
//       if (blocker === "In player") {
//         contextBridge.exposeInMainWorld("_pruner", obj => { ...delete ad fields... });
//         webFrame.executeJavaScript(this.script);   // the JSON.parse / json() proxies
//       }
//     }
//
//   plus a list of `{ chain, cValue: "undefined" }` entries applied with
//   uBlock Origin's "set-constant" scriptlet.
//
// HOW IT WORKS
//   YouTube does not fetch ads as separate files that a blocklist could block.
//   Ads are described *inside* the player's JSON data, in three fields:
//   `playerAds`, `adPlacements` and `adSlots`. If those fields are missing,
//   the player has no ads to schedule and plays the song directly.
//   That JSON reaches the page in three ways, and each one is covered here:
//     1. Embedded in the HTML as `window.ytInitialPlayerResponse`
//        → part 2 (set-constant) makes those fields always read as undefined.
//     2. Parsed with `JSON.parse(text)`        → part 1 proxies JSON.parse.
//     3. Parsed with `fetch(...).then(r => r.json())` → part 1 proxies Response.json.
//
//   The original's other mode, "With blocklists" (Ghostery engine + EasyList
//   style network filtering), is not ported. See README.md.
//
// WHY THIS RUNS EARLY: wry injects init scripts with WebView2's
// AddScriptToExecuteOnDocumentCreated, so this runs before any of YouTube's
// scripts. It also runs in the page's own JS world, so the original's
// contextBridge hand-off (`window._pruner`) is unnecessary.
// =============================================================================
(() => {
  'use strict';

  if (window.__ytmAdblock) return;
  window.__ytmAdblock = true;

  const AD_KEYS = ['playerAds', 'adPlacements', 'adSlots'];

  // ---------------------------------------------------------------------------
  // Part 1: prune ad fields from every parsed JSON object.
  // Port of the `_pruner` function from preload.cjs. It only touches these
  // specific keys, so any other JSON passes through unchanged.
  // ---------------------------------------------------------------------------
  const stripAds = (obj) => {
    if (obj && typeof obj === 'object') {
      // Reflect.deleteProperty returns false instead of throwing (this file is
      // strict mode) if a property is locked, e.g. one trapped by part 2.
      for (const k of AD_KEYS) Reflect.deleteProperty(obj, k);
    }
  };
  const prune = (obj) => {
    if (obj && typeof obj === 'object') {
      stripAds(obj); // the object *is* a player response
      stripAds(obj.playerResponse); // ...or wraps one
      stripAds(obj.ytInitialPlayerResponse);
    }
    return obj;
  };

  // A Proxy keeps the original function's name/length/toString, so page
  // code that inspects JSON.parse sees nothing unusual.
  JSON.parse = new Proxy(JSON.parse, {
    apply(target, thisArg, args) {
      return prune(Reflect.apply(target, thisArg, args));
    },
  });
  Response.prototype.json = new Proxy(Response.prototype.json, {
    apply(target, thisArg, args) {
      return Reflect.apply(target, thisArg, args).then(prune);
    },
  });

  // ---------------------------------------------------------------------------
  // Part 2: uBlock Origin's "set-constant" scriptlet, simplified to the one
  // value the original uses (undefined).
  //
  // For a chain like "ytInitialPlayerResponse.adPlacements" it installs a
  // getter/setter on `window.ytInitialPlayerResponse` (before YouTube assigns
  // it). Whenever YouTube assigns an object there, it wraps that object's
  // `adPlacements` so reading it always returns `undefined`.
  // ---------------------------------------------------------------------------
  const CHAINS = [
    'playerResponse.adPlacements',
    'ytInitialPlayerResponse.playerAds',
    'ytInitialPlayerResponse.adPlacements',
    'ytInitialPlayerResponse.adSlots',
  ];

  /** Make `owner[prop]` always read as undefined (writes are swallowed). */
  const forceUndefined = (owner, prop) => {
    const desc = Object.getOwnPropertyDescriptor(owner, prop);
    if (desc && desc.configurable === false) return; // cannot redefine; give up
    Object.defineProperty(owner, prop, {
      configurable: false,
      get: () => undefined,
      set: () => {},
    });
  };

  /** Walk "a.b.c": trap `a` so that whenever it is assigned, `b.c` gets trapped too. */
  const trapChain = (owner, chain) => {
    const dot = chain.indexOf('.');
    if (dot === -1) return forceUndefined(owner, chain);

    const head = chain.slice(0, dot);
    const rest = chain.slice(dot + 1);
    const current = owner[head];
    if (current && typeof current === 'object') {
      // Already exists: descend into it now.
      return trapChain(current, rest);
    }
    const desc = Object.getOwnPropertyDescriptor(owner, head);
    if (desc && desc.configurable === false) return;

    // Several chains share the same head (three start with
    // "ytInitialPlayerResponse."). If an earlier chain already installed a
    // trap here, call its setter too, or this one would silently replace it.
    // The original scriptlet chains the previous get/set the same way.
    const prevSet = desc?.set;

    // Not created yet: intercept the moment the page assigns it.
    let value = current;
    Object.defineProperty(owner, head, {
      configurable: true,
      get: () => value,
      set: (v) => {
        prevSet?.call(owner, v);
        value = v;
        if (v && typeof v === 'object') trapChain(v, rest);
      },
    });
  };

  for (const chain of CHAINS) {
    try {
      trapChain(window, chain);
    } catch (err) {
      console.warn('[ytm-adblock] could not trap', chain, err);
    }
  }
})();
