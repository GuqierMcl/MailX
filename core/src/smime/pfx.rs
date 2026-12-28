//! PKCS#12 (PFX) archive parsing.
//!
//! The `pkcs12` crate supplies the ASN.1 structures and the RFC 7292 KDF,
//! while password-based encryption is delegated to `pkcs5` (PBES2) and
//! `des`/`rc2`/`cbc` (RFC 7292 PBES1 3DES/RC2), all pure Rust. Legacy RC4
//! archives are rejected rather than silently mis-parsed.
use cbc02::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use cms::content_info::ContentInfo;
use cms::enveloped_data::EncryptedContentInfo;
use const_oid::ObjectIdentifier;
use der::{
    Decode, DecodeValue, Encode, FixedTag, Header, Reader, Tag, TagNumber, Tagged,
    asn1::{AnyRef, OctetString, OctetStringRef},
};
use hmac::{Hmac, Mac};
use pkcs12::cert_type::CertBag;
use pkcs12::digest_info::DigestInfo;
use pkcs12::kdf::{Pkcs12KeyType, derive_key, derive_key_utf8};
use pkcs12::pfx::Pfx;
use pkcs12::safe_bag::SafeContents;
use sha1::Sha1;
use sha2::Sha256;
use spki::AlgorithmIdentifierRef;
use subtle::ConstantTimeEq;
use x509_cert::Certificate;

use super::key::{KeyError, SmimePrivateKey};
use super::types::SmimeFailure;

/// `id-data` from RFC 5911 — a plaintext SafeContents payload.
const ID_DATA: ObjectIdentifier = const_oid::db::rfc5911::ID_DATA;
/// `id-encryptedData` from RFC 5911 — a PBES2-protected SafeContents payload.
const ID_ENCRYPTED_DATA: ObjectIdentifier = const_oid::db::rfc5911::ID_ENCRYPTED_DATA;
const KEY_BAG: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.10.1.1");
const SHROUDED_KEY_BAG: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.10.1.2");
const CERT_BAG: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.10.1.3");
/// `pkcs-9 x509Certificate` certificate type.
const X509_CERTIFICATE: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.22.1");
/// `hmacWithSHA1` / `hmacWithSHA256`, used by PKCS#12 MACs.
const HMAC_SHA1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.2.7");
const HMAC_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.2.9");
/// Some PKCS#12 writers (including OpenSSL) name the digest OID directly.
const SHA1: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.14.3.2.26");
/// RFC 7292 Appendix B.1: `pbeWithSHAAnd3-KeyTripleDES-CBC` and
/// `pbeWithSHAAnd2-KeyTripleDES-CBC`, the default for many Windows/Outlook
/// `.p12` exports.
const PBE_SHA1_3DES: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.1.3");
const PBE_SHA1_2DES: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.1.4");
/// RFC 7292 Appendix B.2: `pbeWithSHAAnd128BitRC2-CBC` and
/// `pbeWithSHAAnd40BitRC2-CBC`, still produced by OpenSSL's legacy provider.
const PBE_SHA1_RC2_128: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.1.5");
const PBE_SHA1_RC2_40: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.12.1.6");

/// Rewrites BER indefinite-length constructed TLVs into definite-length DER.
///
/// Windows CryptoAPI, Outlook and older OpenSSL PKCS#12 writers emit indefinite
/// lengths (`0x80` + EOC), which `der`'s strict DER decoder rejects with
/// `CertificateInvalid`. Primitive contents are copied verbatim, so the
/// `authSafe` payload covered by the archive MAC stays byte-identical.
pub(crate) fn normalize_ber(input: &[u8]) -> Result<Vec<u8>, SmimeFailure> {
    normalize_ber_with(input, false)
}

