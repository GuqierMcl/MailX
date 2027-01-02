//! Remote storage transport abstraction for E2EE sync.

pub mod gist;
pub mod git_http;
pub mod gitea;
pub mod gitlab;
pub mod http;
pub mod s3;
pub mod webdav;

use std::future::Future;
use std::pin::Pin;

use crate::error::{AppError, ErrorCode};
use crate::net::certificate::CertificateDetails;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteProbe {
    pub exists: bool,
    pub etag: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteDocument {
    pub bytes: Vec<u8>,
    pub etag: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PutOutcome {
    pub etag: Option<String>,
    pub updated_at: Option<String>,
    /// Populated when a new GitHub Gist / Gitee Snippet was auto-created on first push.
    pub created_gist_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutCondition<'a> {
    /// First-time vault creation (`If-None-Match: *` where supported; fail with `Conflict` if file already exists).
    CreateNew,
    /// Optimistic CAS update against a previously fetched revision token.
    IfMatch(&'a str),
    /// Unconditional overwrite used when updating an existing document with no ETag or escaping a stuck conditional proxy.
    Unconditional,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncTransportError {
    AuthFailed,
    Conflict,
    NotFound,
    DirectoryMissing,
    Proxy,
    Tls,
    Certificate(Box<CertificateDetails>),
    Timeout,
    Network,
    RateLimited { retry_after_secs: Option<u64> },
    Unavailable,
    InvalidConfig,
    RedirectBlocked,
}

impl SyncTransportError {
    pub fn retry_after_secs(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after_secs } => *retry_after_secs,
            _ => None,
        }
    }

    pub fn to_app_error(&self) -> AppError {
        match self {
            Self::AuthFailed => AppError::new(ErrorCode::SyncAuthFailed),
            Self::Conflict => AppError::new(ErrorCode::SyncRemoteConflict),
            Self::NotFound => AppError::new(ErrorCode::SyncResourceNotFound),
            Self::DirectoryMissing => AppError::new(ErrorCode::SyncDirectoryMissing),
            Self::Proxy => AppError::new(ErrorCode::SyncProxy),
            Self::Tls => AppError::new(ErrorCode::SyncTls),
            Self::Certificate(_) => AppError::new(ErrorCode::SyncCertificate),
            Self::Timeout => AppError::new(ErrorCode::SyncTimeout),
            Self::RateLimited { .. } => AppError::new(ErrorCode::SyncRateLimited),
            Self::Unavailable => AppError::new(ErrorCode::SyncUnavailable),
            Self::InvalidConfig => AppError::validation("backend"),
            Self::Network | Self::RedirectBlocked => AppError::new(ErrorCode::SyncNetwork),
        }
    }
}

pub trait SyncTransport: Send + Sync {
    /// Whether this backend supports separate binary blob storage (`blobs/<id>.enc`).
    fn supports_external_blobs(&self) -> bool;

    /// Verifies authentication, target container/repository existence, and required permissions
    /// for "Test Connection" before probing vault contents.
    fn test_access(&self) -> BoxFuture<'_, Result<(), SyncTransportError>> {
        Box::pin(async move {
            let _ = self.probe().await?;
            Ok(())
        })
    }

    /// Lightweight check whether the remote sync document exists and its current version token.
    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>>;

    /// Optional hint-aware probe allowing backends (e.g. GitHub Gist `/commits?per_page=1`)
    /// to confirm an unchanged known revision without downloading full payloads.
    fn probe_with_hint<'a>(
        &'a self,
        _known_etag: Option<&'a str>,
    ) -> BoxFuture<'a, Result<RemoteProbe, SyncTransportError>> {
        self.probe()
    }

    /// Whether `RemoteProbe::updated_at` is a cryptographically strong revision token
    /// (such as a Git commit OID) rather than a coarse 1-second timestamp.
    fn probe_updated_at_is_strong_version(&self) -> bool {
        false
    }

    /// Downloads the remote sync document bytes (or `Ok(None)` if not yet initialized).
    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>>;

    /// Uploads the sync document bytes, enforcing `condition` where supported.
    fn put_document<'a>(
        &'a self,
        bytes: Vec<u8>,
        condition: PutCondition<'a>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>>;

    /// Downloads an encrypted binary blob if external blobs are supported.
    fn get_blob<'a>(
        &'a self,
        blob_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, SyncTransportError>>;

    /// Uploads an encrypted binary blob idempotently.
    fn put_blob<'a>(
        &'a self,
        blob_id: &'a str,
        bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<(), SyncTransportError>>;
}
