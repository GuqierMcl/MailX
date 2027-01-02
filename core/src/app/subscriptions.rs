//! Application APIs for the aggregated Subscription Manager and RFC 8058 One-Click unsubscribe.

use chrono::{SecondsFormat, Utc};

use super::{DELETE_UNDO_WINDOW, MailxCore};
use crate::diagnostics::{DiagnosticEvent, UnsubscribeDiagnosticOutcome};
use crate::error::{AppError, ErrorCode};
use crate::events::{CoreEvent, MailChangeSource, MailStateChangeKind, MailStateChanged};
use crate::mail::{
    CleanupSubscriptionsRequest, ListSubscriptionsRequest, OneClickUnsubscribeOutcome,
    OneClickUnsubscribeRequest, OneClickUnsubscribeStatus, SetSubscriptionStateRequest,
    SubscriptionCleanupAction, SubscriptionCleanupOutcome, SubscriptionState, SubscriptionSummary,
    UnsubscribeFailureKind, UnsubscribeMethod,
};
use crate::net::unsubscribe::{TransportOutcome, UnsubscribeTransportError};

impl MailxCore {
    /// Lists aggregated subscriptions on a read-only WAL snapshot connection.
    pub fn list_subscriptions(
        &self,
        request: ListSubscriptionsRequest,
    ) -> Result<Vec<SubscriptionSummary>, AppError> {
        if let Some(id) = request.account_id.as_deref() {
            crate::accounts::validate_uuid(id, "accountId")?;
        }
        for id in request.account_ids.iter().flatten() {
            crate::accounts::validate_uuid(id, "accountIds")?;
        }
        self.read_accounts()?
            .storage()
            .list_subscriptions(&request, Utc::now())
    }

    /// Persists local unsubscribe state (`active` / `unsubscribed`) for a sender.
    pub fn set_subscription_state(
        &self,
        request: SetSubscriptionStateRequest,
    ) -> Result<(), AppError> {
        crate::accounts::validate_uuid(&request.account_id, "accountId")?;
        self.accounts()?.storage_mut().set_subscription_state(
            &request.account_id,
            &request.sender_address,
            request.state,
            request.method,
            Utc::now(),
        )?;
        self.events
            .emit(&CoreEvent::MailStateChanged(MailStateChanged {
                account_ids: vec![request.account_id],
                email_ids: Vec::new(),
                source: MailChangeSource::User,
                kind: MailStateChangeKind::SenderRule,
                changed_count: 1,
                undo_token: None,
            }));
        Ok(())
    }

