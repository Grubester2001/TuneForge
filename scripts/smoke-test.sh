#!/usr/bin/env bash
# End-to-end smoke test (Linux): start TuneForge on a song's page and check,
# through its local API server, that the page loads and shows the song.
#
#   scripts/smoke-test.sh <binary>
#
# The app gets an empty home folder of its own (a fresh config.json, no
# sign-in), runs under Xvfb when there is no display, and in a D-Bus session
# of its own (tray, notifications, media controls). The test passes when
# `GET /api/v1/queue`, which asks the page, lists the song within TIMEOUT
# seconds (default 120) and the app is still running. Whether the song is
# then reported as playing (`GET /api/v1/song`, within SONG_TIMEOUT, default
# 20) is reported but not required: YouTube's bot check stops playback on CI
# machines. What the app logged is printed at the end; on a failure, the
# screen is saved to SCREENSHOT (a PNG path, if set; needs ImageMagick).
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
answer=""
# Ask `/api/v1/<route>` every 2 s, for up to <seconds>, until its answer (in
# `answer`) names the song. Fails (returns 1) if it never does; stops the
# test if TuneForge has exited.
wait_for() {
    local route=$1 limit=$2 since=$SECONDS
    answer=""
    until [[ $answer == *"\"videoId\":\"$video_id\""* ]]; do
        if ! kill -0 "$app" 2> /dev/null; then
            echo "::error::TuneForge exited during the test."
            exit 1
        fi
        (( SECONDS - since < limit )) || return 1
        sleep 2
        # No server yet, or 204 (nothing yet), gives an empty answer.
        answer=$(curl --silent --fail "http://127.0.0.1:$port/api/v1/$route" || true)
    done
}

# Required: the queue is read from the page itself on each request, so its
# answer listing the song shows that the window, the web view, YouTube
# Music's page, the page scripts, the page <-> app link and the API all work.
if ! wait_for queue "$timeout"; then
    echo "::error::The page did not list the song within ${timeout}s (last answer: '${answer}')."
    exit 1
fi
report="Smoke test passed in $((SECONDS - started)) s: the page lists $video_id"

# Wanted but not required: the song reported as playing. YouTube refuses to
# play for some networks (data-centre machines such as CI's get "Sign in to
# confirm you're not a bot"), and then no song starts.
if wait_for song "${SONG_TIMEOUT:-20}"; then
    title=$(grep -o '"title":"[^"]*"' <<< "$answer" | head -1 | cut -d '"' -f4)
    artist=$(grep -o '"artist":"[^"]*"' <<< "$answer" | head -1 | cut -d '"' -f4)
    report="$report and reports '$title' by '$artist' as playing."
else
    echo "::warning::The song was not reported as playing: YouTube may refuse to play on this network."
    report="$report; YouTube did not play it on this network, so no song was reported."
fi
echo "$report"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    echo "$report" >> "$GITHUB_STEP_SUMMARY"
fi
