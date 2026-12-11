#!/bin/sh
set -eu
if [ "$#" -ne 1 ]; then
    echo "usage: $0 /path/to/parental-control" >&2
    exit 2
fi
baseline=$(cd "$1" && pwd)
project=$(cd "$(dirname "$0")/../.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
mkdir "$scratch/go" "$scratch/golden"
git -C "$baseline" archive --output="$scratch/go.tar" 7701f25
tar -xf "$scratch/go.tar" -C "$scratch/go"
cp "$project/tests/reference/reports_test.go" "$scratch/go/internal/bot/ifocus_reports_test.go"
cp -R "$project/agent/tests/archive" "$scratch/archive"
(
    cd "$scratch/go"
    TZ=UTC PARENTAL_CONTROL_DB="$scratch/archive" IFOCUS_GOLDEN="$scratch/golden" \
        go test ./internal/bot -run '^TestExportIFocus$' -count=1
)
diff -ru "$project/agent/tests/golden" "$scratch/golden"
