//! RFC 5751 CMS operations built on the pure Rust `cms` crate.
//!
//! The `cms` crate provides the ASN.1 structures plus builders for
//! `SignedData` and `EnvelopedData`. Verification and decryption are
//! implemented here because the crate only offers the producing side.
use cbc::Decryptor as CbcDecryptor;
use cms::builder::{
    ContentEncryptionAlgorithm, EnvelopedDataBuilder, KeyEncryptionInfo,
    KeyTransRecipientInfoBuilder, SignedDataBuilder, SignerInfoBuilder,
};
use cms::cert::{CertificateChoices, IssuerAndSerialNumber};
use cms::content_info::ContentInfo;
use cms::enveloped_data::{
    EnvelopedData, KeyTransRecipientInfo, RecipientIdentifier, RecipientInfo,
};
use cms::signed_data::{
    CertificateSet, EncapsulatedContentInfo, SignedData, SignerIdentifier, SignerInfo,
};
use const_oid::ObjectIdentifier;
use der::asn1::{AnyRef, OctetString};
use der::{Decode, Encode, EncodePem};
use sha2::{Digest, Sha256, Sha384, Sha512};
use signature::Verifier;
use spki::{AlgorithmIdentifierOwned, DecodePublicKey};
use x509_cert::Certificate;
use x509_cert::ext::pkix::SubjectKeyIdentifier;

use super::certificate::{LoadedCertificate, fingerprint, name_string};
use super::key::{DigestAlgorithm, SmimePrivateKey, SmimeSignature, SmimeSigner, digest_for};
use super::types::{
    MAX_SMIME_CERT_CHAIN, SmimeCipher, SmimeDigest, SmimeFailure, SmimeSignatureInfo,
    SmimeSignatureStatus,
};

/// The set of certificates a received signature or chain is checked against.
#[derive(Clone, Debug, Default)]
pub(crate) struct TrustStore {
    pub anchors: Vec<Certificate>,
    /// Certificates the user imported as known S/MIME identities or public
    /// recipient certificates. A signature made by one of these exact
    /// certificates is trusted without a CA path, since the user explicitly
    /// added it; expiry and sender-address checks still apply.
    pub trusted_certificates: Vec<Certificate>,
}

impl TrustStore {
    /// Builds a trust store from the operating system roots plus the CA
    /// certificates the user imported.
    pub(crate) fn build(extra_certificates: &[Vec<u8>]) -> Result<Self, SmimeFailure> {
        let mut anchors = Vec::new();
        for certificate in rustls_native_certs::load_native_certs().certs {
            if let Ok(parsed) = Certificate::from_der(certificate.as_ref()) {
                anchors.push(parsed);
            }
        }
        for der in extra_certificates {
            anchors.push(Certificate::from_der(der).map_err(|_| SmimeFailure::CertificateInvalid)?);
        }
        Ok(Self {
            anchors,
            trusted_certificates: Vec::new(),
        })
    }

    /// Marks imported leaf and chain certificates as explicit signer trust.
    pub(crate) fn with_trusted_certificates(mut self, certificates: &[Vec<u8>]) -> Self {
        for der in certificates {
            if let Ok(certificate) = Certificate::from_der(der) {
                self.trusted_certificates.push(certificate);
            }
        }
        self
    }
}

/// Builds a trust store from DER-encoded user-imported CA certificates.
/// Kept as a free function because callers across the crate construct it from
/// raw storage rows rather than from a [`LoadedCertificate`].
pub(crate) fn trust_store(extra_certificates: &[Vec<u8>]) -> Result<TrustStore, SmimeFailure> {
    TrustStore::build(extra_certificates)
}

fn digest_algorithm(algorithm: SmimeDigest) -> DigestAlgorithm {
    match algorithm {
        SmimeDigest::Sha256 => DigestAlgorithm::Sha256,
        SmimeDigest::Sha384 => DigestAlgorithm::Sha384,
        SmimeDigest::Sha512 => DigestAlgorithm::Sha512,
    }
}

fn digest_bytes(algorithm: DigestAlgorithm, content: &[u8]) -> Vec<u8> {
    match algorithm {
        DigestAlgorithm::Sha256 => Sha256::digest(content).to_vec(),
        DigestAlgorithm::Sha384 => Sha384::digest(content).to_vec(),
        DigestAlgorithm::Sha512 => Sha512::digest(content).to_vec(),
    }
}

fn content_encryption(algorithm: SmimeCipher) -> ContentEncryptionAlgorithm {
    match algorithm {
        SmimeCipher::Aes128Cbc => ContentEncryptionAlgorithm::Aes128Cbc,
        SmimeCipher::Aes256Cbc => ContentEncryptionAlgorithm::Aes256Cbc,
    }
}

