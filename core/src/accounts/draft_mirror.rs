//! Server-side mirror of local drafts (docs/architecture/sending.md section 7).
//!
//! The worker lives in `app::draft_mirror`; this module owns the storage-backed
//! decisions: which drafts still need a copy, and the MIME they would send as.

use chrono::Utc;

use super::AccountService;
use super::backend::MailBackend;
use super::outbox::{SendBuild, SendPlan};
use super::sync_plan::{PlanError, SyncPlan};
use crate::drafts::types::Draft;
use crate::error::{AppError, ErrorCode};
use crate::send::types::QueueSendRequest;
use crate::storage::draft_mirror::{DraftMirrorFolder, DraftMirrorJob};

/// What the worker should do for one queued draft.
pub(crate) enum DraftMirrorPlan {
    /// Put this revision into the Drafts folder (unless it is already there).
    Push {
        draft: Box<Draft>,
        build: Box<SendBuild>,
        plan: Box<SyncPlan>,
        /// The account's Drafts folder and the mailbox source it belongs to.
        folder: DraftMirrorFolder,
        /// Message-ID chosen for this copy; opaque and stable per revision.
        message_id: String,
    },
    /// The draft is gone, blank, has no recipients yet, or is OpenPGP-encrypted:
    /// remove any server copy we still hold.
    DeleteOnly,
    /// A send owns the draft right now; try again shortly.
    Locked,
    /// The account cannot mirror drafts (not IMAP, or no Drafts folder).
    NotApplicable,
    /// The IMAP account's folders have not synced yet; keep the row and retry.
    Waiting,
}

fn plan_error(error: PlanError) -> AppError {
    match error {
        PlanError::CredentialMissing => AppError::new(ErrorCode::SecretMissing),
        PlanError::CredentialUntrusted => AppError::new(ErrorCode::CredentialUntrusted),
        PlanError::Account(app) => app,
    }
}

impl AccountService {
    pub(crate) fn draft_mirror_due(
        &self,
        now: &str,
        limit: u32,
    ) -> Result<Vec<DraftMirrorJob>, AppError> {
        self.storage().draft_mirror_due(now, limit)
    }

