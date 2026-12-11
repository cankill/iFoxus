#!/bin/bash
set -euo pipefail
if [[ $# -lt 1 || $# -gt 2 ]]; then echo "usage: verify-dmg.sh IMAGE.dmg [SIGNER_SHA256]" >&2; exit 2; fi
image=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
work=$(mktemp -d)
mounted=false
cleanup() {
    if "$mounted"; then hdiutil detach "$work/mount" -quiet || return; fi
    rm -rf "$work"
}
trap cleanup EXIT
pin=${2:-}
if [[ $# == 2 && ! "$pin" =~ ^[0-9a-f]{64}$ ]]; then echo "Invalid certificate SHA-256" >&2; exit 2; fi
verify_signer() {
    codesign --verify --strict "$1"
    codesign --display --extract-certificates="$work/signer" "$1" 2>/dev/null
    [[ -f "$work/signer0" && "$(shasum -a 256 "$work/signer0" | cut -d' ' -f1)" == "$pin" ]] ||
        { echo "Unexpected iFocus signer" >&2; return 1; }
    /usr/bin/openssl x509 -inform DER -in "$work/signer0" -noout -checkend 0 >/dev/null
    rm "$work/signer0"
}
if [[ -n "$pin" ]]; then verify_signer "$image"; fi
mkdir "$work/mount"
hdiutil verify -quiet "$image"
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$work/mount" "$image"
mounted=true
pkgutil --expand-full "$work/mount/iFocus.pkg" "$work/pkg"
location=$(xmllint --xpath 'string(/pkg-info/@install-location)' "$work/pkg/PackageInfo")
[[ "$location" == /opt/ifocus ]]
payload=$work/pkg/Payload
expected=$(printf '%s\n' ./ifocus ./ifocusd ./launchd ./launchd/com.simplemoves.ifocus.plist ./launchd/com.simplemoves.ifocusd.plist)
actual=$(cd "$payload" && find . -mindepth 1 -print | LC_ALL=C sort)
[[ "$expected" == "$actual" ]]
expected_modes=$(printf '%s\n' '. 40755 0/0' './ifocus 100755 0/0' './ifocusd 100755 0/0' './launchd 40755 0/0' './launchd/com.simplemoves.ifocus.plist 100644 0/0' './launchd/com.simplemoves.ifocusd.plist 100644 0/0')
actual_modes=$(lsbom -p fm/ "$work/pkg/Bom" | awk '{print $1, $2, $3}' | LC_ALL=C sort)
[[ "$actual_modes" == "$expected_modes" ]] || { echo "Unexpected package modes or owners: $actual_modes" >&2; exit 1; }
for binary in ifocus ifocusd; do
    [[ -f "$payload/$binary" && ! -L "$payload/$binary" && -x "$payload/$binary" ]]
    [[ "$(lipo "$payload/$binary" -archs)" == arm64 ]]
    if [[ -n "$pin" ]]; then verify_signer "$payload/$binary"; else codesign --verify --strict "$payload/$binary"; fi
    codesign -dvv "$payload/$binary" 2>&1 | grep -Fx "Identifier=com.simplemoves.$binary"
    if [[ "$binary" == ifocus ]]; then
        otool -P -X "$payload/$binary" > "$work/agent-info.plist"
        [[ -n "$(plutil -extract NSCameraUsageDescription raw -o - "$work/agent-info.plist")" ]]
        [[ -n "$(plutil -extract NSAppleEventsUsageDescription raw -o - "$work/agent-info.plist")" ]]
        codesign --display --entitlements - --xml "$payload/$binary" > "$work/entitlements.plist" 2>/dev/null
        [[ "$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.device.camera' "$work/entitlements.plist")" == true ]]
        [[ "$(/usr/libexec/PlistBuddy -c 'Print :com.apple.security.automation.apple-events' "$work/entitlements.plist")" == true ]]
    fi
    plist="$payload/launchd/com.simplemoves.$binary.plist"
    plutil -lint "$plist"
    [[ "$(plutil -extract Label raw -o - "$plist")" == "com.simplemoves.$binary" ]]
    [[ "$(plutil -extract ProgramArguments.0 raw -o - "$plist")" == "/opt/ifocus/$binary" ]]
done