/// Extracts the RSA public key of a certificate, which is what CMS key
/// transport needs.
fn rsa_public_key(certificate: &Certificate) -> Option<rsa::RsaPublicKey> {
    use spki::DecodePublicKey;
    let spki = &certificate.tbs_certificate.subject_public_key_info;
    if spki.algorithm.oid != const_oid::db::rfc5912::RSA_ENCRYPTION {
        return None;
    }
    rsa::RsaPublicKey::from_public_key_der(&spki.to_der().ok()?).ok()
}

/// Signs arbitrary bytes as detached CMS. The digest is configurable; the
/// signature algorithm follows the private key type.
pub(crate) fn sign_detached(
    content: &[u8],
    identity: &LoadedCertificate,
    chain: &[Vec<u8>],
    algorithm: SmimeDigest,
) -> Result<Vec<u8>, SmimeFailure> {
    identity.check_private_key()?;
    let key = identity
        .private_key
        .as_ref()
        .ok_or(SmimeFailure::PrivateKeyMissing)?;
    let digest = digest_for(key, digest_algorithm(algorithm));
    let message_digest = digest_bytes(digest, content);
    let eci = EncapsulatedContentInfo {
        econtent_type: const_oid::db::rfc5911::ID_DATA,
        econtent: None,
    };
    let signer_identifier = SignerIdentifier::IssuerAndSerialNumber(IssuerAndSerialNumber {
        issuer: identity.leaf.tbs_certificate.issuer.clone(),
        serial_number: identity.leaf.tbs_certificate.serial_number.clone(),
    });
    let digest_algorithm = AlgorithmIdentifierOwned {
        oid: digest.oid(),
        parameters: None,
    };
    // The signer is owned locally so the builder can borrow it for the whole
    // signing operation. RSA keys are materialised here from the parsed key.
    let signer = SmimeSigner::new(key, digest).ok_or(SmimeFailure::UnsupportedAlgorithm)?;
    let signer_info = SignerInfoBuilder::new(
        &signer,
        signer_identifier,
        digest_algorithm.clone(),
        &eci,
        Some(&message_digest),
    )
    .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    let mut signed = SignedDataBuilder::new(&eci);
    signed
        .add_digest_algorithm(digest_algorithm)
        .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    // A CMS CertificateSet is a DER SET OF: adding the same certificate twice
    // (for example a chain passed alongside an identity's own chain) is invalid.
    let mut embedded = Vec::new();
    embedded.push(identity.leaf.clone());
    embedded.extend(identity.chain.iter().cloned());
    for bytes in chain {
        embedded.push(Certificate::from_der(bytes).map_err(|_| SmimeFailure::CertificateInvalid)?);
    }
    let mut seen = Vec::new();
    for certificate in embedded {
        let der = certificate
            .to_der()
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
        if seen.contains(&der) {
            continue;
        }
        seen.push(der);
        signed
            .add_certificate(CertificateChoices::Certificate(certificate))
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
    }
    signed
        .add_signer_info::<SmimeSigner, SmimeSignature>(signer_info)
        .map_err(|_| SmimeFailure::SignatureInvalid)?;
    signed
        .build()
        .map_err(|_| SmimeFailure::SignatureInvalid)?
        .to_der()
        .map_err(|_| SmimeFailure::SignatureInvalid)
}

/// Verifies a detached CMS signature over `content`.
pub(crate) fn verify_detached(
    signature_der: &[u8],
    content: &[u8],
    trust: &TrustStore,
    expected_sender: Option<&str>,
) -> SmimeSignatureStatus {
    let Ok(signature_der) = super::pfx::normalize_ber(signature_der) else {
        return SmimeSignatureStatus::Unsupported;
    };
    let Ok(parsed) = ContentInfo::from_der(&signature_der) else {
        return SmimeSignatureStatus::Unsupported;
    };
    if parsed.content_type != const_oid::db::rfc5911::ID_SIGNED_DATA {
        return SmimeSignatureStatus::Unsupported;
    }
    // `parsed.content` is an `Any` holding the full SignedData TLV; `value()`
    // would only return its inner bytes without tag and length.
    let Ok(content_der) = parsed.content.to_der() else {
        return SmimeSignatureStatus::Unsupported;
    };
    let Ok(signed) = SignedData::from_der(&content_der) else {
        return SmimeSignatureStatus::Unsupported;
    };
    let embedded = embedded_certificates(&signed);
    let Some(signer) = signer_certificate(&signed, &embedded) else {
        return SmimeSignatureStatus::Invalid;
    };
    // A SignedData without a SignerInfo has no signature to verify.
    let Some(signer_info) = signed.signer_infos.0.get(0).cloned() else {
        return SmimeSignatureStatus::Invalid;
    };
    let addresses = email_addresses(&signer);
    let info = SmimeSignatureInfo {
        fingerprint_sha256: fingerprint(&signer),
        subject: name_string(&signer.tbs_certificate.subject),
        issuer: name_string(&signer.tbs_certificate.issuer),
        email_addresses: addresses.clone(),
        signing_time: signing_time(&signer_info),
        digest_algorithm: digest_name(&signer_info.digest_alg.oid),
        not_before: super::certificate::not_before(&signer).to_rfc3339(),
        not_after: super::certificate::not_after(&signer).to_rfc3339(),
        certificate_pem: signer.to_pem(der::pem::LineEnding::LF).unwrap_or_default(),
    };
    // Prove content integrity first, independently of certificate trust.
    if !verify_signer(&signer_info, &signer, content) {
        return SmimeSignatureStatus::Invalid;
    }
    if addresses.is_empty()
        || expected_sender.is_some_and(|sender| {
            !addresses
                .iter()
                .any(|address| address.eq_ignore_ascii_case(sender))
        })
    {
        return SmimeSignatureStatus::InvalidPurpose { signer: info };
    }
    let now = super::certificate::now();
    let not_after = super::certificate::not_after(&signer);
    let not_before = super::certificate::not_before(&signer);
    if now < not_before || now > not_after {
        return SmimeSignatureStatus::Expired { signer: info };
    }
    let intermediates: Vec<Certificate> = embedded
        .iter()
        .filter(|certificate| *certificate != &signer)
        .cloned()
        .collect();
    if trust
        .trusted_certificates
        .iter()
        .any(|trusted| trusted == &signer)
        || chain_trusts(&signer, &intermediates, trust)
    {
        SmimeSignatureStatus::Valid { signer: info }
    } else {
        SmimeSignatureStatus::Untrusted { signer: info }
    }
}

