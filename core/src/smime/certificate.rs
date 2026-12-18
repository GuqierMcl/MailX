//! X.509 certificate and private-key loading. Private keys never leave this
//! module except as an encrypted PKCS#8 blob handed to the storage layer.
use std::cmp::Ordering;

use base64::{Engine, engine::general_purpose::STANDARD};
use openssl::{
    cms::CmsContentInfo,
    hash::MessageDigest,
    nid::Nid,
    pkcs12::Pkcs12,
    pkey::{PKey, Private},
    symm::Cipher,
    x509::{X509, X509ExtendedKeyUsage, X509KeyUsage, X509NameRef},
};
use zeroize::Zeroizing;

use super::types::{
    MAX_SMIME_CERT_CHAIN, MAX_SMIME_IMPORT_BYTES, SmimeCertificateInfo, SmimeCredentialFormat,
    SmimeFailure, SmimeKeySource,
};

#[derive(Clone)]
pub(crate) struct LoadedCertificate {
    pub leaf: X509,
    pub chain: Vec<X509>,
    pub private_key: Option<PKey<Private>>,
}

impl LoadedCertificate {
    pub fn info(
        &self,
        id: &str,
        name: &str,
        trust_ca: bool,
        imported_at: &str,
    ) -> SmimeCertificateInfo {
        let now = openssl::asn1::Asn1Time::days_from_now(0).expect("current ASN.1 time");
        let valid = self.is_valid_at(&now);
        let emails = self.email_addresses();
        let can_sign = valid
            && emails.iter().any(|address| address.contains('@'))
            && self.key_usage_allows(false)
            && self.extended_usage_allows();
        let can_encrypt = valid
            && emails.iter().any(|address| address.contains('@'))
            && self.key_usage_allows(true)
            && self.extended_usage_allows();
        SmimeCertificateInfo {
            id: id.into(),
            name: name.into(),
            fingerprint_sha256: fingerprint(&self.leaf),
            subject: name_string(self.leaf.subject_name()),
            issuer: name_string(self.leaf.issuer_name()),
            not_before: self.leaf.not_before().to_string(),
            not_after: self.leaf.not_after().to_string(),
            email_addresses: emails,
            has_private_key: self.private_key.is_some(),
            trust_ca,
            can_sign,
            can_encrypt,
            imported_at: imported_at.into(),
        }
    }

    pub fn is_valid_at(&self, now: &openssl::asn1::Asn1TimeRef) -> bool {
        matches!(
            self.leaf.not_before().compare(now),
            Ok(Ordering::Less | Ordering::Equal)
        ) && matches!(
            self.leaf.not_after().compare(now),
            Ok(Ordering::Greater | Ordering::Equal)
        )
    }

    fn key_usage_allows(&self, encryption: bool) -> bool {
        let Some(usage) = self.leaf.key_usage() else {
            return true;
        };
        if encryption {
            usage.contains(X509KeyUsage::KEY_ENCIPHERMENT)
                || usage.contains(X509KeyUsage::KEY_AGREEMENT)
        } else {
            usage.contains(X509KeyUsage::DIGITAL_SIGNATURE)
                || usage.contains(X509KeyUsage::NON_REPUDIATION)
        }
    }

    fn extended_usage_allows(&self) -> bool {
        let Some(usage) = self.leaf.extended_key_usage() else {
            return true;
        };
        usage.contains(X509ExtendedKeyUsage::SMIME)
            || usage.contains(X509ExtendedKeyUsage::SSL_CLIENT)
            || usage.is_empty()
    }

    pub fn email_addresses(&self) -> Vec<String> {
        let mut addresses = Vec::new();
        if let Some(names) = self.leaf.subject_alt_names() {
            for name in names.iter() {
                if let Some(email) = name.email() {
                    push_address(&mut addresses, email);
                }
            }
        }
        // Older S/MIME certificates put the mailbox in subject CN. Prefer SAN
        // when present, but retain CN as a compatibility fallback.
        if addresses.is_empty() {
            for entry in self.leaf.subject_name().entries_by_nid(Nid::COMMONNAME) {
                if let Ok(value) = entry.data().to_string() {
                    push_address(&mut addresses, &value);
                }
            }
        }
        addresses.sort();
        addresses.dedup();
        addresses
    }

