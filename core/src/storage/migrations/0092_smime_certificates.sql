CREATE TABLE smime_certificates (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    leaf_der BLOB NOT NULL,
    chain_der BLOB NOT NULL,
    encrypted_private_key BLOB,
    private_key_ref TEXT,
    email_addresses TEXT NOT NULL,
    trust_ca INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
) STRICT;

CREATE INDEX smime_certificates_email ON smime_certificates(email_addresses);
