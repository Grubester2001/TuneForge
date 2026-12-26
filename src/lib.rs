//! # TuneForge
//!
//! A Rust re-implementation of the **core** of "YouTube Music" for desktop,
//! reverse-engineered from `YouTube-Music.exe` (pear-desktop v3.12.0, the
//! project formerly known as th-ch/youtube-music).
//!
//! ## What the original is
//! The .exe is an NSIS installer. Inside it (`$PLUGINSDIR/app-64.7z`) is an
//! Electron app: `YouTube Music.exe` is the stock Electron/Chromium runtime,
//! and all app logic is JavaScript in `resources/app.asar`:
//!
//! * `dist/main/index.js`: main process (window, lifecycle, IPC, plugins)
//! * `dist/preload/preload.cjs`: bridge between the page and main
//! * `dist/renderer/youtube-music.iife.js`: code injected into music.youtube.com
//!
//! ## How this port maps onto it
//!
//! | Original (Electron / JS)                        | This port (Rust)                |
//! |-------------------------------------------------|---------------------------------|
//! | `BrowserWindow` + bundled Chromium              | `tao` + `wry` (WebView2), [`window`] |
//! | `electron-store` config + defaults              | [`config`]                      |
//! | renderer `peard:*` IPC handlers                 | `bridge.js` + [`bridge`]        |
//! | `song-info.ts` IPC listeners                    | [`session`]                     |
//! | `providers/song-controls.ts`                    | [`player`]                      |
//! | `providers/song-info.ts`                        | [`song_info`]                   |
//! | `tray.ts`                                       | [`tray`]                        |
//! | song-info's downloaded `image` (cover art)      | [`covers`]                      |
//! | "shortcuts" plugin (media keys)                 | [`media_keys`]                  |
//! | Chromium's Media Session (OS media controls)    | [`media_session`]               |
//! | "api-server" plugin (REST API)                  | [`api_server`]                  |
//! | "do-not-track" (ad blocker)                     | `adblock.js` + [`blocklist`]    |
//! | "precise-volume" (wheel volume)                 | `scroll_volume.js`              |
//! | "synced-lyrics" plugin                          | [`lyrics`], [`youtube_lyrics`] + `synced_lyrics.js` |
//! | "video-toggle" plugin                           | `video_toggle.js`               |
//! | "sponsorblock" plugin                           | [`sponsorblock`] + `sponsorblock.js` |
//! | "discord" plugin (Rich Presence)                | [`discord`]                     |
//! | "downloader" plugin (yt-dlp here)               | [`downloader`]                  |
//! | "scrobbler" plugin (Last.fm, ListenBrainz)      | [`scrobbler`]                   |
//! | "notifications" plugin                          | [`notifications`]               |
//! | "taskbar-mediacontrol" plugin                   | [`taskbar`]                     |
//! | "playback-speed" plugin                         | `playback_speed.js`             |
//! | "crossfade" plugin                              | `crossfade.js` (on `audio.js`)  |
//! | "skip-silences" plugin                          | `skip_silences.js` (on `audio.js`) |
//! | "picture-in-picture" plugin (mini player)       | [`mini_player`]                 |
//! | `requestSingleInstanceLock` / `second-instance` | [`instance`]                    |
//! | `providers/protocol-handler.ts`                 | [`protocol`], [`system`], [`xdg`] |
//! | `electron-updater` (update check)               | [`updates`]                     |
//! | `assets/error.html` (offline page)              | [`offline`]                     |
//! | `menu.ts` (application menu)                    | [`settings`] + `menu.rs`        |
//! | (new) settings window                           | [`settings_window`]             |
//! | `options.themes` (custom CSS)                   | [`themes`]                      |
//! | (new) station and music service tabs            | [`tabs`] + `stations.js`        |
//! | (new) Jellyfin music player (after Finamp)      | [`jellyfin`] + `jellyfin.js`    |
//! | (new) secrets in the OS credential store        | [`vault`]                       |
//!
//! ## Crate layout
//!
//! This library holds everything that can be tested without a window. The
//! binary (`src/main.rs`) owns the `tao` event loop and the web view, and
//! calls into these modules. In Python terms: the library is the importable
//! package, `main.rs` is the `if __name__ == "__main__":` script.

pub mod api_server;
pub mod blocklist;
pub mod bridge;
pub mod config;
pub mod cookies;
pub mod covers;
pub mod discord;
pub mod download_queue;
pub mod downloader;
pub mod http;
pub mod instance;
pub mod jellyfin;
pub mod logfile;
pub mod lyrics;
pub mod media_keys;
pub mod media_session;
pub mod mini_player;
pub mod notifications;
pub mod offline;
pub mod pickers;
pub mod player;
pub mod profile_lock;
pub mod protocol;
pub mod scrobbler;
pub mod session;
pub mod settings;
pub mod settings_window;
pub mod song_info;
pub mod sponsorblock;
pub mod system;
pub mod tabs;
pub mod taskbar;
pub mod themes;
pub mod tools;
pub mod tray;
pub mod updates;
pub mod vault;
pub mod window;
pub mod xdg;
pub mod youtube_lyrics;
