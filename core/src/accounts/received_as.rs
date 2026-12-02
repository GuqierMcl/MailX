//! Optional alias information for the reader. Only cached headers are used.
use super::{AccountService, validate_email_id};
use crate::{
    AppError, EmailDetail, ErrorCode, SenderIdentity,
    diagnostics::{DiagnosticEvent, DiagnosticSink, addon},
    identities::{delivery_addresses, pick, without_tag},
    storage::bodies::{BlobStore, StoredBlob},
};

struct ReceivedAsSource {
    identities: Vec<SenderIdentity>,
    raw: Option<(BlobStore, StoredBlob)>,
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
        let source = addon(
            || {
                let identities = self
                    .storage
                    .identities_of_account(&detail.summary.account_id)?;
                let raw = if detail.body.is_some() && identities.len() > 1 {
                    let identity = self.storage.body_identity(id)?;
                    self.storage
                        .body_raw(&identity)?
                        .map(|raw| (self.storage.blobs.clone(), raw))
                } else {
                    None
                };
                Ok(ReceivedAsSource { identities, raw })
            },
            || Err(AppError::new(ErrorCode::Internal)),
        );
        Ok(EmailRead {
            detail,
            source,
            diagnostics: self.diagnostics.clone(),
        })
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
            || {
                let source = source?;
                let delivery = match source.raw {
                    Some((blobs, raw)) => delivery_addresses(&blobs.read(&raw)?),
                    None => Vec::new(),
                };
                let candidates = detail
                    .to
                    .iter()
                    .chain(&detail.cc)
                    .map(|entry| entry.address.as_str())
                    .chain(delivery.iter().map(String::as_str));
                Ok(
                    pick(&source.identities, None, candidates).and_then(|(identity, address)| {
                        (!identity.is_primary).then(|| without_tag(&address).unwrap_or(address))
                    }),
                )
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
