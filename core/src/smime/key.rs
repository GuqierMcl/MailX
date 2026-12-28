//! Pure-Rust private key handling for S/MIME.
//!
//! OpenSSL's `PKey` is gone, so the key material is modelled as an explicit
//! enum. Only the algorithms S/MIME actually needs are supported: RSA for
//! transport encryption and signatures, and ECDSA over P-256/P-384 for
//! signatures.
//!
//! The concrete RSA/ECDSA key types from the `rsa`/`ecdsa` crates do not
//! implement `Zeroize`/`DefaultIsZeroes`, so they cannot be wrapped in
//! `zeroize::Zeroizing`. They do zeroize their own secret scalar material on
//! drop (via the underlying bigint/elliptic-curve types), which is why the
//! wrapper is intentionally omitted here.
use pkcs8::EncodePrivateKey;
use rsa::{RsaPrivateKey, RsaPublicKey};
use sha2::{Sha256, Sha384, Sha512};
use signature::{Keypair, SignatureEncoding, Signer};
use spki::{AlgorithmIdentifierOwned, DynSignatureAlgorithmIdentifier, EncodePublicKey};

/// Digests usable for CMS message digests and signatures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DigestAlgorithm {
    Sha256,
    Sha384,
    Sha512,
}

impl DigestAlgorithm {
    /// The algorithm identifier OID used in CMS `AlgorithmIdentifier` fields.
    pub(crate) const fn oid(self) -> const_oid::ObjectIdentifier {
        match self {
            Self::Sha256 => const_oid::db::rfc5912::ID_SHA_256,
            Self::Sha384 => const_oid::db::rfc5912::ID_SHA_384,
            Self::Sha512 => const_oid::db::rfc5912::ID_SHA_512,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "sha-256",
            Self::Sha384 => "sha-384",
            Self::Sha512 => "sha-512",
        }
    }
}

/// A parsed private key.
#[derive(Clone)]
pub(crate) enum SmimePrivateKey {
    Rsa(RsaPrivateKey),
    EcdsaP256(ecdsa::SigningKey<p256::NistP256>),
    EcdsaP384(ecdsa::SigningKey<p384::NistP384>),
}

/// Reasons a private key could not be parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyError {
    /// The key uses an algorithm this implementation does not support.
    Unsupported,
    /// The key bytes are malformed for their declared algorithm.
    Malformed,
}

impl SmimePrivateKey {
    /// Parses a PKCS#8 `PrivateKeyInfo` document.
    pub(crate) fn from_pkcs8(document: &pkcs8::PrivateKeyInfo<'_>) -> Result<Self, KeyError> {
        match document.algorithm.oid {
            const_oid::db::rfc5912::RSA_ENCRYPTION => RsaPrivateKey::try_from(document.clone())
                .map(Self::Rsa)
                .map_err(|_| KeyError::Malformed),
            const_oid::db::rfc5912::ID_EC_PUBLIC_KEY => {
                let curve = document
                    .algorithm
                    .parameters_oid()
                    .map_err(|_| KeyError::Malformed)?;
                match curve {
                    const_oid::db::rfc5912::SECP_256_R_1 => {
                        ecdsa::SigningKey::try_from(document.clone())
                            .map(Self::EcdsaP256)
                            .map_err(|_| KeyError::Malformed)
                    }
                    const_oid::db::rfc5912::SECP_384_R_1 => {
                        ecdsa::SigningKey::try_from(document.clone())
                            .map(Self::EcdsaP384)
                            .map_err(|_| KeyError::Malformed)
                    }
                    _ => Err(KeyError::Unsupported),
                }
            }
            _ => Err(KeyError::Unsupported),
        }
    }

    /// Serializes the key as an unencrypted PKCS#8 document.
    pub(crate) fn to_pkcs8(&self) -> Result<Vec<u8>, KeyError> {
        let document = match self {
            Self::Rsa(key) => key.to_pkcs8_der(),
            Self::EcdsaP256(key) => key.to_pkcs8_der(),
            Self::EcdsaP384(key) => key.to_pkcs8_der(),
        };
        document
            .map(|document| document.as_bytes().to_vec())
            .map_err(|_| KeyError::Malformed)
    }

    /// Returns the public key as a `SubjectPublicKeyInfo` document.
    ///
    /// Comparing these encodings proves that a private key belongs to a
    /// certificate without depending on a concrete key type.
    pub(crate) fn public_key_der(&self) -> Result<Vec<u8>, KeyError> {
        let document = match self {
            Self::Rsa(key) => RsaPublicKey::from(key).to_public_key_der(),
            Self::EcdsaP256(key) => key.verifying_key().to_public_key_der(),
            Self::EcdsaP384(key) => key.verifying_key().to_public_key_der(),
        };
        document
            .map(|document| document.as_bytes().to_vec())
            .map_err(|_| KeyError::Malformed)
    }
}

/// The signature produced by one of the supported algorithms.
///
/// CMS carries ECDSA signatures as a DER `SEQUENCE { r, s }`, which is what
/// the `ecdsa` crate already produces, so both variants are raw byte strings.
#[derive(Clone, Debug)]
pub(crate) struct SmimeSignature(pub(crate) Vec<u8>);

/// A signing key that the CMS builder can use directly.
///
/// The `cms` builder is generic over the key type, so RSA and ECDSA cannot be
/// passed to it side by side. This wrapper owns the concrete signing key and
/// implements the `signature` traits once, dispatching to the right algorithm.
pub(crate) enum SmimeSigner {
    RsaSha256(rsa::pkcs1v15::SigningKey<Sha256>),
    RsaSha384(rsa::pkcs1v15::SigningKey<Sha384>),
    RsaSha512(rsa::pkcs1v15::SigningKey<Sha512>),
    EcdsaP256(ecdsa::SigningKey<p256::NistP256>),
    EcdsaP384(ecdsa::SigningKey<p384::NistP384>),
}

