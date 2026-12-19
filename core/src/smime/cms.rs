//! RFC 5751 CMS operations. All raw OpenSSL calls are confined to the
//! `mailx-smime-ffi` crate so this module remains safe Rust.
use openssl::{
    cms::{CMSOptions, CmsContentInfo},
    hash::MessageDigest,
    pkey::{PKey, Private},
    symm::Cipher,
    x509::{
        X509, X509NameRef,
        store::{X509Store, X509StoreBuilder},
    },
};

use super::certificate::{LoadedCertificate, fingerprint, is_ca, parse_cms};
use super::types::{
    SmimeCipher, SmimeDigest, SmimeFailure, SmimeSignatureInfo, SmimeSignatureStatus,
};

pub(crate) fn trust_store(extra_certificates: &[Vec<u8>]) -> Result<X509Store, SmimeFailure> {
    let mut builder = X509StoreBuilder::new().map_err(|_| SmimeFailure::CertificateInvalid)?;
    builder
        .set_default_paths()
        .map_err(|_| SmimeFailure::CertificateUntrusted)?;
    let native = rustls_native_certs::load_native_certs().certs;
    for certificate in native {
        builder
            .add_cert(
                X509::from_der(certificate.as_ref())
                    .map_err(|_| SmimeFailure::CertificateInvalid)?,
            )
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
    }
    for der in extra_certificates {
        let certificate = X509::from_der(der).map_err(|_| SmimeFailure::CertificateInvalid)?;
        builder
            .add_cert(certificate)
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
    }
    Ok(builder.build())
}

fn digest(algorithm: SmimeDigest) -> MessageDigest {
    match algorithm {
        SmimeDigest::Sha256 => MessageDigest::sha256(),
        SmimeDigest::Sha384 => MessageDigest::sha384(),
        SmimeDigest::Sha512 => MessageDigest::sha512(),
    }
}

fn cipher(algorithm: SmimeCipher) -> Cipher {
    match algorithm {
        SmimeCipher::Aes128Cbc => Cipher::aes_128_cbc(),
        SmimeCipher::Aes256Cbc => Cipher::aes_256_cbc(),
    }
}

fn name_string(name: &X509NameRef) -> String {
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

/// Signs arbitrary bytes as detached CMS. The digest is configurable; the
/// signature algorithm follows the private key type (RSA/ECDSA/EdDSA).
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
    let flags = CMSOptions::BINARY | CMSOptions::PARTIAL;
    let mut cms = CmsContentInfo::sign::<Private>(None, None, None, None, flags)
        .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    mailx_smime_ffi::add_signer(&mut cms, &identity.leaf, key, digest(algorithm))
        .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    for certificate in std::iter::once(&identity.leaf).chain(identity.chain.iter()) {
        mailx_smime_ffi::add_certificate(&mut cms, certificate)
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
    }
    for certificate in chain {
        let certificate =
            X509::from_der(certificate).map_err(|_| SmimeFailure::CertificateInvalid)?;
        mailx_smime_ffi::add_certificate(&mut cms, &certificate)
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
    }
    mailx_smime_ffi::finalize_detached(&mut cms, content)
        .map_err(|_| SmimeFailure::SignatureInvalid)?;
    cms.to_der().map_err(|_| SmimeFailure::SignatureInvalid)
}

pub(crate) fn verify_detached(
    signature_der: &[u8],
    content: &[u8],
    trust: &X509Store,
    expected_sender: Option<&str>,
) -> SmimeSignatureStatus {
    verify_inner(signature_der, Some(content), trust, expected_sender)
}

