#!/usr/bin/env bash
# Generates disposable S/MIME test certificates. Never use these in production.
set -euo pipefail
umask 077
out="${1:-$(mktemp -d)}"
mkdir -p "$out"
password="${SMIME_TEST_PFX_PASSWORD:-mailx-test-only}"

cat > "$out/ca.cnf" <<'EOF'
[req]
distinguished_name=dn
x509_extensions=v3_ca
prompt=no
[dn]
CN=MailX Disposable Test CA
[v3_ca]
basicConstraints=critical,CA:TRUE
keyUsage=critical,keyCertSign,cRLSign
subjectKeyIdentifier=hash
EOF
cat > "$out/leaf.cnf" <<'EOF'
[req]
distinguished_name=dn
prompt=no
[dn]
CN=MailX Test Identity
[v3_leaf]
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=emailProtection
subjectAltName=email:lin@example.com
subjectKeyIdentifier=hash
authorityKeyIdentifier=keyid,issuer
EOF
cat > "$out/recipient.cnf" <<'EOF'
[req]
distinguished_name=dn
prompt=no
[dn]
CN=MailX Test Recipient
[v3_leaf]
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=emailProtection
subjectAltName=email:li@example.org
subjectKeyIdentifier=hash
authorityKeyIdentifier=keyid,issuer
EOF

openssl req -x509 -newkey rsa:3072 -nodes -days 3650 -config "$out/ca.cnf" \
  -keyout "$out/ca.key" -out "$out/ca.pem" >/dev/null 2>&1
openssl req -new -newkey rsa:3072 -nodes -config "$out/leaf.cnf" \
  -keyout "$out/identity.key" -out "$out/identity.csr" >/dev/null 2>&1
openssl x509 -req -in "$out/identity.csr" -CA "$out/ca.pem" -CAkey "$out/ca.key" \
  -CAcreateserial -days 3650 -extfile "$out/leaf.cnf" -extensions v3_leaf \
  -out "$out/identity.pem" >/dev/null 2>&1
openssl req -new -newkey rsa:3072 -nodes -config "$out/recipient.cnf" \
  -keyout "$out/recipient.key" -out "$out/recipient.csr" >/dev/null 2>&1
openssl x509 -req -in "$out/recipient.csr" -CA "$out/ca.pem" -CAkey "$out/ca.key" \
  -CAserial "$out/ca.srl" -days 3650 -extfile "$out/recipient.cnf" -extensions v3_leaf \
  -out "$out/recipient.pem" >/dev/null 2>&1
cat "$out/identity.pem" "$out/ca.pem" > "$out/identity-chain.pem"
cat "$out/identity.key" >> "$out/identity-chain.pem"
openssl pkcs12 -export -inkey "$out/identity.key" -in "$out/identity.pem" \
  -certfile "$out/ca.pem" -passout "pass:$password" -out "$out/identity.pfx"
# Keep recipient.key: verify-smime-interop.sh needs the matching private key to
# decrypt mail addressed to li@example.org. CA and identity private keys are
# redundant (identity key already lives in identity-chain.pem and identity.pfx).
rm -f "$out/ca.key" "$out/identity.key" "$out/identity.csr" "$out/recipient.csr" "$out/ca.srl"
printf 'Disposable S/MIME fixtures written to %s\n' "$out"