impl SmimeSigner {
    /// Builds the signer for `key` and `digest`.
    pub(crate) fn new(key: &SmimePrivateKey, digest: DigestAlgorithm) -> Option<Self> {
        match (key, digest) {
            (SmimePrivateKey::Rsa(key), DigestAlgorithm::Sha256) => {
                Some(Self::RsaSha256(rsa::pkcs1v15::SigningKey::new(key.clone())))
            }
            (SmimePrivateKey::Rsa(key), DigestAlgorithm::Sha384) => {
                Some(Self::RsaSha384(rsa::pkcs1v15::SigningKey::new(key.clone())))
            }
            (SmimePrivateKey::Rsa(key), DigestAlgorithm::Sha512) => {
                Some(Self::RsaSha512(rsa::pkcs1v15::SigningKey::new(key.clone())))
            }
            (SmimePrivateKey::EcdsaP256(key), _) => Some(Self::EcdsaP256(key.clone())),
            (SmimePrivateKey::EcdsaP384(key), _) => Some(Self::EcdsaP384(key.clone())),
        }
    }
}

/// The verifying key that matches a [`SmimeSigner`].
///
/// Required by the `signature::Keypair` bound on the CMS signer; the CMS
/// builder only uses the signing side, so these key payloads are never read.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) enum SmimeVerifyingKey {
    RsaSha256(rsa::pkcs1v15::VerifyingKey<Sha256>),
    RsaSha384(rsa::pkcs1v15::VerifyingKey<Sha384>),
    RsaSha512(rsa::pkcs1v15::VerifyingKey<Sha512>),
    EcdsaP256(p256::ecdsa::VerifyingKey),
    EcdsaP384(p384::ecdsa::VerifyingKey),
}

impl Keypair for SmimeSigner {
    type VerifyingKey = SmimeVerifyingKey;

    fn verifying_key(&self) -> Self::VerifyingKey {
        match self {
            Self::RsaSha256(key) => SmimeVerifyingKey::RsaSha256(
                <rsa::pkcs1v15::SigningKey<Sha256> as Keypair>::verifying_key(key),
            ),
            Self::RsaSha384(key) => SmimeVerifyingKey::RsaSha384(
                <rsa::pkcs1v15::SigningKey<Sha384> as Keypair>::verifying_key(key),
            ),
            Self::RsaSha512(key) => SmimeVerifyingKey::RsaSha512(
                <rsa::pkcs1v15::SigningKey<Sha512> as Keypair>::verifying_key(key),
            ),
            Self::EcdsaP256(key) => SmimeVerifyingKey::EcdsaP256(*key.verifying_key()),
            Self::EcdsaP384(key) => SmimeVerifyingKey::EcdsaP384(*key.verifying_key()),
        }
    }
}

impl Signer<SmimeSignature> for SmimeSigner {
    fn try_sign(&self, message: &[u8]) -> signature::Result<SmimeSignature> {
        let bytes = match self {
            Self::RsaSha256(key) => key.try_sign(message)?.to_vec(),
            Self::RsaSha384(key) => key.try_sign(message)?.to_vec(),
            Self::RsaSha512(key) => key.try_sign(message)?.to_vec(),
            Self::EcdsaP256(key) => {
                let sig: p256::ecdsa::Signature = key.try_sign(message)?;
                // RFC 5751 carries ECDSA signatures as DER `ECDSA-Sig-Value`.
                sig.to_der().to_vec()
            }
            Self::EcdsaP384(key) => {
                let sig: p384::ecdsa::Signature = key.try_sign(message)?;
                sig.to_der().to_vec()
            }
        };
        Ok(SmimeSignature(bytes))
    }
}

impl spki::SignatureBitStringEncoding for SmimeSignature {
    fn to_bitstring(&self) -> der::Result<der::asn1::BitString> {
        der::asn1::BitString::from_bytes(&self.0)
    }
}

impl DynSignatureAlgorithmIdentifier for SmimeSigner {
    fn signature_algorithm_identifier(&self) -> spki::Result<AlgorithmIdentifierOwned> {
        Ok(match self {
            Self::RsaSha256(_) => AlgorithmIdentifierOwned {
                oid: const_oid::db::rfc5912::SHA_256_WITH_RSA_ENCRYPTION,
                parameters: Some(der::Any::null()),
            },
            Self::RsaSha384(_) => AlgorithmIdentifierOwned {
                oid: const_oid::db::rfc5912::SHA_384_WITH_RSA_ENCRYPTION,
                parameters: Some(der::Any::null()),
            },
            Self::RsaSha512(_) => AlgorithmIdentifierOwned {
                oid: const_oid::db::rfc5912::SHA_512_WITH_RSA_ENCRYPTION,
                parameters: Some(der::Any::null()),
            },
            Self::EcdsaP256(_) => AlgorithmIdentifierOwned {
                oid: const_oid::db::rfc5912::ECDSA_WITH_SHA_256,
                parameters: None,
            },
            Self::EcdsaP384(_) => AlgorithmIdentifierOwned {
                oid: const_oid::db::rfc5912::ECDSA_WITH_SHA_384,
                parameters: None,
            },
        })
    }
}

/// The digest used with a given key type.
pub(crate) fn digest_for(key: &SmimePrivateKey, requested: DigestAlgorithm) -> DigestAlgorithm {
    match key {
        SmimePrivateKey::EcdsaP256(_) => DigestAlgorithm::Sha256,
        SmimePrivateKey::EcdsaP384(_) => DigestAlgorithm::Sha384,
        SmimePrivateKey::Rsa(_) => requested,
    }
}
