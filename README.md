# TuneForge

*TuneForge* is a native Rust desktop music app for Windows and Linux. It puts the
places your music lives in one window, one tab each, with one set of controls
for all of them:

| Tab | What it is |
|---|---|
| **YouTube Music** | the full site, with TuneForge's plugins (below) |
| **Spotify**, **Amazon Music** | the web players, signed in inside the tab |
| **Pandora**, **iHeartRadio**, **Seeburg 1000** | internet radio |
| **Jellyfin** | a player of TuneForge's own for your Jellyfin server, in the spirit of [Finamp](https://github.com/finamp-app/finamp): queue, playlists, favourites, downloads for offline listening, gapless playback, lyrics and a now-playing screen |

**For every tab:**
* the tray icon and its menu (with the cover);
* the media keys and the OS media controls (MPRIS on Linux);
* Discord Rich Presence;
* scrobbling to Last.fm and ListenBrainz;
* song notifications and the mini player;
* one source playing at a time (optional);
* the tabs in the order you choose, with the ones you don't use hidden;
* Ctrl+scroll zoom.

**For YouTube Music:**
* synced lyrics, ad blocking and SponsorBlock;
* downloads, the equalizer and the visualizer;
* crossfade, skip silences and playback speed;
* a local REST and WebSocket API, and `youtubemusic://` links.