/// Rewrites a CMS `EnvelopedData` BER document into DER.
///
/// In addition to indefinite lengths, Outlook chunks `encryptedContent` into
/// multiple primitive OCTET STRINGs inside a constructed `[0]` implicit
/// OCTET STRING (`A0 80 04 ... 04 ... 00 00`). DER only allows the primitive
/// form, so those chunks are concatenated into one `[0]` primitive value.
/// Only `EnvelopedData` inputs may use this mode: `SignedData` also has a
/// `[0] EXPLICIT OCTET STRING` field (eContent) that must stay constructed.
pub(crate) fn normalize_cms_ber(input: &[u8]) -> Result<Vec<u8>, SmimeFailure> {
    normalize_ber_with(input, true)
}

fn normalize_ber_with(input: &[u8], merge_cms_octets: bool) -> Result<Vec<u8>, SmimeFailure> {
    let mut out = Vec::with_capacity(input.len());
    let mut pos = 0;
    while pos < input.len() {
        let tlv = ber_tlv(input, &mut pos, false, 0, merge_cms_octets)?
            .ok_or(SmimeFailure::CertificateInvalid)?;
        out.extend_from_slice(&encode_ber_tlv(&tlv)?);
    }
    Ok(out)
}

struct BerTlv {
    tag: Vec<u8>,
    content: Vec<u8>,
}

fn ber_tlv(
    input: &[u8],
    pos: &mut usize,
    allow_eoc: bool,
    depth: usize,
    merge_cms_octets: bool,
) -> Result<Option<BerTlv>, SmimeFailure> {
    if depth > 32 || *pos >= input.len() {
        return Err(SmimeFailure::CertificateInvalid);
    }
    if input[*pos] == 0x00 && input.get(*pos + 1) == Some(&0x00) {
        if !allow_eoc {
            return Err(SmimeFailure::CertificateInvalid);
        }
        *pos += 2;
        return Ok(None);
    }
    let tag_start = *pos;
    let first = input[*pos];
    *pos += 1;
    if first & 0x1f == 0x1f {
        loop {
            let next = *input.get(*pos).ok_or(SmimeFailure::CertificateInvalid)?;
            *pos += 1;
            if next & 0x80 == 0 {
                break;
            }
        }
    }
    let tag = input[tag_start..*pos].to_vec();
    let constructed = first & 0x20 != 0;
    let len_byte = *input.get(*pos).ok_or(SmimeFailure::CertificateInvalid)?;
    *pos += 1;

    if len_byte == 0x80 {
        if !constructed {
            return Err(SmimeFailure::CertificateInvalid);
        }
        let mut children = Vec::new();
        while let Some(child) = ber_tlv(input, pos, true, depth + 1, merge_cms_octets)? {
            children.push(child);
        }
        return Ok(Some(combine_children(tag, children, merge_cms_octets)?));
    }
    let len = if len_byte < 0x80 {
        len_byte as usize
    } else {
        let count = (len_byte & 0x7f) as usize;
        if count == 0 || count > 4 {
            return Err(SmimeFailure::CertificateInvalid);
        }
        let bytes = input
            .get(*pos..*pos + count)
            .ok_or(SmimeFailure::CertificateInvalid)?;
        *pos += count;
        bytes.iter().try_fold(0usize, |acc, &byte| {
            acc.checked_mul(256)
                .and_then(|value| value.checked_add(byte as usize))
                .ok_or(SmimeFailure::CertificateInvalid)
        })?
    };
    let end = pos
        .checked_add(len)
        .ok_or(SmimeFailure::CertificateInvalid)?;
    let raw = input
        .get(*pos..end)
        .ok_or(SmimeFailure::CertificateInvalid)?;
    *pos = end;
    if constructed {
        let mut child_pos = 0;
        let mut children = Vec::new();
        while child_pos < raw.len() {
            let child = ber_tlv(raw, &mut child_pos, false, depth + 1, merge_cms_octets)?
                .ok_or(SmimeFailure::CertificateInvalid)?;
            children.push(child);
        }
        combine_children(tag, children, merge_cms_octets).map(Some)
    } else {
        Ok(Some(BerTlv {
            tag,
            content: raw.to_vec(),
        }))
    }
}