fn verify_inner(
    signature_der: &[u8],
    content: Option<&[u8]>,
    trust: &X509Store,
    expected_sender: Option<&str>,
) -> SmimeSignatureStatus {
    let Ok(mut cms) = parse_cms(signature_der) else {
        return SmimeSignatureStatus::Unsupported;
    };
    let certificates = mailx_smime_ffi::embedded_certificates(&cms);
    let Ok(stack) = mailx_smime_ffi::certificate_stack(&certificates) else {
        return SmimeSignatureStatus::Unsupported;
    };
    // First prove content integrity independently of certificate trust.
    let flags = CMSOptions::BINARY | CMSOptions::NO_SIGNER_CERT_VERIFY;
    if cms
        .verify(Some(&stack), None, content, None, flags)
        .is_err()
    {
        return SmimeSignatureStatus::Invalid;
    }
    let signers = mailx_smime_ffi::signer_certificates(&mut cms);
    let Some(signer) = signers.first() else {
        return SmimeSignatureStatus::Invalid;
    };
    let addresses: Vec<String> = LoadedCertificate {
        leaf: signer.clone(),
        chain: Vec::new(),
        private_key: None,
    }
    .email_addresses();
    let info = SmimeSignatureInfo {
        fingerprint_sha256: fingerprint(signer),
        subject: name_string(signer.subject_name()),
        issuer: name_string(signer.issuer_name()),
        email_addresses: addresses.clone(),
        signing_time: None,
        digest_algorithm: "unknown".into(),
    };
    if addresses.is_empty()
        || expected_sender.is_some_and(|sender| {
            !addresses
                .iter()
                .any(|address| address.eq_ignore_ascii_case(sender))
        })
    {
        return SmimeSignatureStatus::InvalidPurpose { signer: info };
    }
    let untrusted = certificates
        .into_iter()
        .filter(|certificate| certificate != signer)
        .collect::<Vec<_>>();
    let Ok(untrusted) = mailx_smime_ffi::certificate_stack(&untrusted) else {
        return SmimeSignatureStatus::Invalid;
    };
    let now = match openssl::asn1::Asn1Time::days_from_now(0) {
        Ok(now) => now,
        Err(_) => return SmimeSignatureStatus::Invalid,
    };
    let expires_first = matches!(
        signer.not_before().compare(&now),
        Ok(std::cmp::Ordering::Greater)
    ) || matches!(
        signer.not_after().compare(&now),
        Ok(std::cmp::Ordering::Less)
    );
    let Ok(mut context) = openssl::x509::X509StoreContext::new() else {
        return SmimeSignatureStatus::Invalid;
    };
    let verified = context.init(trust, signer, &untrusted, |context| context.verify_cert());
    match verified {
        Ok(true) if expires_first => SmimeSignatureStatus::Expired { signer: info },
        Ok(true) => SmimeSignatureStatus::Valid { signer: info },
        Ok(false) if expires_first => SmimeSignatureStatus::Expired { signer: info },
        Ok(false) => SmimeSignatureStatus::Untrusted { signer: info },
        Err(_) => SmimeSignatureStatus::Invalid,
    }
}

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
    let mut certificates = Vec::new();
    for recipient in recipients {
        certificates.push(recipient.leaf.clone());
        certificates.extend(recipient.chain.iter().cloned());
    }
    for intermediate in chain {
        certificates
            .push(X509::from_der(intermediate).map_err(|_| SmimeFailure::CertificateInvalid)?);
    }
    let Ok(certificates) = mailx_smime_ffi::certificate_stack(&certificates) else {
        return Err(SmimeFailure::CertificateInvalid);
    };
    CmsContentInfo::encrypt(
        &certificates,
        content,
        cipher(algorithm),
        CMSOptions::BINARY,
    )
    .and_then(|cms| cms.to_der())
    .map_err(|_| SmimeFailure::UnsupportedAlgorithm)
}

pub(crate) fn decrypt(
    encrypted_der: &[u8],
    identities: &[(LoadedCertificate, PKey<Private>)],
) -> Result<Vec<u8>, SmimeFailure> {
    let cms = parse_cms(encrypted_der)?;
    for (identity, key) in identities {
        if let Ok(plaintext) = cms.decrypt(key, &identity.leaf) {
            return Ok(plaintext);
        }
    }
    Err(SmimeFailure::DecryptFailed)
}

/// Trust anchors for import validation. Chain verification still checks time
/// and purpose whenever a message is processed.
pub(crate) fn validate_trust_anchor(certificate: &X509) -> Result<(), SmimeFailure> {
    if is_ca(certificate) {
        Ok(())
    } else {
        Err(SmimeFailure::CertificateInvalid)
    }
}