/// Extracts a leaf certificate and chain from a PKCS#7/CMS `SignedData`
/// document. Detached S/MIME signatures (`.p7s`) and certificate bundles
/// (`.p7b`/`.p7c`) use this representation. The signature and private key are
/// deliberately ignored: importing one of these files only adds public
/// certificates, which is sufficient for encrypting mail to the signer.
pub(crate) fn certificates_from_pkcs7(
    encoded: &[u8],
) -> Result<(Certificate, Vec<Certificate>), SmimeFailure> {
    let normalized =
        super::pfx::normalize_ber(encoded).map_err(|_| SmimeFailure::CertificateInvalid)?;
    let parsed =
        ContentInfo::from_der(&normalized).map_err(|_| SmimeFailure::CertificateInvalid)?;
    // `.p7s`/`.p7b`/`.p7c` are SignedData; `.p7m` may be SignedData (signed
    // message) or EnvelopedData (encrypted message). Only SignedData carries
    // the signer's public certificate; EnvelopedData can only offer certificates
    // explicitly placed in `originatorInfo`.
    let (leaf, certificates) = if parsed.content_type == const_oid::db::rfc5911::ID_SIGNED_DATA {
        let content_der = parsed
            .content
            .to_der()
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
        let signed =
            SignedData::from_der(&content_der).map_err(|_| SmimeFailure::CertificateInvalid)?;
        let certificates = embedded_certificates(&signed);
        let leaf = signer_certificate(&signed, &certificates)
            .or_else(|| certificates.first().cloned())
            .ok_or(SmimeFailure::CertificateMissing)?;
        (leaf, certificates)
    } else if parsed.content_type == const_oid::db::rfc5911::ID_ENVELOPED_DATA {
        // BER segmented OCTET STRINGs in the encrypted payload can defeat
        // strict DER decoding; either way, an EnvelopedData without an
        // `originatorInfo` certificate set has no public key to import.
        let cms =
            super::pfx::normalize_cms_ber(encoded).map_err(|_| SmimeFailure::CertificateInvalid)?;
        let cms_info = ContentInfo::from_der(&cms).map_err(|_| SmimeFailure::CertificateInvalid)?;
        let content_der = cms_info
            .content
            .to_der()
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
        let certificates = EnvelopedData::from_der(&content_der)
            .ok()
            .and_then(|enveloped| enveloped.originator_info)
            .and_then(|info| info.certs)
            .map(|certs| certificate_set(&certs))
            .unwrap_or_default();
        let leaf = certificates
            .first()
            .cloned()
            .ok_or(SmimeFailure::NoPublicCertificate)?;
        (leaf, certificates)
    } else {
        return Err(SmimeFailure::CertificateInvalid);
    };
    if certificates.len() > MAX_SMIME_CERT_CHAIN + 1 {
        return Err(SmimeFailure::CertificateInvalid);
    }
    let mut chain = Vec::new();
    let mut seen = Vec::new();
    let leaf_der = leaf
        .to_der()
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    seen.push(leaf_der);
    for certificate in certificates {
        if certificate == leaf {
            continue;
        }
        let der = certificate
            .to_der()
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
        if seen.contains(&der) {
            continue;
        }
        seen.push(der);
        chain.push(certificate);
    }
    Ok((leaf, chain))
}

/// Returns the certificates embedded in a `SignedData` object.
fn embedded_certificates(signed: &SignedData) -> Vec<Certificate> {
    signed
        .certificates
        .as_ref()
        .map(certificate_set)
        .unwrap_or_default()
}

