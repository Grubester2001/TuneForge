#!/usr/bin/env bash
# Print the CHANGELOG.md section of one version (without its heading), for
# the GitHub release text. Fails if the version has no section.
#
#   ./scripts/release-notes.sh 0.1.0
set -euo pipefail

version=$1
changelog=${2:-CHANGELOG.md}

awk -v version="$version" '
    # A version heading: "## [0.1.0] - 2026-12-01".
    /^## \[/ {
        if (found) exit
        found = index($0, "## [" version "]") == 1
        next
    }
    found { print }
    END { if (!found) exit 1 }
' "$changelog" || {
    echo "CHANGELOG.md has no section for $version" >&2
    exit 1
}
