//! Batched local mail changes shared by UI and tool callers.
use std::collections::{BTreeSet, HashSet, VecDeque};
use std::time::{Duration, Instant};

use super::{FlagChange, MailxCore, MessageFlag};
use crate::events::{CoreEvent, MailChangeSource, MailStateChangeKind, MailStateChanged};
use crate::storage::archives::{ArchiveEffects, ArchiveEntry, ArchiveKey};
use crate::{AppError, ErrorCode};

const UNDO_LIFETIME: Duration = Duration::from_secs(10 * 60);
const MAX_UNDO_RECEIPTS: usize = 100;

/// Each requested field has its own result: read can be queued while a star is
/// local-only, and a later field's failure does not erase earlier success.
#[derive(Clone, Debug)]
pub struct EmailFlagResult {
    pub email_id: String,
    pub is_read: Option<Result<FlagChange, AppError>>,
    pub is_starred: Option<Result<FlagChange, AppError>>,
}

#[derive(Clone, Debug, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveOutcome {
    pub processed_count: u32,
    pub changed_count: u32,
    /// For the trusted host UI only. Tool results must not expose this token.
    pub undo_token: Option<String>,
    /// Ids a `partial` request skipped, in input order; always empty otherwise.
    pub skipped_ids: Vec<String>,
}

/// What a batch flag change did to one message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub enum FlagBatchItemOutcome {
    Unchanged,
    Queued,
    LocalOnly,
    /// See the item's `code`; other messages are not affected.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct FlagBatchItem {
    pub email_id: String,
    pub outcome: FlagBatchItemOutcome,
    /// Set only when `outcome` is `failed`.
    pub code: Option<ErrorCode>,
}

/// Per-message results of a batch read / starred change, in input order with
/// repeated ids reported once.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct FlagBatchOutcome {
    pub results: Vec<FlagBatchItem>,
}

struct UndoReceipt {
    token: String,
    expires_at: Instant,
    keys: BTreeSet<ArchiveKey>,
    entries: Vec<ArchiveEntry>,
    move_batch_ids: Vec<String>,
}

#[derive(Default)]
pub(super) struct ArchiveUndoRegistry {
    receipts: VecDeque<UndoReceipt>,
}

impl ArchiveUndoRegistry {
    fn prune(&mut self) {
        let now = Instant::now();
        self.receipts.retain(|r| r.expires_at > now);
    }

    pub(super) fn invalidate(&mut self, keys: &BTreeSet<ArchiveKey>) {
        self.prune();
        self.receipts.retain(|r| r.keys.is_disjoint(keys));
    }

    pub(super) fn add(
        &mut self,
        entries: Vec<ArchiveEntry>,
        move_batch_ids: Vec<String>,
    ) -> String {
        while self.receipts.len() >= MAX_UNDO_RECEIPTS {
            self.receipts.pop_front();
        }
        let token = uuid::Uuid::new_v4().to_string();
        self.receipts.push_back(UndoReceipt {
            token: token.clone(),
            expires_at: Instant::now() + UNDO_LIFETIME,
            keys: entries.iter().map(|entry| entry.key.clone()).collect(),
            entries,
            move_batch_ids,
        });
        token
    }
}

fn server_archive_undo_window(source: MailChangeSource) -> chrono::Duration {
    match source {
        MailChangeSource::Ai => super::AI_MOVE_UNDO_WINDOW,
        MailChangeSource::User | MailChangeSource::Mcp => super::DELETE_UNDO_WINDOW,
    }
}

impl From<crate::storage::LocalChange> for FlagChange {
    fn from(change: crate::storage::LocalChange) -> Self {
        match change {
            crate::storage::LocalChange::Unchanged => Self::Unchanged,
            crate::storage::LocalChange::Queued => Self::Queued,
            crate::storage::LocalChange::LocalOnly => Self::LocalOnly,
        }
    }
}