    /// Sends an RFC 8058 One-Click POST unsubscribe using the account's route
    /// (never touching mail credentials and never holding the DB lock during network I/O).
    pub async fn unsubscribe_one_click(
        &self,
        request: OneClickUnsubscribeRequest,
    ) -> Result<OneClickUnsubscribeOutcome, AppError> {
        crate::accounts::validate_uuid(&request.account_id, "accountId")?;
        let account_id = request.account_id.clone();
        let sender_address = request.sender_address.clone();
        let email_id = request.email_id.clone();

        let core = self.clone();
        let prepared = tokio::task::spawn_blocking(move || -> Result<_, AppError> {
            // Scan candidate headers and 64 KiB blob prefixes on the read-only
            // pool so the main writer lock is never held during disk I/O.
            let (target, repairs) = core
                .read_accounts()?
                .storage()
                .resolve_one_click_target_readonly(
                    &account_id,
                    &sender_address,
                    email_id.as_deref(),
                )?;
            if target.is_none() && repairs.is_empty() {
                return Ok(None);
            }
            let mut service = core.accounts()?;
            if !repairs.is_empty() {
                service.storage_mut().apply_one_click_repairs(&repairs);
            }
            let Some(target) = target else {
                return Ok(None);
            };
            let route = service
                .image_route(&account_id)
                .map_err(|_| AppError::new(ErrorCode::Internal))?;
            Ok(Some((target, route)))
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;

        let Some((target, route)) = prepared else {
            self.record_unsubscribe_diagnostic(UnsubscribeDiagnosticOutcome::NotSupported, None);
            return Ok(OneClickUnsubscribeOutcome {
                status: OneClickUnsubscribeStatus::Failed,
                http_status: None,
                failure: Some(UnsubscribeFailureKind::NotSupported),
                unsubscribed_at: None,
            });
        };

        let result = crate::net::unsubscribe::post_one_click(&route, &target.web_url).await;
        match result {
            Ok(TransportOutcome::Completed { status }) => {
                self.record_unsubscribe_diagnostic(
                    UnsubscribeDiagnosticOutcome::Completed,
                    Some(status),
                );
                let now = Utc::now();
                let ts = now.to_rfc3339_opts(SecondsFormat::Millis, true);
                let aid = request.account_id.clone();
                let sender = target.sender_address.clone();
                let core = self.clone();
                tokio::task::spawn_blocking(move || -> Result<(), AppError> {
                    core.accounts()?.storage_mut().set_subscription_state(
                        &aid,
                        &sender,
                        SubscriptionState::Unsubscribed,
                        Some(UnsubscribeMethod::OneClickPost),
                        now,
                    )
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::Internal))??;
                self.events
                    .emit(&CoreEvent::MailStateChanged(MailStateChanged {
                        account_ids: vec![request.account_id],
                        email_ids: Vec::new(),
                        source: MailChangeSource::User,
                        kind: MailStateChangeKind::SenderRule,
                        changed_count: 1,
                        undo_token: None,
                    }));
                Ok(OneClickUnsubscribeOutcome {
                    status: OneClickUnsubscribeStatus::Completed,
                    http_status: Some(status),
                    failure: None,
                    unsubscribed_at: Some(ts),
                })
            }
            Ok(TransportOutcome::RequiresBrowserFallback { status }) => {
                self.record_unsubscribe_diagnostic(
                    UnsubscribeDiagnosticOutcome::RequiresBrowserFallback,
                    Some(status),
                );
                Ok(OneClickUnsubscribeOutcome {
                    status: OneClickUnsubscribeStatus::RequiresBrowserFallback,
                    http_status: Some(status),
                    failure: None,
                    unsubscribed_at: None,
                })
            }
            Err(err) => {
                let (diag, failure, http_status) = map_transport_error(err);
                self.record_unsubscribe_diagnostic(diag, http_status);
                Ok(OneClickUnsubscribeOutcome {
                    status: OneClickUnsubscribeStatus::Failed,
                    http_status,
                    failure: Some(failure),
                    unsubscribed_at: None,
                })
            }
        }
    }

    /// Bulk-archives or moves to Trash historical messages from one or more
    /// `(account_id, sender_address)` subscription pairs without the 500-item cap.
    pub fn cleanup_subscriptions(
        &self,
        request: CleanupSubscriptionsRequest,
    ) -> Result<SubscriptionCleanupOutcome, AppError> {
        if request.targets.is_empty() || request.targets.len() > 200 {
            return Err(AppError::validation("targets"));
        }
        let mut pairs = Vec::with_capacity(request.targets.len());
        for target in &request.targets {
            crate::accounts::validate_uuid(&target.account_id, "accountId")?;
            let sender = target.sender_address.trim().to_ascii_lowercase();
            if sender.is_empty() || !sender.contains('@') {
                return Err(AppError::validation("senderAddress"));
            }
            pairs.push((target.account_id.clone(), sender));
        }

        const CLEANUP_CHUNK_SIZE: usize = 500;
        match request.action {
            SubscriptionCleanupAction::Archive => {
                let mark_read = self.mark_read_on_archive_or_delete();
                let mut all_entries = Vec::new();
                let mut all_move_batch_ids = Vec::new();
                let mut all_wake_accounts = std::collections::BTreeSet::new();
                let mut combined_effects = crate::storage::archives::ArchiveEffects::default();
                let mut seen_accounts = std::collections::BTreeSet::new();
                let mut seen_emails = std::collections::BTreeSet::new();
                // Stage server-archive move chunks with a generous temporary delay so
                // an already-awake worker cannot claim chunk 1 (`started = 1`) before
                // later chunks finish; refresh every batch's `due_at` right before
                // waking workers below.
                let staging_now = Utc::now();
                let staging_delay = chrono::Duration::seconds(60);

                loop {
                    let (changed, has_more) = {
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
                        let (changed, has_more) = service.archive_inbox_senders_chunk_with_policy(
                            &pairs,
                            mark_read,
                            staging_now,
                            staging_delay,
                            CLEANUP_CHUNK_SIZE,
                        )?;
                        if !changed.touched_keys.is_empty() {
                            registry.invalidate(&changed.touched_keys);
                            snooze_registry.invalidate(&changed.touched_keys);
                            set_aside_registry.invalidate(&changed.touched_keys);
                        }
                        (changed, has_more)
                    };
                    let chunk_changed = changed.effects.changed_count;
                    if chunk_changed == 0
                        && changed.touched_keys.is_empty()
                        && changed.move_batch_ids.is_empty()
                    {
                        break;
                    }
                    combined_effects.changed_count =
                        combined_effects.changed_count.saturating_add(chunk_changed);
                    for account in changed.effects.account_ids {
                        if seen_accounts.insert(account.clone()) {
                            combined_effects.account_ids.push(account);
                        }
                    }
                    for email_id in changed.effects.email_ids {
                        if combined_effects.email_ids.len() < 100
                            && seen_emails.insert(email_id.clone())
                        {
                            combined_effects.email_ids.push(email_id);
                        }
                    }
                    all_wake_accounts.extend(changed.wake_accounts);
                    all_entries.extend(changed.entries);
                    all_move_batch_ids.extend(changed.move_batch_ids);
                    if !has_more || chunk_changed == 0 {
                        break;
                    }
                    // Yield between bounded transactions so foreground UI and IDLE workers proceed.
                    std::thread::yield_now();
                }

                if !all_move_batch_ids.is_empty() {
                    let due_at = Utc::now() + DELETE_UNDO_WINDOW;
                    self.accounts()?
                        .storage_mut()
                        .refresh_move_batches_due_at(&all_move_batch_ids, due_at)?;
                }
                let has_moves = !all_move_batch_ids.is_empty();
                let undo_token = if !all_entries.is_empty() || has_moves {
                    let mut registry = self
                        .archive_undo
                        .lock()
                        .map_err(|_| AppError::new(ErrorCode::Internal))?;
                    Some(registry.add(all_entries, all_move_batch_ids))
                } else {
                    None
                };
                if has_moves {
                    self.rethread_notify.notify_one();
                }
                let changed_count = combined_effects.changed_count;
                for account in all_wake_accounts {
                    self.sync.changes_waiting(&account);
                }
                if changed_count > 0 {
                    self.snooze.wake();
                    self.emit_mail_state(
                        combined_effects,
                        MailChangeSource::User,
                        MailStateChangeKind::Archive,
                        undo_token.clone(),
                    );
                }
                Ok(SubscriptionCleanupOutcome {
                    action: SubscriptionCleanupAction::Archive,
                    changed_count,
                    skipped_no_trash_count: 0,
                    archive_undo_token: undo_token,
                    deletion: None,
                })
            }
            SubscriptionCleanupAction::Trash => {
                let mark_read = self.mark_read_on_archive_or_delete();
                let (eligible, skipped_no_trash_count) = self
                    .read_accounts()?
                    .storage()
                    .prepare_sender_trash_targets(&pairs)?;
                let batch_id = uuid::Uuid::new_v4().to_string();
                let mut total_changed = 0u32;
                let mut touched_accounts: Vec<String> = Vec::new();
                // Stage chunks with a generous temporary delay so an already-awake sync
                // worker cannot claim chunk 1 (`started = 1`) before all chunks finish;
                // refresh the whole batch's `due_at` to `now + DELETE_UNDO_WINDOW` right
                // before waking workers below.
                let staging_delay = chrono::Duration::seconds(60);

                if !eligible.is_empty() {
                    let staging_now = Utc::now();
                    loop {
                        let (chunk_changed, chunk_accounts, has_more) = self
                            .accounts()?
                            .storage_mut()
                            .schedule_sender_trash_deletion_chunk(
                                &eligible,
                                &batch_id,
                                mark_read,
                                staging_now,
                                staging_delay,
                                CLEANUP_CHUNK_SIZE,
                            )?;
                        total_changed = total_changed.saturating_add(chunk_changed);
                        for aid in chunk_accounts {
                            if !touched_accounts.contains(&aid) {
                                touched_accounts.push(aid);
                            }
                        }
                        if !has_more || chunk_changed == 0 {
                            break;
                        }
                        std::thread::yield_now();
                    }
                }

                let deletion = if total_changed > 0 {
                    let due_at = Utc::now() + DELETE_UNDO_WINDOW;
                    self.accounts()?
                        .storage_mut()
                        .refresh_deletion_batch_due_at(&batch_id, due_at)?;
                    let scheduled = crate::storage::deletions::ScheduledDeletion {
                        batch_id,
                        due_at,
                        permanent: false,
                        account_ids: touched_accounts,
                        skipped_ids: Vec::new(),
                    };
                    let (account_ids, del) = self.finish_deletion(scheduled);
                    self.events
                        .emit(&CoreEvent::MailStateChanged(MailStateChanged {
                            account_ids,
                            email_ids: Vec::new(),
                            source: MailChangeSource::User,
                            kind: MailStateChangeKind::Flags,
                            changed_count: total_changed,
                            undo_token: None,
                        }));
                    Some(del)
                } else {
                    None
                };
                Ok(SubscriptionCleanupOutcome {
                    action: SubscriptionCleanupAction::Trash,
                    changed_count: total_changed,
                    skipped_no_trash_count,
                    archive_undo_token: None,
                    deletion,
                })
            }
        }
    }

    fn record_unsubscribe_diagnostic(
        &self,
        outcome: UnsubscribeDiagnosticOutcome,
        http_status: Option<u16>,
    ) {
        if let Some(sink) = self.events.diagnostics() {
            sink(DiagnosticEvent::UnsubscribeOneClick {
                outcome,
                http_status,
            });
        }
    }
}

fn map_transport_error(
    error: UnsubscribeTransportError,
) -> (
    UnsubscribeDiagnosticOutcome,
    UnsubscribeFailureKind,
    Option<u16>,
) {
    match error {
        UnsubscribeTransportError::TargetBlocked => (
            UnsubscribeDiagnosticOutcome::TargetBlocked,
            UnsubscribeFailureKind::TargetBlocked,
            None,
        ),
        UnsubscribeTransportError::Dns => (
            UnsubscribeDiagnosticOutcome::Dns,
            UnsubscribeFailureKind::Dns,
            None,
        ),
        UnsubscribeTransportError::Connect => (
            UnsubscribeDiagnosticOutcome::Connect,
            UnsubscribeFailureKind::Connect,
            None,
        ),
        UnsubscribeTransportError::Proxy => (
            UnsubscribeDiagnosticOutcome::Proxy,
            UnsubscribeFailureKind::Proxy,
            None,
        ),
        UnsubscribeTransportError::Tls => (
            UnsubscribeDiagnosticOutcome::Tls,
            UnsubscribeFailureKind::Tls,
            None,
        ),
        UnsubscribeTransportError::HttpStatus(code) => (
            UnsubscribeDiagnosticOutcome::HttpStatus,
            UnsubscribeFailureKind::HttpStatus,
            Some(code),
        ),
        UnsubscribeTransportError::TooManyRedirects => (
            UnsubscribeDiagnosticOutcome::TooManyRedirects,
            UnsubscribeFailureKind::TooManyRedirects,
            None,
        ),
        UnsubscribeTransportError::Timeout => (
            UnsubscribeDiagnosticOutcome::Timeout,
            UnsubscribeFailureKind::Timeout,
            None,
        ),
    }
}

#[cfg(test)]
mod tests;
