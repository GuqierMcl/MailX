//! X.509 certificate and private-key loading. Private keys never leave this
//! module except as an encrypted PKCS#8 blob handed to the storage layer.
//!
//! Certificates are parsed with the pure Rust `x509-cert` crate, so the
//! desktop, mobile and server builds keep the zero-native-toolchain boundary
//! described in `docs/architecture/openpgp.md`.
use base64::{Engine, engine::general_purpose::STANDARD};
use cms::content_info::ContentInfo;
use der::asn1::Utf8StringRef;
use der::{Decode, Encode};
use pkcs12::pfx::Pfx;
use x509_cert::Certificate;
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::ext::pkix::{ExtendedKeyUsage, KeyUsage};
use zeroize::Zeroizing;

use super::key::{KeyError, SmimePrivateKey};
use super::types::{
    MAX_SMIME_CERT_CHAIN, MAX_SMIME_IMPORT_BYTES, SmimeCertificateInfo, SmimeCredentialFormat,
    SmimeFailure, SmimeKeySource,
};

#[derive(Clone)]
pub(crate) struct LoadedCertificate {
    pub leaf: Certificate,
    pub chain: Vec<Certificate>,
    pub private_key: Option<SmimePrivateKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DetectedFormat {
    Pem,
    Der,
    Pfx,
    Pkcs7,
}

/// Detects the container from its bytes rather than trusting a filename
/// extension. PEM is checked first because it is textual; PKCS#7 and PKCS#12
/// are both DER ContentInfo wrappers and are distinguished by their content
/// type. A final DER parse covers ordinary X.509 certificates.
fn detect_format(bytes: &[u8]) -> DetectedFormat {
    const PEM_MARKERS: &[&[u8]] = &[
        b"-----BEGIN CERTIFICATE-----",
        b"-----BEGIN PRIVATE KEY-----",
        b"-----BEGIN ENCRYPTED PRIVATE KEY-----",
    ];
    if PEM_MARKERS
        .iter()
        .any(|marker| bytes.windows(marker.len()).any(|window| window == *marker))
    {
        return DetectedFormat::Pem;
    }
    if bytes
        .windows(b"-----BEGIN PKCS7-----".len())
        .any(|window| window == b"-----BEGIN PKCS7-----")
    {
        return DetectedFormat::Pkcs7;
    }
    // Windows/Outlook and older OpenSSL writers emit BER indefinite lengths.
    // Normalize before sniffing so those archives are recognized as PFX/PKCS#7
    // instead of falling through to the plain DER certificate parser.
    let Ok(normalized) = super::pfx::normalize_ber(bytes) else {
        return DetectedFormat::Der;
    };
    if let Ok(content) = ContentInfo::from_der(&normalized) {
        if content.content_type == const_oid::db::rfc5911::ID_SIGNED_DATA
            || content.content_type == const_oid::db::rfc5911::ID_ENVELOPED_DATA
        {
            return DetectedFormat::Pkcs7;
        }
        if Pfx::from_der(&normalized).is_ok() {
            return DetectedFormat::Pfx;
        }
    } else if Pfx::from_der(&normalized).is_ok() {
        return DetectedFormat::Pfx;
    }
    DetectedFormat::Der
}

/// The instant used for validity checks.
pub(crate) fn now() -> chrono::DateTime<chrono::Utc> {
    chrono::Utc::now()
}

fn certificate_time(certificate: &Certificate, before: bool) -> chrono::DateTime<chrono::Utc> {
    let validity = &certificate.tbs_certificate.validity;
    let time = if before {
        validity.not_before
    } else {
        validity.not_after
    };
    let duration = time.to_unix_duration();
    chrono::DateTime::from_timestamp(duration.as_secs() as i64, duration.subsec_nanos())
        .unwrap_or(chrono::DateTime::<chrono::Utc>::UNIX_EPOCH)
}

pub(crate) fn not_before(certificate: &Certificate) -> chrono::DateTime<chrono::Utc> {
    certificate_time(certificate, true)
}

pub(crate) fn not_after(certificate: &Certificate) -> chrono::DateTime<chrono::Utc> {
    certificate_time(certificate, false)
}

impl LoadedCertificate {
    pub fn info(
        &self,
        id: &str,
        name: &str,
        trust_ca: bool,
        imported_at: &str,
    ) -> SmimeCertificateInfo {
        let valid = self.is_valid_at(&now());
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
            subject: name_string(&self.leaf.tbs_certificate.subject),
            issuer: name_string(&self.leaf.tbs_certificate.issuer),
            not_before: not_before(&self.leaf).to_rfc3339(),
            not_after: not_after(&self.leaf).to_rfc3339(),
            email_addresses: emails,
            has_private_key: self.private_key.is_some(),
            trust_ca,
            can_sign,
            can_encrypt,
            imported_at: imported_at.into(),
        }
    }

