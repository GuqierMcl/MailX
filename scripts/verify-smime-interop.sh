#!/usr/bin/env bash
# Verify MailX-produced RFC 5751 MIME with the OpenSSL CLI.
# Usage: ./scripts/verify-smime-interop.sh signed.eml encrypted.eml recipient.pem recipient-key.pem ca.pem
set -euo pipefail

if [[ $# -ne 5 ]]; then
  echo "usage: $0 signed.eml encrypted.eml recipient.pem recipient-key.pem ca.pem" >&2
  exit 2
fi
signed=$1
encrypted=$2
recipient=$3
recipient_key=$4
ca=$5
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Signature check: exit 0 means the CMS signature and trusted chain verified.
openssl smime -verify -in "$signed" -CAfile "$ca" -out "$work/signed-content" >/dev/null
printf 'signature: OK\n'

# Decrypt, then verify the inner SignedData when sign-and-encrypt was used.
openssl smime -decrypt -in "$encrypted" -recip "$recipient" -inkey "$recipient_key" \
  -out "$work/decrypted.eml" >/dev/null
printf 'decryption: OK\n'
if grep -qi '^Content-Type: multipart/signed' "$work/decrypted.eml"; then
  openssl smime -verify -in "$work/decrypted.eml" -CAfile "$ca" -out "$work/decrypted-content" >/dev/null
  printf 'inner signature: OK\n'
fi
printf 'plaintext: %s\n' "$work/decrypted.eml"
