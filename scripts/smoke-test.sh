#!/usr/bin/env bash
# End-to-end smoke test (Linux): start TuneForge on a radio station, with a
# song's page open in YouTube Music behind it, and check that the app, its
# pages and its API work.
#
#   scripts/smoke-test.sh <binary>
#
# The app gets an empty home folder of its own (a fresh config.json, no
# sign-in), runs under Xvfb when there is no display, and in a D-Bus session
# of its own (tray, notifications, media controls).
#
# Always required, within TIMEOUT seconds (default 120): the app keeps
# running, its local API answers, and the iHeartRadio page (the tab shown at
# start) runs its page script, which reports to the app.
#
# Then, within TIMEOUT more, what the sites serve: iHeartRadio reports what it
# plays (a `[stations]` line in the log), YouTube Music's page lists the song
# (`GET /api/v1/queue`, which asks the page itself), and the song plays
# (`GET /api/v1/song`). These are required unless CONTENT_REQUIRED=0 (CI:
# Google and the station block many data-centre machines), which makes a
# missing one a warning.
#
# What the app logged is printed at the end; on a failure, the screen is
# saved to SCREENSHOT (a PNG path, if set; needs ImageMagick).
set -euo pipefail

binary=$(realpath "${1:?usage: smoke-test.sh <binary>}")
timeout=${TIMEOUT:-120}
port=${PORT:-26538}
# A long-lived music video that YouTube Music plays without signing in.
video_id=dQw4w9WgXcQ
# A long-running station (Z100, New York) that plays without signing in.
station_url=https://www.iheart.com/live/z100-1469/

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
  "tabs": { "open": "iheartradio", "lastUrls": { "iheartradio": "$station_url" } },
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
# Run `<command...>` every 2 s until it succeeds (returns 0) or <seconds>
# pass (returns 1). Stops the test if TuneForge has exited.
poll() {
    local limit=$1 since=$SECONDS
    shift
    until "$@"; do
        if ! kill -0 "$app" 2> /dev/null; then
            echo "::error::TuneForge exited during the test."
            exit 1
        fi
        (( SECONDS - since < limit )) || return 1
        sleep 2
    done
}

# The last log line matching the pattern (empty if none).
logged() {
    cat "$work/output.txt" "$XDG_DATA_HOME"/tuneforge/logs/*.log 2> /dev/null |
        grep -o "$1" | tail -1 || true
}

# The answer of `GET /api/v1/<route>` (empty when there is nothing yet).
api() {
    curl --silent --fail "http://127.0.0.1:$port/api/v1/$1" || true
}

# ---- Always required ----------------------------------------------------------
app_ready() {
    curl --silent --fail --output /dev/null "http://127.0.0.1:$port/api/v1/song" &&
        [ -n "$(logged '\[stations\] iHeartRadio: page script ready')" ]
}
if ! poll "$timeout" app_ready; then
    echo "::error::Within ${timeout}s, the API did not answer or the iHeartRadio page did not report in."
    exit 1
fi
report="Smoke test passed: the app, its API and the iHeartRadio page are up after $((SECONDS - started)) s."

# ---- What the sites serve ---------------------------------------------------------
# Each check keeps what it found; `content_done` succeeds once all have.
station_found="" listed_found="" playing_found=""
content_done() {
    [ -n "$station_found" ] || station_found=$(logged '\[stations\] iHeartRadio: .* - .*')
    if [ -z "$listed_found" ] && [[ $(api queue) == *"\"videoId\":\"$video_id\""* ]]; then
        listed_found=yes
    fi
    if [ -z "$playing_found" ]; then
        local song
        song=$(api song)
        if [[ $song == *"\"videoId\":\"$video_id\""* ]]; then
            playing_found=$(grep -o '"title":"[^"]*"' <<< "$song" | head -1 | cut -d '"' -f4)
        fi
    fi
    [ -n "$station_found" ] && [ -n "$listed_found" ] && [ -n "$playing_found" ]
}
poll "$timeout" content_done || true

missing=()
if [ -n "$station_found" ]; then
    report="$report iHeartRadio reports '${station_found#*: }'."
else
    missing+=("iHeartRadio did not report what it plays")
fi
if [ -n "$listed_found" ]; then
    report="$report YouTube Music lists $video_id."
else
    missing+=("YouTube Music did not list $video_id")
fi
if [ -n "$playing_found" ]; then
    report="$report YouTube Music plays '$playing_found'."
else
    missing+=("YouTube Music did not play $video_id")
fi
for problem in "${missing[@]}"; do
    if [ "${CONTENT_REQUIRED:-1}" = 1 ]; then
        echo "::error::$problem within ${timeout}s."
    else
        echo "::warning::$problem (the site may block this network)."
        report="$report Not seen here: $problem."
    fi
done
if [ "${CONTENT_REQUIRED:-1}" = 1 ] && [ "${#missing[@]}" -gt 0 ]; then
    exit 1
fi

echo "$report"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    echo "$report" >> "$GITHUB_STEP_SUMMARY"
fi
