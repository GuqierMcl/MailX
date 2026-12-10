//! OpenPGP key manager DTOs shared with the hosts (docs/architecture/openpgp.md).
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::secrets::SecretValue;

/// Largest key file the importer reads, before decoding.
pub const MAX_OPENPGP_IMPORT_BYTES: usize = 4 * 1024 * 1024;
/// Most keys one import can carry.
pub const MAX_OPENPGP_IMPORT_KEYS: usize = 200;

/// Key data the user picked or pasted.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum OpenPgpKeySource {
    /// ASCII-armored text; may hold several armored blocks.
    Armored { text: String },
    /// Binary or armored file contents, base64 encoded for transport.
    File { base64: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OpenPgpKeyStatus {
    Valid,
    Expired,
    Revoked,
}

/// One User ID that carries a valid self-signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpUserId {
    /// The User ID as written, usually `Name <address>`.
    pub value: String,
    pub name: Option<String>,
    /// Lowercased address, when the User ID has one.
    pub email: Option<String>,
    pub primary: bool,
    pub revoked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpSubkey {
    pub fingerprint: String,
    pub key_id: String,
    /// Display label such as `RSA 4096` or `Curve25519`.
    pub algorithm: String,
    pub created_at: String,
    pub expires_at: Option<String>,
    pub status: OpenPgpKeyStatus,
    pub can_encrypt: bool,
    pub can_sign: bool,
    pub can_authenticate: bool,
}

/// What MailX knows about one key, computed from its verified self-signatures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpKeyInfo {
    /// Uppercase hex fingerprint of the primary key.
    pub fingerprint: String,
    pub key_id: String,
    pub version: u8,
    pub algorithm: String,
    pub created_at: String,
    pub expires_at: Option<String>,
    pub status: OpenPgpKeyStatus,
    /// Primary User ID first.
    pub user_ids: Vec<OpenPgpUserId>,
    pub subkeys: Vec<OpenPgpSubkey>,
    /// A usable (unexpired, unrevoked) component can encrypt.
    pub can_encrypt: bool,
    /// A usable component can sign.
    pub can_sign: bool,
    /// The secret key is stored in MailX.
    pub has_secret: bool,
    /// When this key was first imported; `null` in an import preview.
    pub imported_at: Option<String>,
}

