#!/usr/bin/env bash
# Summarise criterion's output (the file given) for GitHub Actions: a table in
# the job summary, and a warning for each benchmark that got slower.
# Regressions warn instead of failing, because shared CI machines are too
# noisy for a hard limit.
set -euo pipefail

log=$1
summary=${GITHUB_STEP_SUMMARY:-/dev/stdout}

awk '
    # A benchmark name: an unindented line criterion prints before "time:"
    # (on the same line, or alone when the name is long).
    /^[^ ]/ && !/^(Benchmarking|Running|Gnuplot|Found|No results|WARNING|Warning)/ {
        name = $0
        sub(/ +time:.*/, "", name)
    }
    /time:/ {
        time = $0
        sub(/.*time: +/, "", time)
        change = ""
        rows[++count] = name
        times[count] = time
    }
    /change:/ {
        change = $0
        sub(/.*change: +/, "", change)
        sub(/ \(p.*/, "", change)
        changes[count] = change
    }
    /Performance has regressed/ {
        verdicts[count] = "slower"
        printf "::warning title=Benchmark slower::%s %s\n", name, change
    }
    /Performance has improved/ { verdicts[count] = "faster" }
    /No change in performance|Change within noise/ { verdicts[count] = "same" }
    END {
        print "### Benchmarks\n" > "/dev/stderr"
        print "| Benchmark | Time | Change | Result |" > "/dev/stderr"
        print "|---|---|---|---|" > "/dev/stderr"
        for (i = 1; i <= count; i++) {
            printf "| %s | %s | %s | %s |\n", rows[i], times[i], changes[i], verdicts[i] > "/dev/stderr"
        }
    }
' "$log" 2>> "$summary"