impl MailxCore {
    /// Each field is committed independently, with bounded per-item results.
    /// The account service lock is held for the batch; notifications and
    /// background write-back wakeups occur only after it is released.
    pub fn mail_flags(
        &self,
        email_ids: &[String],
        is_read: Option<bool>,
        is_starred: Option<bool>,
        source: MailChangeSource,
    ) -> Result<Vec<EmailFlagResult>, AppError> {
        if email_ids.is_empty()
            || email_ids.len() > 500
            || (is_read.is_none() && is_starred.is_none())
        {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let mut service = self.accounts()?;
        let outcome = service.set_messages_flags(email_ids, is_read, is_starred)?;
        if source == MailChangeSource::User {
            let _ = service.acknowledge_snooze_by_ids(email_ids);
        }
        drop(service);
        for account in outcome.wake {
            self.sync.changes_waiting(&account);
        }
        self.emit_mail_state(outcome.affected, source, MailStateChangeKind::Flags, None);
        let results = outcome
            .results
            .into_iter()
            .map(|item| EmailFlagResult {
                email_id: item.email_id,
                is_read: item.is_read.map(|res| res.map(FlagChange::from)),
                is_starred: item.is_starred.map(|res| res.map(FlagChange::from)),
            })
            .collect();
        Ok(results)
    }

    /// The user's batch read / starred change from the main window. 1 to 500
    /// distinct ids (`validation`); each message reports its own result, and
    /// local Sent copies fail with `notFound`.
    pub fn set_emails_flag(
        &self,
        email_ids: &[String],
        flag: MessageFlag,
        wanted: bool,
    ) -> Result<FlagBatchOutcome, AppError> {
        let mut seen: HashSet<&str> = HashSet::with_capacity(email_ids.len());
        let mut ids: Vec<String> = Vec::with_capacity(email_ids.len());
        for id in email_ids {
            if seen.insert(id.as_str()) {
                ids.push(id.clone());
            }
        }
        if ids.is_empty() || ids.len() > crate::mail::MAX_SELECTION as usize {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let (read, starred) = match flag {
            MessageFlag::Read => (Some(wanted), None),
            MessageFlag::Starred => (None, Some(wanted)),
        };
        let results = self
            .mail_flags(&ids, read, starred, MailChangeSource::User)?
            .into_iter()
            .map(|result| {
                let (outcome, code) = match result.is_read.or(result.is_starred) {
                    Some(Ok(FlagChange::Unchanged)) => (FlagBatchItemOutcome::Unchanged, None),
                    Some(Ok(FlagChange::Queued)) => (FlagBatchItemOutcome::Queued, None),
                    Some(Ok(FlagChange::LocalOnly)) => (FlagBatchItemOutcome::LocalOnly, None),
                    Some(Err(error)) => (FlagBatchItemOutcome::Failed, Some(error.code)),
                    None => (FlagBatchItemOutcome::Failed, Some(ErrorCode::Internal)),
                };
                FlagBatchItem {
                    email_id: result.email_id,
                    outcome,
                    code,
                }
            })
            .collect();
        Ok(FlagBatchOutcome { results })
    }

    /// Marks every cached visible unread message matching `scope` as read in a
    /// single transaction, waking write-back workers and emitting one state change.
    pub fn mark_scope_read(
        &self,
        scope: crate::mail::MarkReadScope,
    ) -> Result<crate::mail::MarkScopeReadOutcome, AppError> {
        self.mark_scope_read_for_accounts(scope, None)
    }

    /// Narrows the operation to the supplied accounts inside the same transaction.
    /// `None` adds no restriction, and an empty slice matches no accounts.
    pub fn mark_scope_read_for_accounts(
        &self,
        scope: crate::mail::MarkReadScope,
        account_ids: Option<&[String]>,
    ) -> Result<crate::mail::MarkScopeReadOutcome, AppError> {
        let mut service = self.accounts()?;
        let (changed_count, affected, wake) = service.mark_scope_read(&scope, account_ids)?;
        drop(service);
        for account in wake {
            self.sync.changes_waiting(&account);
        }
        self.emit_mail_state(
            affected,
            MailChangeSource::User,
            MailStateChangeKind::Flags,
            None,
        );
        Ok(crate::mail::MarkScopeReadOutcome { changed_count })
    }

    /// Change all archive targets atomically. The receipt counts visible
    /// messages changed, including copies sharing the same archive key.
    pub fn change_email_archive(
        &self,
        email_ids: &[String],
        archive: bool,
        source: MailChangeSource,
    ) -> Result<ArchiveOutcome, AppError> {
        self.change_email_archive_partial(email_ids, archive, false, source)
    }

    /// Like [`Self::change_email_archive`]; with `partial`, ids that are not
    /// visible inbox messages are skipped and reported instead of failing the
    /// batch. The undo receipt covers only the messages actually changed.
    pub fn change_email_archive_partial(
        &self,
        email_ids: &[String],
        archive: bool,
        partial: bool,
        source: MailChangeSource,
    ) -> Result<ArchiveOutcome, AppError> {
        // Every archive / snooze / set-aside and restoration path takes these locks in fixed order:
        // service -> archive_undo -> snooze_undo -> set_aside_undo.
        let mut service = self.accounts()?;
        let mut registry = self
            .archive_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut snooze_registry = self
            .snooze_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut set_aside_registry = self
            .set_aside_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mark_read =
            archive && source == MailChangeSource::User && self.mark_read_on_archive_or_delete();
        let move_delay = server_archive_undo_window(source);
        let changed = service.change_archive_with_policy(
            email_ids,
            archive,
            partial,
            mark_read,
            chrono::Utc::now(),
            move_delay,
        )?;
        // A later explicit operation, even a no-op, supersedes old undo intent.
        registry.invalidate(&changed.touched_keys);
        snooze_registry.invalidate(&changed.touched_keys);
        set_aside_registry.invalidate(&changed.touched_keys);
        let has_moves = !changed.move_batch_ids.is_empty();
        let undo_token = if !changed.entries.is_empty() || has_moves {
            Some(registry.add(changed.entries, changed.move_batch_ids))
        } else {
            None
        };
        let outcome = ArchiveOutcome {
            processed_count: changed.processed_count,
            changed_count: changed.effects.changed_count,
            undo_token: undo_token.clone(),
            skipped_ids: changed.skipped_ids,
        };
        drop(set_aside_registry);
        drop(snooze_registry);
        drop(registry);
        drop(service);
        if has_moves {
            self.rethread_notify.notify_one();
        }
        for account in changed.wake_accounts {
            self.sync.changes_waiting(&account);
        }
        self.snooze.wake();
        self.emit_mail_state(
            changed.effects,
            source,
            if archive {
                MailStateChangeKind::Archive
            } else {
                MailStateChangeKind::Unarchive
            },
            undo_token,
        );
        Ok(outcome)
    }

    /// Archives every visible inbox message matching `request` in one
    /// undoable batch, without the 500-item selection cap.
    pub fn archive_inbox_category(
        &self,
        request: crate::mail::ArchiveInboxCategoryRequest,
        source: MailChangeSource,
    ) -> Result<ArchiveOutcome, AppError> {
        let mut service = self.accounts()?;
        let mut registry = self
            .archive_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut snooze_registry = self
            .snooze_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut set_aside_registry = self
            .set_aside_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mark_read = source == MailChangeSource::User && self.mark_read_on_archive_or_delete();
        let move_delay = server_archive_undo_window(source);
        let changed = service.archive_inbox_category_with_policy(
            &request,
            mark_read,
            chrono::Utc::now(),
            move_delay,
        )?;
        registry.invalidate(&changed.touched_keys);
        snooze_registry.invalidate(&changed.touched_keys);
        set_aside_registry.invalidate(&changed.touched_keys);
        let has_moves = !changed.move_batch_ids.is_empty();
        let undo_token = if !changed.entries.is_empty() || has_moves {
            Some(registry.add(changed.entries, changed.move_batch_ids))
        } else {
            None
        };
        let outcome = ArchiveOutcome {
            processed_count: changed.processed_count,
            changed_count: changed.effects.changed_count,
            undo_token: undo_token.clone(),
            skipped_ids: changed.skipped_ids,
        };
        drop(set_aside_registry);
        drop(snooze_registry);
        drop(registry);
        drop(service);
        if has_moves {
            self.rethread_notify.notify_one();
        }
        for account in changed.wake_accounts {
            self.sync.changes_waiting(&account);
        }
        self.snooze.wake();
        self.emit_mail_state(
            changed.effects,
            source,
            MailStateChangeKind::Archive,
            undo_token,
        );
        Ok(outcome)
    }

    /// Trusted host action: restores only this operation's changed keys and/or
    /// cancels queued server archive moves. A later operation on any local key
    /// invalidates the entire short-lived token.
    pub fn undo_archive(&self, token: &str) -> Result<(), AppError> {
        if uuid::Uuid::parse_str(token).is_err() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let mut service = self.accounts()?;
        let mut registry = self
            .archive_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut snooze_registry = self
            .snooze_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut set_aside_registry = self
            .set_aside_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        registry.prune();
        let receipt_idx = registry
            .receipts
            .iter()
            .position(|r| r.token == token)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let (affected, wake_accounts) = {
            let receipt = &registry.receipts[receipt_idx];
            service.restore_archive_with_moves(&receipt.entries, &receipt.move_batch_ids)?
        };
        let keys = registry.receipts[receipt_idx].keys.clone();
        let had_moves = !registry.receipts[receipt_idx].move_batch_ids.is_empty();
        registry.receipts.remove(receipt_idx);
        registry.invalidate(&keys);
        snooze_registry.invalidate(&keys);
        set_aside_registry.invalidate(&keys);
        drop(set_aside_registry);
        drop(snooze_registry);
        drop(registry);
        drop(service);
        if had_moves {
            self.rethread_notify.notify_one();
        }
        for account in wake_accounts {
            self.sync.changes_waiting(&account);
        }
        self.snooze.wake();
        self.emit_mail_state(
            affected,
            MailChangeSource::User,
            MailStateChangeKind::UndoArchive,
            None,
        );
        Ok(())
    }

    /// Moves up to 500 locally-archived inbox messages on eligible server-archive
    /// accounts into each account's server Archive folder (or Gmail All Mail).
    /// When `account_ids` is `Some(slice)`, migration is strictly scoped to those
    /// accounts (e.g. a single account or the active Profile).
    pub fn migrate_local_archives(
        &self,
        account_id: Option<&str>,
    ) -> Result<crate::mail::MigrateLocalArchivesOutcome, AppError> {
        let single = account_id.map(|id| vec![id.to_owned()]);
        self.migrate_local_archives_for_accounts(single.as_deref())
    }

    pub fn migrate_local_archives_for_accounts(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<crate::mail::MigrateLocalArchivesOutcome, AppError> {
        let mut service = self.accounts()?;
        let mut registry = self
            .archive_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut snooze_registry = self
            .snooze_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let mut set_aside_registry = self
            .set_aside_undo
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        let (outcome, effects, touched_keys, wake_accounts) =
            service.migrate_local_archives(account_ids, chrono::Utc::now())?;
        if !touched_keys.is_empty() {
            registry.invalidate(&touched_keys);
            snooze_registry.invalidate(&touched_keys);
            set_aside_registry.invalidate(&touched_keys);
        }
        drop(set_aside_registry);
        drop(snooze_registry);
        drop(registry);
        drop(service);
        if outcome.moved_count > 0 {
            self.rethread_notify.notify_one();
            for account in wake_accounts {
                self.sync.changes_waiting(&account);
            }
            self.emit_mail_state(
                effects,
                MailChangeSource::User,
                MailStateChangeKind::Archive,
                None,
            );
        }
        Ok(outcome)
    }

    pub fn list_mail_tags(&self) -> Result<Vec<crate::mail::MailTag>, AppError> {
        self.read_accounts()?.list_mail_tags()
    }

    /// Lists all tag definitions with counts restricted to the supplied accounts.
    pub fn list_mail_tags_for_accounts(
        &self,
        account_ids: Option<&[String]>,
    ) -> Result<Vec<crate::mail::MailTag>, AppError> {
        for account_id in account_ids.into_iter().flatten() {
            crate::accounts::validate_uuid(account_id, "accountIds")?;
        }
        self.read_accounts()?
            .list_mail_tags_for_accounts(account_ids)
    }

    pub(crate) fn find_mail_tag_by_id_or_name(
        &self,
        identifier: &str,
    ) -> Result<Option<crate::mail::MailTag>, AppError> {
        self.read_accounts()?
            .find_mail_tag_by_id_or_name(identifier)
    }

    pub(crate) fn next_tag_preset_color(&self) -> Result<String, AppError> {
        self.read_accounts()?.next_tag_preset_color()
    }

    pub fn create_mail_tag(
        &self,
        request: &crate::mail::CreateMailTagRequest,
        source: MailChangeSource,
    ) -> Result<crate::mail::MailTag, AppError> {
        let tag = self.accounts()?.create_mail_tag(request)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::MAIL_TAG,
            &tag.id,
            false,
        );
        self.emit_tags_catalog_changed(source);
        Ok(tag)
    }

    pub fn update_mail_tag(
        &self,
        request: &crate::mail::UpdateMailTagRequest,
        source: MailChangeSource,
    ) -> Result<crate::mail::MailTag, AppError> {
        let tag = self.accounts()?.update_mail_tag(request)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::MAIL_TAG,
            &tag.id,
            false,
        );
        self.emit_tags_catalog_changed(source);
        Ok(tag)
    }

    pub fn delete_mail_tag(&self, id: &str, source: MailChangeSource) -> Result<(), AppError> {
        self.accounts()?.delete_mail_tag(id)?;
        self.rethread_notify.notify_one();
        self.notify_e2ee_dirty(crate::e2ee_sync::model::record_kinds::MAIL_TAG, id, true);
        self.emit_tags_catalog_changed(source);
        Ok(())
    }

    pub fn reorder_mail_tags(
        &self,
        tag_ids: &[String],
        source: MailChangeSource,
    ) -> Result<Vec<crate::mail::MailTag>, AppError> {
        let tags = self.accounts()?.reorder_mail_tags(tag_ids)?;
        for tag in &tags {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::MAIL_TAG,
                &tag.id,
                false,
            );
        }
        self.emit_tags_catalog_changed(source);
        Ok(tags)
    }