The colour themes (dark by default) recolour the window, YouTube Music and the
Jellyfin player. Each feature is described in [section 3](#3-configuration).

**Where it started:** TuneForge began as a Rust re-implementation of the core of
the *YouTube Music* desktop app ([pear-desktop](https://github.com/pear-devs/pear-desktop)),
reverse-engineered from `YouTube-Music.exe`. Sections [1](#1-what-the-original-exe-turned-out-to-be),
[2](#2-how-the-original-works-and-how-this-port-mirrors-it) and
[4](#4-differences-from-the-original) record that port. The other tabs were
added after it.

## Building and testing

```
cargo run            # debug build, logs to the console, devtools enabled
cargo run --release  # release build, no console window
cargo test           # 325 tests: unit tests per module, API end-to-end, doc examples
cargo bench          # criterion benchmarks for the parsing hot paths
cargo doc --open     # API docs for the library
npm install          # once: jsdom, for the page-script tests (dev only, not shipped)
npm test             # 159 tests for the injected scripts (src/*.js)
```

The page-script tests ([tests/js/](tests/js/)) load each `src/*.js` file into a
[jsdom](https://github.com/jsdom/jsdom) page at `https://music.youtube.com/`, with
fake player elements, a hand-driven clock (so polling and fade-out timers run
instantly) and `window.ipc.postMessage` captured. They need Node.js 20 or newer.

The end-to-end smoke test ([scripts/smoke-test.sh](scripts/smoke-test.sh), Linux,
run by CI on x86-64 and ARM64 against the installed `.deb`) starts a build of the
real app with an empty
home folder of its own (a fresh config, no sign-in), under Xvfb when there is no
display, on the iHeartRadio tab, with a song's page open in YouTube Music behind
it. Within 120 seconds each:

1. the app must keep running, its local API must answer, and the iHeartRadio
   page's script must report to the app;
2. then iHeartRadio must report what it plays (a `[stations]` line in the log),
   YouTube Music's page must list the song through the API (`GET /api/v1/queue`,
   which asks the page itself, so the page scripts and the link between page
   and app work too), and the song must play (`GET /api/v1/song`).

The sites block many CI machines (YouTube shows "Sign in to confirm you're not a
bot", sometimes the whole site a reCAPTCHA page; iHeartRadio may not play), so
CI sets `CONTENT_REQUIRED=0`, which turns a miss in step 2 into a warning; step
1 is always required. A failed run saves a screenshot (CI keeps it as an
artifact). It needs `xvfb` and
`curl` (Ubuntu: `sudo apt-get install xvfb curl`), `dbus-run-session`, and
ImageMagick for the screenshot:

```
cargo build --release && ./scripts/smoke-test.sh target/release/tuneforge
```

The code is split into a **library** ([src/lib.rs](src/lib.rs)), which holds
everything that can be tested without a window, and a **binary**
([src/main.rs](src/main.rs), [src/webview.rs](src/webview.rs)), which owns the
event loop and the web view. Before committing, all of these must pass:
`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`,
`cargo doc --no-deps` and `npm test`. `missing_docs` is on, so every public item needs a doc comment.

### Platforms

| System | Needs | Build |
|---|---|---|
| Windows 10/11 (x86-64) | the WebView2 Runtime (preinstalled on Windows 11) | `cargo build --release` gives `target\release\tuneforge.exe` (about 13 MB) |
| Linux x86-64 | WebKitGTK 4.1, GTK 3, AppIndicator (Ubuntu: `libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1`) | `./scripts/linux-deps.sh` once (the `-dev` packages), then `cargo build --release` |
| Linux ARM64 | the same, ARM builds | the same, on the ARM machine |

The program is a single file; copy it anywhere you like. On Linux, a release
build installs its launcher entry and icon (`~/.local/share/applications/tuneforge.desktop`)
on start, so TuneForge shows up in the app menu.

**Debian and Ubuntu package:** each release has a `.deb` for x86-64 (`amd64`) and
ARM64 (`arm64`), built on Ubuntu 24.04, so it installs on Ubuntu 24.04 or newer
and Debian 13 or newer. apt installs the libraries it needs:

```
sudo apt install ./tuneforge_<version>-1_amd64.deb   # TuneForge is then in the app menu
sudo apt remove tuneforge
```

It puts `tuneforge` in `/usr/bin`, its launcher entry
([packaging/linux/tuneforge.desktop](packaging/linux/tuneforge.desktop)) and icon
under `/usr/share`, and the README, CHANGELOG and licenses in
`/usr/share/doc/tuneforge`. Build one yourself with
[cargo-deb](https://github.com/kornelski/cargo-deb): `cargo build --release && cargo deb --no-build`
(the package settings are under `[package.metadata.deb]` in Cargo.toml). A
newer release is installed the same way; the update check only points at it.
CI builds the package, installs it, and runs the smoke test (above) on the
installed copy.

**On Linux** the window, menu bar, tray menu, dialogs, settings window, MPRIS
media controls, API, lyrics and the other page plugins work as on Windows.
Windows-only so far: the stale-profile recovery (it uses WebView2 events). The
offline page, the crash dialog and the remembered page zoom work on Linux too,
through WebKitGTK's signals, and the ad blocker's *With blocklists* mode through
WebKit content filters. Media keys reach TuneForge through MPRIS (with
`systemMediaControls` on) instead of a global key grab, and the tray icon only
has its menu, because Linux tray icons report no clicks.

### Releases and CI

[.github/workflows/ci.yml](.github/workflows/ci.yml) runs on every push to
`main` and every pull request: formatting, clippy, tests, docs and a release
build on Windows, Ubuntu x86-64 and Ubuntu ARM64, the page-script
tests, and the benchmarks. On pull requests the benchmarks are compared with
`main`'s last run; anything more than 10 % slower is flagged as a warning in
the job summary.

Pushing a version tag publishes a release
([.github/workflows/release.yml](.github/workflows/release.yml)):

```
git tag v1.1.0 && git push origin v1.1.0
```

The tag must match `version` in Cargo.toml, and CHANGELOG.md needs a
`## [1.1.0]` section, which becomes the release text. The release gets a
Windows zip, a Windows installer, Linux x86-64 and ARM64 tarballs and `.deb`
packages, and `SHA256SUMS.txt`. The installer ([packaging/windows/tuneforge.iss](packaging/windows/tuneforge.iss),
Inno Setup) installs for the current user only, without an administrator
prompt, adds a Start menu entry and an uninstaller, and on uninstall removes the
start-at-login and `youtubemusic://` entries if they point at that TuneForge.

**Icons:** all come from the TuneForge artwork in `assets/TuneForge.png`: the
rounded square is the app icon (`icon.ico`, `icon.png`), the round play button the
tray icon (`tray.png`, dimmed in `tray-paused.png`). [build.rs](build.rs) embeds
`assets/icon.ico` (16 to 256 px) plus version info into the `.exe`, so Explorer, the
taskbar and shortcuts show it. To use a different icon, replace
`assets/icon.ico` and rebuild. Include several sizes, or small views will look
blurry. Windows caches icons, so an old icon may linger in Explorer until you
rename or move the exe.

---

## 1. What the original `.exe` turned out to be

This section and the next describe the program TuneForge was first ported
from, and how its YouTube Music tab still works the same way.

| Layer | Finding | How it was established |
|---|---|---|
| `YouTube-Music.exe` (287 MB) | **NSIS installer**, 32-bit stub | `file` → "Nullsoft Installer self-extracting archive" |
| `$PLUGINSDIR/app-64.7z` | The 64-bit app, packed with 7-Zip | extracted with 7-Zip (nothing executed) |
| `YouTube Music.exe` (232 MB) | **Stock Electron/Chromium runtime**, no app logic | Electron fuse sentinel present (REA `inspect_electron_fuses`) |
| `resources/app.asar` (42 MB) | **All the app logic, in JavaScript** | REA `analyze_javascript_application` |
| `resources/app-update.yml` | Auto-updates from GitHub `pear-devs/pear-desktop` | plain text |

`package.json` inside the asar identifies it as **pear-desktop v3.12.0**
(formerly *th-ch/youtube-music*), an MIT-licensed open-source project.

**Why there is no Ghidra step:** Ghidra decompiles *native machine code*. The
only native binary here is Electron itself (Chromium + Node.js), which is
generic and contains none of this app's behaviour. The behaviour lives in the
asar's JavaScript, which REA's JavaScript analyzer reads directly, so
decompiling the 232 MB Chromium binary would have told us nothing about the app.

### REA analysis summary (app.asar)

- 219 relevant files, 211 JavaScript files parsed, 120 modules, 0 parse failures
- 3 `BrowserWindow`s, 46 IPC operations (35 main-process handlers, 27 literal channels)
- Bundled with *rolldown*. Names are minified (`hc`, `$9`, ...), but code structure
  and `//#region src/...` markers survive, so original file names are known.
- Electron fuses: `RunAsNode` **on**, `EnableNodeCliInspectArguments` **on**,
  `EnableEmbeddedAsarIntegrityValidation` **off**, `OnlyLoadAppFromAsar` **off**.
  In other words, the shipped app is not hardened against local tampering.
- Evidence IDs (from this REA session): asar analysis
  `ev_792f58379bd8f8a41f58b1f7b256ca0b7fba1db8685181388a57b48b02b1cb90`,
  fuses `ev_4ccf3f82140824cc3d6047542d856aef6b32c0d32e8f05dd543a4f5791602e31`.

### Key original files that were studied

| Bundled file | Original source | What it does |
|---|---|---|
| `dist/main/index.js` (end) | `src/index.ts` | startup, window creation, lifecycle |
| `dist/main/config-*.js` | `src/config/*` | defaults + electron-store + migrations |
| `dist/main/song-controls-*.js` | `src/providers/song-controls.ts` | every player command → `peard:*` IPC |
| `dist/main/song-info-*.js` | `src/providers/song-info.ts` | builds `SongInfo` from YouTube's player response |
| `dist/main/tray-*.js` | `src/tray.ts`, `protocol-handler.ts` | tray icon/menu, `youtubemusic://` |
| `dist/main/api-server-*.js` | `src/plugins/api-server/*` | REST API on port 26538 |
| `dist/main/shortcuts-*.js` | `src/plugins/shortcuts/*` | media keys |
| `dist/renderer/youtube-music.iife.js` | `src/renderer.ts` + plugins | code injected into the page |

---

## 2. How the original works (and how this port mirrors it)

```
 ┌──────────── Electron main process ────────────┐        ┌──── music.youtube.com page ────┐
 │ tray / media keys / API / youtubemusic://     │        │                                │
 │            │                                  │ IPC    │ renderer bundle                │
 │            ▼                                  │ peard:*│  • finds #movie_player         │
 │   song-controls.ts ── send("peard:next") ─────┼───────▶│  • clicks buttons / calls API  │
 │   song-info.ts     ◀─ "peard:video-src-changed"┼────────│  • reports track/progress      │
 └───────────────────────────────────────────────┘        └────────────────────────────────┘

 ┌──────────── this Rust port (one thread) ──────┐        ┌──── WebView2 page ─────────────┐
 │ tray.rs / media_keys.rs / api_server.rs /     │        │                                │
 │ instance.rs+protocol.rs  ──► UserEvent ──►    │ eval   │ bridge.js                      │
 │   main.rs event loop ── PlayerCommand::to_js ─┼───────▶│  window.__ytmBridge.run(...)   │
 │   main.rs ◀── BridgeMessage (JSON) ───────────┼────────│  window.ipc.postMessage(...)   │
 └───────────────────────────────────────────────┘        └────────────────────────────────┘
```

The key insight: the original never talks to YouTube's servers directly for
playback. It **remote-controls the real YouTube Music website**, using the
site's own `#movie_player` object (`playVideo()`, `seekTo()`,
`getPlayerResponse()`, ...) and its custom elements (`ytmusic-player-bar`,
`#like-button-renderer`). The port does exactly the same.

The other tabs work alike. Spotify, Amazon Music and the radio sites are the
real web pages, read and driven by [src/stations.js](src/stations.js). Jellyfin
is a page TuneForge serves itself ([src/jellyfin.js](src/jellyfin.js)), which
talks to your server's API.

### Module map

| File | Ports | Read this to learn… |
|---|---|---|
| [src/main.rs](src/main.rs) | `src/index.ts` | how everything is wired; the event loop (`App`) |
| [src/webview.rs](src/webview.rs) | `BrowserWindow` setup | injected scripts, Premium redirect, zoom, browser switches |
| [src/lib.rs](src/lib.rs) | | the library's module list and crate overview |
| [src/session.rs](src/session.rs) | `song-info.ts` listeners | what each page message changes; the lyrics cache |
| [src/bridge.js](src/bridge.js) | renderer bundle | how the page is driven and observed |
| [src/adblock.js](src/adblock.js) | do-not-track plugin | removing ads from the player data |
| [src/scroll_volume.js](src/scroll_volume.js) | precise-volume plugin | wheel and arrow-key volume, "NN%" overlay, saved volume |
| [src/lyrics.rs](src/lyrics.rs) | synced-lyrics (search) | LRCLib search, artist matching, LRC parsing |
| [src/synced_lyrics.js](src/synced_lyrics.js) | synced-lyrics (display) | lyrics tab, current-line highlight, click-to-seek |
| [src/video_toggle.js](src/video_toggle.js) | video-toggle plugin | Song/Video switch over the player |
| [src/audio.js](src/audio.js) | equalizer plugin, renderer audio graph | Web Audio graph and equalizer filters |
| [src/visualizer.js](src/visualizer.js) | visualizer plugin | bars / wave drawn over the player |
| [src/bridge.rs](src/bridge.rs) | `peard:*` channels | the JS → Rust message types |
| [src/player.rs](src/player.rs) | `song-controls.ts` | every command + its JS |
| [src/song_info.rs](src/song_info.rs) | `song-info.ts` | parsing YouTube's player response, title clean-up |
| [src/tabs.rs](src/tabs.rs) + [src/stations.js](src/stations.js) | (new) | the Pandora, iHeartRadio, Seeburg 1000, Amazon Music and Spotify tabs: their pages, messages and commands |
| [src/jellyfin.rs](src/jellyfin.rs) + [src/jellyfin.js](src/jellyfin.js) | (new) | the Jellyfin player: its page, served by the app, and the sign-in |
| [src/config.rs](src/config.rs) | `config/*` | settings, defaults, file location |
| [src/window.rs](src/window.rs) | `createMainWindow()` | off-screen check, debounced size/position saving |
| [src/tray.rs](src/tray.rs) | `tray.ts` | tray icon, menu (with the song and its cover), tooltip |
| [src/cookies.rs](src/cookies.rs) | (new) | the sign-in for downloads: cookies.txt, kept secret and deleted after use |
| [src/covers.rs](src/covers.rs) | song-info's downloaded `image` | song covers, cached on disk |
| [src/media_keys.rs](src/media_keys.rs) | shortcuts, precise-volume | system-wide media keys and volume shortcuts |
| [src/media_session.rs](src/media_session.rs) | (Chromium's media session) | the entry in the OS media controls |
| [src/api_server.rs](src/api_server.rs) + [src/api_server/](src/api_server/) | api-server plugin | REST + WebSocket API (route table in the file header), tokens |
| [src/api_backend.rs](src/api_backend.rs) | | how API calls reach the event loop; the approval dialog |
| [src/instance.rs](src/instance.rs) | single-instance lock | forwarding a 2nd launch to the 1st |
| [src/protocol.rs](src/protocol.rs) | `protocol-handler.ts` | `youtubemusic://` parsing |
| [src/system.rs](src/system.rs) | `setAsDefaultProtocolClient`, `setLoginItemSettings` | `youtubemusic://` registration, start at login |
| [src/updates.rs](src/updates.rs) | `electron-updater` | the GitHub release check |
| [src/offline.rs](src/offline.rs) + [src/offline.html](src/offline.html) | `assets/error.html` | the "Cannot load" page |
| [src/dialogs.rs](src/dialogs.rs) | `dialog.showMessageBox` | approval, update and crash dialogs |
| [src/http.rs](src/http.rs) | | the HTTP client shared by lyrics and updates |
| [src/menu.rs](src/menu.rs) + [src/settings.rs](src/settings.rs) | `menu.ts` | the menu bar, and what each item changes |
| [src/settings_window.rs](src/settings_window.rs) | (new) | the settings window (`tuneforge --settings`) |
| [src/themes.rs](src/themes.rs) | `options.themes` | colour schemes and custom CSS |
| [src/download_queue.rs](src/download_queue.rs) | (new) | the running download and the waiting ones |
| [src/downloader.rs](src/downloader.rs) + [src/toast.js](src/toast.js) | downloader plugin | downloads with yt-dlp, and the notice in the page |
| [src/logfile.rs](src/logfile.rs) | (new) | the log file of release builds |
| [src/pickers.rs](src/pickers.rs) | `dialog.showOpenDialog` | the file and folder dialogs |
| [src/tools.rs](src/tools.rs) | (new) | TuneForge's own yt-dlp and ffmpeg: fetched, checked, kept up to date |
| [src/xdg.rs](src/xdg.rs) | (new) | Linux launcher entry, icon and link handler |

A good reading order is `main.rs` → `bridge.js` → `bridge.rs` → `session.rs` → `player.rs` →
`song_info.rs`, then the rest as needed.

---

## 3. Configuration

File: `%APPDATA%\tuneforge\config.json`, created on first exit.
You can edit it while TuneForge runs: saved changes are picked up within a second or
two. Themes, custom CSS, always on top, the window title, start at login and the
`youtubemusic://` handler apply at once. Anything else (plugins, proxy, tray, ...)
asks whether to restart. A file that is not valid JSON yet is ignored until it is.
It uses the same key names as the original. Example:

```json
{
  "window-size": { "width": 1100, "height": 550 },
  "window-maximized": false,
  "window-position": { "x": -1, "y": -1 },
  "url": "https://music.youtube.com",
  "options": {
    "tray": true,
    "trayClickPlayPause": false,
    "appVisible": true,
    "alwaysOnTop": false,
    "resumeOnStart": true,
    "disableHardwareAcceleration": false,
    "proxy": "",
    "overrideUserAgent": false,
    "usePodcastParticipantAsArtist": false,
    "customWindowTitle": "My Music",
    "zoomFactor": 1.0,
    "autoUpdates": true,
    "startAtLogin": false,
    "registerProtocol": false
  },
  "plugins": {
    "api-server":   { "enabled": true, "hostname": "127.0.0.1", "port": 26538 },
    "shortcuts":    { "mediaKeys": true },
    "do-not-track": { "enabled": true, "blocker": "In player" },
    "precise-volume": { "enabled": true, "steps": 1 },
    "synced-lyrics": { "enabled": true, "lineEffect": "fancy", "showTimeCodes": false,
                       "defaultTextString": "♪", "showLyricsEvenIfInexact": true },
    "video-toggle":  { "enabled": true, "mode": "custom", "hideVideo": false,
                       "forceHide": false, "align": "left" }
  }
}
```

Login cookies and the WebView2 cache live in `%LOCALAPPDATA%\tuneforge\webview`.
Folders of the project's earlier names (`perry`, before that `ai_youtube_music`) are moved to
`tuneforge` automatically on the first start, unless a `tuneforge` folder already exists.
The original app's own config (`%APPDATA%\YouTube Music\config.json`) is never touched.

**Secrets are not kept in config.json** ([src/vault.rs](src/vault.rs)): the API server's
`secret`, the Last.fm `sessionKey` and the ListenBrainz `token` go to Windows Credential
Manager (encrypted to your Windows account; entries named `<secret>.TuneForge`), or the
Secret Service (GNOME Keyring, KWallet) on Linux. config.json keeps `"vault:"` and 8 hex
digits in their place. A secret you type into config.json yourself is moved there at the
next save; without a credential store it stays in the file.

### Menu bar and themes

The menu bar ([src/menu.rs](src/menu.rs), rules in
[src/settings.rs](src/settings.rs)) holds only the tabs, **YouTube Music,
Pandora, iHeartRadio, Seeburg 1000, Amazon Music, Spotify** (see *Station tabs*
below), and
**Options**, which holds the original's other menus:

* *Settings...* (below).
* **Plugins:** a switch per plugin, plus *Ad blocker: use filter lists*,
  *Equalizer: bass booster*, *Visualizer: waveform instead of bars*,
  *Notifications: also when playback resumes* and
  *Skip silences: only at the start of a song*.
* **View:** reload, zoom, full screen, *Mini player*.
* **Navigation:** back, forward, copy the current URL, restart, quit.
* **Download**, with the downloader plugin on (see *Downloads* below).
* Auto-update, resume last song, **Visual tweaks > Theme**, always on top,
  start at login, open `youtubemusic://` links, tray mode and play/pause on
  click, and **Advanced options** (user agent, hardware acceleration, restart on
  config changes, edit config.json).
* **About**, with *Open log folder*.

Most plugin and advanced changes need a restart: TuneForge asks *Restart now /
Later*, or restarts by itself with *Restart on config changes*. Themes, always
on top, start at login and the link handler apply at once.

**Themes** ([src/themes.rs](src/themes.rs)):

| `options.colorTheme` | Look |
|---|---|
| `"dark"` (default) | YouTube Music as it is |
| `"light"` | light pages, dark text; pictures and video keep their colours |
| `"darkBlue"` | dark, tinted navy |
| `"gray"` | dark gray instead of near-black |

The window frame and menu bar follow the scheme. As in the original, you can
also layer your own CSS files on top (*Theme > Import CSS file...*, saved in
`options.themes`; *Custom CSS* lists them, and clicking one removes it). Custom
CSS is applied after the scheme, so it can override it.

### Settings window

*Options > Settings...* opens a window with every menu setting, grouped into
General, Appearance, Tray, Tabs, Plugins, Downloads and Advanced, plus what the menu
cannot hold: a fixed window title, the custom CSS files, the proxy, and the
download folder and yt-dlp program. It is a separate process
(`tuneforge --settings`, built with egui) that only edits config.json, so TuneForge
applies each change the same way as a hand edit. Changes that need a restart do
not ask every time: the window shows *Restart TuneForge now* once instead. Opening
it again brings the open one to the front.

It uses the same colour theme as TuneForge (dark by default, light, dark blue or
gray), and Ctrl+scroll or Ctrl+= / Ctrl+- / Ctrl+0 zoom it. Text fields are
saved when you press Enter or leave them.

On the Plugins page, four plugins have a *... settings* section under their
switch (greyed out while the plugin is off):

| Plugin | Settings |
|---|---|
| API server | address, port, whether programs on other devices must be approved, and the approved programs (each with *Revoke*) |
| SponsorBlock | which parts to skip (sponsor, self promotion, intro, ...); categories it does not list are kept |
| Synced lyrics | the looser search, time codes, the text shown during instrumental parts, the line effect |
| Scrobbler | Last.fm on/off and *Sign out of Last.fm* (TuneForge asks you to approve it again on the next start), ListenBrainz on/off and its user token (shown hidden), and the scrobbling rules |

The rest (Discord, the equalizer's filters, ...) is edited in config.json
(*Advanced > Edit config.json*).

### Station tabs (`tabs`)

Next to YouTube Music, the menu bar opens three radio sites and two music
services ([src/tabs.rs](src/tabs.rs), page script [src/stations.js](src/stations.js);
the radio sites are shared with StreamForge):

| Tab | Page | What TuneForge reads |
|---|---|---|
| Pandora | `www.pandora.com` | track, artist, play state; play/pause, skip, replay, volume, mute |
| iHeartRadio | `www.iheart.com` | station or track (from the player bar, else the page's media session), play state; play/stop, volume, mute |
| Seeburg 1000 | `seeburg1000.com/player/` | the song from its stream info, else "Background music, 24/7"; play/pause, volume, mute |
| Amazon Music | `music.amazon.com` | track, artist, cover and play state from the page's media session; play/pause, next, previous |
| Spotify | `open.spotify.com` | the same, from the page's media session |

Amazon Music and Spotify are read through the browser's media session (what
they tell Windows' media flyout) rather than their page layout, which changes
often and follows the site's language. Both need you signed in (in the tab)
to play whole songs, and their sign-ins stay in the tab: Spotify's on
`accounts.spotify.com`, Amazon's on `www.amazon.com`. Signing in with Google,
Facebook or Apple opens those sites in the browser instead, so use the
site's own email sign-in. Amazon Music's sites for other countries
(`music.amazon.co.uk`, ...) open in the browser too.

The stations share one web view laid over YouTube Music, which keeps playing
in the background while you browse a station. On Windows, YouTube Music's view
stays shown underneath (only covered), so it can also start new songs there,
from the media keys, the tray or the API. TuneForge reopens the last tab
and the last page of each station on the next start (`tabs.open`,
`tabs.lastUrls`).

By default only one thing plays at a time: starting a station pauses YouTube
Music, and starting YouTube Music stops the station. *Settings > Tabs > Let
YouTube Music and a station play at the same time* (`tabs.playTogether`) turns
that off. The tray (with the cover), the media keys, the OS media controls,
Discord and the scrobbler follow whichever played last. The station's cover is
the picture the page gives the browser's media session (Pandora and
iHeartRadio, Amazon Music and Spotify; Seeburg 1000 has none). Only songs with a named artist are
scrobbled, never a station's own name or Seeburg's fixed title, and as their
length is unknown they count after 30 seconds. On Discord the button reads
*Listen on Pandora* (or the station's name) instead of *Play on YouTube Music*.

The API, `youtubemusic://` links, lyrics, SponsorBlock and downloads stay
YouTube Music only, and *Options > Download* is greyed out while a station is
shown.

Each station stays on its own sites: a link to anywhere else, or a pop-up
window, opens in the default browser, and a pop-up to a station page loads in
the tab instead.

*Settings > Tabs* puts the tabs in the order you like (*Up* and *Down* move one
place; saved as `tabs.order`, a list of tab ids) and hides the sites you don't
use (`tabs.hidden`); with every station hidden the menu bar holds only
*Options*. Both need a restart.

### Jellyfin player (`jellyfin`)

The **Jellyfin** tab is a music player of TuneForge's own for your
[Jellyfin](https://jellyfin.org) server, in the spirit of
[Finamp](https://github.com/finamp-app/finamp) (no code is shared; Finamp is a
Flutter app). The page ([src/jellyfin.html](src/jellyfin.html),
[src/jellyfin.js](src/jellyfin.js)) is served by TuneForge itself
([src/jellyfin.rs](src/jellyfin.rs)) and talks to the server's API directly:

* **Sign in** with the server's address (`http://192.168.1.20:8096`; `http://`
  is added when left out) and your Jellyfin user name and password. The
  password goes only to the server; the access token is kept in the OS
  credential store, and config.json's `jellyfin` section holds the server, the
  user and a `vault:` reference. *Sign out* ends the session on the server too.
* **Albums**, **Artists**, **Playlists**, **Genres**, **Favourites** and
  **Downloads**, the
  long lists loaded page by page as you scroll, and **search** (artists,
  albums, playlists and songs).
* An **album** page (its songs, by disc), an **artist** page (their albums), a
  **playlist** page and a **genre** page (its albums; *Play* plays up to 200 of
  its songs in random order), each with *Play*, *Shuffle*, *Instant mix* (not
  for playlists), a heart and a menu. Clicking a song plays the list from it.
* Every song has a **heart** (a Jellyfin favourite) and a **menu**, also on
  right-click: *Play next*, *Add to queue*, *Instant mix* (up to 200 songs like
  it), *Add to playlist...* (one of yours, or a new one), *Download* (or
  *Remove download*), *Go to album*, *Go to artist* and the favourite. The
  page menus have *Download* too, for a whole album, playlist or artist.
* **Downloads**, for listening without the server: songs are fetched one at a
  time (as MP3 when the web view cannot play their format) and kept with their
  album covers in the page's own storage (IndexedDB, in the web view's
  profile). Downloaded songs show a mark and always play from the download.
  When the server cannot be reached, *Play downloads* opens the *Downloads*
  page, which lists them with their total size, *Play*, *Shuffle* and *Remove
  all*. Downloads belong to the server and user they came from; signing out
  keeps them for the next sign-in.
* The **queue** (the button at the right of the player bar): the song playing
  and what comes next. Click a song to jump to it, drag songs to reorder them,
  remove them, or *Clear* what is left. The queue is kept between starts and
  comes back paused where it was, for the same server and user.
* A **player bar**: cover, title, artist, the heart, shuffle / previous /
  play-pause / next / repeat (off, all, this song), a seek bar, the queue and
  the volume (remembered). Shuffle mixes the songs after the playing one, and
  turning it off puts them back in order. Space plays and pauses.
* The **now-playing screen** (click the cover or the title in the player bar):
  the player bar laid out large, as in Finamp, with the album's cover over a
  blurred copy of it, the title, artist and album (click them to open their
  pages), the heart, the song menu and the controls. The arrow at the top
  left, or Escape, goes back to the page it was opened from.
* **Gapless playback**: the next song is loaded in a second player during the
  last 30 seconds of the current one, and starts the moment it ends.
* **Lyrics** (the speech-bubble button in the player bar), from the server's
  lyrics (an `.lrc` file next to the song, or a lyrics plugin). Synced lyrics
  light up line by line as the song plays; click a line to play from there.
  Lyrics are kept with downloads, so they show offline too.
* **Settings** (click your user name):
  * **Server addresses**, one per line, in the order to try them: for example
    `http://192.168.1.20:8096` at home, then `http://100.64.0.7:8096` for
    Tailscale. Each start asks every address at once (`/System/Info/Public`,
    up to 3 seconds) and uses the first in your order that answers as *your*
    server: an address where another Jellyfin answers is never sent the token.
    They are kept in config.json (`jellyfin.addresses`) and stay through
    signing out and in again.
  * **Streaming quality** and **Download quality**: *Original* (the default:
    songs play as they are when the web view can play their format) or 320,
    256, 192, 128 or 96 kbit/s (songs above it are converted), and **Convert
    to** MP3, AAC or Opus. These are kept on this computer.

Songs play as they are when the web view can play their format (MP3, AAC,
FLAC, Opus, Vorbis, WAV) and are converted to MP3 by the server otherwise. The
server is told what plays, so its play counts, *Continue listening* and
dashboard work. To TuneForge the page is a station tab: the tray, the media
keys, the OS media controls (including seeking), Discord and the scrobbler
follow it, and starting it pauses YouTube Music.

The page is at `http://tuneforge.localhost/jellyfin/` on Windows and
`tuneforge://localhost/jellyfin/` on Linux. Only that page may change the
sign-in, and the sign-in is only handed to it.

Next: a queue view, playlists, favourites and instant mix; then albums kept
for offline listening.

### Log files

Release builds have no console, so TuneForge writes its messages (download
progress, errors, panics, ...) to a log instead: `tuneforge.log` in
`%LOCALAPPDATA%\tuneforge\logs` (Linux: `~/.local/share/tuneforge/logs`), one line each
with a UTC timestamp. The settings window writes `settings.log` there. A log
that passes 2 MB is renamed `tuneforge.log.1` (replacing the older one) and a new
one starts. *Options > About > Open log folder* opens the folder. Debug builds
(`cargo run`) still write to the console.

A panic (an internal error) ends a release build at once (`panic = "abort"` in
Cargo.toml, which keeps the binary small); its message is written to the log first.

### Binary size

The release profile in Cargo.toml trades build time (about 2.5 minutes) for a
small, fast binary: full link-time optimization, one code generation unit,
symbols stripped and no panic unwinding. CI runs
[scripts/binary-report.sh](scripts/binary-report.sh) after the release build: it
puts the size and the start-up time (`tuneforge --version`, median of 20 runs) in
the run's summary, and fails if the binary outgrows its budget: 14 MB on
Windows (12.9 MB today), 21 MB on Linux x86-64 (19.2 MB) and 18 MB on Linux
ARM64 (16.5 MB). Run it locally with
`./scripts/binary-report.sh target/release/tuneforge.exe 14`.

### Startup, updates and errors

| Setting (`options.`) | Default | Meaning |
|---|---|---|
| `startAtLogin` | `false` | start TuneForge when you sign in (Windows: the `Run` registry key; Linux: `~/.config/autostart`) |
| `registerProtocol` | `false` | make TuneForge the handler for `youtubemusic://` links (see below) |
| `autoUpdates` | `true` | 2 s after start, check this project's GitHub releases and offer **OK / Download / Disable updates** (Download opens the release page). A copy installed with the installer is offered **Install now / Later / Disable updates** instead: TuneForge downloads the release's installer, checks it against the release's `SHA256SUMS.txt`, runs it silently, and quits; the installer starts the new TuneForge. Nothing happens without that click |
| `systemMediaControls` | `true` | show the song, cover and play state in the OS media controls (Windows volume flyout and lock screen, Linux MPRIS), with working play/pause, next, previous and seeking. Chromium's own entry is switched off so the song is not listed twice |

The first two are applied on every start of a **release** build, so they keep
working if you move the exe. Debug builds (`cargo run`) leave them alone. The
update check is skipped in debug builds too.

If YouTube Music **cannot be loaded** (no internet, DNS failure), TuneForge shows
a "Cannot load YouTube Music" page. **Retry** reloads the page that failed. The
page also retries by itself when Windows reports that the connection is back.

If the page **hangs or crashes**, a dialog offers **Wait / Relaunch / Quit**
for a hang, **Reload / Relaunch / Quit** for a crash, and **Relaunch / Quit** if
WebView2 itself stopped. On Linux the same comes from WebKitGTK (`load-failed`,
`web-process-terminated`, and the page process no longer responding).

### Zoom

**Ctrl + mouse wheel**, **Ctrl+=** / **Ctrl+-** and **Ctrl+0** (reset) zoom
the page, the same keys as the original's View menu. Pinch-to-zoom works on
touchpads too. The level is saved as `options.zoomFactor` (1.0 = 100%, allowed
range 0.25 to 5.0) when you quit, and restored on the next start. The saving
is new in this port: Electron's Chromium remembered zoom by itself, but
WebView2 does not.

### Synced lyrics (`plugins.synced-lyrics`)

Open the **Lyrics** tab on the now-playing page. The app looks up
time-synced lyrics on [LRCLib](https://lrclib.net) for each new song.
The current line is highlighted and kept centred (unless you scrolled in the
last 3 s), and **clicking a line seeks to it**. A small line at the top says
which entry was matched. If LRCLib has nothing, YouTube Music's own lyrics
are shown as usual.

| Setting | Values | Meaning |
|---|---|---|
| `lineEffect` | `"fancy"` (default), `"scale"`, `"offset"`, `"focus"` | how the current line stands out |
| `showTimeCodes` | `true` / `false` | prefix lines with `[01:23.45]` |
| `defaultTextString` | `"♪"`, `" "`, `[".", "..", "..."]`, ... | shown in instrumental gaps; a list is animated |
| `showLyricsEvenIfInexact` | `true` / `false` | try a looser search if the exact one finds nothing |

How it works: [src/lyrics.rs](src/lyrics.rs) runs the search in Rust on a
background thread. It is a port of the original's LRCLib provider: similar
artist name (Jaro-Winkler > 0.9, or a matching YouTube tag), closest length,
and nothing more than 15 s off. [src/synced_lyrics.js](src/synced_lyrics.js)
draws the result. Results are cached per song; failed searches are retried
once and not cached.

Two providers, tried in this order:

1. **LRCLib**, as described above.
2. **YouTube Music's own lyrics** ([src/youtube_lyrics.rs](src/youtube_lyrics.rs)),
   when LRCLib has nothing, or only plain text while YouTube Music has synced
   lyrics. The original's "YTMusic" provider sent these requests through a
   third-party proxy server; TuneForge sends them straight to `music.youtube.com`,
   without your cookies, so no one else sees what you look up.

MusixMatch (it relies on an unofficial app token) and Genius (it scrapes
genius.com) are deliberately not ported, because both go against those
services' terms. Romanization and Chinese conversion are not ported either.

To check that both providers' APIs still work: `cargo test -- --ignored`.

### Video toggle (`plugins.video-toggle`)

For songs that have a music video, a **Song | Video** switch appears at the
top of the player. "Song" shows the art (the video's thumbnail) instead of the
video, and your choice is remembered (`hideVideo`). For audio-only tracks the
switch hides itself.

| Setting | Values | Meaning |
|---|---|---|
| `mode` | `"custom"` (default) | our switch |
| | `"native"` / `"disabled"` | force YouTube Music's own toggle on / off |
| `forceHide` | `true` / `false` | remove the video/art panel entirely; queue/lyrics use the full width |
| `align` | `"left"`, `"middle"`, `"right"` | where the switch sits |

Fixed compared to the original: playing an audio-only track no longer silently
switches your saved choice to "Song".

### Precise volume (`plugins.precise-volume`)

Change the volume in exact steps:

* **mouse wheel** over the video / album art or the player bar at the bottom;
* **Arrow Up / Arrow Down** while the window has focus (not while typing or
  searching);
* optional **system-wide shortcuts**, which work even while TuneForge is hidden.

A large "NN%" appears for 2 seconds. The volume you set is **remembered** and
restored on the next start.

```json
{
  "plugins": {
    "precise-volume": { "enabled": true, "steps": 5, "arrowsShortcut": true,
                        "globalShortcuts": { "volumeUp": "CommandOrControl+Shift+Up",
                                             "volumeDown": "CommandOrControl+Shift+Down" } }
  }
}
```

| Setting | Meaning |
|---|---|
| `steps` | percent per notch or key press (default 1, range 1–100) |
| `arrowsShortcut` | Arrow Up / Down (default on) |
| `globalShortcuts` | Electron-style accelerators: modifiers `CommandOrControl`, `Ctrl`, `Alt`, `Shift`, `Super`, joined with `+` to a key such as `Up`, `F9`, `K`, `Plus`. Empty = none. A key another app already owns is skipped with a log message |
| `savedVolume` | written by TuneForge |

It must be **inside `"plugins"`**. A `precise-volume` block at the top level of
the file is ignored.

Ported from the original's "precise-volume" plugin
([src/scroll_volume.js](src/scroll_volume.js), shortcuts in
[src/media_keys.rs](src/media_keys.rs)). Differences: it is **on by default**,
**Ctrl + wheel still zooms** instead of being swallowed, and the saved volume is
the player's real level (the original sometimes saved the slider position,
which is on a different scale).

### Ad blocking (`plugins.do-not-track`)

Off by default, as in the original. To turn it on, set
`"do-not-track": { "enabled": true }` and restart. The plugin was called
`adblocker` before v3.12.0.

Two modes, as in the original (`"blocker"`):

**"In player"** (default; [src/adblock.js](src/adblock.js), ported from
`dist/preload/preload.cjs`). YouTube describes ads *inside* the player's JSON
data (`playerAds`, `adPlacements`, `adSlots`). The script runs before YouTube's
own code and removes those fields wherever that JSON enters the page
(`JSON.parse`, `Response.json()`, `window.ytInitialPlayerResponse`), so the
player never schedules the ads.

**"With blocklists"** ([src/blocklist.rs](src/blocklist.rs)) additionally
blocks ad and tracker requests (`doubleclick.net`, `pagead`, ...) using the same
uBlock Origin-style filter lists as the original. It uses Brave's `adblock`
engine instead of Ghostery's. On Windows it answers WebView2's request events.
On Linux the lists are converted to WebKit content-blocker rules (about 71,000
from the default lists), which WebKitGTK compiles once into
`~/.local/share/tuneforge/content-filters` and applies itself; later starts reuse
the compiled filter.

```json
"do-not-track": { "enabled": true, "blocker": "With blocklists",
                  "cache": true, "additionalBlockLists": [], "disableDefaultLists": false }
```

| Setting | Meaning |
|---|---|
| `cache` | keep the built engine in `%LOCALAPPDATA%\tuneforge\tb-engine.bin` (Linux: `~/.local/share/tuneforge/`, with the WebKit rules as `tb-rules.json`); later starts load it in milliseconds instead of downloading the lists (about 2 s). It is rebuilt when older than 7 days |
| `additionalBlockLists` | extra list URLs. As in the original, the cache is not used when there are any |
| `disableDefaultLists` | use only `additionalBlockLists` |

Differences: the default lists come from the same index as the original
([tb.json](https://raw.githubusercontent.com/organization/tb-list/refs/heads/main/tb.json)).
The lists' scriptlets (`##+js(...)`) are not run. "In player" pruning runs in
this mode too, and covers the YouTube ones. Only page-specific element-hiding
rules are applied. On the very first start, requests made before the lists
finish downloading are not filtered.

### SponsorBlock (`plugins.sponsorblock`)

Skips the parts of a video that the [SponsorBlock](https://sponsor.ajay.app)
community has marked, such as sponsor messages, intros, outros and non-music
sections of music videos. Off by default, as in the original:

```json
"sponsorblock": { "enabled": true, "apiURL": "https://sponsor.ajay.app",
                  "categories": ["sponsor", "intro", "outro", "interaction", "selfpromo", "music_offtopic"] }
```

When a song starts, [src/sponsorblock.rs](src/sponsorblock.rs) looks up its
segments and merges overlapping ones. [src/sponsorblock.js](src/sponsorblock.js)
then jumps to the end of a segment as soon as playback enters it. The lookup
sends the video id to the server, as the original does.

### Discord Rich Presence (`plugins.discord`)

Shows "Listening to ..." with the song, artist, album art, a progress bar and a
"Play on YouTube Music" button on your Discord profile. Off by default, as in
the original. Discord must be running on the same PC. TuneForge connects to it by
itself, and reconnects if Discord is started later.

```json
"discord": { "enabled": true, "autoReconnect": true, "activityTimeoutEnabled": true,
             "activityTimeoutTime": 600000, "playOnYouTubeMusic": true,
             "hideGitHubButton": true, "hideDurationLeft": false, "statusDisplayType": 2,
             "clientId": "1177081335727267940" }
```

| Setting | Meaning |
|---|---|
| `activityTimeoutEnabled`, `activityTimeoutTime` | clear the status after this many ms of pause (10 min) |
| `hideDurationLeft` | no progress bar |
| `statusDisplayType` | what the member list shows: `0` app name, `1` artist, `2` song title |
| `hideGitHubButton` | `true` by default here, because this project's repository is private |
| `clientId` | the Discord application shown. The default is the original app's; use your own from the [Discord developer portal](https://discord.com/developers/applications) to change its name |

[src/discord.rs](src/discord.rs) speaks Discord's local IPC protocol directly
(a named pipe on Windows, a socket on Linux). Song, pause and seek changes are
sent at once. Progress is sent at most every 15 s, as in the original.

### Notifications (`plugins.notifications`)

Shows a notification when a song starts: its title, the artist and album, and
the cover. It works for the station tabs too, for songs with a named artist
(not a station's own name). Off by default, as in the original. Turn it on in
*Options > Plugins > Notifications* (a restart follows);
*Options > Plugins > Notifications: also when playback resumes* also announces a paused
song that plays again (no restart needed).

```json
"notifications": { "enabled": true, "unpauseNotification": false, "urgency": "normal" }
```

| Key | Meaning |
|---|---|
| `unpauseNotification` | also announce a song that plays again after a pause |
| `urgency` | `low`, `normal` or `critical` (Windows: stays until dismissed) |

On Windows they are toasts, listed under *TuneForge* in *Settings > System >
Notifications*, where Windows lets you mute them or change how they show. For
that, TuneForge registers its name and icon for the current user
(`HKCU\Software\Classes\AppUserModelId\TuneForge.Player`, with the icon in
`%LOCALAPPDATA%\tuneforge`). The uninstaller removes both. On Linux they go to the
desktop's notification service (D-Bus). The original's buttons on the
notification (`interactive` and the related keys) are not ported.

### Mini player (`plugins.picture-in-picture`)

*Options > View > Mini player* opens a small window with the cover, the title and
artist, a progress bar, and previous / play-pause / next. It shows whichever
tab played last (YouTube Music or a station; radio has no progress bar), and
its buttons work like the media keys. A click on the cover brings TuneForge's
main window to the front. Choose the menu item again, or close the window, to
close it. Ctrl+scroll and Ctrl+= / Ctrl+- / Ctrl+0 zoom it, and it follows the
colour theme.

```json
"picture-in-picture": { "alwaysOnTop": true, "savePosition": true, "saveSize": true }
```

| Key | Meaning |
|---|---|
| `alwaysOnTop` | keep the mini player above other windows |
| `savePosition` / `saveSize` | reopen it where it was / at the size it had (`pip-position`, `pip-size`, written by TuneForge) |

The original app shrank its main window into the player. TuneForge opens a
window of its own instead, so the main window keeps its size and page and the
mini player can follow the station tabs too. The original's other keys
(`hotkey`, `useNativePiP`, ...) are kept but not used. See
[src/mini_player.rs](src/mini_player.rs).

### Crossfade (`plugins.crossfade`)

Fades each song out over its last seconds and the next one in over its
first, so songs run smoothly into each other. Turn it on in
*Options > Plugins > Crossfade (fade between songs)* (a restart follows); off by default.

```json
"crossfade": { "enabled": true, "fadeInDuration": 1500, "fadeOutDuration": 5000,
               "fadeScaling": "linear" }
```

| Key | Meaning |
|---|---|
| `fadeInDuration` | how long a song fades in, in milliseconds |
| `fadeOutDuration` | how long a song fades out before its end, in milliseconds |
| `fadeScaling` | `"linear"`, or `"logarithmic"` for steps that sound even (the same number of decibels each second) |

The original app overlapped the next song with the end of the current one.
YouTube Music plays one song at a time, so TuneForge fades instead: there is a
moment of quiet between songs, not an overlap. The volume follows the song's
position, so pausing, seeking and the playback speed work as usual. Songs of
unknown length (live streams) only fade in. Your volume setting is not
changed: the fade happens in the audio graph after it. `secondsBeforeEnd`
from the original's settings is kept but not used. See
[src/crossfade.js](src/crossfade.js).

### Skip silences (`plugins.skip-silences`)

Jumps over silent parts of songs: a quiet lead-in, a gap before a hidden
track, a long silent ending. Turn it on in *Options > Plugins > Skip silences* (a restart
follows); off by default.
*Options > Plugins > Skip silences: only at the start of a song* (`onlySkipBeginning`)
skips only the silence before a song's first sound.

TuneForge listens to the sound. After 0.2 s below about -60 dB, it moves the
song 0.25 s forward at a time, so at most a quarter second of music is lost
where the silence ends. It does nothing while the song loads, seeks or is
paused, or while YouTube Music is muted or at volume 0. See
[src/skip_silences.js](src/skip_silences.js).

### Playback speed (`plugins.playback-speed`)

Adds a speed button to the player bar, left of the volume, showing the speed
(for example *1.25x*). Turn it on in *Options > Plugins > Playback speed* (a restart
follows); off by default, as in the original.

* **Click:** the next speed of 0.5x, 0.75x, 1x, 1.25x, 1.5x, 1.75x and 2x.
* **Scroll wheel:** 0.05x faster or slower, from 0.25x to 4x.
* **Right-click:** back to 1x.

The pitch stays the same. The speed is kept from song to song until TuneForge
closes, as in the original. If you change it with YouTube Music's own speed
menu (on podcasts), the button follows. The original's slider in the song's
menu is replaced by this button. See [src/playback_speed.js](src/playback_speed.js).

### Taskbar media controls (`plugins.taskbar-mediacontrol`, Windows)

Adds *Previous*, *Play/Pause* and *Next* buttons to the window preview that
shows when you point at TuneForge's taskbar button. The middle button shows
what a click does (play while paused, pause while playing). Like the media
keys, the buttons control whichever tab played last. Off by default, as in the
original; turn it on in *Options > Plugins > Taskbar media controls (Windows)*, which
restarts TuneForge. Other systems have no such buttons, so there it does
nothing.

```json
"taskbar-mediacontrol": { "enabled": true }
```

### Scrobbling to Last.fm / ListenBrainz (`plugins.scrobbler`)

Adds what you listen to to your Last.fm and/or ListenBrainz history. As in
the original, a song counts once half of it has played (at most 4 minutes;
a radio tab's song, whose length is unknown, after 30 seconds),
and the current song shows as "now playing". Off by default.

```json
"scrobbler": { "enabled": true, "scrobbleOtherMedia": true,
               "alternativeTitles": true, "alternativeArtist": true,
               "scrobblers": { "lastfm": { "enabled": true },
                               "listenbrainz": { "enabled": false } } }
```

**Last.fm** needs an API account of your own, because the API key is not built
into TuneForge:

1. Create one at <https://www.last.fm/api/account/create> (the callback URL can
   stay empty).
2. Copy [.env.example](.env.example) to `.env` and fill in `LASTFM_API_KEY` and
   `LASTFM_SECRET`. TuneForge looks for `.env` next to `tuneforge.exe`, then in
   `%APPDATA%\tuneforge\`, then in the current folder. `.env` is git-ignored.
3. Start TuneForge. Last.fm's approval page opens in your browser. Approve it, and
   TuneForge keeps the resulting session key in the credential store, with a
   reference in config.json (`sessionKey`). Delete that key to sign in again.

**ListenBrainz** needs your user token from <https://listenbrainz.org/settings/>,
either as `LISTENBRAINZ_TOKEN` in `.env` (preferred) or as `token` in config.json
(as in the original), which TuneForge moves into the credential store.

Differences: no built-in API key; approval in your normal browser instead of a
pop-up window; scrobbles carry the time the song *started* (the original sent
"now"); ListenBrainz sees the client as TuneForge.

### Equalizer and visualizer (`plugins.equalizer`, `plugins.visualizer`)

Both are off by default, as in the original, and share one Web Audio graph
([src/audio.js](src/audio.js)): the player's sound goes through the equalizer's
filters, then to the speakers, and the visualizer reads a copy.

```json
"equalizer":  { "enabled": true, "presets": { "bass-booster": true },
                "filters": [ { "type": "peaking", "frequency": 1000, "Q": 1, "gain": -3 } ] },
"visualizer": { "enabled": true, "type": "vudio" }
```

* **Equalizer:** `filters` are Web Audio biquad filters (`type`: `lowshelf`,
  `highshelf`, `peaking`, `lowpass`, `highpass`, `bandpass`, `notch`, `allpass`;
  `frequency` in Hz, `Q`, `gain` in dB), applied in order. The `bass-booster`
  preset adds +12 dB below 80 Hz. Unlike the original, the filters are chained,
  so the song is not also played unfiltered next to them.
* **Visualizer** ([src/visualizer.js](src/visualizer.js)): drawn over the
  player. `"vudio"` draws frequency bars and `"wave"` draws the waveform. The
  original's third type, `"butterchurn"` (Milkdrop presets), needs a large
  WebGL library that is not included, so it draws bars. Drawing pauses while
  the music is paused or the window is hidden.

### Downloads (`plugins.downloader`)

With *Downloader (yt-dlp)* switched on (*Options > Plugins* or the settings window, then a
restart), *Options > Download* downloads the song that is playing:

* **Best audio only**: the best audio stream, preferring Opus, YouTube's best
  audio codec (`-f ba/b -S acodec:opus`). It is saved as **`.opus`** (only the
  container changes, nothing is re-encoded) or, with `audioFormat: "mp3"`, as
  **`.mp3`** (re-encoded at the best variable bit rate, `--audio-quality 0`);
* **Best video and audio**: sorted by resolution, frame rate, video codec,
  audio codec, then MP4/M4A as the tie-breaker
  (`-S res,fps,vcodec,acodec,ext:mp4:m4a`), and saved as **`.mp4`**, or
  **`.mkv`** when the codecs do not fit in an MP4 (`--merge-output-format
  mp4/mkv`; a single `.webm` is repackaged as `.mkv`). YouTube's best streams
  are usually AV1 or VP9 with Opus, which gives an `.mkv`;
* **Album or playlist: best audio only / best video and audio**: every song of
  the album or playlist the current song plays from (the page address's
  `list=`), after asking. The songs go into a folder named after it, numbered
  in order (`01 - Title [id].opus`); an unavailable song does not stop the rest,
  and the notice shows "song 3 of 25". Radios and mixes (endless lists YouTube
  makes up as they play) cannot be downloaded whole;
* **Cancel downloads**: stops the running download (yt-dlp and everything it
  started) and empties the queue; its partial files are deleted (an album's
  finished songs stay);
* **Open download folder**.

Both get the song's details written into the file: title, artist, album, genre
and date (`--embed-metadata`; the video description is left out), and the cover
as a JPEG (`--embed-thumbnail`), cropped square for audio like album art.

TuneForge runs [yt-dlp](https://github.com/yt-dlp/yt-dlp) in the background, with
[ffmpeg](https://ffmpeg.org) for the conversions, and shows the progress and
the result in a small notice in the page. **There is nothing to install:**
TuneForge fetches both on the first download and keeps them up to date
([src/tools.rs](src/tools.rs)):

| Tool | From | Kept in (Linux: `~/.local/share/tuneforge/...`) | Checked for updates |
|---|---|---|---|
| yt-dlp | yt-dlp's latest GitHub release (`yt-dlp.exe`, `yt-dlp_linux`, ...) | `%LOCALAPPDATA%\tuneforge\yt-dlp` | daily |
| ffmpeg + ffprobe | yt-dlp's [FFmpeg builds](https://github.com/yt-dlp/FFmpeg-Builds), which yt-dlp recommends (Windows: the 92 MB "shared" build; Linux: the static build) | `%LOCALAPPDATA%\tuneforge\ffmpeg` | monthly |

Each download is checked against the release's published SHA-256 checksums
before it is kept, and an update is unpacked next to the old copy and swapped
in only when complete. Without a network the existing copies are used. YouTube
changes often and an old yt-dlp soon stops working, which is why the tools are
fetched rather than built into TuneForge. A yt-dlp program set in the settings is
used instead of TuneForge's copy; if TuneForge's ffmpeg cannot be had, an installed one
is used, and with none, files are saved as YouTube serves them (often `.webm`)
and the result notice says so. The ffmpeg builds are GPL-licensed programs that
TuneForge runs; they are not part of TuneForge. Files are named
`Title [video id].ext` (videos: `Title [video id] (video).ext`); only the song is
downloaded, never the playlist it was played from. Downloads run one at a
time: asking for another while one runs adds it to a queue (the same song and
quality only once). Progress shows in the page notice, on the taskbar button and
in the tray tooltip.

| Setting (`plugins.downloader.`) | Default | Meaning |
|---|---|---|
| `enabled` | `false` | show *Options > Download* |
| `downloadFolder` | `""` | where files go; empty: your Downloads folder |
| `ytDlpPath` | `""` | your own yt-dlp program; empty: TuneForge's own copy (above) |
| `audioFormat` | `"opus"` | `"opus"` or `"mp3"`: the file type of *Best audio only* |
| `useSignIn` | `false` | download with the YouTube Music account signed in to TuneForge (see below) |

All four are set on the settings window's **Downloads** page (with *Choose
folder...* and *Choose program...*) and apply to the next download without a
restart. Downloading may go against YouTube's terms of service; it is up to you.

**Downloading with your sign-in** (`useSignIn`, off by default): age-restricted
songs only download for a signed-in account, and Premium audio may only be
offered to one. With the switch on, TuneForge reads the page's cookies for
`music.youtube.com` at the moment of the download, writes them in the
cookies.txt format to a file in its data folder (readable only by you), passes
it to yt-dlp with `--cookies`, and deletes it when yt-dlp finishes. Cookie files
of a download cut short by a crash or a forced close are deleted when TuneForge
starts or quits. Cookie values are never logged. yt-dlp's authors warn that
YouTube may flag or block accounts used with download tools, so only switch it
on for an account you are willing to risk. When YouTube asks to confirm your age
for a song, the download's notice says so: with the switch off it points to the
switch, and with it on it asks for a sign-in with an account verified as 18 or
older.

### The API (`plugins.api-server`)

Off by default. Set `"api-server": { "enabled": true }` and restart. It has the
original's paths, bodies and replies, so Stream Deck plugins, web remotes and
scripts written for pear-desktop work with it. The full route table is at the
top of [src/api_server.rs](src/api_server.rs). Besides the player controls, that
includes the **queue** (`GET`/`POST`/`PATCH`/`DELETE /api/v1/queue`,
`/queue/{index}`, `GET /queue/next`), **search** (`POST /api/v1/search`) and a
**WebSocket** feed (`/api/v1/ws`) that pushes `VIDEO_CHANGED`,
`PLAYER_STATE_CHANGED`, `POSITION_CHANGED`, `VOLUME_CHANGED`, `REPEAT_CHANGED`
and `SHUFFLE_CHANGED` as they happen. New in TuneForge: `GET /api/v1/song/cover` returns the
current song's cover image (`204` until it has been downloaded); `imageSrc` in `/song` still
has YouTube's URL.

```powershell
curl.exe -X POST http://127.0.0.1:26538/api/v1/toggle-play
curl.exe -X POST -H "Content-Type: application/json" -d '{\"seconds\":30}' http://127.0.0.1:26538/api/v1/seek-to
curl.exe http://127.0.0.1:26538/api/v1/song
curl.exe -o cover.jpg http://127.0.0.1:26538/api/v1/song/cover
curl.exe http://127.0.0.1:26538/api/v1/queue/next
```

| Setting | Default | Meaning |
|---|---|---|
| `hostname` | `"127.0.0.1"` | `"0.0.0.0"` lets other devices on your network connect |
| `port` | `26538` | |
| `authStrategy` | `"AUTH_AT_FIRST"` | `"NONE"` turns tokens off for everyone (not recommended off-PC) |
| `authorizedClients` | `[]` | client ids you approved; remove one to revoke its token |
| `secret` | random, created on first start | signs tokens; kept in the credential store; changing it revokes all of them |

**Tokens.** Programs on this PC need none. Anything else, such as a phone, a
Stream Deck on another PC, or a web page served from another site, must first
call `POST /auth/{some-name}`. TuneForge then asks you whether to allow it (Windows
shows a dialog; on other systems, add the name to `authorizedClients` by hand).
If you allow it, the reply is `{"accessToken": "..."}`. The client then sends
`Authorization: Bearer <token>` with each request, or `?token=<token>` on the
WebSocket. Without a valid token the reply is `401`.

How "this PC" is decided: the request comes from `127.0.0.1` / `::1` **and**
is not made by a website on another origin. Browsers mark such requests
with an `Origin` header, so a page you visit cannot control the player.

Queue and search are answered by the YouTube Music page itself. If the page
does not answer within 10 s (still loading, signed out), the reply is `504`.

### `youtubemusic://` links (optional)

Set `"registerProtocol": true` in `options` and start the release build once.
TuneForge then registers itself under `HKEY_CURRENT_USER\Software\Classes\youtubemusic`.
Setting it back to `false` removes that registration, but only if it still
points at TuneForge, so the original app's registration is never deleted.

It is off by default because the original YouTube Music app registers the same
scheme, and installing TuneForge should not take its links away. To register by
hand instead, save this as `youtubemusic.reg` (fix the path) and double-click it:

```reg
Windows Registry Editor Version 5.00

[HKEY_CURRENT_USER\Software\Classes\youtubemusic]
@="URL:youtubemusic"
"URL Protocol"=""

[HKEY_CURRENT_USER\Software\Classes\youtubemusic\shell\open\command]
@="\"C:\\path\\to\\tuneforge.exe\" \"%1\""
```

Then `start youtubemusic://next` or `start "youtubemusic://seekTo%2030"` controls the running app.

**On Linux**, TuneForge's launcher entry declares the scheme
(`MimeType=x-scheme-handler/youtubemusic;`) and `~/.config/mimeapps.list` gets
`x-scheme-handler/youtubemusic=tuneforge.desktop`. Turning the option off removes
that line, again only if it names TuneForge. Then `xdg-open youtubemusic://next`
controls the running app.

---

## 4. Differences from the original

How TuneForge's YouTube Music tab compares with pear-desktop. The other tabs
have no counterpart there.

**Ported:** window + size/position memory, resume-last-song, single instance,
tray (icon, tooltip with song, menu, click behaviour), media keys, song info
extraction, the whole REST + WebSocket API (player, queue, search, tokens),
`youtubemusic://` commands (including the queue ones) and registration, start at login,
the update check, the offline page, the hung/crashed page dialog, Premium-page
redirect to sign-in, proxy / disable-GPU / user-agent / always-on-top / custom title,
both ad blocker modes, zoom shortcuts (now also remembered across restarts),
precise volume (wheel, arrow keys, global shortcuts, remembered level), synced lyrics (LRCLib and YouTube Music providers), the video toggle, SponsorBlock, Discord Rich Presence, song notifications, taskbar media controls, playback speed, crossfade, skip silences, the mini player, the Last.fm/ListenBrainz scrobbler, the equalizer and the visualizer, the menu bar and custom CSS themes.

**Deliberately different** (each one is explained in a comment at the relevant code):

- WebView2 instead of a bundled Chromium, so the binary is a few MB instead of 230 MB.
- YouTube's security headers (CSP) are **not** stripped. wry's init scripts run
  regardless of CSP, but YouTube's *Trusted Types* rule still applies to them:
  `element.innerHTML = "..."` throws. So our scripts build HTML with
  `createElement` (see the note in src/video_toggle.js).
- Synced lyrics are searched in Rust instead of in the page, so no fetch proxy is needed.
- The API binds `127.0.0.1` by default (original: `0.0.0.0`), and programs on this PC
  need no token (original: every client needs one). Tokens are signed with a random
  secret instead of the current time. HTTPS (`useHttps`) is not ported.
- Queue and search requests time out after 10 s with `504` (original: wait forever).
- `youtubemusic://` registration is opt-in (`registerProtocol`); the original always registers.
- Updates come from this project's releases, not pear-desktop's. The offline page also
  retries when the connection comes back, and a crashed page offers Reload instead of Wait.
- Media keys are on by default, since WebView2 does not reliably receive them.
- Player state (volume/shuffle/repeat/like) is pushed to Rust when it changes and cached,
  rather than fetched with request/response IPC round-trips.
- `imageSrc` keeps YouTube's full URL (the original strips the query string after an HTTP
  HEAD check). Covers are downloaded once into `%LOCALAPPDATA%\tuneforge\covers`
  (`~/.cache/tuneforge/covers` on Linux, at most 200, least recently used removed first), only
  when the tray or the API is on.
- Separate config file (see §3).

**Not ported:** the other optional plugins, the visualizer's Butterchurn type, the API's HTTPS option and translations
(English only).

### Known quirks

- **Amazon Music and Spotify on Linux:** both protect their audio with
  Widevine, which WebKitGTK does not have, so their pages open but may not
  play. On Windows, WebView2 fetches Widevine itself (it is kept in
  `%LOCALAPPDATA%\tuneforge\webview\EBWebView\WidevineCdm`).

- **Seeburg 1000 shows "Your connection isn't private"**
  (`NET::ERR_CERTIFICATE_TRANSPARENCY_REQUIRED`) when the WebView2 runtime is
  too old to know the certificate log the site's certificate is in. Updating
  the WebView2 Runtime (or Edge) fixes it; TuneForge does not bypass
  certificate checks.

- **API volume:** `POST /volume` sets the slider, `GET /volume` returns the
  actual level. YouTube Music maps one to the other with a curve
  (50 → 20), and the original API behaves the same way.
- **Hard-killing the app** (Task Manager "End task" on a hung process) can
  leave WebView2 helper processes holding the profile folder, so the next start
  fails with `0x800700AA` ("resource in use"). Startup retries for 10 s, then
  offers to close those leftovers (only TuneForge's own, recognised by their profile
  folder) and try again. If even that fails, delete
  `%LOCALAPPDATA%\tuneforge\webview\EBWebView` (this signs you out).

---

## License

TuneForge is licensed under either of

* Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
* MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option. It is a port of pear-desktop, which is MIT-licensed; its
notice is kept in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
