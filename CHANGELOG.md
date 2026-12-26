# Changelog

## [Unreleased]

## [2.1.0] - 2026-12-26

A Jellyfin player in the spirit of Finamp (queue, playlists, favourites, downloads for offline
listening, gapless playback, lyrics, several server addresses and a now-playing screen); Amazon
Music and Spotify tabs; tabs you can reorder; and a tidier menu bar.

### Added

- **Jellyfin now-playing screen**: click the cover or the title in the player bar to see the
  song large, as in Finamp: the album's cover over a blurred copy of it, the title, artist and
  album (links to their pages), the heart, the song menu and the controls. The arrow at the top
  left, or Escape, goes back to the page it was opened from. The queue and lyrics buttons now
  also go back to that page when clicked again, instead of to *Albums*.
- **Jellyfin lyrics, server addresses and quality**: a lyrics view (synced lyrics light up as the
  song plays, and a click plays from a line; kept with downloads). *Settings* (the user name)
  takes several addresses for the server, tried in order at each start, so the same sign-in
  works at home and over Tailscale; only an address that answers as the signed-in server is
  used. It also sets the streaming and download quality (original, or 320 to 96 kbit/s) and the
  format songs are converted to (MP3, AAC or Opus).
- **Jellyfin downloads and gapless playback**: *Download* in the menu of a song, album,
  playlist or artist keeps the songs and their covers in the page's storage, to play without the
  server. A *Downloads* page lists them with their size, *Play*, *Shuffle* and *Remove all*, and
  is offered when the server cannot be reached. Downloaded songs play from the download. The next
  song now loads before the current one ends and starts the moment it does.
- **Jellyfin queue, playlists, genres and favourites**: the Jellyfin tab gains *Playlists*,
  *Genres* and *Favourites*; playlist and genre pages; a heart on every song, album and artist;
  a song menu (also on right-click) with *Play next*, *Add to queue*, *Instant mix*, *Add to
  playlist...* (including a new playlist), *Go to album* and *Go to artist*; a queue page to
  jump to, reorder (by dragging), remove and clear songs; shuffle and repeat (all or one song)
  in the player bar. The queue is kept between starts and comes back paused.
- **Jellyfin player** (the *Jellyfin* tab), in the spirit of Finamp: sign in to your Jellyfin
  server, browse albums and artists, search, open an album or artist page, and play with *Play*,
  *Shuffle* or a click on a song. The player bar has previous / play-pause / next, seeking and
  the volume, and the server is told what plays. The tray, media keys, OS media controls,
  Discord and the scrobbler follow it like the other tabs. The access token is kept in the OS
  credential store; the password is only sent to the server.
- The OS media controls can seek in the Jellyfin player (the other station tabs cannot seek).
- **Reorder the tabs**: *Settings > Tabs* lists the menu bar's tabs in order, with *Up* and
  *Down* to move each one (saved as `tabs.order`; applies after a restart).
- **Amazon Music and Spotify tabs**, next to the radio tabs. TuneForge reads what plays, the
  cover and the play state from the page's media session, and the tray, media keys, OS media
  controls, Discord and the scrobbler follow them as they do the other tabs. Sign in inside the
  tab with the site's own email sign-in. On Linux they may not play, since WebKitGTK lacks the
  Widevine DRM both use. *Settings > Tabs* hides them.

### Changed

- The menu bar holds only the site tabs and **Options**: *Plugins*, *View*, *Navigation*,
  *Download* and *About* are now submenus of Options, so the tabs are no longer crowded out.

- When YouTube asks to confirm your age for a download (explicit or age-restricted songs), the
  notice now says what to do instead of showing yt-dlp's error: turn on *Settings > Downloads >
  Download with my YouTube Music sign-in*, or, with it on, sign in with an account verified as
  18 or older.

### Fixed

- The Jellyfin tab fits a narrow window without a sideways scrollbar: below about 850 px the
  search, the user name and *Sign out* move below the links, below 720 px the player bar puts
  the controls on a second row, and the now-playing screen's cover is sized to the space left
  under the header.

## [2.0.0] - 2026-12-17

Notifications, taskbar buttons, playback speed, crossfade, silence skipping and a mini player;
secrets in the system's credential store; a smaller release binary; and Debian and Ubuntu
packages.

### Added

- **Debian and Ubuntu packages**: each release now has a `.deb` for x86-64 and ARM64
  (`sudo apt install ./tuneforge_<version>-1_amd64.deb`), with TuneForge in `/usr/bin`, its
  launcher entry and icon, and the libraries it needs as dependencies. CI builds and
  installs it, and runs the smoke test on the installed copy.