    pub fn list_mail_categories(
        &self,
        request: &crate::mail::ListMailCategoriesRequest,
    ) -> Result<Vec<crate::mail::MailCategoryDef>, AppError> {
        if let Some(id) = request.account_id.as_deref() {
            crate::accounts::validate_uuid(id, "accountId")?;
        }
        for id in request.account_ids.iter().flatten() {
            crate::accounts::validate_uuid(id, "accountIds")?;
        }
        self.read_accounts()?.list_mail_categories(request)
    }

    pub(crate) fn find_mail_category_by_id_or_name(
        &self,
        identifier: &str,
    ) -> Result<Option<crate::mail::MailCategoryDef>, AppError> {
        self.read_accounts()?
            .find_mail_category_by_id_or_name(identifier)
    }

    pub fn create_mail_category(
        &self,
        request: &crate::mail::CreateMailCategoryRequest,
        source: MailChangeSource,
    ) -> Result<crate::mail::MailCategoryDef, AppError> {
        let cat = self.accounts()?.create_mail_category(request)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::MAIL_CATEGORY,
            cat.id.as_str(),
            false,
        );
        self.emit_categories_catalog_changed(source);
        Ok(cat)
    }

    pub fn update_mail_category(
        &self,
        request: &crate::mail::UpdateMailCategoryRequest,
        source: MailChangeSource,
    ) -> Result<crate::mail::MailCategoryDef, AppError> {
        let cat = self.accounts()?.update_mail_category(request)?;
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::MAIL_CATEGORY,
            cat.id.as_str(),
            false,
        );
        self.emit_categories_catalog_changed(source);
        Ok(cat)
    }

    pub fn delete_mail_category(&self, id: &str, source: MailChangeSource) -> Result<(), AppError> {
        self.accounts()?.delete_mail_category(id)?;
        self.rethread_notify.notify_one();
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::MAIL_CATEGORY,
            id,
            true,
        );
        self.emit_categories_catalog_changed(source);
        Ok(())
    }

    pub fn reorder_mail_categories(
        &self,
        category_ids: &[crate::mail::MailCategory],
        source: MailChangeSource,
    ) -> Result<Vec<crate::mail::MailCategoryDef>, AppError> {
        let cats = self.accounts()?.reorder_mail_categories(category_ids)?;
        for cat in &cats {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::MAIL_CATEGORY,
                cat.id.as_str(),
                false,
            );
        }
        self.emit_categories_catalog_changed(source);
        Ok(cats)
    }

    pub fn set_emails_category(
        &self,
        request: &crate::mail::SetEmailsCategoryRequest,
        source: MailChangeSource,
    ) -> Result<crate::mail::SetEmailsCategoryOutcome, AppError> {
        let (outcome, effects) = self.accounts()?.set_emails_category(request)?;
        self.emit_mail_state(effects, source, MailStateChangeKind::Categories, None);
        Ok(outcome)
    }

    pub fn restore_emails_category(
        &self,
        request: &crate::mail::RestoreEmailsCategoryRequest,
        source: MailChangeSource,
    ) -> Result<(), AppError> {
        let effects = self.accounts()?.restore_emails_category(request)?;
        self.emit_mail_state(effects, source, MailStateChangeKind::Categories, None);
        Ok(())
    }

    pub fn list_mail_rules(&self) -> Result<Vec<crate::mail::MailRule>, AppError> {
        self.read_accounts()?.list_mail_rules()
    }

    pub fn upsert_mail_rule(
        &self,
        request: &crate::mail::UpsertMailRuleRequest,
    ) -> Result<crate::mail::MailRule, AppError> {
        self.upsert_mail_rule_with_source(request, MailChangeSource::User)
    }

    pub(crate) fn validate_mail_rule_draft(
        &self,
        request: &crate::mail::UpsertMailRuleRequest,
        has_pending_new_tags: bool,
    ) -> Result<(), AppError> {
        self.read_accounts()?
            .validate_mail_rule_draft(request, has_pending_new_tags)
    }

    pub fn upsert_mail_rule_with_source(
        &self,
        request: &crate::mail::UpsertMailRuleRequest,
        source: MailChangeSource,
    ) -> Result<crate::mail::MailRule, AppError> {
        self.upsert_mail_rule_with_new_tags(request, &[], source)
            .map(|(rule, _)| rule)
    }

    pub(crate) fn upsert_mail_rule_with_new_tags(
        &self,
        request: &crate::mail::UpsertMailRuleRequest,
        new_tag_names: &[String],
        source: MailChangeSource,
    ) -> Result<(crate::mail::MailRule, Vec<crate::mail::MailTag>), AppError> {
        let (rule, created_tags) = self
            .accounts()?
            .upsert_mail_rule_with_new_tags(request, new_tag_names)?;
        for tag in &created_tags {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::MAIL_TAG,
                &tag.id,
                false,
            );
        }
        if !created_tags.is_empty() {
            self.emit_tags_catalog_changed(source);
        }
        self.notify_e2ee_dirty(
            crate::e2ee_sync::model::record_kinds::MAIL_RULE,
            &rule.id,
            false,
        );
        self.events.emit(&CoreEvent::MailStateChanged(
            crate::events::MailStateChanged {
                account_ids: Vec::new(),
                email_ids: Vec::new(),
                source,
                kind: MailStateChangeKind::Rules,
                changed_count: 0,
                undo_token: None,
            },
        ));
        Ok((rule, created_tags))
    }

    pub fn delete_mail_rule(&self, rule_id: &str) -> Result<bool, AppError> {
        self.delete_mail_rule_with_source(rule_id, MailChangeSource::User)
    }

    pub fn delete_mail_rule_with_source(
        &self,
        rule_id: &str,
        source: MailChangeSource,
    ) -> Result<bool, AppError> {
        let deleted = self.accounts()?.delete_mail_rule(rule_id)?;
        if deleted {
            let canonical = uuid::Uuid::parse_str(rule_id)
                .map(|id| id.hyphenated().to_string())
                .unwrap_or_else(|_| rule_id.to_owned());
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::MAIL_RULE,
                &canonical,
                true,
            );
            self.events.emit(&CoreEvent::MailStateChanged(
                crate::events::MailStateChanged {
                    account_ids: Vec::new(),
                    email_ids: Vec::new(),
                    source,
                    kind: MailStateChangeKind::Rules,
                    changed_count: 0,
                    undo_token: None,
                },
            ));
        }
        Ok(deleted)
    }

    pub fn reorder_mail_rules(
        &self,
        rule_ids: &[String],
    ) -> Result<Vec<crate::mail::MailRule>, AppError> {
        let rules = self.accounts()?.reorder_mail_rules(rule_ids)?;
        for rule in &rules {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::MAIL_RULE,
                &rule.id,
                false,
            );
        }
        self.events.emit(&CoreEvent::MailStateChanged(
            crate::events::MailStateChanged {
                account_ids: Vec::new(),
                email_ids: Vec::new(),
                source: MailChangeSource::User,
                kind: MailStateChangeKind::Rules,
                changed_count: 0,
                undo_token: None,
            },
        ));
        Ok(rules)
    }

    pub fn preview_mail_rule(
        &self,
        request: &crate::mail::RunMailRuleRequest,
    ) -> Result<crate::mail::MailRulePreview, AppError> {
        self.read_accounts()?.preview_mail_rule(request)
    }

    pub fn preview_mail_rule_scoped(
        &self,
        request: &crate::mail::RunMailRuleRequest,
        allowed_accounts: Option<&[String]>,
    ) -> Result<crate::mail::MailRulePreview, AppError> {
        self.read_accounts()?
            .preview_mail_rule_scoped(request, allowed_accounts)
    }

    pub fn run_mail_rule(
        &self,
        request: &crate::mail::RunMailRuleRequest,
    ) -> Result<crate::mail::MailRuleRunOutcome, AppError> {
        self.run_mail_rule_scoped(request, None, MailChangeSource::User)
    }

    pub fn run_mail_rule_scoped(
        &self,
        request: &crate::mail::RunMailRuleRequest,
        allowed_accounts: Option<&[String]>,
        source: MailChangeSource,
    ) -> Result<crate::mail::MailRuleRunOutcome, AppError> {
        let (outcome, effects) =
            self.accounts()?
                .run_mail_rule_scoped(request, allowed_accounts, chrono::Utc::now())?;
        if !effects.wake_accounts.is_empty() {
            self.rethread_notify.notify_one();
        }
        for account_id in &effects.wake_accounts {
            if self.is_pop3(account_id) {
                self.pop3.start(account_id);
            } else {
                self.sync.changes_waiting(account_id);
            }
        }
        let kind = if effects.tags_changed {
            MailStateChangeKind::Tags
        } else {
            MailStateChangeKind::Flags
        };
        self.emit_mail_state(effects.affected, source, kind, None);
        Ok(outcome)
    }

    pub fn set_email_tags(
        &self,
        request: &crate::mail::SetEmailTagsRequest,
        partial: bool,
        source: MailChangeSource,
    ) -> Result<crate::mail::SetEmailTagsOutcome, AppError> {
        let (outcome, _) = self.set_email_tags_with_restores(request, partial, source)?;
        Ok(outcome)
    }

    pub(crate) fn set_email_tags_with_restores(
        &self,
        request: &crate::mail::SetEmailTagsRequest,
        partial: bool,
        source: MailChangeSource,
    ) -> Result<
        (
            crate::mail::SetEmailTagsOutcome,
            Vec<crate::storage::tags::TagRestoreEntry>,
        ),
        AppError,
    > {
        let changed = self.accounts()?.set_email_tags(request, partial)?;
        for (account_id, message_id, deleted) in changed.e2ee_dirty {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::MESSAGE_TAG,
                &format!("{account_id}\n{message_id}"),
                deleted,
            );
        }
        self.emit_mail_state(changed.effects, source, MailStateChangeKind::Tags, None);
        Ok((changed.outcome, changed.restores))
    }

    fn emit_tags_catalog_changed(&self, source: MailChangeSource) {
        self.events
            .emit(&CoreEvent::MailStateChanged(MailStateChanged {
                account_ids: Vec::new(),
                email_ids: Vec::new(),
                source,
                kind: MailStateChangeKind::Tags,
                changed_count: 1,
                undo_token: None,
            }));
    }

    fn emit_categories_catalog_changed(&self, source: MailChangeSource) {
        self.events
            .emit(&CoreEvent::MailStateChanged(MailStateChanged {
                account_ids: Vec::new(),
                email_ids: Vec::new(),
                source,
                kind: MailStateChangeKind::Categories,
                changed_count: 1,
                undo_token: None,
            }));
    }

    pub(super) fn emit_mail_state(
        &self,
        effects: ArchiveEffects,
        source: MailChangeSource,
        kind: MailStateChangeKind,
        undo_token: Option<String>,
    ) {
        if effects.changed_count != 0 {
            if !matches!(kind, MailStateChangeKind::Flags) {
                self.rethread_notify.notify_one();
            }
            self.events
                .emit(&CoreEvent::MailStateChanged(MailStateChanged {
                    account_ids: effects.account_ids,
                    email_ids: effects.email_ids,
                    source,
                    kind,
                    changed_count: effects.changed_count,
                    undo_token,
                }));
        }
    }
}

#[cfg(test)]
mod tests;
