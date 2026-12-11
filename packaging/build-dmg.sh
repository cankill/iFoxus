#!/bin/bash
set -euo pipefail

if [[ $# != 2 || ! $1 =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]]; then
    echo "usage: build-dmg.sh VERSION OUTPUT_DIRECTORY" >&2
    exit 2
fi
version=$1
project=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
payload=$work/payload
image=$work/image
mkdir -p "$payload/launchd" "$image"
chmod 0755 "$payload" "$payload/launchd" "$image"
identity=${IFOCUS_LOCAL_IDENTITY:-}
target=aarch64-apple-darwin
build_dir=${CARGO_TARGET_DIR:-"$project/target"}
if [[ -z "${IFOCUS_BIN_DIR:-}" ]]; then
    cargo build --locked --manifest-path "$project/Cargo.toml" --target-dir "$build_dir" \
        --target "$target" --release -p ifocus -p ifocus-helper --bin ifocus --bin ifocusd
    IFOCUS_BIN_DIR="$build_dir/$target/release"
fi
keychain_args=()
if [[ -n "${IFOCUS_SIGNING_KEYCHAIN:-}" ]]; then keychain_args=(--keychain "$IFOCUS_SIGNING_KEYCHAIN"); fi
for binary in ifocus ifocusd; do
    install -m 0755 "$IFOCUS_BIN_DIR/$binary" "$payload/$binary"
    lipo "$payload/$binary" -verify_arch arm64
    entitlements=()
    if [[ "$binary" == ifocus ]]; then entitlements=(--entitlements "$project/packaging/agent.entitlements"); fi
    if [[ -n "$identity" ]]; then
        codesign --force --options runtime --timestamp=none --identifier "com.simplemoves.$binary" \
            ${entitlements[@]+"${entitlements[@]}"} ${keychain_args[@]+"${keychain_args[@]}"} --sign "$identity" "$payload/$binary"
    else
        codesign --force --identifier "com.simplemoves.$binary" ${entitlements[@]+"${entitlements[@]}"} --sign - "$payload/$binary"
    fi
    codesign --verify --strict "$payload/$binary"
    plist="com.simplemoves.$binary.plist"
    plutil -lint "$project/packaging/launchd/$plist"
    install -m 0644 "$project/packaging/launchd/$plist" "$payload/launchd/$plist"
done
pkgbuild --root "$payload" --install-location /opt/ifocus --ownership recommended \
    --identifier com.simplemoves.ifocus.pkg --version "${version%%-*}" \
    "$image/iFocus.pkg"
chmod 0644 "$image/iFocus.pkg"

name="iFocus-$version-macos-arm64.dmg"
hdiutil create -quiet -format UDZO -fs HFS+ -volname "iFocus $version" -srcfolder "$image" "$work/$name"
if [[ -n "$identity" ]]; then
    codesign --force --timestamp=none ${keychain_args[@]+"${keychain_args[@]}"} --sign "$identity" "$work/$name"
    codesign --verify --strict "$work/$name"
fi
hdiutil verify "$work/$name"
mv -f "$work/$name" "$out/$name"
(cd "$out" && shasum -a 256 "$name" > "$name.sha256")