- An end-to-end smoke test in CI ([scripts/smoke-test.sh](scripts/smoke-test.sh)): on Linux
  x86-64 and ARM64, the release build is started under Xvfb on the iHeartRadio tab with a
  song's page open in YouTube Music. The test requires the app to keep running, its local
  API to answer and the station page's script to report in, then checks that the station
  reports what it plays and that YouTube Music lists and plays the song (warnings in CI,
  where the sites block many machines). A failed run saves a screenshot.
- **Notifications plugin** (*Plugins > Notifications*, off by default): a notification with
  the title, artist, album and cover when a song starts, on YouTube Music and on the station
  tabs. *Notifications: also when playback resumes* also announces a song that plays again
  after a pause, and `urgency` (low, normal, critical) is read from config.json. On Windows the
  toasts carry TuneForge's name and icon, registered for the current user and removed by the
  uninstaller.
- **Taskbar media controls** (*Plugins > Taskbar media controls (Windows)*, off by default):
  previous, play/pause and next buttons in the taskbar's window preview. They control the tab
  that played last, and the middle button shows play or pause.
- **Playback speed** (*Plugins > Playback speed*, off by default): a speed button in the player
  bar. Click for the next of 0.5x to 2x, scroll for 0.05x steps (0.25x to 4x), right-click for
  1x. The pitch is kept, and the speed lasts from song to song.
- **Crossfade** (*Plugins > Crossfade (fade between songs)*, off by default): each song fades out
  over its last 5 seconds and the next fades in over 1.5 seconds (`fadeInDuration`,
  `fadeOutDuration`, `fadeScaling` linear or logarithmic). YouTube Music plays one song at a time,
  so the songs fade rather than overlap.
- **Skip silences** (*Plugins > Skip silences*, off by default): silent parts of a song are
  jumped over in 0.25-second steps; *only at the start of a song* limits it to the lead-in.
- **Mini player** (*View > Mini player*): a small always-on-top window with the cover, title,
  artist, progress and previous / play-pause / next, for the tab that played last (YouTube Music
  or a station). It remembers its place and size (`plugins.picture-in-picture`), follows the
  colour theme, and zooms with Ctrl+scroll.

### Changed

- A smaller, faster release binary: the release build is optimized as one unit (full
  link-time optimization, one code generation unit) and a panic ends the program at once
  instead of unwinding, so `tuneforge.exe` is 12.9 MB instead of 19.1 MB. A panic is still
  written to the log file before the program ends. CI reports the binary's size and start-up
  time in each run's summary and fails if it outgrows its budget (14 MB on Windows, 21 MB
  on Linux x86-64, 18 MB on Linux ARM64).
- `tuneforge --version` prints the version and exits.

### Fixed

- With a station tab open, or TuneForge started on one, YouTube Music could not start a song
  (from the media keys, the tray, the taskbar or the API) until its tab was shown: it stayed
  "buffering", because the hidden page did not load new songs. On Windows, YouTube Music now
  stays shown under the station view, which covers it.

### Security

- Secrets are no longer stored in config.json. The API server's signing key, the Last.fm
  session key and the ListenBrainz token are kept in Windows Credential Manager (the Secret
  Service on Linux), and config.json holds only a `vault:` reference. Existing ones are moved
  there at the first save; without a credential store they stay in the file.

## [1.3.0] - 2026-12-15

Radio tabs: **Pandora**, **iHeartRadio** and **Seeburg 1000** next to YouTube Music.

### Added

- **Pandora, iHeartRadio and Seeburg 1000 tabs** in the menu bar, next to YouTube Music, with
  the page script from StreamForge. The last tab and each station's last page are reopened on
  the next start, and *Settings > Tabs* hides tabs you don't use.
- One thing plays at a time: starting a station pauses YouTube Music, and starting YouTube Music
  stops the station, unless *Settings > Tabs > Let YouTube Music and a station play at the same
  time* is on.
- The tray (with the cover), the media keys, the OS media controls, Discord and the scrobbler
  follow whichever tab played last. A station's cover is the picture its page gives the media
  session (Pandora, iHeartRadio). Only songs with a named artist are scrobbled, never a
  station's own name, after 30 seconds since radio pages do not give a song's length. Discord's
  button names the station (*Listen on iHeartRadio*).
- Station tabs keep to the stations' own sites: other links and pop-ups open in the default
  browser, and a pop-up to a station page loads in the tab. The Download menu is greyed out
  while a station is shown, since it downloads YouTube Music's song.
