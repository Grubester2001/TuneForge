#!/usr/bin/env bash
# Install the libraries TuneForge builds against on Ubuntu / Debian (x86-64 or
# ARM64): WebKitGTK (the web view), GTK 3 (window, menus, dialogs) and the
# AppIndicator library (tray icon).
set -euo pipefail

packages=(libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev)
sudo=$([ "$(id -u)" -eq 0 ] && echo "" || echo sudo)

$sudo apt-get update
$sudo apt-get install -y --no-install-recommends "${packages[@]}"