/// Extracts X.509 certificates from a CMS `CertificateSet`.
fn certificate_set(set: &CertificateSet) -> Vec<Certificate> {
    set.0
        .iter()
        .filter_map(|choice| match choice {
            CertificateChoices::Certificate(certificate) => Some(certificate.clone()),
            _ => None,
        })
        .collect()
}

/// Finds the certificate that produced the signature.
fn signer_certificate(signed: &SignedData, embedded: &[Certificate]) -> Option<Certificate> {
    let signer_info = signed.signer_infos.0.get(0)?;
    match &signer_info.sid {
        SignerIdentifier::IssuerAndSerialNumber(identifier) => embedded
            .iter()
            .find(|certificate| {
                certificate.tbs_certificate.issuer == identifier.issuer
                    && certificate.tbs_certificate.serial_number == identifier.serial_number
            })
            .cloned(),
        SignerIdentifier::SubjectKeyIdentifier(identifier) => embedded
            .iter()
            .find(|certificate| {
                certificate
                    .tbs_certificate
                    .get::<SubjectKeyIdentifier>()
                    .ok()
                    .flatten()
                    .is_some_and(|(_, extension)| extension.0 == identifier.0)
            })
            .cloned(),
    }
    .or_else(|| embedded.first().cloned())
}

/// Verifies the signature bytes of one `SignerInfo` against `content`.
///
/// RFC 5652 § 5.4: when signed attributes are present the signature covers
/// their DER encoding as a SET OF; otherwise it covers the content itself.
fn verify_signer(signer_info: &SignerInfo, signer: &Certificate, content: &[u8]) -> bool {
    let signature = signer_info.signature.as_bytes();
    let public_key = &signer.tbs_certificate.subject_public_key_info;
    let Some(digest) = digest_from_oid(&signer_info.digest_alg.oid) else {
        return false;
    };
    let Some(signed_attributes) = signer_info.signed_attrs.as_ref() else {
        // Without signed attributes the signature covers the content itself.
        return verify_raw(public_key, digest, content, signature);
    };
    // RFC 5652 §5.4: the signed attributes carry a messageDigest attribute
    // that commits to the content; the signature alone would validate even
    // when the content was swapped or modified.
    let expected_digest = digest_bytes(digest, content);
    let mut digest_matches = false;
    for attribute in signed_attributes.iter() {
        if attribute.oid != const_oid::db::rfc5911::ID_MESSAGE_DIGEST {
            continue;
        }
        for value in attribute.values.iter() {
            let any = AnyRef::from(value);
            if let Ok(octets) = any.decode_as::<der::asn1::OctetStringRef<'_>>()
                && octets.as_bytes() == expected_digest.as_slice()
            {
                digest_matches = true;
            }
        }
    }
    if !digest_matches {
        return false;
    }
    let Ok(encoded) = signed_attributes.to_der() else {
        return false;
    };
    verify_raw(public_key, digest, &encoded, signature)
}

/// Verifies a signature with the algorithm named by the certificate's key.
fn verify_raw(
    public_key: &x509_cert::spki::SubjectPublicKeyInfoOwned,
    digest: DigestAlgorithm,
    message: &[u8],
    signature: &[u8],
) -> bool {
    let spki_der = public_key.to_der().unwrap_or_default();
    match public_key.algorithm.oid {
        const_oid::db::rfc5912::RSA_ENCRYPTION => {
            let Ok(key) = rsa::RsaPublicKey::from_public_key_der(&spki_der) else {
                return false;
            };
            // `Verifier` is implemented for the concrete PKCS#1 v1.5 signature
            // type, so decode the raw bytes into it first.
            let Ok(sig) = rsa::pkcs1v15::Signature::try_from(signature) else {
                return false;
            };
            match digest {
                DigestAlgorithm::Sha256 => rsa::pkcs1v15::VerifyingKey::<Sha256>::new(key)
                    .verify(message, &sig)
                    .is_ok(),
                DigestAlgorithm::Sha384 => rsa::pkcs1v15::VerifyingKey::<Sha384>::new(key)
                    .verify(message, &sig)
                    .is_ok(),
                DigestAlgorithm::Sha512 => rsa::pkcs1v15::VerifyingKey::<Sha512>::new(key)
                    .verify(message, &sig)
                    .is_ok(),
            }
        }
        const_oid::db::rfc5912::ID_EC_PUBLIC_KEY => {
            // ECDSA verifying keys are curve-generic; dispatch on the named
            // curve from the AlgorithmIdentifier parameters. `parameters_oid`
            // is only available on the borrowed `AlgorithmIdentifierRef`, so
            // convert the owned form to its reference view first.
            let params = public_key.algorithm.parameters.as_ref();
            let curve = params.and_then(|any| {
                AnyRef::from(any)
                    .decode_as::<const_oid::ObjectIdentifier>()
                    .ok()
            });
            match curve {
                Some(c) if c == const_oid::db::rfc5912::SECP_256_R_1 => {
                    let Ok(key) = p256::ecdsa::VerifyingKey::from_public_key_der(&spki_der) else {
                        return false;
                    };
                    let Ok(sig) = p256::ecdsa::Signature::from_der(signature) else {
                        return false;
                    };
                    key.verify(message, &sig).is_ok()
                }
                Some(c) if c == const_oid::db::rfc5912::SECP_384_R_1 => {
                    let Ok(key) = p384::ecdsa::VerifyingKey::from_public_key_der(&spki_der) else {
                        return false;
                    };
                    let Ok(sig) = p384::ecdsa::Signature::from_der(signature) else {
                        return false;
                    };
                    key.verify(message, &sig).is_ok()
                }
                _ => false,
            }
        }
        _ => false,
    }
}