- iHeartRadio's track is read from the page's media session when the player bar has no title
  link (live stations without a page of their own).

### Known issues

- Seeburg 1000 can show "Your connection isn't private"
  (`NET::ERR_CERTIFICATE_TRANSPARENCY_REQUIRED`) with an out-of-date WebView2 Runtime; updating
  it fixes this.
- The tabs are untested on Linux, where Pandora and iHeartRadio may need DRM that WebKitGTK
  lacks.

### Changed

- Releases no longer carry a copy of the Windows installer under perry's old name; it was removed
  from the 1.2.0 release too.
- The repository moved to `Grubester2001/TuneForge` with the GitHub account's new name: the update
  check, `Cargo.toml` and the installer's links use it.

## [1.2.0] - 2026-12-14

perry is now **TuneForge**, with its own icon.

### Changed

- Renamed the project from `perry` to TuneForge. The executable is now `tuneforge.exe`
  (`tuneforge` on Linux), the GitHub repository `BrandonG2001/TuneForge` (old links redirect).
- Settings, the WebView2 data, logs and the fetched yt-dlp and ffmpeg live in `tuneforge`
  folders (`%APPDATA%\tuneforge`, `%LOCALAPPDATA%\tuneforge`; Linux `~/.config/tuneforge`,
  `~/.local/share/tuneforge`). On the first start the `perry` folders, or else the older
  `ai_youtube_music` ones, are moved there, so settings and the Google sign-in carry over.
  The cover cache starts empty in its new folder.
- New icons from the TuneForge artwork (`assets/TuneForge.png`): the rounded-square design for
  the exe, window, settings window and Linux launcher; the round play-button design for the tray,
  dimmed while paused.
- The Windows installer keeps the old AppId, so it upgrades a perry install: it installs into
  `%LOCALAPPDATA%\Programs\tuneforge`, removes `Programs\perry` with its shortcuts, and drops
  perry's start-at-login entry. perry 1.1's update check offers *Download* (not *Install now*)
  for this release; run the TuneForge installer from the release page.
- On Linux, the old `perry.desktop` launcher entry and autostart entry are not removed
  automatically; delete them from `~/.local/share/applications` and `~/.config/autostart`.
- CI and release workflows use the Node.js 24 versions of GitHub's actions (`checkout@v7`,
  `setup-node@v7`, `cache@v6`, `upload-artifact@v7`, `download-artifact@v8`); the Node.js 20
  ones are deprecated.

## [1.1.0] - 2026-12-03

Downloads grow up: whole albums and playlists, a queue you can cancel, progress on the taskbar
and tray, and optional sign-in for age-restricted songs. Updates install from the app, a log
file records problems, Linux gets the offline page, crash dialog, remembered zoom and the
filter-list ad blocker, and the settings window edits the API server, SponsorBlock, lyrics and
scrobbler.

### Changed

- perry's yt-dlp and ffmpeg downloads are written straight to disk and hashed as they arrive, instead
  of being held in memory (the ffmpeg build is 92 MB); archives are unpacked from that file.
  `http::Fetch` streams (`get_into`); `get` stays for small files.

### Added

- Settings window: the details of four plugins, in a section under each switch on the Plugins
  page: the API server's address, port, approval rule and approved programs; SponsorBlock's
  categories; synced lyrics' search, time codes, placeholder and line effect; and the scrobbler's
  services, Last.fm sign-out, ListenBrainz token (hidden) and rules. One generic
  `edit_plugin` replaces the downloader-only helper. eframe's `system_fonts` feature is on, so
  characters egui's font lacks (the lyrics placeholder "♪") are drawn with a system font.
- Linux: the ad blocker's "With blocklists" mode. The lists are converted to WebKit
  content-blocker rules (`blocklist::content_rules`, on a second thread while the engine is
  built), cached as `tb-rules.json` next to the engine, and compiled by WebKitGTK's
  `UserContentFilterStore`, which keeps the compiled filter; unchanged rules reuse it.
  Rules from `additionalBlockLists` are stored under their own name, so they never replace the
  cached ones. `blocklist::load` now returns `Loaded` (engine plus rules).
- Linux: the offline page and the crash / unresponsive dialog (WebKitGTK's `load-failed`,
  `web-process-terminated` and responsiveness signals), and the page zoom is remembered
  (`zoom_level`). A failed load reports its own address, so Retry returns to it.
