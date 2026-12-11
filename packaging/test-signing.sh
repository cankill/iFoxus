#!/bin/bash
# Exercise the complete signing and verification path with a disposable test key.
set -euo pipefail
umask 077
if [[ $# != 1 ]]; then echo "usage: test-signing.sh TEST_OUTPUT_DIRECTORY" >&2; exit 2; fi
project=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
export IFOCUS_SIGNING_KEYCHAIN="$work/test.keychain-db"
cleanup() {
    security delete-keychain "$IFOCUS_SIGNING_KEYCHAIN" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT
password=$(/usr/bin/openssl rand -hex 32)
security create-keychain -p "$password" "$IFOCUS_SIGNING_KEYCHAIN"
security unlock-keychain -p "$password" "$IFOCUS_SIGNING_KEYCHAIN"
IFOCUS_SIGNER_SHA256=$("$project/packaging/create-local-identity.sh")
export IFOCUS_SIGNER_SHA256
security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$IFOCUS_SIGNING_KEYCHAIN" >/dev/null
unset password IFOCUS_CERTIFICATES IFOCUS_CERT_PASSWORD
if ! "$project/packaging/sign-release.sh" 0.1.0-rc.1 "$1"; then
    security find-identity -p codesigning "$IFOCUS_SIGNING_KEYCHAIN" >&2
    exit 1
fi
image="$1/iFocus-0.1.0-rc.1-macos-arm64.dmg"
if "$project/packaging/verify-dmg.sh" "$image" "$(printf '%064d' 0)" > "$work/rejection" 2>&1; then
    echo "Accepted an unexpected signer" >&2
    exit 1
fi
grep -q 'Unexpected iFocus signer' "$work/rejection"
echo "Verified the disposable test release and rejected a mismatched publisher."
