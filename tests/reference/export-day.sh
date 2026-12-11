#!/bin/sh
set -eu
umask 077
if [ "$#" != 4 ]; then
    echo 'usage: export-day.sh GO_CHECKOUT ARCHIVE_COPY YYYY-MM-DD NEW_JSON_FILE' >&2
    exit 2
fi
repo=$(cd "$1" && pwd)
database=$(cd "$2" && pwd)
out=$(cd "$(dirname "$4")" && pwd)/$(basename "$4")
project=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git -C "$repo" archive --output="$work/go.tar" 7701f25
tar -xf "$work/go.tar" -C "$work"
cp "$project/day.go" "$work/main.go"
(cd "$work" && PARENTAL_CONTROL_DB="$database" go run main.go "$3" "$out")
