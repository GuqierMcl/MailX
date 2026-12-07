//! The account service's side of POP3: everything one serial round needs, and
//! the writes it makes. The rules live in [`crate::storage::pop3`].
//!
//! The round never touches `Storage` directly, so the service lock is held for
//! short, complete units of work rather than across network calls. The plan
//! and the state are read separately on purpose: CAPA has to be recorded
//! before the policy and the ledger are read, because recording it can reset
//! the server-delete policy.

use std::collections::HashSet;

use crate::{
    AppError,
    accounts::sync_plan::PlanError,
    storage::{
        bodies::BlobStore,
        pop3::{Pop3DeletionConfirmation, Pop3LedgerRow, Pop3MessageStore, Pop3Policy},
        sequenced::SequencedMessage,
    },
};

use super::AccountService;

/// What a round reads from storage after its capabilities are known.
pub(crate) struct Pop3State {
    pub source_id: String,
    /// The account's remote Inbox, where fetched mail lands.
    pub folder_id: String,
    /// The server host, which selects the provider compatibility policy for
    /// header decoding.
    pub host: String,
    pub policy: Pop3Policy,
    pub ledger: Vec<Pop3LedgerRow>,
    pub blobs: BlobStore,
}

impl AccountService {
    /// The round's inputs, or `None` when the account is no longer a POP3
    /// account. The credential must already be trusted for the stored
    /// endpoint; that check is `pop3_plan`'s.
    pub(crate) fn pop3_state(&self, account_id: &str) -> Result<Option<Pop3State>, AppError> {
        let snapshot = self.storage.load(account_id)?;
        let source_id = snapshot.account.mailbox_source_id.clone();
        let Some(folder_id) = self.storage.pop3_inbox(account_id, &source_id)? else {
            // The container is rebuilt at startup; a round that cannot find it
            // has nothing to write into.
            return Ok(None);
        };
        let Some(policy) = self.storage.pop3_policy(account_id)? else {
            return Ok(None);
        };
        let ledger = self.storage.pop3_ledger(account_id, &source_id)?;
        let host = self
            .storage
            .pop3_connection(account_id)?
            .map(|connection| connection.pop3.host)
            .unwrap_or_default();
        Ok(Some(Pop3State {
            source_id,
            folder_id,
            host,
            policy,
            ledger,
            blobs: self.body_blobs(),
        }))
    }

    /// Stores one fetched message together with its ledger row.
    pub(crate) fn pop3_store_message(
        &mut self,
        account_id: &str,
        source_id: &str,
        folder_id: &str,
        store: Pop3MessageStore,
        message: SequencedMessage,
        now: &str,
    ) -> Result<Vec<u32>, AppError> {
        self.storage
            .store_pop3_message(account_id, source_id, folder_id, store, message, now)
    }

    /// Records a message the round will not read at all, so the next round
    /// skips it instead of asking for it again.
    pub(crate) fn record_pop3_skipped(
        &mut self,
        account_id: &str,
        source_id: &str,
        store: Pop3MessageStore,
        now: &str,
    ) -> Result<(), AppError> {
        self.storage
            .record_pop3_skipped(account_id, source_id, store, now)
    }

    pub(crate) fn pop3_reconcile_absences(
        &mut self,
        account_id: &str,
        source_id: &str,
        uidl_kind: &str,
        present: &HashSet<String>,
        now: &str,
    ) -> Result<Pop3DeletionConfirmation, AppError> {
        self.storage
            .pop3_reconcile_absences(account_id, source_id, uidl_kind, present, now)
    }

    /// Gives a drifted message its new server identity while keeping the
    /// ledger row, so its fetch state and its delete clock survive the rename.
    pub(crate) fn pop3_relabel_uidl(
        &mut self,
        id: &str,
        uidl: &str,
        size: Option<u64>,
        message_id_header: Option<&str>,
        now: &str,
    ) -> Result<(), AppError> {
        self.storage
            .pop3_relabel_uidl(id, uidl, size, message_id_header, now)
    }

    pub(crate) fn pop3_touch_ledger(
        &mut self,
        account_id: &str,
        source_id: &str,
        uidls: &[String],
        now: &str,
    ) -> Result<(), AppError> {
        self.storage
            .touch_pop3_ledger(account_id, source_id, uidls, now)
    }

    /// The server messages this round may delete, already recorded as
    /// `delete_pending`. The round resolves each identity to a session number
    /// and issues `DELE` only for the ones it can confirm.
    pub(crate) fn claim_due_pop3_deletions(
        &mut self,
        account_id: &str,
        source_id: &str,
        now: &str,
    ) -> Result<Vec<crate::storage::pop3::Pop3DueDeletion>, AppError> {
        self.storage
            .claim_due_pop3_deletions(account_id, source_id, now)
    }

    pub(crate) fn pop3_mark_delete_issued(
        &mut self,
        ids: &[String],
        now: &str,
    ) -> Result<(), AppError> {
        self.storage.pop3_mark_delete_issued(ids, now)
    }

    /// Records that the account's first complete sync round finished. The
    /// stamp is not a setting: it is what keeps the one-time history option
    /// from applying twice, so nothing but a new mailbox source clears it.
    pub(crate) fn pop3_mark_initial_sync_completed(
        &mut self,
        account_id: &str,
        now: &str,
    ) -> Result<(), AppError> {
        self.storage
            .mark_pop3_initial_sync_completed(account_id, now)
    }

    pub(crate) fn pop3_cleanup_tombstones(
        &mut self,
        account_id: &str,
        source_id: &str,
        cutoff: &str,
    ) -> Result<usize, AppError> {
        self.storage
            .cleanup_pop3_tombstones(account_id, source_id, cutoff)
    }

    /// The account's display name, for a new-mail announcement.
    pub(crate) fn display_name(&self, account_id: &str) -> Result<String, AppError> {
        Ok(self.get(account_id)?.display_name)
    }

    /// Maps a plan failure the way the round reacts to it: an account or
    /// credential problem stops the worker, anything else is retried.
    pub(crate) fn pop3_stopped_by(plan: &PlanError) -> bool {
        match plan {
            PlanError::CredentialUntrusted | PlanError::CredentialMissing => true,
            PlanError::Account(error) => {
                error.code == crate::ErrorCode::NotFound
                    || error.code == crate::ErrorCode::SecretMissing
            }
        }
    }
}
