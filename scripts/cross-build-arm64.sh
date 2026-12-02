#!/usr/bin/env bash
# Build perry for 64-bit ARM Linux (aarch64) on an x86-64 Linux machine.
# Needs the ARM libraries and compiler: ./scripts/linux-deps.sh arm64
# Extra arguments go to cargo. The binary lands in
# target/aarch64-unknown-linux-gnu/release/perry.
set -euo pipefail

target=aarch64-unknown-linux-gnu
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc
# Find the ARM libraries' pkg-config files, not this machine's.
export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_LIBDIR=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig

rustup target add "$target"
cargo build --release --target "$target" "$@"
