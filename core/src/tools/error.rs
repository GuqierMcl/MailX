//! Tool failures with stable codes and messages that are safe to show a model.
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{AppError, ErrorCode};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolErrorCode {
    /// No such tool, or not visible to this audience.
    UnknownTool,
    InvalidInput,
    /// The grant lacks the action.
    NotPermitted,
    /// Also reported for resources outside the grant's account scope.
    NotFound,
    BodyNotCached,
    /// An on-demand body download did not finish within the time limit.
    DownloadTimeout,
    /// An on-demand body download failed (network, authentication, proxy,
    /// TLS or protocol problem).
    DownloadFailed,
    /// The message is larger than the body download limit.
    BodyTooLarge,
    /// The draft changed since `expectedRevision`; read it again.
    Conflict,
    /// The draft is queued or being sent.
    DraftLocked,
    /// The user has the draft open in a composer window.
    DraftOpen,
    AlreadySending,
    AttachmentTooLarge,
    TooManyAttachments,
    /// Not a supported inline image format (`PNG`, `JPEG`, `GIF`, `WebP`, `AVIF`, `BMP`, `ICO`).
    UnsupportedImage,
    FileUnavailable,
    FileWriteFailed,
    /// Storage or the core is not ready; retrying later may work.
    Unavailable,
    Internal,
}

impl ToolErrorCode {
    fn message(self) -> &'static str {
        match self {
            Self::UnknownTool => "Unknown tool.",
            Self::InvalidInput => "The input is invalid.",
            Self::NotPermitted => "This action is not permitted.",
            Self::NotFound => "The requested item was not found.",
            Self::BodyNotCached => {
                "The message body is not stored on this device. Call mail_read with download: true to fetch it, then try again."
            }
            Self::DownloadTimeout => "Downloading the message body took too long. Try again later.",
            Self::DownloadFailed => {
                "The message body could not be downloaded from the mail server. Try again later."
            }
            Self::BodyTooLarge => "The message is too large to download.",
            Self::Conflict => {
                "The item changed or is not in a state that allows this action. Read it again."
            }
            Self::DraftLocked => "The draft is queued for sending and cannot be changed.",
            Self::DraftOpen => "The user is editing this draft in MailX.",
            Self::AlreadySending => "Sending has already started and cannot be canceled.",
            Self::AttachmentTooLarge => "The attachments exceed the allowed size.",
            Self::TooManyAttachments => "The draft has too many attachments.",
            Self::UnsupportedImage => {
                "Only PNG/APNG, JPEG, GIF, WebP, AVIF, BMP and ICO images can be used here."
            }
            Self::FileUnavailable => "The attachment file could not be read.",
            Self::FileWriteFailed => "The attachment could not be exported.",
            Self::Unavailable => "MailX is temporarily unavailable. Try again later.",
            Self::Internal => "An internal error occurred.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolError {
    pub code: ToolErrorCode,
    pub message: String,
    /// The offending input field for `invalidInput`.
    pub field: Option<String>,
}

impl ToolError {
    pub fn new(code: ToolErrorCode) -> Self {
        Self {
            code,
            message: code.message().to_owned(),
            field: None,
        }
    }

    /// Invalid input; `detail` must be a fixed string, never mail or server text.
    pub fn invalid(field: &str, detail: &str) -> Self {
        Self {
            code: ToolErrorCode::InvalidInput,
            message: format!("Invalid `{field}`: {detail}."),
            field: Some(field.to_owned()),
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for ToolError {}

impl From<AppError> for ToolError {
    /// Only the code (and the input field name) survive; app messages may
    /// carry text that is not meant for a model.
    fn from(error: AppError) -> Self {
        match error.code {
            ErrorCode::Conflict | ErrorCode::FolderAlreadyExists => {
                Self::new(ToolErrorCode::Conflict)
            }
            ErrorCode::Unsupported | ErrorCode::FolderRejected => {
                Self::new(ToolErrorCode::InvalidInput)
            }
            ErrorCode::DraftLocked => Self::new(ToolErrorCode::DraftLocked),
            ErrorCode::SenderUnavailable => Self::invalid(
                "senderAddress",
                "not one of the account's sending addresses; list them with accounts_list",
            ),
            ErrorCode::AlreadySending => Self::new(ToolErrorCode::AlreadySending),
            ErrorCode::AttachmentTooLarge => Self::new(ToolErrorCode::AttachmentTooLarge),
            ErrorCode::TooManyAttachments => Self::new(ToolErrorCode::TooManyAttachments),
            ErrorCode::UnsupportedImage => Self::new(ToolErrorCode::UnsupportedImage),
            ErrorCode::Validation | ErrorCode::IdempotencyConflict => {
                match error.field.as_deref() {
                    Some(field) if field.len() <= 64 && field.chars().all(is_field_char) => {
                        Self::invalid(field, "value rejected")
                    }
                    _ => Self::new(ToolErrorCode::InvalidInput),
                }
            }
            ErrorCode::NotFound => Self::new(ToolErrorCode::NotFound),
            ErrorCode::BodyNotCached => Self::new(ToolErrorCode::BodyNotCached),
            ErrorCode::BodyFetchFailed => Self::new(ToolErrorCode::DownloadFailed),
            ErrorCode::Forbidden => Self::new(ToolErrorCode::NotPermitted),
            ErrorCode::StorageUnavailable
            | ErrorCode::StorageCorrupt
            | ErrorCode::StorageIncompatible
            | ErrorCode::CoreNotReady
            | ErrorCode::AlreadyOpen
            | ErrorCode::SecretStoreLocked
            | ErrorCode::SecretStoreUnavailable
            | ErrorCode::Network
            | ErrorCode::Proxy
            | ErrorCode::Tls
            | ErrorCode::Certificate
            | ErrorCode::Timeout
            | ErrorCode::Authentication
            | ErrorCode::SignInRequired
            | ErrorCode::ServerBusy
            | ErrorCode::ProviderPolicy
            | ErrorCode::CredentialUntrusted
            | ErrorCode::CredentialMissing
            | ErrorCode::Protocol
            | ErrorCode::FolderUnavailable => Self::new(ToolErrorCode::Unavailable),
            _ => Self::new(ToolErrorCode::Internal),
        }
    }
}

fn is_field_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '.' || c == '_'
}