fn digest_from_oid(oid: &const_oid::ObjectIdentifier) -> Option<DigestAlgorithm> {
    if *oid == const_oid::db::rfc5912::ID_SHA_256 {
        Some(DigestAlgorithm::Sha256)
    } else if *oid == const_oid::db::rfc5912::ID_SHA_384 {
        Some(DigestAlgorithm::Sha384)
    } else if *oid == const_oid::db::rfc5912::ID_SHA_512 {
        Some(DigestAlgorithm::Sha512)
    } else {
        None
    }
}

fn digest_name(oid: &const_oid::ObjectIdentifier) -> String {
    digest_from_oid(oid)
        .map(|algorithm| algorithm.name().to_owned())
        .unwrap_or_else(|| "unknown".into())
}

/// Reads the signing time from the signed attributes.
fn signing_time(signer_info: &SignerInfo) -> Option<String> {
    let attributes = signer_info.signed_attrs.as_ref()?;
    for attribute in attributes.iter() {
        if attribute.oid != const_oid::db::rfc5911::ID_SIGNING_TIME {
            continue;
        }
        for value in attribute.values.iter() {
            let any = AnyRef::from(value);
            if let Ok(time) = any.decode_as::<der::asn1::UtcTime>() {
                return Some(time.to_date_time().to_string());
            }
            if let Ok(time) = any.decode_as::<der::asn1::GeneralizedTime>() {
                return Some(time.to_date_time().to_string());
            }
        }
    }
    None
}

/// Extracts the email addresses a certificate names.
fn email_addresses(certificate: &Certificate) -> Vec<String> {
    super::certificate::email_addresses(certificate)
}

/// Walks the certificate chain from `leaf` towards a trust anchor.
///
/// A chain is trusted when it reaches one of the configured anchors, either
/// directly or through the embedded intermediates. Each link must be signed by
/// the next certificate, which keeps the check honest without pulling in a
/// full path-validation engine.
fn chain_trusts(leaf: &Certificate, intermediates: &[Certificate], trust: &TrustStore) -> bool {
    if trust.anchors.is_empty() {
        return false;
    }
    let mut current = leaf.clone();
    let mut used: Vec<Vec<u8>> = Vec::new();
    // Walk at most the number of certificates we know about plus one.
    for _ in 0..=(intermediates.len() + 1) {
        if trust
            .anchors
            .iter()
            .any(|anchor| anchor.tbs_certificate.subject == current.tbs_certificate.issuer)
        {
            // The issuer is a trust anchor: the chain must still be signed by it.
            if let Some(anchor) = trust
                .anchors
                .iter()
                .find(|anchor| anchor.tbs_certificate.subject == current.tbs_certificate.issuer)
            {
                return is_signed_by(&current, anchor);
            }
            return false;
        }
        let Some(issuer) = intermediates.iter().find(|candidate| {
            candidate.tbs_certificate.subject == current.tbs_certificate.issuer
                && !used
                    .iter()
                    .any(|seen| seen == &candidate.to_der().unwrap_or_default())
        }) else {
            return false;
        };
        let der = issuer.to_der().unwrap_or_default();
        if used.contains(&der) {
            return false;
        }
        used.push(der);
        if !is_signed_by(&current, issuer) {
            return false;
        }
        current = issuer.clone();
    }
    false
}

/// Verifies that `certificate` carries a valid signature from `issuer`.
fn is_signed_by(certificate: &Certificate, issuer: &Certificate) -> bool {
    let message = certificate.tbs_certificate.to_der().unwrap_or_default();
    let Some(signature) = certificate.signature.as_bytes() else {
        return false;
    };
    let public_key = &issuer.tbs_certificate.subject_public_key_info;
    let digest = match certificate.signature_algorithm.oid {
        const_oid::db::rfc5912::SHA_256_WITH_RSA_ENCRYPTION => DigestAlgorithm::Sha256,
        const_oid::db::rfc5912::SHA_384_WITH_RSA_ENCRYPTION => DigestAlgorithm::Sha384,
        const_oid::db::rfc5912::SHA_512_WITH_RSA_ENCRYPTION => DigestAlgorithm::Sha512,
        const_oid::db::rfc5912::ECDSA_WITH_SHA_256 => DigestAlgorithm::Sha256,
        const_oid::db::rfc5912::ECDSA_WITH_SHA_384 => DigestAlgorithm::Sha384,
        _ => return false,
    };
    verify_raw(public_key, digest, &message, signature)
}

