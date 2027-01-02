//! Shared recognition remembers only core's opaque, per-result identity. Each
//! attempt resolves that identity again, without a network read or MIME parse.
use crate::auth::{notifications::Source, web_push::VerificationMode};
use futures_util::future::BoxFuture;
use mailx_core::{MailxCore, VerificationCodeState};
use std::collections::HashMap;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{display::Display, policy::Batch, push_wire::showable};

pub(super) trait Verifier: Send + Sync {
    fn recognize(&self, email: String) -> BoxFuture<'_, Option<Zeroizing<String>>>;
    fn cached(&self, source: &Source, email: &str) -> Option<(Uuid, Zeroizing<String>)>;

    fn current(
        &self,
        source: &Source,
        email: &str,
        recognition: Uuid,
    ) -> Option<Zeroizing<String>> {
        let (id, code) = self.cached(source, email)?;
        (id == recognition).then_some(code)
    }
}

impl Verifier for MailxCore {
    fn recognize(&self, email: String) -> BoxFuture<'_, Option<Zeroizing<String>>> {
        Box::pin(async move {
            let matched = self.notification_verification_code(email).await.ok()??;
            Some(Zeroizing::new(matched.code))
        })
    }

    fn cached(&self, source: &Source, email: &str) -> Option<(Uuid, Zeroizing<String>)> {
        if !self
            .notification_code_is_current(&source.account_id, email)
            .ok()?
        {
            return None;
        }
        let status = self.cached_verification_code_status(email).ok()?;
        let code = Zeroizing::new(status.code?);
        if status.email_id != email || status.state != VerificationCodeState::Ready {
            return None;
        }
        Some((Uuid::parse_str(&status.recognition_id?).ok()?, code))
    }
}

pub(super) enum Preview {
    Hint,
    Code(Zeroizing<String>),
}

impl Batch {
    // Resolve the at-most-five hits on the blocking worker before acquiring the
    // auth store. The final policy check can still remove individual messages.
    pub(super) fn previews(
        &self,
        display: &Display,
        ids: &[String],
        verifier: &dyn Verifier,
    ) -> HashMap<&str, Preview> {
        let mut previews = HashMap::new();
        let Some(hits) = self.recognized.get() else {
            return previews;
        };
        if display.mode == VerificationMode::Off {
            return previews;
        }
        for (email, recognition) in hits {
            if !ids.contains(email)
                || self
                    .arrival
                    .candidates
                    .get(email)
                    .is_none_or(|end| *end < display.expires_ms)
            {
                continue;
            }
            let Some(code) = verifier.current(&self.arrival.source, email, *recognition) else {
                continue;
            };
            // Deduplication or a later read must never promote a summary into a code.
            let preview =
                if display.mode == VerificationMode::Code && self.ids.len() == 1 && showable(&code)
                {
                    Preview::Code(code)
                } else {
                    Preview::Hint
                };
            previews.insert(email.as_str(), preview);
        }
        previews
    }
}
