#!/usr/bin/env bash
# End-to-end smoke test (Linux): start TuneForge on a song's page and check,
# through its local API server, that the page loads and reports the song.
#
#   scripts/smoke-test.sh <binary>
#
# The app gets an empty home folder of its own (a fresh config.json, no
# sign-in), runs under Xvfb when there is no display, and
# in a D-Bus session of its own (tray, notifications, media controls). The
# test passes when `GET /api/v1/song` names the song within TIMEOUT seconds
# (default 120) and the app is still running. What the app logged is printed
# at the end; on a failure, the screen is saved to SCREENSHOT (a PNG path, if
# set; needs ImageMagick's `import`).
set -euo pipefail

binary=$(realpath "${1:?usage: smoke-test.sh <binary>}")
timeout=${TIMEOUT:-120}
port=${PORT:-26538}
# A long-lived music video that YouTube Music plays without signing in.
video_id=dQw4w9WgXcQ

work=$(mktemp -d)
export HOME=$work/home
export XDG_CONFIG_HOME=$work/config XDG_DATA_HOME=$work/data XDG_CACHE_HOME=$work/cache
export XDG_RUNTIME_DIR=$work/run
mkdir -p "$HOME" "$XDG_CONFIG_HOME/tuneforge" "$XDG_DATA_HOME" "$XDG_CACHE_HOME"
mkdir -m 700 "$XDG_RUNTIME_DIR"
cat > "$XDG_CONFIG_HOME/tuneforge/config.json" <<EOF
{
  "url": "https://music.youtube.com/watch?v=$video_id",
  "options": { "resumeOnStart": true },
  "plugins": {
    "api-server": { "enabled": true, "hostname": "127.0.0.1", "port": $port }
  }
}
EOF

display=()
if [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
    display=(xvfb-run --auto-servernum --server-args="-screen 0 1280x800x24")
fi
# `setsid` starts a process group of its own, so the app and everything it
# started (Xvfb, D-Bus, WebKit's processes) can be stopped together. The
# display it runs on is written down first, for the screenshot.
# shellcheck disable=SC2016 # `$DISPLAY` is expanded by the inner shell.
setsid "${display[@]}" bash -c 'echo "$DISPLAY ${XAUTHORITY:-}" > "$1"; shift; exec "$@"' \
    _ "$work/display" dbus-run-session -- "$binary" > "$work/output.txt" 2>&1 &
app=$!

finish() {
    local status=$?
    if [ "$status" -ne 0 ] && [ -n "${SCREENSHOT:-}" ] && [ -s "$work/display" ]; then
        read -r shot_display shot_auth < "$work/display"
        XAUTHORITY=$shot_auth import -display "$shot_display" -window root "$SCREENSHOT" ||
            true
    fi
    kill -TERM -- "-$app" 2> /dev/null || true
    wait "$app" 2> /dev/null || true
    echo "---- what TuneForge logged ----"
    # Debug builds log to the console, release builds to a file.
    cat "$work/output.txt" "$XDG_DATA_HOME"/tuneforge/logs/*.log 2> /dev/null || true
    # The document portal (started through D-Bus) may still hold a folder.
    rm -rf "$work" 2> /dev/null || true
}
trap finish EXIT

started=$SECONDS
song=""
until [[ $song == *"\"videoId\":\"$video_id\""* ]]; do
    if ! kill -0 "$app" 2> /dev/null; then
        echo "::error::TuneForge exited before it reported a song."
        exit 1
    fi
    if (( SECONDS - started >= timeout )); then
        echo "::error::No song reported within ${timeout}s (last answer: '${song}')."
        exit 1
    fi
    sleep 2
    # 204 (nothing playing yet) gives an empty answer; no server yet, none.
    song=$(curl --silent --fail "http://127.0.0.1:$port/api/v1/song" || true)
done

field() {
    grep -o "\"$1\":\"[^\"]*\"" <<< "$song" | head -1 | cut -d '"' -f4
}
title=$(field title)
artist=$(field artist)
if [ -z "$title" ]; then
    echo "::error::The song was reported without a title: $song"
    exit 1
fi
report="Smoke test passed in $((SECONDS - started)) s: '$title' by '$artist' ($video_id)."
echo "$report"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    echo "$report" >> "$GITHUB_STEP_SUMMARY"
fi
