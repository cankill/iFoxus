#!/bin/sh
# Compare the verified Go baseline and Rust on identical images on this Mac.
set -eu
if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
  echo "usage: $0 /path/to/parental-control [compiled-model.mlmodelc]" >&2
  exit 2
fi
reference_repo=$(cd "$1" && pwd)
project=$(cd "$(dirname "$0")/../.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
for file in detector.h detector.m; do
  git -C "$reference_repo" show "7701f25:internal/vision/$file" > "$scratch/$file"
done
xcrun clang -I "$scratch" "$project/tests/reference/main.c" "$scratch/detector.m" \
  -framework Vision -framework CoreML -framework ImageIO -framework CoreGraphics -framework Foundation \
  -o "$scratch/reference"
if [ "$#" -eq 2 ]; then
  IFOCUS_MODEL=$(cd "$2" && pwd)
else
  xcrun coremlcompiler compile "$project/tests/fixtures/SyntheticTint.mlmodel" "$scratch" >/dev/null
  IFOCUS_MODEL="$scratch/SyntheticTint.mlmodelc"
fi
export IFOCUS_MODEL
IFOCUS_REFERENCE="$scratch/reference" cargo test --locked --manifest-path "$project/Cargo.toml" \
  --test parity -- --ignored