/// Reassembles constructed children, collapsing the two BER string forms that
/// cannot survive as DER: universal constructed OCTET STRINGs (`0x24`) and,
/// for `EnvelopedData`, the `[0]` implicit OCTET STRING holding chunked CMS
/// ciphertext. A `[0] EXPLICIT` wrapper around a SEQUENCE is left alone.
fn combine_children(
    tag: Vec<u8>,
    children: Vec<BerTlv>,
    merge_cms_octets: bool,
) -> Result<BerTlv, SmimeFailure> {
    let octet_chunks =
        !children.is_empty() && children.iter().all(|child| child.tag.as_slice() == b"\x04");
    if octet_chunks && tag.as_slice() == b"\x24" {
        let mut content = Vec::new();
        for child in children {
            content.extend_from_slice(&child.content);
        }
        return Ok(BerTlv {
            tag: vec![0x04],
            content,
        });
    }
    if merge_cms_octets && octet_chunks && tag.as_slice() == b"\xa0" {
        let mut content = Vec::new();
        for child in children {
            content.extend_from_slice(&child.content);
        }
        return Ok(BerTlv {
            tag: vec![0x80],
            content,
        });
    }
    let mut content = Vec::new();
    for child in &children {
        content.extend_from_slice(&encode_ber_tlv(child)?);
    }
    Ok(BerTlv { tag, content })
}

fn encode_ber_tlv(tlv: &BerTlv) -> Result<Vec<u8>, SmimeFailure> {
    let len = tlv.content.len();
    let mut out = Vec::with_capacity(tlv.tag.len() + 5 + len);
    out.extend_from_slice(&tlv.tag);
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = len.to_be_bytes();
        let start = bytes
            .iter()
            .position(|&byte| byte != 0)
            .unwrap_or(bytes.len() - 1);
        let significant = &bytes[start..];
        out.push(0x80 | significant.len() as u8);
        out.extend_from_slice(significant);
    }
    out.extend_from_slice(&tlv.content);
    Ok(out)
}

/// The contents of a parsed PFX archive.
pub(crate) struct PfxArchive {
    pub leaf: Certificate,
    pub chain: Vec<Certificate>,
    pub private_key: Option<SmimePrivateKey>,
}

/// Parses a PKCS#12 archive protected with `password`.
pub(crate) fn parse(der: &[u8], password: &[u8]) -> Result<PfxArchive, SmimeFailure> {
    let der = normalize_ber(der)?;
    let pfx = Pfx::from_der(&der).map_err(|_| SmimeFailure::CertificateInvalid)?;

    // `ContentInfo.content` is the inner value of the `[0] EXPLICIT` field.
    // `to_der()` restores tag and length: for `id-data` it is an OCTET STRING
    // whose payload is the DER-encoded `AuthenticatedSafe`; for
    // `id-encryptedData` it is the `EncryptedData` SEQUENCE.
    let auth_safe_der = pfx
        .auth_safe
        .content
        .to_der()
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    let (authenticated_safe_der, mac_message) = if pfx.auth_safe.content_type == ID_DATA {
        let octets =
            OctetString::from_der(&auth_safe_der).map_err(|_| SmimeFailure::CertificateInvalid)?;
        let payload = octets.as_bytes().to_vec();
        (payload.clone(), payload)
    } else if pfx.auth_safe.content_type == ID_ENCRYPTED_DATA {
        let encrypted = EncryptedDataContent::from_der(&auth_safe_der)
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
        let plaintext = decrypt_pbes2(&encrypted.info, password)?;
        (plaintext.clone(), plaintext)
    } else {
        return Err(SmimeFailure::UnsupportedAlgorithm);
    };

    // RFC 7292 §5.1: the MAC covers the AuthenticatedSafe payload, excluding
    // the outer OCTET STRING tag and length bytes. Verify it before trusting
    // anything extracted from the archive.
    if let Some(mac_data) = pfx.mac_data.as_ref() {
        verify_mac(
            &mac_data.mac,
            mac_data.mac_salt.as_bytes(),
            mac_data.iterations,
            password,
            &mac_message,
        )?;
    }

    // AuthenticatedSafe ::= SEQUENCE OF ContentInfo. Each entry carries one
    // SafeContents, either in the clear (`id-data`, an OCTET STRING) or
    // encrypted with PBES1/PBES2 (`id-encryptedData`). The payload itself may
    // still use BER indefinite lengths inside the OCTET STRING.
    let authenticated_safe_der = normalize_ber(&authenticated_safe_der)?;
    let containers = Vec::<ContentInfo>::from_der(&authenticated_safe_der)
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    let mut archives: Vec<SafeContents> = Vec::new();
    for container in containers {
        let content_der = container
            .content
            .to_der()
            .map_err(|_| SmimeFailure::CertificateInvalid)?;
        let bags_der = if container.content_type == ID_DATA {
            let octets = OctetString::from_der(&content_der)
                .map_err(|_| SmimeFailure::CertificateInvalid)?;
            octets.as_bytes().to_vec()
        } else if container.content_type == ID_ENCRYPTED_DATA {
            let encrypted = EncryptedDataContent::from_der(&content_der)
                .map_err(|_| SmimeFailure::CertificateInvalid)?;
            decrypt_pbes2(&encrypted.info, password)?
        } else {
            return Err(SmimeFailure::UnsupportedAlgorithm);
        };
        let bags_der = normalize_ber(&bags_der)?;
        let bags =
            SafeContents::from_der(&bags_der).map_err(|_| SmimeFailure::CertificateInvalid)?;
        archives.push(bags);
    }
    collect_bags(archives, password)
}