/// Encrypts `content` to every recipient with CMS EnvelopedData.
pub(crate) fn encrypt(
    content: &[u8],
    recipients: &[LoadedCertificate],
    chain: &[Vec<u8>],
    algorithm: SmimeCipher,
) -> Result<Vec<u8>, SmimeFailure> {
    if recipients.is_empty() {
        return Err(SmimeFailure::RecipientCertificateMissing {
            address: String::new(),
        });
    }
    // Each recipient builder holds a mutable borrow of its RNG for the whole
    // lifetime of `builder`, so give every recipient its own RNG.
    let mut rngs: Vec<rand::rngs::ThreadRng> =
        (0..recipients.len()).map(|_| rand::thread_rng()).collect();
    let mut builder = EnvelopedDataBuilder::new(None, content, content_encryption(algorithm), None)
        .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    for (recipient, rng) in recipients.iter().zip(rngs.iter_mut()) {
        let Some(public_key) = rsa_public_key(&recipient.leaf) else {
            return Err(SmimeFailure::UnsupportedAlgorithm);
        };
        let identifier =
            RecipientIdentifier::IssuerAndSerialNumber(cms::cert::IssuerAndSerialNumber {
                issuer: recipient.leaf.tbs_certificate.issuer.clone(),
                serial_number: recipient.leaf.tbs_certificate.serial_number.clone(),
            });
        builder
            .add_recipient_info(
                KeyTransRecipientInfoBuilder::new(
                    identifier,
                    KeyEncryptionInfo::Rsa(public_key),
                    rng,
                )
                .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?,
            )
            .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    }
    let _ = chain;
    let enveloped = builder
        .build_with_rng(&mut rand::thread_rng())
        .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    // The builder returns the bare `EnvelopedData`; S/MIME expects it wrapped
    // in a `ContentInfo` with content type `id-envelopedData`.
    let enveloped_der = enveloped
        .to_der()
        .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    let content =
        der::asn1::Any::from_der(&enveloped_der).map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    ContentInfo {
        content_type: const_oid::db::rfc5911::ID_ENVELOPED_DATA,
        content,
    }
    .to_der()
    .map_err(|_| SmimeFailure::UnsupportedAlgorithm)
}

/// Decrypts a CMS EnvelopedData with any of the supplied identities.
pub(crate) fn decrypt(
    encrypted_der: &[u8],
    identities: &[(LoadedCertificate, SmimePrivateKey)],
) -> Result<Vec<u8>, SmimeFailure> {
    let normalized =
        super::pfx::normalize_cms_ber(encrypted_der).map_err(|_| SmimeFailure::InvalidMime)?;
    let parsed = ContentInfo::from_der(&normalized).map_err(|_| SmimeFailure::InvalidMime)?;
    if parsed.content_type != const_oid::db::rfc5911::ID_ENVELOPED_DATA {
        return Err(SmimeFailure::InvalidMime);
    }
    let content_der = parsed
        .content
        .to_der()
        .map_err(|_| SmimeFailure::InvalidMime)?;
    let enveloped = EnvelopedData::from_der(&content_der).map_err(|_| SmimeFailure::InvalidMime)?;
    let Some(encrypted_content) = enveloped.encrypted_content.encrypted_content.as_ref() else {
        return Err(SmimeFailure::DecryptFailed);
    };
    let (cipher, iv) = content_cipher(&enveloped.encrypted_content)?;
    let body = encrypted_content.as_bytes();
    if body.is_empty() || body.len() % cipher.block_len() != 0 {
        return Err(SmimeFailure::DecryptFailed);
    }
    // Distinguish "we hold no private key for any recipient of this message"
    // from a damaged ciphertext. Without this check both paths ended as
    // `DecryptFailed` and the UI could only show a generic failure.
    let has_matching_identity = identities.iter().any(|(identity, _)| {
        enveloped
            .recip_infos
            .0
            .iter()
            .any(|recipient| match recipient {
                RecipientInfo::Ktri(info) => recipient_matches(info, identity),
                _ => false,
            })
    });
    if !has_matching_identity {
        return Err(SmimeFailure::PrivateKeyMissing);
    }
    for (identity, private_key) in identities {
        let Some(content_key) = recover_content_key(&enveloped, identity, private_key) else {
            continue;
        };
        if content_key.len() != cipher.key_len() {
            continue;
        }
        if let Some(plaintext) = decrypt_content(cipher, &content_key, &iv, body) {
            return Ok(plaintext);
        }
    }
    Err(SmimeFailure::DecryptFailed)
}

/// Content-encryption algorithms commonly found in S/MIME mail. Outlook
/// traditionally encrypts mail with 3DES (`des-ede3-cbc`) even when the
/// recipient certificate is RSA-2048/AES-capable, and legacy gateways still
/// emit RC2-CBC, so AES alone is not enough to read real incoming mail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContentCipher {
    Aes128,
    Aes192,
    Aes256,
    DesEde3,
    Des,
    Rc2 { key_len: usize },
}

