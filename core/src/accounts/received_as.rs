//! Optional alias information for the reader. Only cached headers are used.
use super::{AccountService, validate_email_id};
use crate::{
    AppError, EmailDetail, ErrorCode, SenderIdentity,
    diagnostics::{DiagnosticEvent, DiagnosticSink, addon},
    identities::{delivery_addresses, pick, without_tag},
    storage::bodies::{BlobStore, StoredBlob},
};

enum ReceivedAsSource {
    Known(Option<String>),
    CheckDelivery {
        identities: Vec<SenderIdentity>,
        blobs: BlobStore,
        raw: StoredBlob,
        recipient_match: Option<String>,
    },
}

fn alias_address((identity, address): (&SenderIdentity, String)) -> Option<String> {
    (!identity.is_primary).then(|| without_tag(&address).unwrap_or(address))
}

pub(crate) struct EmailRead {
    detail: EmailDetail,
    source: Result<ReceivedAsSource, AppError>,
    diagnostics: Option<DiagnosticSink>,
}

impl AccountService {
    pub fn get_email(&self, id: &str) -> Result<EmailDetail, AppError> {
        Ok(self.prepare_email_read(id)?.finish())
    }

    pub(crate) fn prepare_email_read(&self, id: &str) -> Result<EmailRead, AppError> {
        validate_email_id(id)?;
        let detail = self.storage.get_email(id)?;
        Ok(self.finish_prepare_email_read(id, detail))
    }

    /// Snapshot variant for `ReadServicePool`: returns `Ok(None)` if the row
    /// hits a one-time write-repair branch (`authoritative` corrupt body or
    /// pre-v64 `list_unsubscribe` lazy backfill) so the caller can drop the
    /// reader guard first and fall back to the writer connection without lock
    /// nesting.
    pub(crate) fn prepare_email_read_snapshot(
        &self,
        id: &str,
    ) -> Result<Option<EmailRead>, AppError> {
        validate_email_id(id)?;
        let Some(detail) = self.storage.get_email_snapshot(id)? else {
            return Ok(None);
        };
        Ok(Some(self.finish_prepare_email_read(id, detail)))
    }

    pub(crate) fn prepare_email_header_insights(
        &self,
        id: &str,
    ) -> Result<(BlobStore, Option<StoredBlob>), AppError> {
        validate_email_id(id)?;
        let identity = self.storage.body_identity(id)?;
        let raw = self.storage.body_raw(&identity)?;
        Ok((self.storage.blobs.clone(), raw))
    }

    fn finish_prepare_email_read(&self, id: &str, detail: EmailDetail) -> EmailRead {
        let source = addon(
            || {
                let identities = self
                    .storage
                    .identities_of_account(&detail.summary.account_id)?;
                if identities.len() == 1 {
                    return Ok(ReceivedAsSource::Known(None));
                }
                let recipients = detail
                    .to
                    .iter()
                    .chain(&detail.cc)
                    .map(|a| a.address.as_str());
                let matched = pick(&identities, recipients);
                let concrete = matched
                    .as_ref()
                    .is_some_and(|(identity, _)| !identity.is_wildcard);
                let recipient_match = matched.and_then(alias_address);
                if concrete || detail.body.is_none() {
                    return Ok(ReceivedAsSource::Known(recipient_match));
                }
                let identity = self.storage.body_identity(id)?;
                Ok(match self.storage.body_raw(&identity)? {
                    None => ReceivedAsSource::Known(recipient_match),
                    Some(raw) => ReceivedAsSource::CheckDelivery {
                        identities,
                        raw,
                        recipient_match,
                        blobs: self.storage.blobs.clone(),
                    },
                })
            },
            || Err(AppError::new(ErrorCode::Internal)),
        );
        EmailRead {
            detail,
            source,
            diagnostics: self.diagnostics.get(),
        }
    }
}

impl EmailRead {
    /// Read the raw MIME after the host has released the service lock.
    pub(crate) fn finish(self) -> EmailDetail {
        let Self {
            mut detail,
            source,
            diagnostics,
        } = self;
        detail.received_as = addon(
            || match source? {
                ReceivedAsSource::Known(address) => Ok(address),
                ReceivedAsSource::CheckDelivery {
                    identities,
                    blobs,
                    raw,
                    recipient_match,
                } => {
                    let delivery = delivery_addresses(&blobs.read(&raw)?);
                    match pick(&identities, delivery.iter().map(String::as_str)) {
                        Some(found) if !found.0.is_wildcard || recipient_match.is_none() => {
                            Ok(alias_address(found))
                        }
                        _ => Ok(recipient_match),
                    }
                }
            },
            || Err(AppError::new(ErrorCode::Internal)),
        )
        .unwrap_or_else(|error| {
            if let Some(sink) = diagnostics {
                sink(DiagnosticEvent::ReceivedAsFailure { code: error.code });
            }
            None
        });
        detail
    }
}