/// Whether a key in an import is already in the key manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OpenPgpExisting {
    None,
    Public,
    Secret,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpImportCandidate {
    pub key: OpenPgpKeyInfo,
    /// The secret key is passphrase protected; importing it needs the passphrase.
    pub secret_locked: bool,
    pub existing: OpenPgpExisting,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpImportPreview {
    pub candidates: Vec<OpenPgpImportCandidate>,
    /// Keys in the data that MailX cannot use (no valid self-signed User ID,
    /// unsupported algorithm or damaged packets).
    pub skipped: u32,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportOpenPgpKeysRequest {
    pub source: OpenPgpKeySource,
    /// Fingerprints from the preview the user chose to import.
    pub fingerprints: Vec<String>,
    /// Unlocks protected secret keys. MailX then protects them with its own
    /// passphrase in the system secret store; this one is not kept.
    #[ts(type = "string | null")]
    pub passphrase: Option<SecretValue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OpenPgpImportChange {
    /// The key was new.
    Added,
    /// New User IDs, subkeys, signatures or the secret key were merged in.
    Updated,
    /// Everything in the import was already known.
    Unchanged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpImportOutcome {
    pub fingerprint: String,
    pub change: OpenPgpImportChange,
    /// This import added the secret key.
    pub secret_added: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpImportResult {
    pub outcomes: Vec<OpenPgpImportOutcome>,
    pub state: OpenPgpState,
}

/// The personal key a sending address signs and decrypts with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpSenderKey {
    pub address: String,
    pub fingerprint: String,
    /// New messages from this address start with encryption on.
    pub encrypt_by_default: bool,
    /// New messages from this address start with signing on.
    pub sign_by_default: bool,
}

/// Sets whether new messages from an address with a personal key start
/// encrypted and / or signed (the composer can still change each message).
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetOpenPgpSenderDefaultsRequest {
    pub address: String,
    pub encrypt_by_default: bool,
    pub sign_by_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpState {
    /// Keys with a secret key first, then by primary User ID.
    pub keys: Vec<OpenPgpKeyInfo>,
    /// The user's own sending addresses (lowercased, wildcards excluded).
    pub own_addresses: Vec<String>,
    pub sender_keys: Vec<OpenPgpSenderKey>,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteOpenPgpKeyRequest {
    pub fingerprint: String,
    /// Required to delete a key whose secret key is stored: without a backup
    /// the user can no longer read mail encrypted to it.
    #[serde(default)]
    pub confirm_secret: bool,
}

#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetOpenPgpSenderKeyRequest {
    pub address: String,
    /// `null` turns OpenPGP off for the address.
    pub fingerprint: Option<String>,
}

/// How an encrypted message carries its OpenPGP data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OpenPgpEncryptionKind {
    /// RFC 3156 `multipart/encrypted`, as Thunderbird and most clients send.
    PgpMime,
    /// An armored `PGP MESSAGE` block in a plain text body.
    Inline,
}

/// The outcome of checking a message's OpenPGP signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OpenPgpSignatureStatus {
    Unsigned,
    /// The signature is valid and made by an imported key.
    #[serde(rename_all = "camelCase")]
    Verified {
        fingerprint: String,
        /// The signing key's primary User ID.
        signer: Option<String>,
        key_status: OpenPgpKeyStatus,
        /// Addresses in the signing key's valid User IDs.
        signer_addresses: Vec<String>,
        /// One of `signer_addresses` is the message's `From` address. When not,
        /// the content is intact but the sender is not who the key says.
        matches_sender: bool,
    },
    /// Signed by a key that is not imported; `key_id` names it when known.
    #[serde(rename_all = "camelCase")]
    UnknownKey {
        key_id: Option<String>,
    },
    /// The signature does not match the content or the key, or cannot be
    /// read; `fingerprint` names the imported key it claims when known.
    Invalid {
        fingerprint: Option<String>,
    },
}

/// One attachment inside a decrypted PGP/MIME message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpDecryptedAttachment {
    /// Pass to `openpgp_save_attachment` (via the attachment save command).
    pub index: u32,
    pub file_name: String,
    pub mime_type: String,
    #[ts(type = "number")]
    pub size: u64,
}

/// A decrypted message, held in memory only: never stored, indexed or sent on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpDecryptedMessage {
    pub encryption: OpenPgpEncryptionKind,
    /// Fingerprint of the stored key that decrypted it.
    pub decrypted_with: String,
    /// The protected subject inside the encryption, when there is one.
    pub subject: Option<String>,
    /// The decrypted content as plain text; HTML is converted to text.
    pub text: String,
    /// The decrypted content has an HTML body: the reader shows it in the
    /// isolated body view (`openpgp_prepare_body`) and falls back to `text`.
    pub has_html: bool,
    /// Inline PGP only: the message also has text outside the encrypted
    /// block. It is not protected, so it is left out of `text`.
    pub has_unencrypted_text: bool,
    pub truncated: bool,
    pub attachments: Vec<OpenPgpDecryptedAttachment>,
    pub signature: OpenPgpSignatureStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum OpenPgpMessageResult {
    /// The message has no OpenPGP encryption or signature.
    NotEncrypted,
    /// Signed but not encrypted: RFC 3156 `multipart/signed` or a
    /// cleartext-signed (`BEGIN PGP SIGNED MESSAGE`) block. The stored body is
    /// shown as usual; this only reports the signature.
    Signed {
        signature: OpenPgpSignatureStatus,
    },
    /// None of the stored secret keys is a recipient.
    #[serde(rename_all = "camelCase")]
    NoSecretKey {
        encryption: OpenPgpEncryptionKind,
        /// Key IDs (or fingerprints) the message is encrypted to.
        recipient_key_ids: Vec<String>,
    },
    Decrypted {
        message: OpenPgpDecryptedMessage,
    },
}

/// Key type for a newly generated key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OpenPgpKeyAlgorithm {
    /// Ed25519 signing key with a Curve25519 encryption subkey, readable by
    /// Thunderbird, GnuPG 2.2+ and current OpenPGP software.
    Curve25519,
    /// RSA, for correspondents on old software.
    Rsa3072,
    Rsa4096,
}

/// Generates a new key for one of the user's own addresses. The key becomes
/// the address's personal key when it has none yet.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GenerateOpenPgpKeyRequest {
    pub address: String,
    /// Display name in the User ID; empty means the address only.
    #[serde(default)]
    pub name: String,
    pub algorithm: OpenPgpKeyAlgorithm,
    /// Days until the key expires; `null` never expires.
    pub expires_in_days: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpGenerateResult {
    pub fingerprint: String,
    pub state: OpenPgpState,
}

/// Moves the expiry of a key whose secret key is stored.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetOpenPgpExpiryRequest {
    pub fingerprint: String,
    /// Days from now; `null` never expires.
    pub expires_in_days: Option<u32>,
}

