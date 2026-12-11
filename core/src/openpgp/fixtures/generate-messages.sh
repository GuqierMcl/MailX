#!/usr/bin/env bash
# Builds the encrypted and signed message fixtures for core/src/openpgp with GnuPG.
# Usage: bash generate-messages.sh <fixtures dir>   (writes LF line endings afterwards: see README.md)
set -euo pipefail
FIX="$1"
export GNUPGHOME="$(mktemp -d)"
PASS='gpg test passphrase'
FPR="$(tr -d '\n' < "$FIX/gnupg-rsa-fingerprint.txt")"
WORK="$(mktemp -d)"

gpg --batch --pinentry-mode loopback --passphrase "$PASS" --import "$FIX/gnupg-rsa-secret.asc" 2>/dev/null
echo "$FPR:6:" | gpg --import-ownertrust 2>/dev/null

# A key MailX will not hold, for the "no secret key" case.
gpg --batch --pinentry-mode loopback --passphrase '' --quick-gen-key 'Stranger <stranger@example.com>' ed25519 cert never 2>/dev/null
OTHER="$(gpg --list-keys --with-colons stranger@example.com | awk -F: '/^fpr/{print $10; exit}')"
gpg --batch --pinentry-mode loopback --passphrase '' --quick-add-key "$OTHER" cv25519 encr never 2>/dev/null

# The inner entity, Thunderbird style: protected subject, text and an attachment.
printf '%s\r\n' \
  'Content-Type: multipart/mixed; boundary="inner"; protected-headers="v1"' \
  'Subject: Quarterly numbers' \
  'From: GnuPG Test <gnupg-test@example.com>' \
  '' \
  '--inner' \
  'Content-Type: text/plain; charset=utf-8' \
  'Content-Transfer-Encoding: 8bit' \
  '' \
  'The secret plan is ready. Café at noon.' \
  '' \
  '--inner' \
  'Content-Type: text/plain; charset=utf-8; name="notes.txt"' \
  'Content-Disposition: attachment; filename="notes.txt"' \
  '' \
  'attached notes' \
  '--inner--' > "$WORK/entity.eml"

gpg --batch --pinentry-mode loopback --passphrase "$PASS" --trust-model always \
  --armor --sign --encrypt -u "$FPR" -r "$FPR" -o "$WORK/entity.asc" "$WORK/entity.eml"

wrap() { # <payload file> <subject>
  printf '%s\r\n' \
    'From: GnuPG Test <gnupg-test@example.com>' \
    'To: GnuPG Test <gnupg-test@example.com>' \
    "Subject: $2" \
    'Message-ID: <pgp-fixture@example.com>' \
    'Date: Tue, 08 Dec 2026 10:00:00 +0000' \
    'MIME-Version: 1.0' \
    'Content-Type: multipart/encrypted; protocol="application/pgp-encrypted"; boundary="outer"' \
    '' \
    'This is an OpenPGP/MIME encrypted message (RFC 4880 and 3156)' \
    '--outer' \
    'Content-Type: application/pgp-encrypted' \
    'Content-Description: PGP/MIME version identification' \
    '' \
    'Version: 1' \
    '' \
    '--outer' \
    'Content-Type: application/octet-stream; name="encrypted.asc"' \
    'Content-Description: OpenPGP encrypted message' \
    'Content-Disposition: inline; filename="encrypted.asc"' \
    ''
  tr -d '\r' < "$1" | sed 's/$/\r/'
  printf '%s\r\n' '' '--outer--'
}
wrap "$WORK/entity.asc" '...' > "$FIX/pgp-mime-signed.eml"

# Encrypted to the stranger only.
gpg --batch --trust-model always --armor --encrypt -r "$OTHER" -o "$WORK/other.asc" "$WORK/entity.eml"
wrap "$WORK/other.asc" 'Not for you' > "$FIX/pgp-mime-other-recipient.eml"
gpg --list-keys --with-colons "$OTHER" | awk -F: '/^sub/{print $5; exit}' > "$FIX/other-recipient-key-id.txt"

