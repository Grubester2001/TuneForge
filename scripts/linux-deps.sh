#!/usr/bin/env bash
# Install the libraries perry builds against on Ubuntu / Debian:
# WebKitGTK (the web view), GTK 3 (window, menus, dialogs) and the
# AppIndicator library (tray icon).
#
#   ./scripts/linux-deps.sh          for this machine's architecture
#   ./scripts/linux-deps.sh arm64    64-bit ARM versions plus the cross
#                                    compiler, for scripts/cross-build-arm64.sh
#                                    on an x86-64 machine (Ubuntu only)
set -euo pipefail

packages=(libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev)
sudo=$([ "$(id -u)" -eq 0 ] && echo "" || echo sudo)

if [ "${1:-}" != arm64 ]; then
    $sudo apt-get update
    $sudo apt-get install -y --no-install-recommends "${packages[@]}"
    exit 0
fi

# Ubuntu serves ARM packages from ports.ubuntu.com, not the usual mirror, so
# the usual sources are limited to amd64 and a ports source is added.
codename=$(. /etc/os-release && echo "$VERSION_CODENAME")
sources=/etc/apt/sources.list.d/ubuntu.sources
if ! grep -q '^Architectures:' "$sources"; then
    $sudo sed -i '/^Types:/a Architectures: amd64' "$sources"
fi
$sudo tee /etc/apt/sources.list.d/ubuntu-ports-arm64.sources > /dev/null <<EOF
Types: deb
URIs: http://ports.ubuntu.com/ubuntu-ports
Suites: $codename $codename-updates $codename-security
Components: main universe
Architectures: arm64
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
EOF
$sudo dpkg --add-architecture arm64
$sudo apt-get update
# `name:arm64` asks for the ARM build of each package.
$sudo apt-get install -y --no-install-recommends gcc-aarch64-linux-gnu "${packages[@]/%/:arm64}"
