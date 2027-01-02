//! Decrypted PGP/MIME bodies for the isolated reader (docs/architecture/openpgp.md).
//!
//! A binding holds the sanitized decrypted HTML, its links and the decrypted
//! entity (for inline images) in memory for as long as the hosts keep its
//! document token. Nothing is written anywhere. Every access checks that the
//! stored message is unchanged and that the key that decrypted it is still
//! stored; remote images are never offered.
use std::sync::Arc;

use super::super::MailxCore;
use super::decrypt::Opened;
use crate::mail::render::{self, InlineImage, RenderedPart};
use crate::openpgp::{OpenPgpEncryptionKind, OpenPgpExisting};
use crate::storage::bodies::{BodyIdentity, StoredBlob};
use crate::{AccountService, AppError, ErrorCode};

/// Opaque host-only binding; the decrypted HTML is never a serializable DTO.
#[derive(Clone)]
pub struct OpenPgpBodyBinding {
    email_id: String,
    identity: BodyIdentity,
    raw: StoredBlob,
    linked: Option<std::sync::Arc<crate::storage::backup::reading::LinkedCopy>>,
    /// The stored key that decrypted the message.
    fingerprint: String,
    html: Arc<String>,
    links: Arc<Vec<String>>,
    entity: Arc<Vec<u8>>,
    parts: Arc<Vec<RenderedPart>>,
}

/// Lightweight live-validation guard for any decrypted OpenPGP print section
/// (HTML, plain-text PGP/MIME, or inline PGP). Re-verifies that the raw
/// message is unchanged and the decrypting secret key is still stored.
#[derive(Clone)]
pub struct OpenPgpLiveGuard {
    identity: BodyIdentity,
    raw: StoredBlob,
    linked: Option<std::sync::Arc<crate::storage::backup::reading::LinkedCopy>>,
    fingerprint: String,
}

impl OpenPgpBodyBinding {
    pub fn email_id(&self) -> &str {
        &self.email_id
    }

    pub fn account_id(&self) -> &str {
        &self.identity.account_id
    }
}

fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

fn internal() -> AppError {
    AppError::new(ErrorCode::Internal)
}

fn check_stamp_and_key(
    service: &AccountService,
    identity: &BodyIdentity,
    raw: &StoredBlob,
    fingerprint: &str,
) -> Result<(), AppError> {
    let current = service.body_stamp(identity)?;
    if !current.is_some_and(|(stored, _)| stored == *raw) {
        return Err(missing());
    }
    // Deleting the key closes what it decrypted.
    let existing = service.openpgp_existing(&[fingerprint.to_owned()])?;
    if existing.get(fingerprint) != Some(&OpenPgpExisting::Secret) {
        return Err(missing());
    }
    Ok(())
}

fn check(service: &AccountService, binding: &OpenPgpBodyBinding) -> Result<(), AppError> {
    if let Some(link) = &binding.linked
        && service.storage().reading_copy(&binding.email_id)?.as_ref() != Some(link.as_ref())
    {
        return Err(missing());
    }
    check_stamp_and_key(
        service,
        &binding.identity,
        &binding.raw,
        &binding.fingerprint,
    )
}

