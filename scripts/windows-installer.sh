#!/usr/bin/env bash
# Build the Windows installer from target/release/tuneforge.exe (run
# `cargo build --release` first). Run in Git Bash on Windows. Writes
# dist/tuneforge-<version>-setup-windows-x86_64.exe, with the version from
# Cargo.toml. Installs Inno Setup with Chocolatey if it is missing.
set -euo pipefail

version=$(grep -m1 '^version = ' Cargo.toml | cut -d '"' -f2)
iscc="/c/Program Files (x86)/Inno Setup 6/ISCC.exe"
if [ ! -x "$iscc" ]; then
    choco install innosetup --no-progress -y > /dev/null
fi
# Git Bash turns arguments that start with "/" into Windows paths; Inno
# Setup's "/DAppVersion=..." must reach it unchanged.
MSYS_NO_PATHCONV=1 "$iscc" "/DAppVersion=$version" packaging/windows/tuneforge.iss