/// Why a key is revoked; stated in the revocation for correspondents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OpenPgpRevocationReason {
    NoReason,
    Superseded,
    Compromised,
    Retired,
}

/// Revokes a key whose secret key is stored. Cannot be undone.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RevokeOpenPgpKeyRequest {
    pub fingerprint: String,
    pub reason: OpenPgpRevocationReason,
    /// Must be `true`: revocation is permanent.
    #[serde(default)]
    pub confirm: bool,
}

/// Writes a backup of a secret key, protected with a passphrase the user
/// chooses now. MailX's own protection passphrase never leaves the core.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportOpenPgpSecretKeyRequest {
    pub fingerprint: String,
    #[ts(type = "string")]
    pub passphrase: SecretValue,
}

/// Looks up the public key of an address online, through the network route
/// of `account_id` (its proxy, if any).
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LookupOpenPgpKeyRequest {
    pub account_id: String,
    pub address: String,
}

/// Where a looked-up key came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum OpenPgpLookupSource {
    /// The address's own domain (Web Key Directory).
    Wkd,
    /// keys.openpgp.org, which only lists addresses their owner confirmed.
    KeysOpenpgpOrg,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum OpenPgpLookupResult {
    NotFound,
    /// Import with `openpgp_import` and `source: { kind: "armored", text: armored }`.
    #[serde(rename_all = "camelCase")]
    Found {
        source: OpenPgpLookupSource,
        armored: String,
        preview: OpenPgpImportPreview,
    },
}

/// OpenPGP protection chosen for one outgoing message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenPgpSendOptions {
    /// Encrypt to every recipient and to the sender; sending fails when any
    /// recipient has no usable public key, never falling back to plain text.
    #[serde(default)]
    pub encrypt: bool,
    /// Sign with the sending address's personal key.
    #[serde(default)]
    pub sign: bool,
}

impl OpenPgpSendOptions {
    pub fn any(&self) -> bool {
        self.encrypt || self.sign
    }
}

/// Which recipients have a usable public key, for the composer.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenPgpComposeStatusRequest {
    /// The sending address; `null` means the account's primary address.
    pub account_id: String,
    pub sender_address: Option<String>,
    pub recipients: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpRecipientKey {
    pub address: String,
    /// The key mail would be encrypted to; `null` when none is usable.
    pub fingerprint: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct OpenPgpComposeStatus {
    /// The sending address's personal key, when it has a usable one.
    pub sender_key: Option<String>,
    /// Defaults for new messages from this address.
    pub encrypt_by_default: bool,
    pub sign_by_default: bool,
    pub recipients: Vec<OpenPgpRecipientKey>,
}