impl MailxCore {
    /// Decrypts a PGP/MIME message for the isolated reader. Messages without
    /// an HTML body (and inline PGP) are shown as text by the reader instead
    /// and give `notFound` here.
    pub async fn prepare_openpgp_body(
        &self,
        email_id: String,
    ) -> Result<OpenPgpBodyBinding, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let Opened::Decrypted {
                encrypted,
                decrypted,
                fingerprint,
                origin: (identity, raw),
                ..
            } = core.openpgp_open(&email_id)?
            else {
                return Err(missing());
            };
            if encrypted.kind != OpenPgpEncryptionKind::PgpMime {
                return Err(missing());
            }
            let entity = decrypted.data;
            let rendered =
                crate::diagnostics::addon(|| render::render(&entity, &email_id).ok(), || None)
                    .ok_or_else(missing)?;
            let html = rendered.sanitized_html.ok_or_else(missing)?;
            let binding = OpenPgpBodyBinding {
                linked: core
                    .read_accounts()?
                    .storage()
                    .reading_copy(&email_id)?
                    .map(std::sync::Arc::new),
                email_id,
                identity,
                raw,
                fingerprint,
                html: Arc::new(html),
                links: Arc::new(rendered.links),
                entity: Arc::new(entity),
                parts: Arc::new(rendered.parts),
            };
            check(&*core.read_accounts()?, &binding)?;
            Ok(binding)
        })
        .await
        .map_err(|_| internal())?
    }

    pub async fn openpgp_body_document(
        &self,
        binding: OpenPgpBodyBinding,
    ) -> Result<String, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            check(&*core.read_accounts()?, &binding)?;
            Ok((*binding.html).clone())
        })
        .await
        .map_err(|_| internal())?
    }

    pub async fn openpgp_body_links(
        &self,
        binding: OpenPgpBodyBinding,
    ) -> Result<Vec<String>, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            check(&*core.read_accounts()?, &binding)?;
            Ok((*binding.links).clone())
        })
        .await
        .map_err(|_| internal())?
    }

    /// The decrypted message behind a prepared document. Takes the service lock.
    pub(crate) fn openpgp_body_raw(
        &self,
        binding: &OpenPgpBodyBinding,
    ) -> Result<Arc<Vec<u8>>, AppError> {
        check(&*self.read_accounts()?, binding)?;
        Ok(Arc::clone(&binding.entity))
    }

    /// An inline image of the decrypted message, by Content-ID.
    pub async fn openpgp_body_part(
        &self,
        binding: OpenPgpBodyBinding,
        content_id: String,
    ) -> Result<InlineImage, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            check(&*core.read_accounts()?, &binding)?;
            let part = binding
                .parts
                .iter()
                .find(|part| {
                    part.content_id
                        .as_deref()
                        .is_some_and(|cid| cid.eq_ignore_ascii_case(&content_id))
                })
                .ok_or_else(missing)?;
            render::inline_image(&binding.entity, part.part_index, &content_id)
                .map_err(|_| missing())
        })
        .await
        .map_err(|_| internal())?
    }

    /// Captures the current stored body stamp and secret-key fingerprint for a
    /// decrypted OpenPGP message so cached host print documents can re-verify
    /// both on every fetch, including plain-text PGP/MIME and inline PGP.
    pub async fn openpgp_live_guard(
        &self,
        email_id: String,
        fingerprint: String,
    ) -> Result<OpenPgpLiveGuard, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let service = core.read_accounts()?;
            let identity = service.body_identity(&email_id)?;
            let (raw, _) = service.body_stamp(&identity)?.ok_or_else(missing)?;
            check_stamp_and_key(&service, &identity, &raw, &fingerprint)?;
            Ok(OpenPgpLiveGuard {
                linked: service
                    .storage()
                    .reading_copy(&email_id)?
                    .map(std::sync::Arc::new),
                identity,
                raw,
                fingerprint,
            })
        })
        .await
        .map_err(|_| internal())?
    }

    /// Re-verifies that the raw message behind a decrypted OpenPGP print
    /// section is unchanged and its decrypting secret key is still stored.
    pub async fn check_openpgp_live_guard(&self, guard: OpenPgpLiveGuard) -> Result<(), AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let service = core.read_accounts()?;
            if let Some(link) = &guard.linked
                && service
                    .storage()
                    .reading_copy(&guard.identity.message_id)?
                    .as_ref()
                    != Some(link.as_ref())
            {
                return Err(missing());
            }
            check_stamp_and_key(&service, &guard.identity, &guard.raw, &guard.fingerprint)
        })
        .await
        .map_err(|_| internal())?
    }

    /// An inline image of the decrypted message, by part index.
    pub async fn openpgp_body_part_at(
        &self,
        binding: OpenPgpBodyBinding,
        index: usize,
    ) -> Result<InlineImage, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            check(&*core.read_accounts()?, &binding)?;
            if !binding.parts.iter().any(|part| part.part_index == index) {
                return Err(missing());
            }
            render::inline_image_at(&binding.entity, index).map_err(|_| missing())
        })
        .await
        .map_err(|_| internal())?
    }
}
