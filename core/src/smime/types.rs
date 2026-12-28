//! S/MIME contracts shared by the core and every host (RFC 5751).
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::secrets::SecretValue;

pub const MAX_SMIME_IMPORT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_SMIME_CERT_CHAIN: usize = 16;
pub const MAX_SMIME_PLAINTEXT_BYTES: usize = crate::mail::render::MAX_MESSAGE_BYTES;

/// File contents travel as base64; the backend never opens arbitrary paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SmimeCredentialFormat {
    Pem,
    Der,
    Pfx,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SmimeSendMode {
    #[default]
    Sign,
    Encrypt,
    SignAndEncrypt,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SmimeDigest {
    #[default]
    Sha256,
    Sha384,
    Sha512,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SmimeCipher {
    #[default]
    Aes128Cbc,
    Aes256Cbc,
}

/// Protection selected for one outgoing message. IDs reference locally stored
/// certificates; no path or private key crosses the RPC boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SmimeSendOptions {
    #[serde(default)]
    pub mode: SmimeSendMode,
    /// Personal certificate and private key used to sign and to make the Sent
    /// copy readable when encrypting.
    pub identity_id: String,
    #[serde(default)]
    pub digest: SmimeDigest,
    #[serde(default)]
    pub cipher: SmimeCipher,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SmimeKeySource {
    pub name: String,
    /// Optional legacy format hint. New clients omit this and let the backend
    /// detect PEM, DER, PKCS#12 and PKCS#7 from the file contents.
    #[serde(default)]
    #[ts(optional)]
    pub format: Option<SmimeCredentialFormat>,
    /// PEM certificate chain, DER certificate, PKCS#12 archive, or PKCS#7
    /// SignedData (.p7s/.p7b/.p7c) containing public certificates.
    pub certificate_base64: String,
    /// Optional PEM/DER private key. Leave absent for public certificates/PFX.
    #[serde(default)]
    #[ts(optional)]
    pub private_key_base64: Option<String>,
    /// Import-only password for PFX or an encrypted PEM key. Never persisted.
    #[serde(default)]
    #[ts(type = "string | null")]
    pub password: Option<SecretValue>,
    /// Treat this certificate as a trust anchor rather than an identity.
    #[serde(default)]
    pub trust_ca: bool,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportSmimeCertificateRequest {
    pub source: SmimeKeySource,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SmimeCertificateInfo {
    pub id: String,
    pub name: String,
    pub fingerprint_sha256: String,
    pub subject: String,
    pub issuer: String,
    pub not_before: String,
    pub not_after: String,
    pub email_addresses: Vec<String>,
    pub has_private_key: bool,
    pub trust_ca: bool,
    pub can_sign: bool,
    pub can_encrypt: bool,
    pub imported_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SmimeCertificate {
    pub certificate: SmimeCertificateInfo,
    /// PEM certificate chain, safe to export (never includes a private key).
    pub pem_chain: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SmimeComposeStatus {
    pub sender_identity_id: Option<String>,
    pub recipients: Vec<SmimeRecipientStatus>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SmimeRecipientStatus {
    pub address: String,
    pub certificate_id: Option<String>,
    pub can_encrypt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SmimeSignatureInfo {
    pub fingerprint_sha256: String,
    pub subject: String,
    pub issuer: String,
    pub email_addresses: Vec<String>,
    pub signing_time: Option<String>,
    pub digest_algorithm: String,
    /// Validity window of the signer certificate, RFC 3339 in UTC.
    pub not_before: String,
    pub not_after: String,
    /// Public signer certificate (PEM). Safe to display, copy or import as a
    /// recipient certificate; never contains a private key.
    pub certificate_pem: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SmimeSignatureStatus {
    /// The decrypted message contains no signature.
    Unsigned,
    /// CMS signature is mathematically valid, and its chain is trusted now.
    Valid { signer: SmimeSignatureInfo },
    /// Signature is intact, but the certificate is expired or not yet valid.
    Expired { signer: SmimeSignatureInfo },
    /// Signature is intact, but its issuer is not in the configured trust store.
    Untrusted { signer: SmimeSignatureInfo },
    /// Certificate does not permit S/MIME signing or names another mailbox.
    InvalidPurpose { signer: SmimeSignatureInfo },
    /// Content, signed attributes or signature bytes do not match.
    Invalid,
    /// CMS is damaged or uses an unsupported algorithm.
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SmimeDecryptedAttachment {
    pub file_name: Option<String>,
    pub mime_type: String,
    /// Transfer-decoded bytes; the host must discard these with the transient result.
    pub content_base64: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SmimeDecryptedMessage {
    /// Complete decrypted RFC 5322 message. Held in memory by the host only.
    pub raw_mime_base64: String,
    pub subject: Option<String>,
    pub text: String,
    /// Sanitized HTML for an isolated, script-free view; remote images removed.
    pub html: Option<String>,
    pub attachments: Vec<SmimeDecryptedAttachment>,
    pub attachment_count: u32,
    pub signature: SmimeSignatureStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SmimeMessageResult {
    NotSmime,
    Signed { signature: SmimeSignatureStatus },
    Decrypted { message: SmimeDecryptedMessage },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SmimeFailure {
    CertificateMissing,
    PrivateKeyMissing,
    PrivateKeyMismatch,
    WrongPassword,
    CertificateExpired,
    NoPublicCertificate,
    CertificateUntrusted,
    CertificateInvalid,
    RecipientCertificateMissing { address: String },
    DecryptFailed,
    SignatureInvalid,
    UnsupportedAlgorithm,
    InvalidMime,
}

impl SmimeFailure {
    pub fn message(&self) -> &'static str {
        match self {
            Self::CertificateMissing => "找不到 S/MIME 证书。",
            Self::PrivateKeyMissing => "找不到用于签名或解密的私钥。",
            Self::PrivateKeyMismatch => "证书与私钥不匹配。",
            Self::WrongPassword => "证书密码错误，无法解锁私钥。",
            Self::CertificateExpired => "证书已过期或尚未生效。",
            Self::NoPublicCertificate => "此文件不包含可导入的公开证书。",
            Self::CertificateUntrusted => "证书链不受信任，请导入签发 CA。",
            Self::CertificateInvalid => "证书格式、用途或邮箱地址无效。",
            Self::RecipientCertificateMissing { .. } => "缺少接收者证书，邮件未发送。",
            Self::DecryptFailed => "S/MIME 解密失败，邮件内容可能已损坏。",
            Self::SignatureInvalid => "S/MIME 签名验证失败，内容可能已被篡改。",
            Self::UnsupportedAlgorithm => "邮件使用了不支持的 S/MIME 算法。",
            Self::InvalidMime => "邮件不是有效的 S/MIME MIME 结构。",
        }
    }
}