    pub fn is_valid_at(&self, moment: &chrono::DateTime<chrono::Utc>) -> bool {
        not_before(&self.leaf) <= *moment && *moment <= not_after(&self.leaf)
    }

    fn key_usage_allows(&self, encryption: bool) -> bool {
        let Ok(Some((_, usage))) = self.leaf.tbs_certificate.get::<KeyUsage>() else {
            return true;
        };
        if encryption {
            usage.key_encipherment() || usage.key_agreement()
        } else {
            usage.digital_signature() || usage.non_repudiation()
        }
    }

    fn extended_usage_allows(&self) -> bool {
        let Ok(Some((_, usage))) = self.leaf.tbs_certificate.get::<ExtendedKeyUsage>() else {
            return true;
        };
        usage
            .0
            .contains(&const_oid::db::rfc5912::ID_KP_EMAIL_PROTECTION)
            || usage.0.is_empty()
    }

    pub fn email_addresses(&self) -> Vec<String> {
        email_addresses(&self.leaf)
    }

    pub fn check_private_key(&self) -> Result<(), SmimeFailure> {
        let key = self
            .private_key
            .as_ref()
            .ok_or(SmimeFailure::PrivateKeyMissing)?;
        let expected = self.leaf.tbs_certificate.subject_public_key_info.to_der();
        let actual = key
            .public_key_der()
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
        if expected == Ok(actual) {
            Ok(())
        } else {
            Err(SmimeFailure::PrivateKeyMismatch)
        }
    }
}

/// Returns the lowercase mailbox addresses named by a certificate, preferring
/// the subjectAltName rfc822Name entries and falling back to subject CN.
pub(crate) fn email_addresses(certificate: &Certificate) -> Vec<String> {
    let mut addresses = Vec::new();
    for (_, names) in certificate
        .tbs_certificate
        .filter::<x509_cert::ext::pkix::SubjectAltName>()
        .flatten()
    {
        for name in names.0.iter() {
            if let GeneralName::Rfc822Name(email) = name {
                push_address(&mut addresses, email.as_str());
            }
        }
    }
    if addresses.is_empty() {
        for common_name in common_names(&certificate.tbs_certificate.subject) {
            push_address(&mut addresses, &common_name);
        }
    }
    addresses.sort();
    addresses.dedup();
    addresses
}

fn push_address(addresses: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if !value.is_empty() && value.len() <= 320 && !value.contains(['\r', '\n', '\0']) {
        addresses.push(value.to_ascii_lowercase());
    }
}

/// Returns the common name attributes of an X.501 name.
fn common_names(name: &x509_cert::name::Name) -> Vec<String> {
    let mut values = Vec::new();
    for rdn in name.0.iter() {
        for attribute in rdn.0.iter() {
            if attribute.oid == const_oid::db::rfc4519::COMMON_NAME
                && let Ok(value) =
                    der::AnyRef::from(&attribute.value).decode_as::<Utf8StringRef<'_>>()
            {
                values.push(value.as_str().to_owned());
            }
        }
    }
    values
}