impl ContentCipher {
    fn key_len(self) -> usize {
        match self {
            Self::Aes128 => 16,
            Self::Aes192 => 24,
            Self::Aes256 => 32,
            Self::DesEde3 => 24,
            Self::Des => 8,
            Self::Rc2 { key_len } => key_len,
        }
    }

    fn block_len(self) -> usize {
        match self {
            Self::Aes128 | Self::Aes192 | Self::Aes256 => 16,
            Self::DesEde3 | Self::Des | Self::Rc2 { .. } => 8,
        }
    }
}

/// RC2-CBC parameters (RFC 8018 Appendix B.2.3). The optional version maps
/// to an effective key length; IV always follows.
struct Rc2CmsParameters {
    version: Option<i32>,
    iv: Vec<u8>,
}

impl<'a> der::DecodeValue<'a> for Rc2CmsParameters {
    fn decode_value<R: der::Reader<'a>>(reader: &mut R, header: der::Header) -> der::Result<Self> {
        use der::Reader;
        reader.read_nested(header.length, |reader| {
            let version = if reader.peek_tag()? == der::Tag::Integer {
                Some(reader.decode::<i32>()?)
            } else {
                None
            };
            let iv = reader.decode::<OctetString>()?.as_bytes().to_vec();
            Ok(Self { version, iv })
        })
    }
}

impl der::FixedTag for Rc2CmsParameters {
    const TAG: der::Tag = der::Tag::Sequence;
}

fn octet_parameters(parameters: Option<&der::asn1::Any>) -> Result<Vec<u8>, SmimeFailure> {
    let parameters = parameters.ok_or(SmimeFailure::InvalidMime)?;
    let der = parameters.to_der().map_err(|_| SmimeFailure::InvalidMime)?;
    let octets = OctetString::from_der(&der).map_err(|_| SmimeFailure::InvalidMime)?;
    Ok(octets.as_bytes().to_vec())
}

fn content_cipher(
    info: &cms::enveloped_data::EncryptedContentInfo,
) -> Result<(ContentCipher, Vec<u8>), SmimeFailure> {
    let algorithm = info.content_enc_alg.oid;
    let params = info.content_enc_alg.parameters.as_ref();
    let (cipher, iv) = if algorithm == const_oid::db::rfc5911::ID_AES_128_CBC {
        (ContentCipher::Aes128, octet_parameters(params)?)
    } else if algorithm == const_oid::db::rfc5911::ID_AES_192_CBC {
        (ContentCipher::Aes192, octet_parameters(params)?)
    } else if algorithm == const_oid::db::rfc5911::ID_AES_256_CBC {
        (ContentCipher::Aes256, octet_parameters(params)?)
    } else if algorithm == DES_EDE3_CBC {
        (ContentCipher::DesEde3, octet_parameters(params)?)
    } else if algorithm == DES_CBC {
        (ContentCipher::Des, octet_parameters(params)?)
    } else if algorithm == RC2_CBC {
        let parameters = params.ok_or(SmimeFailure::InvalidMime)?;
        let der = parameters.to_der().map_err(|_| SmimeFailure::InvalidMime)?;
        let parsed = Rc2CmsParameters::from_der(&der).map_err(|_| SmimeFailure::InvalidMime)?;
        // RFC 8018 Appendix B.2.3: parameter version 160 -> 40-bit,
        // 120 -> 64-bit, 58 -> 128-bit, 40 -> 160-bit key.
        let key_len = match parsed.version {
            Some(160) => 5,
            Some(120) => 8,
            Some(58) => 16,
            Some(40) => 20,
            None => 16,
            _ => return Err(SmimeFailure::UnsupportedAlgorithm),
        };
        (ContentCipher::Rc2 { key_len }, parsed.iv)
    } else {
        return Err(SmimeFailure::UnsupportedAlgorithm);
    };
    // RFC 3560 / RFC 5751: the CBC IV travels in the algorithm parameters as
    // an OCTET STRING, not prefixed to the ciphertext.
    let expected_iv = if cipher.block_len() == 16 { 16 } else { 8 };
    if iv.len() != expected_iv {
        return Err(SmimeFailure::InvalidMime);
    }
    Ok((cipher, iv))
}

const DES_EDE3_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.3.7");
const DES_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.14.3.2.7");
const RC2_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.3.2");