    pub fn check_private_key(&self) -> Result<(), SmimeFailure> {
        let key = self
            .private_key
            .as_ref()
            .ok_or(SmimeFailure::PrivateKeyMissing)?;
        let public = self
            .leaf
            .public_key()
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
        if public.public_eq(key) {
            Ok(())
        } else {
            Err(SmimeFailure::PrivateKeyMismatch)
        }
    }
}

fn push_address(addresses: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if !value.is_empty() && value.len() <= 320 && !value.contains(['\r', '\n', '\0']) {
        addresses.push(value.to_ascii_lowercase());
    }
}

pub(crate) fn name_string(name: &X509NameRef) -> String {
    name.entries()
        .map(|entry| {
            let value = entry
                .data()
                .to_string()
                .unwrap_or_else(|_| "<binary>".into());
            format!(
                "{}={}",
                entry.object().nid().long_name().unwrap_or("OID"),
                value
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn fingerprint(certificate: &X509) -> String {
    certificate
        .digest(MessageDigest::sha256())
        .map(|bytes| bytes.iter().map(|byte| format!("{byte:02X}")).collect())
        .unwrap_or_default()
}

fn decode(value: &str) -> Result<Vec<u8>, SmimeFailure> {
    if value.len() > MAX_SMIME_IMPORT_BYTES * 2 {
        return Err(SmimeFailure::CertificateInvalid);
    }
    STANDARD
        .decode(value.as_bytes())
        .map_err(|_| SmimeFailure::CertificateInvalid)
}

pub(crate) fn load(source: &SmimeKeySource) -> Result<LoadedCertificate, SmimeFailure> {
    let encoded = decode(&source.certificate_base64)?;
    if encoded.len() > MAX_SMIME_IMPORT_BYTES {
        return Err(SmimeFailure::CertificateInvalid);
    }
    let key_bytes = source
        .private_key_base64
        .as_deref()
        .map(decode)
        .transpose()?
        .map(Zeroizing::new);
    let password = Zeroizing::new(
        source
            .password
            .as_ref()
            .map_or_else(String::new, |p| p.expose_secret().to_owned()),
    );
    let mut chain = match source.format {
        SmimeCredentialFormat::Pfx => {
            let archive =
                Pkcs12::from_der(&encoded).map_err(|_| SmimeFailure::CertificateInvalid)?;
            let parsed = archive
                .parse2(&password)
                .map_err(|_| SmimeFailure::WrongPassword)?;
            let leaf = parsed.cert.ok_or(SmimeFailure::CertificateMissing)?;
            let mut chain = vec![leaf];
            if let Some(ca) = parsed.ca {
                chain.extend(ca.into_iter());
            }
            chain
        }
        SmimeCredentialFormat::Pem => {
            let certificates =
                X509::stack_from_pem(&encoded).map_err(|_| SmimeFailure::CertificateInvalid)?;
            if certificates.is_empty() || certificates.len() > MAX_SMIME_CERT_CHAIN {
                return Err(SmimeFailure::CertificateInvalid);
            }
            certificates
        }
        SmimeCredentialFormat::Der => {
            vec![X509::from_der(&encoded).map_err(|_| SmimeFailure::CertificateInvalid)?]
        }
    };
    let leaf = chain.remove(0);
    let private_key = match source.format {
        SmimeCredentialFormat::Pfx => {
            let archive =
                Pkcs12::from_der(&encoded).map_err(|_| SmimeFailure::CertificateInvalid)?;
            archive
                .parse2(&password)
                .map_err(|_| SmimeFailure::WrongPassword)?
                .pkey
        }
        SmimeCredentialFormat::Pem => match key_bytes {
            Some(bytes) => Some(
                PKey::private_key_from_pem(&bytes)
                    .or_else(|_| {
                        PKey::private_key_from_pkcs8_passphrase(&bytes, password.as_bytes())
                    })
                    .or_else(|_| PKey::private_key_from_der(&bytes))
                    .map_err(|_| {
                        if password.is_empty() {
                            SmimeFailure::CertificateInvalid
                        } else {
                            SmimeFailure::WrongPassword
                        }
                    })?,
            ),
            None => match PKey::private_key_from_pem(&encoded)
                .or_else(|_| PKey::private_key_from_pkcs8_passphrase(&encoded, password.as_bytes()))
            {
                Ok(key) => Some(key),
                Err(_)
                    if !password.is_empty()
                        && encoded
                            .windows(22)
                            .any(|window| window == b"ENCRYPTED PRIVATE KEY") =>
                {
                    return Err(SmimeFailure::WrongPassword);
                }
                Err(_) => None,
            },
        },
        SmimeCredentialFormat::Der => key_bytes
            .map(|bytes| {
                PKey::private_key_from_der(&bytes).map_err(|_| SmimeFailure::CertificateInvalid)
            })
            .transpose()?,
    };
    let loaded = LoadedCertificate {
        leaf,
        chain,
        private_key,
    };
    // Public-only personal certificates are required for recipient encryption;
    // only signing/decryption paths require a private key.
    if source.trust_ca && loaded.private_key.is_some() {
        return Err(SmimeFailure::CertificateInvalid);
    }
    if loaded.private_key.is_some() {
        loaded.check_private_key()?;
    }
    Ok(loaded)
}

/// Encrypts a private key for SQLite. The random protection password is
/// returned separately and must be committed to SecretStore in the same logical
/// import operation.
pub(crate) fn seal_private_key(
    loaded: &LoadedCertificate,
) -> Result<(Vec<u8>, Zeroizing<String>), SmimeFailure> {
    let key = loaded
        .private_key
        .as_ref()
        .ok_or(SmimeFailure::PrivateKeyMissing)?;
    let mut random = [0_u8; 32];
    getrandom::fill(&mut random).map_err(|_| SmimeFailure::CertificateInvalid)?;
    let password = Zeroizing::new(
        random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
    );
    let encrypted = key
        .private_key_to_pkcs8_passphrase(Cipher::aes_256_cbc(), password.as_bytes())
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    Ok((encrypted, password))
}

pub(crate) fn unseal_private_key(
    encrypted: &[u8],
    password: &str,
) -> Result<PKey<Private>, SmimeFailure> {
    PKey::private_key_from_pkcs8_passphrase(encrypted, password.as_bytes())
        .map_err(|_| SmimeFailure::WrongPassword)
}

pub(crate) fn parse_der_chain(
    certificate: &[u8],
    chain: &[Vec<u8>],
) -> Result<LoadedCertificate, SmimeFailure> {
    let leaf = X509::from_der(certificate).map_err(|_| SmimeFailure::CertificateInvalid)?;
    let chain = chain
        .iter()
        .take(MAX_SMIME_CERT_CHAIN)
        .map(|bytes| X509::from_der(bytes))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    Ok(LoadedCertificate {
        leaf,
        chain,
        private_key: None,
    })
}

pub(crate) fn parse_cms(der: &[u8]) -> Result<CmsContentInfo, SmimeFailure> {
    CmsContentInfo::from_der(der).map_err(|_| SmimeFailure::InvalidMime)
}

/// A self-signed certificate with an email SAN is also a useful trust anchor.
pub(crate) fn is_ca(certificate: &X509) -> bool {
    matches!(
        certificate
            .issuer_name()
            .try_cmp(certificate.subject_name()),
        Ok(Ordering::Equal)
    )
}
