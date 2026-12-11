#!/bin/bash
# Create the long-lived signing key on the release Mac, or reuse the existing identity.
set -euo pipefail
umask 077
name='iFocus Local Signing'
kc=${IFOCUS_SIGNING_KEYCHAIN:-$(security default-keychain -d user | sed -E 's/^[[:space:]]*"//; s/"$//')}
[[ -f "$kc" ]] || { echo "Signing keychain unavailable" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
if security find-certificate -c "$name" -p "$kc" > "$work/cert.pem" 2>/dev/null; then
    :
else
    cat > "$work/config" <<'CONF'
[req]
prompt=no
distinguished_name=dn
x509_extensions=publisher
[dn]
CN=iFocus Local Signing
[ publisher ]
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=critical,codeSigning
CONF
    ssl=/usr/bin/openssl
    "$ssl" req -new -x509 -sha256 -newkey rsa:3072 -nodes -days 1825 -config "$work/config" \
        -out "$work/cert.pem" -keyout "$work/key.pem" 2>"$work/generation.log"
    IFOCUS_IMPORT_PASS=$("$ssl" rand -hex 32)
    export IFOCUS_IMPORT_PASS
    "$ssl" pkcs12 -export -in "$work/cert.pem" -inkey "$work/key.pem" -out "$work/identity.p12" \
        -name "$name" -passout env:IFOCUS_IMPORT_PASS
    security import "$work/identity.p12" -k "$kc" -P "$IFOCUS_IMPORT_PASS" \
        -T /usr/bin/codesign -T /usr/bin/pkgbuild -T /usr/bin/productsign >&2
    unset IFOCUS_IMPORT_PASS
fi
hash=$(/usr/bin/openssl x509 -in "$work/cert.pem" -fingerprint -sha1 -noout | cut -d= -f2 | tr -d :)
identities=$(security find-identity -p codesigning "$kc")
[[ "$identities" == *"$hash"* ]] || { echo "Certificate exists but its signing key is unavailable" >&2; exit 1; }
/usr/bin/openssl x509 -in "$work/cert.pem" -checkend 0 -noout >/dev/null
/usr/bin/openssl x509 -in "$work/cert.pem" -outform DER | /usr/bin/shasum -a 256 | awk '{print $1}'