- Updates install from the app: a copy installed with the installer is offered *Install now*,
  which downloads the release's installer, checks it against `SHA256SUMS.txt` (the same verified,
  streamed download the tools use, now `tools::download_verified`), runs it silently and quits;
  the installer starts the new perry. Portable copies and Linux keep *Download*.
- Whole albums and playlists (*Download > Album or playlist*): every song of the list the current
  song plays from, after a confirmation, into a folder named after it with numbered files;
  unavailable songs are skipped (`-i`), progress shows "song 3 of 25", and cancelling keeps the
  finished songs. Radios and mixes are refused.
- A download queue: downloads asked for while one runs wait their turn (one at a time, the same
  song and quality once), with progress in the page notice, on the taskbar button and in the tray
  tooltip. *Download > Cancel downloads* stops the running one, with every process yt-dlp
  started (`taskkill /T` on Windows, its process group on Linux), deletes its partial files and
  empties the queue.
- Downloads can use the YouTube Music sign-in (`useSignIn`, off by default, with a warning on the
  Downloads page that YouTube may flag accounts used with download tools), so age-restricted songs
  download. The page's cookies for music.youtube.com (WebView2 or WebKitGTK cookie manager) are
  written as cookies.txt to a file only the user can read, passed to yt-dlp with `--cookies` and
  deleted afterwards; leftovers of a crash are removed at start and quit; values are secrets
  (`secrecy`) and never logged.
- Downloads carry the song's details: title, artist, album, genre and date, and the cover as a
  JPEG, cropped square for audio files (`--embed-metadata --embed-thumbnail`; the video's
  description is left out).
- A log file for release builds, which have no console: stderr (every message, and panics) goes
  through a pipe to `perry.log` in `%LOCALAPPDATA%\perry\logs` (Linux:
  `~/.local/share/perry/logs`), each line with a UTC timestamp, rotated at 2 MB with one older
  file kept. The settings window logs to `settings.log`. *About > Open log folder* opens it.

## [1.0.0] - 2026-12-02

The first stable release. It adds downloads: the current song as Opus or MP3 audio, or as MP4
or MKV video, with yt-dlp and ffmpeg fetched and kept up to date by perry itself.

### Added

- Downloads with yt-dlp (`plugins.downloader`, "Downloader (yt-dlp)" in the Plugins menu): a
  Download menu saves the current song as the best audio only or the best video and audio, with
  progress and the result shown in a notice in the page. The download folder and the yt-dlp
  program are set on the settings window's new Downloads page and need no restart.
- Download formats: audio is saved as `.opus` (no re-encoding) or `.mp3` (`audioFormat`, chosen
  on the Downloads page), and video as `.mp4`, or `.mkv` when the codecs do not fit, instead of
  `.webm`. yt-dlp sorts formats by resolution, frame rate, video and audio codec, preferring
  Opus audio and MP4/M4A as the tie-breaker. Without ffmpeg the files are saved as served, and
  the notice says so.
- yt-dlp needs no separate install: perry fetches the official build for the system from
  yt-dlp's latest release on the first download, checks it against the published SHA-256
  checksums, keeps it in its data folder and looks for a newer release at most once a day.
  A program set in Settings > Downloads is used instead. The uninstaller removes perry's copy.
- ffmpeg needs no separate install either: perry fetches yt-dlp's FFmpeg build for the system
  (Windows: the 92 MB "shared" zip; Linux: the static tar.xz), checks its SHA-256, keeps only
  its `bin` folder in `perryfmpeg`, passes it to yt-dlp with `--ffmpeg-location`, and checks
  for a newer build monthly. An installed ffmpeg is the fallback. yt-dlp and ffmpeg share one
  "managed tool" module (`tools.rs`, formerly `ytdlp.rs`); updates are unpacked into a staging
  folder and swapped in only when complete.
- One "download a URL" interface (`http::Fetch`) for covers and yt-dlp.
- The settings window's file and folder dialogs are shared (`pickers`, `rfd` on Windows, GTK on
  Linux), and its text settings use one helper.

## [0.1.0] - 2026-12-01

The first release.

### Changed

- Dialogs are shared by Windows and Linux (`rfd` on Windows, GTK on Linux) instead of being
  Windows-only.
- Menu labels are defined once (`MenuAction::label`) and shared by the menu bar and the settings
  window. `Config::save` uses a temporary file per process.