# Inline PGP: encrypted, unsigned, with text around the block.
printf 'Hello inline world\n' > "$WORK/inline.txt"
gpg --batch --trust-model always --armor --encrypt -r "$FPR" -o "$WORK/inline.asc" "$WORK/inline.txt"
{
  printf '%s\r\n' \
    'From: GnuPG Test <gnupg-test@example.com>' \
    'To: GnuPG Test <gnupg-test@example.com>' \
    'Subject: Inline' \
    'Message-ID: <pgp-inline@example.com>' \
    'Date: Tue, 08 Dec 2026 10:00:00 +0000' \
    'MIME-Version: 1.0' \
    'Content-Type: text/plain; charset=us-ascii' \
    '' \
    'Before the block.' \
    ''
  tr -d '\r' < "$WORK/inline.asc" | sed 's/$/\r/'
  printf '%s\r\n' '' 'After the block.'
} > "$FIX/inline-encrypted.eml"


# Signed mail: RFC 3156 multipart/signed, a cleartext signature, and
# sign-then-encrypt (Enigmail and some Thunderbird versions).
headers() { # <subject>
  printf '%s\r\n' \
    'From: GnuPG Test <gnupg-test@example.com>' \
    'To: GnuPG Test <gnupg-test@example.com>' \
    "Subject: $1" \
    'Message-ID: <pgp-signed@example.com>' \
    'Date: Tue, 08 Dec 2026 10:00:00 +0000' \
    'MIME-Version: 1.0'
}

# RFC 3156 multipart/signed: the signature covers the first part exactly,
# its MIME headers included, with CRLF line endings.
printf '%s\r\n' \
  'Content-Type: text/plain; charset=utf-8' \
  'Content-Transfer-Encoding: 8bit' \
  '' \
  'Signed hello from GnuPG.' \
  '-- ' \
  'GnuPG Test' > "$WORK/signed-part.txt"
# printf leaves a final CRLF; the signed part ends before the delimiter's CRLF.
head -c -2 "$WORK/signed-part.txt" > "$WORK/signed-part"
gpg --batch --pinentry-mode loopback --passphrase "$PASS" --armor --detach-sign \
  -u "$FPR" -o "$WORK/signed-part.asc" "$WORK/signed-part"

multipart_signed() { # <signed part file> <signature file>
  printf '%s\r\n' \
    'Content-Type: multipart/signed; micalg=pgp-sha256; protocol="application/pgp-signature"; boundary="sig"' \
    '' \
    'This is an OpenPGP/MIME signed message (RFC 4880 and 3156)' \
    '--sig'
  cat "$1"
  printf '\r\n%s\r\n' '--sig'
  printf '%s\r\n' \
    'Content-Type: application/pgp-signature; name="OpenPGP_signature.asc"' \
    'Content-Description: OpenPGP digital signature' \
    'Content-Disposition: attachment; filename="OpenPGP_signature.asc"' \
    ''
  tr -d '\r' < "$2" | sed 's/$/\r/'
  printf '%s\r\n' '' '--sig--'
}

{ headers 'Signed only'; multipart_signed "$WORK/signed-part" "$WORK/signed-part.asc"; } > "$FIX/signed-mime.eml"

# Cleartext signature in a plain text body.
printf 'Clear and signed.\n- dashed line\n' > "$WORK/clear.txt"
gpg --batch --pinentry-mode loopback --passphrase "$PASS" --clearsign \
  -u "$FPR" -o "$WORK/clear.asc" "$WORK/clear.txt"
{
  headers 'Cleartext signed'
  printf '%s\r\n' 'Content-Type: text/plain; charset=us-ascii' ''
  tr -d '\r' < "$WORK/clear.asc" | sed 's/$/\r/'
} > "$FIX/cleartext-signed.eml"

multipart_signed "$WORK/signed-part" "$WORK/signed-part.asc" > "$WORK/signed-entity.eml"
gpg --batch --trust-model always --armor --encrypt -r "$FPR" -o "$WORK/signed-entity.asc" "$WORK/signed-entity.eml"
wrap "$WORK/signed-entity.asc" 'Signed then encrypted' > "$FIX/pgp-mime-signed-inner.eml"

rm -rf "$GNUPGHOME" "$WORK"