/// Recovers the content-encryption key for one recipient. Multiple recipient
/// entries are tried independently: a key entry for another certificate or a
/// malformed recipient must not stop the loop before the matching identity.
fn recover_content_key(
    enveloped: &EnvelopedData,
    identity: &LoadedCertificate,
    private_key: &SmimePrivateKey,
) -> Option<Vec<u8>> {
    let SmimePrivateKey::Rsa(private) = private_key else {
        return None;
    };
    for recipient in enveloped.recip_infos.0.iter() {
        let RecipientInfo::Ktri(info) = recipient else {
            continue;
        };
        if !recipient_matches(info, identity) {
            continue;
        }
        let encrypted = info.enc_key.as_bytes();
        let decrypted = if info.key_enc_alg.oid == const_oid::db::rfc5912::RSA_ENCRYPTION {
            use rsa::traits::Decryptor;
            rsa::pkcs1v15::DecryptingKey::new(private.clone())
                .decrypt(encrypted)
                .ok()
        } else if info.key_enc_alg.oid == const_oid::db::rfc5912::ID_RSAES_OAEP {
            rsa_oaep_decrypt(private, encrypted)
        } else {
            None
        };
        if let Some(key) = decrypted {
            return Some(key);
        }
    }
    None
}

/// RecipientInfo may identify the recipient by issuer+serial or by the
/// certificate's SubjectKeyIdentifier (Outlook/Exchange and Apple Mail use
/// both forms in practice).
fn recipient_matches(info: &KeyTransRecipientInfo, identity: &LoadedCertificate) -> bool {
    match &info.rid {
        RecipientIdentifier::IssuerAndSerialNumber(identifier) => {
            identifier.issuer == identity.leaf.tbs_certificate.issuer
                && identifier.serial_number == identity.leaf.tbs_certificate.serial_number
        }
        RecipientIdentifier::SubjectKeyIdentifier(identifier) => identity
            .leaf
            .tbs_certificate
            .get::<SubjectKeyIdentifier>()
            .ok()
            .flatten()
            .is_some_and(|(_, extension)| extension.0 == identifier.0),
    }
}

/// Tries the OAEP hash variants a sender can select (default SHA-1, modern
/// clients SHA-256). OAEP's integrity check rejects mismatched variants.
fn rsa_oaep_decrypt(private: &rsa::RsaPrivateKey, encrypted: &[u8]) -> Option<Vec<u8>> {
    use rsa::oaep::DecryptingKey;
    use rsa::traits::Decryptor;
    DecryptingKey::<sha1::Sha1>::new(private.clone())
        .decrypt(encrypted)
        .ok()
        .or_else(|| {
            DecryptingKey::<Sha256>::new(private.clone())
                .decrypt(encrypted)
                .ok()
        })
        .or_else(|| {
            DecryptingKey::<Sha384>::new(private.clone())
                .decrypt(encrypted)
                .ok()
        })
        .or_else(|| {
            DecryptingKey::<Sha512>::new(private.clone())
                .decrypt(encrypted)
                .ok()
        })
}

fn decrypt_content(cipher: ContentCipher, key: &[u8], iv: &[u8], body: &[u8]) -> Option<Vec<u8>> {
    use cbc02::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
    match cipher {
        ContentCipher::Aes128 | ContentCipher::Aes192 | ContentCipher::Aes256 => {
            aes_cbc_decrypt(key, iv, body)
        }
        ContentCipher::DesEde3 => cbc02::Decryptor::<des::TdesEde3>::new_from_slices(key, iv)
            .ok()?
            .decrypt_padded_vec::<Pkcs7>(body)
            .ok(),
        ContentCipher::Des => cbc02::Decryptor::<des::Des>::new_from_slices(key, iv)
            .ok()?
            .decrypt_padded_vec::<Pkcs7>(body)
            .ok(),
        ContentCipher::Rc2 { .. } => cbc02::Decryptor::<rc2::Rc2>::new_from_slices(key, iv)
            .ok()?
            .decrypt_padded_vec::<Pkcs7>(body)
            .ok(),
    }
}

/// Decrypts an AES-CBC ciphertext with PKCS#7 padding.
fn aes_cbc_decrypt(key: &[u8], iv: &[u8], body: &[u8]) -> Option<Vec<u8>> {
    use aes::cipher::block_padding::Pkcs7;
    use aes::cipher::{BlockDecryptMut, KeyIvInit};
    let plaintext = match key.len() {
        16 => CbcDecryptor::<aes::Aes128>::new_from_slices(key, iv)
            .ok()?
            .decrypt_padded_vec_mut::<Pkcs7>(body),
        24 => CbcDecryptor::<aes::Aes192>::new_from_slices(key, iv)
            .ok()?
            .decrypt_padded_vec_mut::<Pkcs7>(body),
        32 => CbcDecryptor::<aes::Aes256>::new_from_slices(key, iv)
            .ok()?
            .decrypt_padded_vec_mut::<Pkcs7>(body),
        _ => return None,
    };
    plaintext.ok()
}

/// Trust anchors for import validation. Chain verification still checks time
/// and purpose whenever a message is processed.
pub(crate) fn validate_trust_anchor(certificate: &Certificate) -> Result<(), SmimeFailure> {
    if super::certificate::is_ca(certificate) {
        Ok(())
    } else {
        Err(SmimeFailure::CertificateInvalid)
    }
}