/// Walks safe bags into a leaf certificate, its chain, and one private key.
///
/// PKCS#12 producers do not guarantee that the leaf certificate is the first
/// certificate bag. Select the certificate matching the private key instead of
/// relying on bag order; otherwise a chain-first archive is rejected as a
/// certificate/private-key mismatch even though the password is correct.
fn collect_bags(archives: Vec<SafeContents>, password: &[u8]) -> Result<PfxArchive, SmimeFailure> {
    let mut certificates = Vec::new();
    let mut private_keys = Vec::new();
    for bags in archives {
        for bag in bags {
            // `SafeBag.bag_value` stores the complete `[0] EXPLICIT` TLV
            // produced by the `pkcs12` decoder; unwrap it to the inner bag TLV.
            let value = normalize_ber(bag_value_tlv(&bag.bag_value)?)?;
            match bag.bag_id {
                CERT_BAG => {
                    if let Some(certificate) = parse_certificate_bag(&value)? {
                        let der = certificate
                            .to_der()
                            .map_err(|_| SmimeFailure::CertificateInvalid)?;
                        if !certificates.iter().any(|existing: &Certificate| {
                            existing.to_der().is_ok_and(|existing| existing == der)
                        }) {
                            certificates.push(certificate);
                        }
                    }
                }
                KEY_BAG => {
                    if let Ok(info) = pkcs8::PrivateKeyInfo::from_der(&value) {
                        private_keys
                            .push(SmimePrivateKey::from_pkcs8(&info).map_err(map_key_error)?);
                    }
                }
                SHROUDED_KEY_BAG => {
                    private_keys.push(decrypt_shrouded_key(&value, password)?);
                }
                // Nested safe contents are rare; ignore them rather than risk
                // attributing a key to the wrong certificate.
                _ => {}
            }
        }
    }
    if certificates.is_empty() {
        return Err(SmimeFailure::CertificateMissing);
    }

    let private_key = private_keys
        .iter()
        .find(|key| {
            key.public_key_der().is_ok_and(|public| {
                certificates.iter().any(|certificate| {
                    certificate
                        .tbs_certificate
                        .subject_public_key_info
                        .to_der()
                        .is_ok_and(|spki| spki == public)
                })
            })
        })
        .cloned()
        .or_else(|| private_keys.first().cloned());

    let leaf_index = private_key.as_ref().map_or_else(
        || {
            certificates
                .iter()
                .position(|certificate| {
                    !super::certificate::email_addresses(certificate).is_empty()
                })
                .unwrap_or(0)
        },
        |key| {
            key.public_key_der().ok().map_or(0, |public| {
                certificates
                    .iter()
                    .position(|certificate| {
                        certificate
                            .tbs_certificate
                            .subject_public_key_info
                            .to_der()
                            .is_ok_and(|spki| spki == public)
                    })
                    .unwrap_or(0)
            })
        },
    );
    let leaf = certificates.remove(leaf_index);
    Ok(PfxArchive {
        leaf,
        chain: certificates,
        private_key,
    })
}

