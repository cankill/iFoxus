#!/bin/bash
set -euo pipefail
umask 077
if [[ $# != 2 ]]; then echo "usage: sign-release.sh VERSION OUTPUT_DIRECTORY" >&2; exit 2; fi
: "${IFOCUS_CERTIFICATES:?missing certificate bundle}" "${IFOCUS_CERT_PASSWORD:?missing certificate password}"
: "${IFOCUS_APP_IDENTITY:?missing application identity}" "${IFOCUS_PKG_IDENTITY:?missing installer identity}"
: "${IFOCUS_NOTARY_KEY:?missing notarization key}" "${IFOCUS_NOTARY_KEY_ID:?missing key ID}" "${IFOCUS_NOTARY_ISSUER:?missing issuer}"
[[ "$IFOCUS_APP_IDENTITY" == 'Developer ID Application: '* && "$IFOCUS_PKG_IDENTITY" == 'Developer ID Installer: '* ]]
project=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
export IFOCUS_SIGNING_KEYCHAIN="$work/release.keychain-db"
cleanup() {
    security delete-keychain "$IFOCUS_SIGNING_KEYCHAIN" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT
keychain_password=$(openssl rand -hex 32)
printf %s "$IFOCUS_CERTIFICATES" | base64 -D > "$work/certificates.p12"
printf %s "$IFOCUS_NOTARY_KEY" | base64 -D > "$work/notary.p8"
unset IFOCUS_CERTIFICATES IFOCUS_NOTARY_KEY
security create-keychain -p "$keychain_password" "$IFOCUS_SIGNING_KEYCHAIN"
security set-keychain-settings -lut 7200 "$IFOCUS_SIGNING_KEYCHAIN"
security unlock-keychain -p "$keychain_password" "$IFOCUS_SIGNING_KEYCHAIN"
security import "$work/certificates.p12" -k "$IFOCUS_SIGNING_KEYCHAIN" -P "$IFOCUS_CERT_PASSWORD" \
    -T /usr/bin/codesign -T /usr/bin/productsign -T /usr/bin/pkgbuild >/dev/null
unset IFOCUS_CERT_PASSWORD
security set-key-partition-list -S apple-tool:,apple: -s -k "$keychain_password" "$IFOCUS_SIGNING_KEYCHAIN" >/dev/null
unset keychain_password
export IFOCUS_BIN_DIR="$project/target/aarch64-apple-darwin/release"
"$project/packaging/build-dmg.sh" "$1" "$2"
name="iFocus-$1-macos-arm64.dmg"
image="$2/$name"
xcrun notarytool submit "$image" --key "$work/notary.p8" --key-id "$IFOCUS_NOTARY_KEY_ID" \
    --issuer "$IFOCUS_NOTARY_ISSUER" --wait --timeout 60m --output-format json > "$work/result.json"
[[ "$(plutil -extract status raw -o - "$work/result.json")" == Accepted ]]
xcrun stapler staple "$image"
xcrun stapler validate "$image"
codesign --verify --strict "$image"
spctl --assess --type open --context context:primary-signature "$image"
"$project/packaging/verify-dmg.sh" "$image"
(cd "$2" && shasum -a 256 "$name" > "$name.sha256" && shasum -a 256 -c "$name.sha256")
