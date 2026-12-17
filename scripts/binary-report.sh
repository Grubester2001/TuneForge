#!/usr/bin/env bash
# Report the release binary's size and start-up time, and fail if it grew
# past its budget. Used by CI after `cargo build --release`.
#
#   scripts/binary-report.sh <binary> <budget in MB>
#
# Start-up time is the median wall time of `<binary> --version` over RUNS
# runs: loading the program and starting Rust, which is what the binary's
# size and the release profile affect (the window and web view come later
# and are dominated by WebView2 / WebKitGTK). The report goes to the job
# summary too when run in GitHub Actions ($GITHUB_STEP_SUMMARY).
set -euo pipefail

binary=${1:?usage: binary-report.sh <binary> <budget MB>}
budget_mb=${2:?usage: binary-report.sh <binary> <budget MB>}
runs=${RUNS:-20}

bytes=$(wc -c < "$binary")
size_mb=$(awk -v b="$bytes" 'BEGIN { printf "%.2f", b / 1048576 }')

"$binary" --version > /dev/null # warm the file cache first
times_ms=()
for _ in $(seq "$runs"); do
    start=$(date +%s%N)
    version=$("$binary" --version)
    end=$(date +%s%N)
    times_ms+=("$(( (end - start) / 1000000 ))")
done
median_ms=$(printf '%s\n' "${times_ms[@]}" | sort -n | awk '{ a[NR] = $1 } END { print a[int((NR + 1) / 2)] }')

report=$(cat <<EOF
### Release binary: $(basename "$binary") on $(uname -s) $(uname -m)

| | |
|---|---|
| Version | $version |
| Size | $size_mb MB ($bytes bytes; budget $budget_mb MB) |
| Start-up (\`--version\`, median of $runs) | $median_ms ms |
EOF
)
echo "$report"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    echo "$report" >> "$GITHUB_STEP_SUMMARY"
fi

if awk -v s="$size_mb" -v b="$budget_mb" 'BEGIN { exit !(s > b) }'; then
    echo "::error::The release binary is $size_mb MB, over its $budget_mb MB budget."
    exit 1
fi