/// Strips the `[0] EXPLICIT` wrapper stored in a decoded `SafeBag`.
fn bag_value_tlv(value: &[u8]) -> Result<&[u8], SmimeFailure> {
    if value.first() != Some(&0xA0) {
        return Ok(value);
    }
    let any = AnyRef::from_der(value).map_err(|_| SmimeFailure::CertificateInvalid)?;
    let Tag::ContextSpecific { number, .. } = any.tag() else {
        return Err(SmimeFailure::CertificateInvalid);
    };
    if number != TagNumber::N0 {
        return Err(SmimeFailure::CertificateInvalid);
    }
    Ok(any.value())
}

/// Minimal decoder for the CMS `EncryptedData` wrapper PKCS#12 uses for the
/// authenticated safe. Only its `encryptedContentInfo` is relevant.
struct EncryptedDataContent {
    info: EncryptedContentInfo,
}

impl<'a> DecodeValue<'a> for EncryptedDataContent {
    fn decode_value<R: Reader<'a>>(reader: &mut R, header: Header) -> der::Result<Self> {
        reader.read_nested(header.length, |reader| {
            let _version: der::asn1::UintRef = reader.decode()?;
            let info = EncryptedContentInfo::decode(reader)?;
            Ok(Self { info })
        })
    }
}

impl FixedTag for EncryptedDataContent {
    const TAG: Tag = Tag::Sequence;
}

/// RFC 7292 Appendix B.1 `PbeParameter ::= SEQUENCE { salt OCTET STRING, iterations INTEGER }`.
struct Pkcs12PbeParams {
    salt: Vec<u8>,
    iterations: i32,
}

impl<'a> DecodeValue<'a> for Pkcs12PbeParams {
    fn decode_value<R: Reader<'a>>(reader: &mut R, header: Header) -> der::Result<Self> {
        reader.read_nested(header.length, |reader| {
            let salt = reader.decode::<OctetString>()?.as_bytes().to_vec();
            let iterations = reader.decode::<i32>()?;
            Ok(Self { salt, iterations })
        })
    }
}

impl FixedTag for Pkcs12PbeParams {
    const TAG: Tag = Tag::Sequence;
}

/// Minimal decoder for `EncryptedPrivateKeyInfo` (RFC 5208 § 6) that keeps the
/// algorithm identifier opaque. `pkcs8::EncryptedPrivateKeyInfo` types its
/// algorithm as `pkcs5::EncryptionScheme`, which rejects PKCS#12-specific
/// PBES1 OIDs (`pbeWithSHAAnd3-KeyTripleDES-CBC`) used by `pkcs8ShroudedKeyBag`.
struct ShroudedKeyInfo<'a> {
    encryption_algorithm: AlgorithmIdentifierRef<'a>,
    encrypted_data: &'a [u8],
}

impl<'a> DecodeValue<'a> for ShroudedKeyInfo<'a> {
    fn decode_value<R: Reader<'a>>(reader: &mut R, header: Header) -> der::Result<Self> {
        reader.read_nested(header.length, |reader| {
            let encryption_algorithm = reader.decode()?;
            let encrypted_data = OctetStringRef::decode(reader)?.as_bytes();
            Ok(Self {
                encryption_algorithm,
                encrypted_data,
            })
        })
    }
}

impl FixedTag for ShroudedKeyInfo<'_> {
    const TAG: Tag = Tag::Sequence;
}

