# Changelog

## [Unreleased]

### Changed

- Renamed the project from `ai_youtube_music` to `perry`. The executable is now `perry.exe`.
- Settings and WebView2 data now live in `%APPDATA%\perry` and `%LOCALAPPDATA%\perry`.
- Split the crate into a library (`src/lib.rs`) and a binary (`src/main.rs`). The event loop is
  now an `App` struct; bridge-message handling and the lyrics cache moved to `src/session.rs`,
  and web view setup to `src/webview.rs`.
- Errors are typed with `thiserror` (`ApiServerError`, `LyricsError`). Startup failures (window,
  web view) are reported through `anyhow` with context, instead of panicking or exiting from
  deep inside the code.
- The shared now-playing cache is an `RwLock` instead of a `Mutex`, and a poisoned lock no
  longer panics.
- The API server builds its `Content-Type` header once instead of on every request, and reads
  request bodies without an intermediate `String`.
- `GET`/`POST` to `/api/v1/search` and `/api/v1/ws` now always reply `501` (some verbs used to
  reply `404`).

### Added

- On first start, the old `ai_youtube_music` config and WebView2 folders are moved to the new
  `perry` folders, so settings and the Google sign-in carry over. An existing `perry` folder is
  never overwritten.
- Unit tests for the API routes, window geometry and save debouncing, tray menu and tooltip,
  single-instance handoff, media keys, bridge messages, lyrics search (with a fake LRCLib) and
  browser switches: 79 tests in total, up from 32.
- Criterion benchmarks (`cargo bench`) for player-response parsing, title clean-up, LRC parsing
  and lyrics matching.
- Doc comments on every public item, enforced with the `missing_docs` lint.
- Tests for the injected page scripts (`npm test`, 54 tests under `tests/js/`): ad stripping
  and the `ytInitialPlayerResponse` traps, every bridge command and message, lyrics rendering,
  highlighting, auto-scroll and seeking, wheel volume and its overlay, and every video-toggle
  mode. They run in jsdom with a fake clock; jsdom is a dev-only dependency.