/// Renders an X.501 name as `OID=value` pairs joined by commas.
pub(crate) fn name_string(name: &x509_cert::name::Name) -> String {
    name.0
        .iter()
        .map(|rdn| {
            rdn.0
                .iter()
                .map(|attribute| {
                    let value = der::AnyRef::from(&attribute.value)
                        .decode_as::<Utf8StringRef<'_>>()
                        .map(|value| value.as_str().to_owned())
                        .unwrap_or_else(|_| "<binary>".to_owned());
                    format!("{}={}", attribute.oid, value)
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The SHA-256 fingerprint of a certificate, uppercase hex without separators.
pub(crate) fn fingerprint(certificate: &Certificate) -> String {
    use sha2::{Digest, Sha256};
    let der = certificate.to_der().unwrap_or_default();
    Sha256::digest(&der)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

fn decode(value: &str) -> Result<Vec<u8>, SmimeFailure> {
    if value.len() > MAX_SMIME_IMPORT_BYTES * 2 {
        return Err(SmimeFailure::CertificateInvalid);
    }
    STANDARD
        .decode(value.as_bytes())
        .map_err(|_| SmimeFailure::CertificateInvalid)
}

/// Parses one DER certificate.
pub(crate) fn parse_certificate(der: &[u8]) -> Result<Certificate, SmimeFailure> {
    Certificate::from_der(der).map_err(|_| SmimeFailure::CertificateInvalid)
}

/// Decodes the first PEM block named `label` and returns its DER payload.
///
/// PEM bundles may contain several blocks (for example a certificate chain
/// followed by a private key), so callers locate boundaries explicitly instead
/// of assuming the document ends at the last `END CERTIFICATE` marker.
fn pem_block(bytes: &[u8], label: &str) -> Option<Vec<u8>> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let start = bytes
        .windows(begin.len())
        .position(|window| window == begin.as_bytes())?;
    let body = &bytes[start + begin.len()..];
    let stop = body
        .windows(end.len())
        .position(|window| window == end.as_bytes())?;
    let encoded: Vec<u8> = body[..stop]
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    STANDARD.decode(encoded).ok()
}

/// Parses every PEM `CERTIFICATE` block in `bytes`, ignoring other blocks.
pub(crate) fn parse_pem_chain(bytes: &[u8]) -> Result<Vec<Certificate>, SmimeFailure> {
    let begin = b"-----BEGIN CERTIFICATE-----";
    let end = b"-----END CERTIFICATE-----";
    let mut chain = Vec::new();
    let mut rest = bytes;
    while let Some(start) = rest.windows(begin.len()).position(|window| window == begin) {
        let block = &rest[start..];
        let stop = block
            .windows(end.len())
            .position(|window| window == end)
            .ok_or(SmimeFailure::CertificateInvalid)?
            + end.len();
        let der =
            pem_block(&block[..stop], "CERTIFICATE").ok_or(SmimeFailure::CertificateInvalid)?;
        chain.push(Certificate::from_der(&der).map_err(|_| SmimeFailure::CertificateInvalid)?);
        rest = &block[stop..];
    }
    if chain.is_empty() {
        return Err(SmimeFailure::CertificateInvalid);
    }
    Ok(chain)
}

/// Parses a PKCS#8 private key document, optionally decrypting it.
fn parse_private_key(bytes: &[u8], password: &[u8]) -> Result<SmimePrivateKey, SmimeFailure> {
    let pem_der = if bytes.windows(5).any(|window| window == b"-----") {
        Some(
            pem_block(bytes, "ENCRYPTED PRIVATE KEY")
                .or_else(|| pem_block(bytes, "PRIVATE KEY"))
                .ok_or(SmimeFailure::CertificateInvalid)?,
        )
    } else {
        None
    };
    let der = pem_der.as_deref().unwrap_or(bytes);
    // An encrypted PKCS#8 document is wrapped in an `EncryptedPrivateKeyInfo`
    // and must be decrypted before the inner `PrivateKeyInfo` can be read.
    if let Ok(encrypted) = pkcs8::EncryptedPrivateKeyInfo::try_from(der) {
        let document = encrypted
            .decrypt(password)
            .map_err(|_| SmimeFailure::WrongPassword)?;
        let info = pkcs8::PrivateKeyInfo::try_from(document.as_bytes())
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
        return SmimePrivateKey::from_pkcs8(&info).map_err(map_key_error);
    }
    let info =
        pkcs8::PrivateKeyInfo::try_from(der).map_err(|_| SmimeFailure::CertificateInvalid)?;
    SmimePrivateKey::from_pkcs8(&info).map_err(map_key_error)
}

fn map_key_error(error: KeyError) -> SmimeFailure {
    match error {
        KeyError::Unsupported => SmimeFailure::UnsupportedAlgorithm,
        KeyError::Malformed => SmimeFailure::CertificateInvalid,
    }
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
    let format = match source.format {
        Some(SmimeCredentialFormat::Pfx) => DetectedFormat::Pfx,
        Some(SmimeCredentialFormat::Pem) => DetectedFormat::Pem,
        Some(SmimeCredentialFormat::Der) => DetectedFormat::Der,
        None => detect_format(&encoded),
    };
    let (leaf, chain, private_key) = match format {
        DetectedFormat::Pfx => {
            let archive = super::pfx::parse(&encoded, password.as_bytes())?;
            if archive.chain.len() > MAX_SMIME_CERT_CHAIN {
                return Err(SmimeFailure::CertificateInvalid);
            }
            (archive.leaf, archive.chain, archive.private_key)
        }
        DetectedFormat::Pem => {
            let mut certificates = parse_pem_chain(&encoded)?;
            if certificates.len() > MAX_SMIME_CERT_CHAIN {
                return Err(SmimeFailure::CertificateInvalid);
            }
            let leaf = certificates.remove(0);
            let private_key = match key_bytes {
                Some(bytes) => Some(parse_private_key(&bytes, password.as_bytes())?),
                None => match parse_private_key(&encoded, password.as_bytes()) {
                    Ok(key) => Some(key),
                    Err(SmimeFailure::WrongPassword) => return Err(SmimeFailure::WrongPassword),
                    Err(_) => None,
                },
            };
            (leaf, certificates, private_key)
        }
        DetectedFormat::Der => {
            let leaf = parse_certificate(&encoded)?;
            let private_key = key_bytes
                .map(|bytes| parse_private_key(&bytes, password.as_bytes()))
                .transpose()?;
            (leaf, Vec::new(), private_key)
        }
        DetectedFormat::Pkcs7 => {
            let pem_der = pem_block(&encoded, "PKCS7");
            let (leaf, chain) =
                super::cms::certificates_from_pkcs7(pem_der.as_deref().unwrap_or(&encoded))?;
            if chain.len() > MAX_SMIME_CERT_CHAIN {
                return Err(SmimeFailure::CertificateInvalid);
            }
            (leaf, chain, None)
        }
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
    let document = Zeroizing::new(
        key.to_pkcs8()
            .map_err(|_| SmimeFailure::CertificateInvalid)?,
    );
    let info =
        pkcs8::PrivateKeyInfo::from_der(&document).map_err(|_| SmimeFailure::CertificateInvalid)?;
    let encrypted = info
        .encrypt(rand::thread_rng(), password.as_bytes())
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    Ok((encrypted.as_bytes().to_vec(), password))
}

pub(crate) fn unseal_private_key(
    encrypted: &[u8],
    password: &str,
) -> Result<SmimePrivateKey, SmimeFailure> {
    parse_private_key(encrypted, password.as_bytes())
}

pub(crate) fn parse_der_chain(
    certificate: &[u8],
    chain: &[Vec<u8>],
) -> Result<LoadedCertificate, SmimeFailure> {
    let leaf = parse_certificate(certificate)?;
    let chain = chain
        .iter()
        .take(MAX_SMIME_CERT_CHAIN)
        .map(|bytes| parse_certificate(bytes))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(LoadedCertificate {
        leaf,
        chain,
        private_key: None,
    })
}

/// A self-signed certificate with an email SAN is also a useful trust anchor.
pub(crate) fn is_ca(certificate: &Certificate) -> bool {
    certificate.tbs_certificate.issuer == certificate.tbs_certificate.subject
}