/// Decrypts either PBES2 (`pkcs5`) or RFC 7292 PBES1 3DES/RC2-CBC encrypted bags.
fn decrypt_algorithm(
    algorithm_der: &[u8],
    ciphertext: &[u8],
    password: &[u8],
) -> Result<Vec<u8>, SmimeFailure> {
    let algorithm = AlgorithmIdentifierRef::from_der(algorithm_der)
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    if matches!(
        algorithm.oid,
        PBE_SHA1_3DES | PBE_SHA1_2DES | PBE_SHA1_RC2_128 | PBE_SHA1_RC2_40
    ) {
        return decrypt_legacy_pbe(
            algorithm.oid,
            algorithm.parameters.as_ref(),
            ciphertext,
            password,
        );
    }
    let scheme = pkcs5::EncryptionScheme::try_from(algorithm_der)
        .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?;
    scheme
        .decrypt(password, ciphertext)
        .map_err(|_| SmimeFailure::WrongPassword)
}

/// Supported RFC 7292 Appendix B.2 PBES1 ciphers.
enum LegacyPbeCipher {
    DesEde3,
    DesEde2,
    Rc2,
}

/// Decrypts an RFC 7292 Appendix B.2 3DES/RC2-CBC encrypted bag using the PKCS#12
/// BMPString KDF for both the key and the 8-byte IV.
fn decrypt_legacy_pbe(
    oid: ObjectIdentifier,
    params: Option<&AnyRef<'_>>,
    ciphertext: &[u8],
    password: &[u8],
) -> Result<Vec<u8>, SmimeFailure> {
    let (key_len, cipher) = match oid {
        PBE_SHA1_3DES => (24, LegacyPbeCipher::DesEde3),
        PBE_SHA1_2DES => (16, LegacyPbeCipher::DesEde2),
        PBE_SHA1_RC2_128 => (16, LegacyPbeCipher::Rc2),
        PBE_SHA1_RC2_40 => (5, LegacyPbeCipher::Rc2),
        _ => return Err(SmimeFailure::UnsupportedAlgorithm),
    };
    let params = params.ok_or(SmimeFailure::CertificateInvalid)?;
    let params_der = params
        .to_der()
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    let pbe =
        Pkcs12PbeParams::from_der(&params_der).map_err(|_| SmimeFailure::CertificateInvalid)?;
    if pbe.iterations <= 0 {
        return Err(SmimeFailure::UnsupportedAlgorithm);
    }
    let password = std::str::from_utf8(password).map_err(|_| SmimeFailure::WrongPassword)?;
    let key = derive_key_utf8::<Sha1>(
        password,
        &pbe.salt,
        Pkcs12KeyType::EncryptionKey,
        pbe.iterations,
        key_len,
    )
    .map_err(|_| SmimeFailure::CertificateInvalid)?;
    let iv = derive_key_utf8::<Sha1>(password, &pbe.salt, Pkcs12KeyType::Iv, pbe.iterations, 8)
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    let plaintext = match cipher {
        LegacyPbeCipher::DesEde3 => cbc02::Decryptor::<des::TdesEde3>::new_from_slices(&key, &iv)
            .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?
            .decrypt_padded_vec::<Pkcs7>(ciphertext),
        LegacyPbeCipher::DesEde2 => cbc02::Decryptor::<des::TdesEde2>::new_from_slices(&key, &iv)
            .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?
            .decrypt_padded_vec::<Pkcs7>(ciphertext),
        LegacyPbeCipher::Rc2 => cbc02::Decryptor::<rc2::Rc2>::new_from_slices(&key, &iv)
            .map_err(|_| SmimeFailure::UnsupportedAlgorithm)?
            .decrypt_padded_vec::<Pkcs7>(ciphertext),
    };
    plaintext.map_err(|_| SmimeFailure::WrongPassword)
}

/// Decrypts the `EncryptedData` content info used by PKCS#12 bags.
fn decrypt_pbes2(info: &EncryptedContentInfo, password: &[u8]) -> Result<Vec<u8>, SmimeFailure> {
    let algorithm_der = info
        .content_enc_alg
        .to_der()
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    let ciphertext = info
        .encrypted_content
        .as_ref()
        .ok_or(SmimeFailure::CertificateInvalid)?
        .as_bytes();
    decrypt_algorithm(&algorithm_der, ciphertext, password)
}