- The page reports volume, shuffle, repeat, like and fullscreen changes as they happen (a
  `MutationObserver` on the player bar and the video's `volumechange`), instead of being polled
  every second. The API and the WebSocket feed see changes at once, and an idle app does less
  work; a 30-second check remains as a safety net.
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
- The API server runs on `axum` + `tokio` instead of `tiny_http`, so slow page requests (queue,
  search) no longer hold up other clients, and WebSocket clients are served alongside HTTP.
- API: programs on this PC still need no token, but requests from the network, or from web
  pages of other sites, now need one (see "API tokens" below).
- API: CORS headers (any origin, plus `Access-Control-Allow-Private-Network`) like the original,
  so browser-based remotes can call it.

### Added

- Linux support (x86-64 and ARM64): the window and menu bar (WebKitGTK and GTK), dialogs, the
  tray menu, the settings window, MPRIS media controls and media keys, and a launcher entry with
  the icon that also handles `youtubemusic://` links (`~/.local/share/applications`,
  `mimeapps.list`).
- Licenses: MIT or Apache-2.0 at your option (`LICENSE-MIT`, `LICENSE-APACHE`), and
  pear-desktop's MIT notice in `THIRD_PARTY_NOTICES.md`.
- GitHub Actions: CI on Windows and Ubuntu x86-64 and ARM64 (format, clippy, tests, docs, release
  build), the page-script tests, and benchmarks compared with `main`. Pushing a `v*`
  tag publishes a release with a Windows zip and installer and Linux x86-64 and ARM64 tarballs.
- Windows installer (Inno Setup, per user, no administrator prompt).
- Settings window (*Options > Settings...*, or `perry --settings`): every menu setting plus the
  window title, custom CSS files and proxy, in the app's colour theme, zoomable with Ctrl+scroll.
  It edits config.json, which perry applies live, and offers one *Restart perry now* for
  changes that need a restart instead of a dialog per change.
- Song covers are downloaded once and cached on disk (at most 200, least recently used removed
  first). The tray menu now starts with the song playing and its cover (click it to show the
  window), and the API serves the cover at `GET /api/v1/song/cover`.
- OS media controls (`options.systemMediaControls`, on by default, also in the Options menu):
  perry appears in the Windows volume flyout and lock screen (SMTC; MPRIS on Linux) with the
  song, cover, play state and position, and its play/pause, next, previous and seek buttons
  work. Chromium's own entry for the page is switched off, so the song is listed once.
- config.json is watched while perry runs: hand edits are applied at once where possible (theme,
  custom CSS, always on top, window title, start at login, link handler) and otherwise offer a
  restart. perry's own saves and half-written files are recognised and skipped.
- If the WebView2 profile is still locked after the start-up retries (`0x800700AA`, leftovers of
  a force-closed perry), a dialog offers to close perry's own leftover WebView2 processes and
  try again. Start-up failures are also shown in a dialog now, since release builds have no
  console.
- A menu bar like the original's: Plugins (a switch per plugin and the main sub-options),
  Options (auto-update, resume, theme, always on top, start at login, link handler, tray,
  advanced), View, Navigation and About. Changes that need a restart ask "Restart now / Later"
  (or restart by themselves with `restartOnConfigChanges`).
- Colour schemes (`options.colorTheme`: dark, light, dark blue, gray) that also restyle the
  window frame and menu bar, and the original's custom CSS themes (`options.themes`, import and
  remove from the menu). Theme changes apply without a restart.
- Equalizer (`plugins.equalizer`: `filters`, `presets.bass-booster`) and visualizer
  (`plugins.visualizer`: `"vudio"` bars or `"wave"`) on a shared Web Audio graph. Filters are
  chained rather than mixed with the unfiltered sound; Butterchurn is not included.
- Synced lyrics: YouTube Music's own lyrics as a second provider, used when LRCLib has none
  (or only plain text). The requests go straight to `music.youtube.com`, anonymously, not
  through the original's third-party proxy.
- Precise volume: Arrow Up / Arrow Down (`arrowsShortcut`), system-wide volume shortcuts
  (`globalShortcuts`, Electron accelerator syntax) and a remembered volume (`savedVolume`),
  as in the original. The media keys and these shortcuts share one registration
  (`media_keys::GlobalKeys`).
