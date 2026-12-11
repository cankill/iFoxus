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
: "${IFOCUS_APP_IDENTITY:=}"
: "${IFOCUS_PKG_IDENTITY:=}"
if [[ -n "$IFOCUS_APP_IDENTITY" || -n "$IFOCUS_PKG_IDENTITY" ]]; then
    if [[ -z "$IFOCUS_APP_IDENTITY" || -z "$IFOCUS_PKG_IDENTITY" ]]; then
        echo "supply both Developer ID identities" >&2
        exit 2
    fi
fi

target=aarch64-apple-darwin
build_dir=${CARGO_TARGET_DIR:-"$project/target"}
cargo build --locked --manifest-path "$project/Cargo.toml" --target-dir "$build_dir" \
    --target "$target" --release -p ifocus -p ifocus-helper --bin ifocus --bin ifocusd
for binary in ifocus ifocusd; do
    install -m 0755 "$build_dir/$target/release/$binary" "$payload/$binary"
    lipo -verify_arch arm64 "$payload/$binary"
    if [[ -n "$IFOCUS_APP_IDENTITY" ]]; then
        codesign --force --options runtime --timestamp --identifier "com.simplemoves.$binary" \
            --sign "$IFOCUS_APP_IDENTITY" "$payload/$binary"
    else
        codesign --force --identifier "com.simplemoves.$binary" --sign - "$payload/$binary"
    fi
    codesign --verify --strict "$payload/$binary"
    plist="com.simplemoves.$binary.plist"
    plutil -lint "$project/packaging/launchd/$plist"
    install -m 0644 "$project/packaging/launchd/$plist" "$payload/launchd/$plist"
done
pkg_args=()
if [[ -n "$IFOCUS_PKG_IDENTITY" ]]; then pkg_args=(--sign "$IFOCUS_PKG_IDENTITY" --timestamp); fi
pkgbuild --root "$payload" --install-location /opt/ifocus --ownership recommended \
    --identifier com.simplemoves.ifocus.pkg --version "${version%%-*}" \
    ${pkg_args[@]+"${pkg_args[@]}"} "$image/iFocus.pkg"
if [[ -n "$IFOCUS_PKG_IDENTITY" ]]; then pkgutil --check-signature "$image/iFocus.pkg"; fi

name="iFocus-$version-macos-arm64.dmg"
hdiutil create -quiet -format UDZO -fs HFS+ -volname "iFocus $version" -srcfolder "$image" "$work/$name"
if [[ -n "$IFOCUS_APP_IDENTITY" ]]; then
    codesign --force --timestamp --sign "$IFOCUS_APP_IDENTITY" "$work/$name"
    codesign --verify --strict "$work/$name"
fi
hdiutil verify "$work/$name"
mv -f "$work/$name" "$out/$name"
(cd "$out" && shasum -a 256 "$name" > "$name.sha256")
