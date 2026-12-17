#!/usr/bin/env bash
# End-to-end smoke test (Linux): start TuneForge on a radio station, with a
# song's page open in YouTube Music behind it, and check that both pages load
# and report what they play.
#
#   scripts/smoke-test.sh <binary>
#
# The app gets an empty home folder of its own (a fresh config.json, no
# sign-in), runs under Xvfb when there is no display, and in a D-Bus session
# of its own (tray, notifications, media controls). Each check gets TIMEOUT
# seconds (default 120):
#
# 1. The iHeartRadio tab, shown at start, reports what is playing (a
#    `[stations] iHeartRadio: ... - ...` line in the app's log).
# 2. YouTube Music's page lists the song: `GET /api/v1/queue` on the local
#    API, which asks the page itself. Then whether the song is reported as
#    playing (`GET /api/v1/song`, within SONG_TIMEOUT, default 20) is
#    reported, not required. With YOUTUBE_REQUIRED=0 (CI: Google blocks many
#    data-centre machines with a bot check), a page that does not load is a
#    warning instead of a failure.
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

station_line=""
# Whether the station page reported what it plays (the line: `station_line`).
station_reported() {
    station_line=$(cat "$work/output.txt" "$XDG_DATA_HOME"/tuneforge/logs/*.log 2> /dev/null |
        grep -o '\[stations\] iHeartRadio: .* - .*' | tail -1 || true)
    [ -n "$station_line" ]
}

answer=""
# Whether `/api/v1/<route>` names the song (the answer: `answer`). No server
# yet, or 204 (nothing yet), gives an empty answer.
api_names_song() {
    answer=$(curl --silent --fail "http://127.0.0.1:$port/api/v1/$1" || true)
    [[ $answer == *"\"videoId\":\"$video_id\""* ]]
}

# 1. Required: the window, the stations web view, its page script and the log.
if ! poll "$timeout" station_reported; then
    echo "::error::iHeartRadio did not report what it plays within ${timeout}s."
    exit 1
fi
report="iHeartRadio reports '${station_line#*: }'."

# 2. The YouTube Music web view, its page scripts, the page <-> app link and
# the API: the queue is read from the page itself on each request.
if poll "$timeout" api_names_song queue; then
    report="$report YouTube Music lists $video_id"
    # YouTube refuses to play for some networks ("Sign in to confirm you're
    # not a bot"), and then no song starts.
    if poll "${SONG_TIMEOUT:-20}" api_names_song song; then
        title=$(grep -o '"title":"[^"]*"' <<< "$answer" | head -1 | cut -d '"' -f4)
        artist=$(grep -o '"artist":"[^"]*"' <<< "$answer" | head -1 | cut -d '"' -f4)
        report="$report and reports '$title' by '$artist' as playing."
    else
        echo "::warning::YouTube Music did not play the song: YouTube may refuse to on this network."
        report="$report, but YouTube did not play it on this network."
    fi
elif [ "${YOUTUBE_REQUIRED:-1}" = 1 ]; then
    echo "::error::YouTube Music did not list the song within ${timeout}s (last answer: '${answer:0:200}')."
    exit 1
else
    echo "::warning::YouTube Music did not load the song: Google may block this network."
    report="$report YouTube Music did not load on this network (not required here)."
fi

report="Smoke test passed in $((SECONDS - started)) s. $report"
echo "$report"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    echo "$report" >> "$GITHUB_STEP_SUMMARY"
fi