    pub(crate) fn draft_mirror_job(
        &self,
        draft_id: &str,
    ) -> Result<Option<DraftMirrorJob>, AppError> {
        self.storage().draft_mirror_job(draft_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draft_mirror_mark_synced(
        &mut self,
        draft_id: &str,
        account_id: &str,
        mailbox_source_id: &str,
        remote_name: &str,
        revision: u32,
        message_id: &str,
        uid_validity: Option<u32>,
        uid: Option<u32>,
        now: &str,
    ) -> Result<(), AppError> {
        self.storage_mut().draft_mirror_mark_synced(
            draft_id,
            account_id,
            mailbox_source_id,
            remote_name,
            revision,
            message_id,
            uid_validity,
            uid,
            now,
        )
    }

    pub(crate) fn draft_mirror_clear_pending_delete(
        &mut self,
        draft_id: &str,
        message_id: &str,
        now: &str,
    ) -> Result<(), AppError> {
        self.storage_mut()
            .draft_mirror_clear_pending_delete(draft_id, message_id, now)
    }

    pub(crate) fn draft_mirror_fail(
        &mut self,
        draft_id: &str,
        error: &str,
        attempts: u32,
        permanent: bool,
        next_attempt_at: Option<&str>,
        now: &str,
    ) -> Result<(), AppError> {
        self.storage_mut().draft_mirror_fail(
            draft_id,
            error,
            attempts,
            permanent,
            next_attempt_at,
            now,
        )
    }

    pub(crate) fn draft_mirror_reschedule(
        &mut self,
        draft_id: &str,
        next_attempt_at: &str,
        now: &str,
    ) -> Result<(), AppError> {
        self.storage_mut()
            .draft_mirror_reschedule(draft_id, next_attempt_at, now)
    }

    pub(crate) fn draft_mirror_remove(
        &mut self,
        draft_id: &str,
        expected_desired_revision: Option<u32>,
    ) -> Result<bool, AppError> {
        self.storage_mut()
            .draft_mirror_remove(draft_id, expected_desired_revision)
    }

    pub(crate) fn draft_mirror_clear_copy(
        &mut self,
        draft_id: &str,
        message_id: &str,
        now: &str,
    ) -> Result<bool, AppError> {
        self.storage_mut()
            .draft_mirror_clear_copy(draft_id, message_id, now)
    }

    pub(crate) fn draft_mirror_enqueue_existing(&mut self, now: &str) -> Result<(), AppError> {
        self.storage_mut().draft_mirror_enqueue_existing(now)
    }

    pub(crate) fn draft_mirror_folder(
        &self,
        account_id: &str,
    ) -> Result<Option<DraftMirrorFolder>, AppError> {
        self.storage().draft_mirror_folder(account_id)
    }

    /// Whether the sending address starts messages encrypted with OpenPGP. The
    /// server copy is built without OpenPGP (the plaintext draft), so those
    /// drafts are never uploaded.
    fn openpgp_encrypts_by_default(&self, address: &str) -> Result<bool, AppError> {
        let keys = self.storage().openpgp_sender_keys()?;
        Ok(keys
            .iter()
            .any(|key| key.address.eq_ignore_ascii_case(address) && key.encrypt_by_default))
    }

    /// Decides what the worker should do for a draft. Only IMAP accounts with
    /// a server Drafts folder take part; POP3, EWS, Graph and local accounts
    /// are left alone.
    pub(crate) fn draft_mirror_plan(
        &self,
        draft_id: &str,
        account_id: &str,
    ) -> Result<DraftMirrorPlan, AppError> {
        let account = match self.get(account_id) {
            Ok(account) => account,
            Err(error) if error.code == ErrorCode::NotFound => {
                return Ok(DraftMirrorPlan::NotApplicable);
            }
            Err(error) => return Err(error),
        };
        if account.connection.backend() != MailBackend::ImapSmtp {
            return Ok(DraftMirrorPlan::NotApplicable);
        }
        let Some(folder) = self.draft_mirror_folder(account_id)? else {
            // A brand-new account has no folders until its first folder sync
            // lands; keep the row instead of dropping it as not applicable.
            return Ok(if self.storage().draft_mirror_has_folders(account_id)? {
                DraftMirrorPlan::NotApplicable
            } else {
                DraftMirrorPlan::Waiting
            });
        };
        let draft = match self.get_draft(draft_id) {
            Ok(draft) => draft,
            Err(error) if error.code == ErrorCode::NotFound => {
                return Ok(DraftMirrorPlan::DeleteOnly);
            }
            Err(error) => return Err(error),
        };
        if draft.is_blank() || (draft.to.is_empty() && draft.cc.is_empty() && draft.bcc.is_empty())
        {
            return Ok(DraftMirrorPlan::DeleteOnly);
        }
        if self.draft_locked(draft_id)? {
            return Ok(DraftMirrorPlan::Locked);
        }
        let sender = self.resolve_sender(&draft.account_id, draft.sender_address.as_deref())?;
        if self.openpgp_encrypts_by_default(&sender.address)? {
            return Ok(DraftMirrorPlan::DeleteOnly);
        }
        let request = QueueSendRequest {
            draft_id: draft.id.clone(),
            expected_revision: draft.revision,
            client_mutation_id: uuid::Uuid::new_v4().to_string(),
            scheduled_at: None,
            watch_reply_until: None,
            openpgp: None,
        };
        let plan = self.prepare_send_scoped(&request, 0, Utc::now(), None)?;
        let SendPlan::Build(build) = plan else {
            // A fresh mutation id cannot replay a queued send.
            return Ok(DraftMirrorPlan::Locked);
        };
        let message_id = build.mirror_message_id(&draft.id, draft.revision)?;
        let plan = self.sync_plan(account_id).map_err(plan_error)?;
        Ok(DraftMirrorPlan::Push {
            draft: Box::new(draft),
            build,
            plan: Box::new(plan),
            folder,
            message_id,
        })
    }
}
