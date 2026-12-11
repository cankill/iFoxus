#!/bin/bash
set -euo pipefail
umask 077
if [[ $# != 2 ]]; then echo "usage: sign-release.sh VERSION OUTPUT_DIRECTORY" >&2; exit 2; fi
: "${IFOCUS_SIGNER_SHA256:?set the expected public certificate SHA-256}"
[[ "$IFOCUS_SIGNER_SHA256" =~ ^[0-9a-f]{64}$ ]] || exit 2
project=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
temporary_keychain=
cleanup() {
    if [[ -n "$temporary_keychain" ]]; then security delete-keychain "$temporary_keychain" >/dev/null 2>&1 || true; fi
    rm -rf "$work"
}
trap cleanup EXIT
if [[ -n "${IFOCUS_CERTIFICATES:-}" ]]; then
    : "${IFOCUS_CERT_PASSWORD:?missing PKCS12 password}"
    temporary_keychain="$work/signing.keychain-db"
    export IFOCUS_SIGNING_KEYCHAIN="$temporary_keychain"
    password=$(/usr/bin/openssl rand -hex 32)
    printf %s "$IFOCUS_CERTIFICATES" | base64 -D > "$work/identity.p12"
    unset IFOCUS_CERTIFICATES
    security create-keychain -p "$password" "$temporary_keychain"
    security unlock-keychain -p "$password" "$temporary_keychain"
    security import "$work/identity.p12" -k "$temporary_keychain" -P "$IFOCUS_CERT_PASSWORD" -T /usr/bin/codesign >/dev/null
    security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$temporary_keychain" >/dev/null
    unset password IFOCUS_CERT_PASSWORD
fi
export IFOCUS_SIGNING_KEYCHAIN=${IFOCUS_SIGNING_KEYCHAIN:-$(security default-keychain -d user | sed -E 's/^[[:space:]]*"//; s/"$//')}
# Older codesign releases also consult the user's search list when looking up
# a private key. Only modify the disposable GitHub-hosted runner's search list.
if [[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]; then
    security list-keychains -d user -s "$IFOCUS_SIGNING_KEYCHAIN"
fi
security find-certificate -p -c 'iFocus Local Signing' "$IFOCUS_SIGNING_KEYCHAIN" |
    /usr/bin/openssl x509 -outform DER > "$work/publisher.der"
[[ "$(shasum -a 256 "$work/publisher.der" | cut -d' ' -f1)" == "$IFOCUS_SIGNER_SHA256" ]] ||
    { echo "Signing keychain does not match the configured publisher" >&2; exit 1; }
# codesign selects Keychain identities by SHA-1. The release pin is SHA-256.
IFOCUS_LOCAL_IDENTITY=$(shasum -a 1 "$work/publisher.der" | cut -d' ' -f1 | tr 'a-f' 'A-F')
export IFOCUS_LOCAL_IDENTITY
"$project/packaging/build-dmg.sh" "$1" "$work/dist"
name="iFocus-$1-macos-arm64.dmg"
"$project/packaging/verify-dmg.sh" "$work/dist/$name" "$IFOCUS_SIGNER_SHA256"
mkdir -p "$2"
install -m 0644 "$work/dist/$name" "$2/$name"
install -m 0644 "$work/dist/$name.sha256" "$2/$name.sha256"
install -m 0644 "$work/publisher.der" "$2/iFocus-publisher.cer"
(cd "$2" && shasum -a 256 -c "$name.sha256")
