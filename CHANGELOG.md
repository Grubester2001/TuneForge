# Changelog

## [Unreleased]

### Changed

- Renamed the project from `ai_youtube_music` to `perry`. The executable is now `perry.exe`.
- Settings and WebView2 data now live in `%APPDATA%\perry` and `%LOCALAPPDATA%\perry`.

### Added

- On first start, the old `ai_youtube_music` config and WebView2 folders are moved to the new
  `perry` folders, so settings and the Google sign-in carry over. An existing `perry` folder is
  never overwritten.