- Scrobbler plugin (`plugins.scrobbler`, the original's keys and timing): Last.fm and
  ListenBrainz "now playing" and scrobbles. The Last.fm API key and secret are read from
  `.env` (`LASTFM_API_KEY`, `LASTFM_SECRET`, see `.env.example`) instead of being built in;
  approval happens in the browser and the session key is saved in config.json.
  `LISTENBRAINZ_TOKEN` can also come from `.env`. Secrets are held in `secrecy` types.
- Discord Rich Presence (`plugins.discord`, the original's keys and defaults, plus `clientId`):
  "Listening to" with title, artist, album art, progress and a "Play on YouTube Music" button,
  over Discord's local IPC. Auto-reconnects every 5 s, throttles progress to every 15 s, and
  clears the status after a long pause. `hideGitHubButton` defaults to `true`.
- SponsorBlock plugin (`plugins.sponsorblock`, same keys and defaults as the original): looks
  up a song's segments when it starts, merges overlapping ones, and skips them during
  playback. Segments are tied to their video, so a late answer never affects the next song.
- Ad blocker "With blocklists" mode: blocks ad and tracker requests with the original's
  uBlock Origin-style filter lists (Brave's `adblock` engine via WebView2's request events),
  honouring `cache`, `additionalBlockLists` and `disableDefaultLists`. The engine is cached in
  `tb-engine.bin` and rebuilt weekly. "In player" pruning runs in this mode too.
- `options.startAtLogin` (the original's key): start perry when you sign in.
- `options.registerProtocol` (new, off by default): register perry as the `youtubemusic://`
  handler for the current user on Windows; turning it off removes only perry's own registration.
- Update check (`options.autoUpdates`, on by default, release builds only): 2 s after start,
  look for a newer GitHub release of this project and offer OK / Download / Disable updates.
- "Cannot load YouTube Music" page when the main page fails to load, with Retry, which also
  retries by itself when the connection comes back.
- A dialog when the page hangs (Wait / Relaunch / Quit), crashes (Reload / Relaunch / Quit) or
  WebView2 stops (Relaunch / Quit).
- An application manifest (Common Controls v6), so dialogs can have their own button labels.
- API queue routes, as in the original: `GET /api/v1/queue` (and `/queue-info`),
  `GET /queue/next`, `POST /queue` (add, at the end or after the playing song), `PATCH /queue`
  (play an index), `DELETE /queue` (clear), `PATCH /queue/{index}` (move) and
  `DELETE /queue/{index}` (remove). The matching `youtubemusic://` commands (`addSongToQueue`,
  `moveSongInQueue`, `removeSongFromQueue`, `setQueueIndex`, `clearQueue`) work too.
- API search: `POST /api/v1/search` with `query`, `params` and `continuation`, answered with
  YouTube Music's own search results.
- API WebSocket feed at `/api/v1/ws`: `PLAYER_INFO` on connect, then `VIDEO_CHANGED`,
  `PLAYER_STATE_CHANGED`, `POSITION_CHANGED`, `VOLUME_CHANGED`, `REPEAT_CHANGED` and
  `SHUFFLE_CHANGED` as they happen.
- API tokens: `POST /auth/{id}` asks you (a dialog on Windows) whether to allow a client, then
  returns an HS256 `accessToken`, sent as `Authorization: Bearer` or `?token=`. Approved ids are
  kept in `authorizedClients`; `authStrategy: "NONE"` turns tokens off. The signing `secret` is
  generated randomly on first start.
- On first start, the old `ai_youtube_music` config and WebView2 folders are moved to the new
  `perry` folders, so settings and the Google sign-in carry over. An existing `perry` folder is
  never overwritten.
- Unit tests for the API routes (including queue, search, auth and the WebSocket, over a real
  socket), window geometry and save debouncing, the tray menu and tooltip, single-instance
  handoff, media keys, bridge messages, lyrics search (with fake LRCLib and YouTube Music
  servers), browser switches, the release check, the offline page, the `youtubemusic://`
  registry entries (against a scratch key), the filter-list engine, SponsorBlock, Discord and
  the scrobbler (against fakes), the equalizer presets, the menu settings, the themes,
  profile-lock recovery, config reloading, the media controls, the cover cache and the settings
  window (driven through its UI with `egui_kittest`) and the Linux launcher entry: 211 tests
  in total, up from 32.
- Criterion benchmarks (`cargo bench`) for player-response parsing, title clean-up, LRC parsing
  and lyrics matching.
- Doc comments on every public item, enforced with the `missing_docs` lint.
- Tests for the injected page scripts (`npm test`, 81 tests under `tests/js/`): ad stripping
  and the `ytInitialPlayerResponse` traps, every bridge command and message, lyrics rendering,
  highlighting, auto-scroll and seeking, wheel volume and its overlay, every video-toggle
  mode, and the queue commands and page requests. They run in jsdom with a fake clock; jsdom is
  a dev-only dependency.