/// Decrypts a `pkcs8ShroudedKeyBag` – an encrypted PKCS#8 PrivateKeyInfo.
fn decrypt_shrouded_key(value: &[u8], password: &[u8]) -> Result<SmimePrivateKey, SmimeFailure> {
    let encrypted =
        ShroudedKeyInfo::from_der(value).map_err(|_| SmimeFailure::CertificateInvalid)?;
    let algorithm_der = encrypted
        .encryption_algorithm
        .to_der()
        .map_err(|_| SmimeFailure::CertificateInvalid)?;
    let document = decrypt_algorithm(&algorithm_der, encrypted.encrypted_data, password)?;
    let info =
        pkcs8::PrivateKeyInfo::from_der(&document).map_err(|_| SmimeFailure::CertificateInvalid)?;
    SmimePrivateKey::from_pkcs8(&info).map_err(map_key_error)
}

/// Parses a `certBag` (RFC 7292 § 4.2.3) and returns its X.509 certificate.
fn parse_certificate_bag(value: &[u8]) -> Result<Option<Certificate>, SmimeFailure> {
    let bag = CertBag::from_der(value).map_err(|_| SmimeFailure::CertificateInvalid)?;
    if bag.cert_id != X509_CERTIFICATE {
        return Ok(None);
    }
    Certificate::from_der(bag.cert_value.as_bytes())
        .map(Some)
        .map_err(|_| SmimeFailure::CertificateInvalid)
}

fn map_key_error(error: KeyError) -> SmimeFailure {
    match error {
        KeyError::Unsupported => SmimeFailure::UnsupportedAlgorithm,
        KeyError::Malformed => SmimeFailure::CertificateInvalid,
    }
}

/// Verifies the archive MAC (RFC 7292 § 4) with the crate's RFC 7292 KDF and a
/// constant-time comparison.
fn verify_mac(
    digest_info: &DigestInfo,
    salt: &[u8],
    iterations: i32,
    password: &[u8],
    authenticated_safe: &[u8],
) -> Result<(), SmimeFailure> {
    // `derive_key` wants a BMPString (UTF-16BE, no BOM, two terminating zero
    // bytes) rather than the raw UTF-8 password. Encode Unicode code points,
    // not individual UTF-8 bytes, so non-ASCII passwords work correctly.
    let utf16 = std::str::from_utf8(password)
        .map_err(|_| SmimeFailure::WrongPassword)?
        .encode_utf16()
        .collect::<Vec<_>>();
    let mut bmp_password = Vec::with_capacity((utf16.len() + 1) * 2);
    for unit in utf16 {
        bmp_password.extend_from_slice(&unit.to_be_bytes());
    }
    bmp_password.extend_from_slice(&[0, 0]);

    let computed = match digest_info.algorithm.oid {
        HMAC_SHA1 | SHA1 => {
            let key = derive_key::<Sha1>(&bmp_password, salt, Pkcs12KeyType::Mac, iterations, 20);
            let mut mac =
                Hmac::<Sha1>::new_from_slice(&key).map_err(|_| SmimeFailure::CertificateInvalid)?;
            mac.update(authenticated_safe);
            mac.finalize().into_bytes().to_vec()
        }
        HMAC_SHA256 | const_oid::db::rfc5912::ID_SHA_256 => {
            let key = derive_key::<Sha256>(&bmp_password, salt, Pkcs12KeyType::Mac, iterations, 32);
            let mut mac = Hmac::<Sha256>::new_from_slice(&key)
                .map_err(|_| SmimeFailure::CertificateInvalid)?;
            mac.update(authenticated_safe);
            mac.finalize().into_bytes().to_vec()
        }
        _ => return Err(SmimeFailure::UnsupportedAlgorithm),
    };

    if bool::from(computed.ct_eq(digest_info.digest.as_bytes())) {
        Ok(())
    } else {
        Err(SmimeFailure::WrongPassword)
    }
}
