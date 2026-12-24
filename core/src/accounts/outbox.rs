//! Send queue operations on the account store (docs/architecture/sending.md
//! sections 5, 6 and 10). The worker and the host-facing methods of
//! `MailxCore` both go through here, under the store lock, in short
//! transactions; no network I/O happens in this file.
use chrono::{DateTime, Utc};
use std::collections::HashSet;

use super::openpgp_send::OpenPgpSendMaterial;
use super::{AccountService, new_id, validate_uuid};
use crate::mail::render::{preview, render};
use crate::openpgp::OpenPgpSendOptions;
use crate::{
    AppError, Draft, ErrorCode,
    accounts::sync_plan::PlanError,
    drafts::body::{outgoing_body, referenced_cids},
    identities::{ResolvedSender, SenderIdentity, sender_identity},
    send::types::*,
    smtp::{
        attachment::{AttachmentData, InlineImageData},
        message::{
            BuiltMessage, OutgoingMessage, build, build_for_draft, local_at, new_message_id,
        },
    },
    storage::{
        attachments::AttachmentFile,
        bodies::{BlobStore, StoredBlob},
        outbox::{Changed, Claim, ClaimedJob, FrozenDraft, NewOutbox},
    },
};

/// What the worker found when it looked at the queue.
pub(crate) enum Next {
    /// The account is gone.
    Gone,
    /// Nothing is due now; look again at this time, if anything is queued.
    Wait(Option<DateTime<Utc>>),
    /// An item moved to `sending`; resolve its plan after reading the snapshot.
    Job { job: Box<ClaimedJob> },
}

/// Outcome of [`AccountService::oauth_send_admission`].
pub(crate) enum SendAdmission {
    /// Password account, or nothing due: claim without an OAuth precheck.
    NotRequired,
    /// This particular item can proceed independently of the account grant.
    Independent(String),
    /// Resolve this credential over this route before claiming at this
    /// account revision. It is the one the account's own server submits with:
    /// Microsoft Graph for a Graph account, SMTP for IMAP/POP3 accounts.
    Ready {
        revision: u32,
        credential: crate::auth::credential::ProtocolCredential,
        route: crate::net::NetRoute,
    },
    /// Keep queued messages waiting with this outbox reason.
    Blocked(&'static str),
    /// OAuth shutdown has begun; touch neither the network nor the outbox.
    Paused,
}

pub(crate) struct Step {
    /// State changes made while looking, for the host.
    pub changed: Vec<Changed>,
    pub next: Next,
}

// An unowned sender must reach the accountChanged check even when OAuth
// needs reauthorization. Only owned senders without an override use the grant.
fn uses_account_server(
    identities: &[SenderIdentity],
    overrides: &HashSet<String>,
    from: &str,
) -> bool {
    sender_identity(identities, from).is_some_and(|identity| {
        !identity
            .id
            .as_ref()
            .is_some_and(|id| overrides.contains(id))
    })
}

/// Maximum distance into the future a scheduled send may be placed.
const MAX_SCHEDULE_DAYS: i64 = 366;

pub(crate) fn parse_scheduled_at(value: Option<&str>) -> Result<Option<DateTime<Utc>>, AppError> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(AppError::validation("scheduledAt"));
    }
    let parsed = DateTime::parse_from_rfc3339(trimmed)
        .map_err(|_| AppError::validation("scheduledAt"))?
        .with_timezone(&Utc);
    Ok(Some(parsed))
}

/// Validates a non-empty `scheduledAt` timestamp is strictly in the future and
/// within `MAX_SCHEDULE_DAYS` of `now`, returning its canonical UTC RFC 3339 form.
pub(crate) fn validate_scheduled_at(raw: &str, now: DateTime<Utc>) -> Result<String, AppError> {
    let parsed =
        parse_scheduled_at(Some(raw))?.ok_or_else(|| AppError::validation("scheduledAt"))?;
    if parsed <= now || parsed > now + chrono::Duration::days(MAX_SCHEDULE_DAYS) {
        return Err(AppError::validation("scheduledAt"));
    }
    Ok(crate::send::clock::stamp(parsed))
}

fn canonical(
    request: &QueueSendRequest,
    scheduled_at: Option<DateTime<Utc>>,
    watch_reply_until: Option<DateTime<Utc>>,
) -> Result<String, AppError> {
    let mut value = match scheduled_at {
        Some(at) => serde_json::json!({
            "op": "queueSend",
            "draftId": request.draft_id,
            "revision": request.expected_revision,
            "scheduledAt": crate::send::clock::stamp(at),
        }),
        None => serde_json::json!({
            "op": "queueSend",
            "draftId": request.draft_id,
            "revision": request.expected_revision,
        }),
    };
    if let Some(watch_at) = watch_reply_until {
        value["watchReplyUntil"] = serde_json::json!(crate::send::clock::stamp(watch_at));
    }
    // Only present when used, so earlier queue rows keep matching.
    if let Some(options) = request.openpgp.filter(OpenPgpSendOptions::any) {
        value["openpgp"] = serde_json::json!({
            "encrypt": options.encrypt,
            "sign": options.sign,
        });
    }
    serde_json::to_string(&value).map_err(|_| AppError::new(ErrorCode::Internal))
}

fn require_account(allowed: Option<&[String]>, account_id: &str) -> Result<(), AppError> {
    if allowed.is_some_and(|ids| !ids.iter().any(|id| id == account_id)) {
        return Err(AppError::new(ErrorCode::NotFound));
    }
    Ok(())
}

pub(crate) const UNDO_CHOICES: [u32; 5] = [0, 5, 10, 20, 30];

/// Phase one of queueing, read under the store lock.
pub(crate) enum SendPlan {
    /// The same request already queued an item.
    Replay(Box<OutboxItem>),
    Build(Box<SendBuild>),
}

/// Everything needed to build the snapshot without holding the store lock.
pub(crate) struct SendBuild {
    draft: Draft,
    sender: ResolvedSender,
    message_id: String,
    canonical: String,
    files: Vec<AttachmentFile>,
    blobs: BlobStore,
    scheduled_at: Option<DateTime<Utc>>,
    watch_reply_until: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    /// OpenPGP keys when the message is signed or encrypted.
    openpgp: Option<OpenPgpSendMaterial>,
}

/// Phase two: the MIME bytes, already written to the blob store.
pub(crate) struct Frozen {
    built: BuiltMessage,
    recipients_preview: Vec<String>,
    snapshot: StoredBlob,
    /// Plain-text excerpt of the frozen message (sending.md section 9.2).
    preview: String,
    /// Regular (non-inline) attachments frozen into the snapshot.
    attachment_count: u32,
}

impl SendBuild {
    /// Reads the attachment blobs (hash verified) and produces the final draft
    /// body with inline images resolved. Touches no database, so both the send
    /// path and the server-side draft mirror can run it outside the store lock.
    fn prepared(&self) -> Result<(Draft, Vec<AttachmentData>, Vec<InlineImageData>), AppError> {
        let (inline, regular): (Vec<_>, Vec<_>) =
            self.files.iter().partition(|file| file.summary.inline);
        let attachments = regular
            .into_iter()
            .map(|file| {
                Ok(AttachmentData {
                    file_name: file.summary.file_name.clone(),
                    media_type: file.summary.media_type.clone(),
                    bytes: self.blobs.read(&file.blob)?,
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        let inline_images = inline
            .into_iter()
            .filter_map(|file| {
                let content_id = file.summary.content_id.clone()?;
                Some(self.blobs.read(&file.blob).map(|bytes| InlineImageData {
                    content_id,
                    file: AttachmentData {
                        file_name: file.summary.file_name.clone(),
                        media_type: file.summary.media_type.clone(),
                        bytes,
                    },
                }))
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        // Dangling `cid:` references lose their `<img>`; text names the files.
        let names: Vec<(String, String)> = inline_images
            .iter()
            .map(|image| (image.content_id.clone(), image.file.file_name.clone()))
            .collect();
        let mut draft = self.draft.clone();
        if !referenced_cids(&draft.body_html).is_empty() {
            let body = outgoing_body(&draft.body_html, &names)?;
            draft.body_html = body.html;
            draft.body_text = body.text;
        }
        Ok((draft, attachments, inline_images))
    }

    /// The exact MIME that would be sent, built for the server-side draft
    /// mirror. It does not write to the outbox or the blob store. The `Bcc:`
    /// header is kept so other clients show the Bcc line; a sent message never
    /// carries it.
    pub(crate) fn mime_for_mirror(&self, message_id: &str) -> Result<Vec<u8>, AppError> {
        let (draft, attachments, inline_images) = self.prepared()?;
        let built = build_for_draft(&OutgoingMessage {
            sender_address: &self.sender.address,
            sender_name: self.sender.name.as_deref(),
            reply_to: self.sender.reply_to.as_deref(),
            draft: &draft,
            message_id,
            date: local_at(self.scheduled_at.unwrap_or(self.now)),
            attachments: &attachments,
            inline_images: &inline_images,
        })?;
        Ok(built.mime)
    }

    /// Message-ID for the server-side draft copy of `draft_id` at `revision`.
    pub(crate) fn mirror_message_id(
        &self,
        draft_id: &str,
        revision: u32,
    ) -> Result<String, AppError> {
        crate::smtp::message::mirror_message_id(&self.sender.address, draft_id, revision)
    }

    /// Reads the attachment blobs (hash verified), builds the MIME and stores
    /// it as a blob. Touches no database, so it runs outside the store lock.
    pub(crate) fn freeze(&self) -> Result<Frozen, AppError> {
        let (draft, attachments, inline_images) = self.prepared()?;
        let mut built = build(&OutgoingMessage {
            sender_address: &self.sender.address,
            sender_name: self.sender.name.as_deref(),
            reply_to: self.sender.reply_to.as_deref(),
            draft: &draft,
            message_id: &self.message_id,
            date: local_at(self.scheduled_at.unwrap_or(self.now)),
            attachments: &attachments,
            inline_images: &inline_images,
        })?;
        // Previews also go to MCP. Only explicitly addressed recipients appear there.
        let recipients_preview = built.envelope.recipients.iter().take(3).cloned().collect();
        built.envelope.from_wildcard = self.sender.is_wildcard;
        built.envelope.add_auto_bcc(&self.sender.bcc)?;
        let encrypted = self
            .openpgp
            .as_ref()
            .is_some_and(|material| material.options.encrypt);
        if let Some(material) = &self.openpgp {
            built.mime = material.protect(&built.mime)?;
        }
        let snapshot = self.blobs.put(&built.mime)?;
        // Same rule as a downloaded message's list preview. An encrypted
        // message keeps its text out of the outbox, the Sent list and search.
        let rendered = render(&built.mime, &self.message_id).ok();
        let preview = if encrypted {
            String::new()
        } else {
            preview(
                rendered
                    .as_ref()
                    .map_or(Some(draft.body_text.as_str()), |r| r.plain_text.as_deref()),
            )
        };
        let attachment_count = u32::try_from(match &rendered {
            Some(r) if !encrypted => r
                .parts
                .iter()
                .filter(|part| !part.is_inline)
                // A signature is not one of the user's attachments.
                .filter(|part| {
                    !part
                        .mime_type
                        .eq_ignore_ascii_case("application/pgp-signature")
                })
                .count(),
            _ => attachments.len(),
        })
        .unwrap_or(u32::MAX);
        Ok(Frozen {
            built,
            recipients_preview,
            snapshot,
            preview,
            attachment_count,
        })
    }
}

impl AccountService {
    /// Snapshots the draft into the queue and locks it, as [`Core::queue_send`]
    /// does in three phases. Returns the item and
    /// whether this call created it (a replay creates nothing).
    #[cfg(test)]
    pub(crate) fn queue_send(
        &mut self,
        request: &QueueSendRequest,
        undo_send_seconds: u32,
        now: DateTime<Utc>,
    ) -> Result<(OutboxItem, Option<DraftChanged>), AppError> {
        match self.prepare_send_scoped(request, undo_send_seconds, now, None)? {
            SendPlan::Replay(item) => Ok((*item, None)),
            SendPlan::Build(build) => {
                let frozen = build.freeze()?;
                self.commit_send(request, undo_send_seconds, &build, frozen, now)
            }
        }
    }

    /// Looks up an idempotent send before reading its possibly deleted draft.
    pub(crate) fn replay_send_scoped(
        &self,
        request: &QueueSendRequest,
        allowed_accounts: Option<&[String]>,
    ) -> Result<Option<OutboxItem>, AppError> {
        validate_uuid(&request.draft_id, "draftId")?;
        validate_uuid(&request.client_mutation_id, "clientMutationId")?;
        let scheduled_at = parse_scheduled_at(request.scheduled_at.as_deref())?;
        let watch_reply_until = parse_scheduled_at(request.watch_reply_until.as_deref())
            .map_err(|_| AppError::validation("watchReplyUntil"))?;
        let Some((item, saved)) = self
            .storage
            .outbox_by_mutation(&request.client_mutation_id)?
        else {
            return Ok(None);
        };
        require_account(allowed_accounts, &item.account_id)?;
        if saved != canonical(request, scheduled_at, watch_reply_until)? {
            return Err(AppError::new(ErrorCode::IdempotencyConflict));
        }
        Ok(Some(item))
    }

    /// Validates the request and gathers what the snapshot is built from.
    #[cfg(test)]
    pub(crate) fn prepare_send(
        &self,
        request: &QueueSendRequest,
        undo_send_seconds: u32,
    ) -> Result<SendPlan, AppError> {
        self.prepare_send_scoped(request, undo_send_seconds, Utc::now(), None)
    }

    pub(crate) fn prepare_send_scoped(
        &self,
        request: &QueueSendRequest,
        undo_send_seconds: u32,
        now: DateTime<Utc>,
        allowed_accounts: Option<&[String]>,
    ) -> Result<SendPlan, AppError> {
        if !UNDO_CHOICES.contains(&undo_send_seconds) {
            return Err(AppError::validation("undoSendSeconds"));
        }
        let scheduled_at = parse_scheduled_at(request.scheduled_at.as_deref())?;
        let watch_reply_until = parse_scheduled_at(request.watch_reply_until.as_deref())
            .map_err(|_| AppError::validation("watchReplyUntil"))?;
        if let Some(item) = self.replay_send_scoped(request, allowed_accounts)? {
            return Ok(SendPlan::Replay(Box::new(item)));
        }
        if let Some(at) = scheduled_at
            && (at <= now || at > now + chrono::Duration::days(MAX_SCHEDULE_DAYS))
        {
            return Err(AppError::validation("scheduledAt"));
        }
        let watch_base = scheduled_at.unwrap_or(now);
        if let Some(at) = watch_reply_until
            && (at <= watch_base || at > watch_base + chrono::Duration::days(MAX_SCHEDULE_DAYS))
        {
            return Err(AppError::validation("watchReplyUntil"));
        }
        let canonical = canonical(request, scheduled_at, watch_reply_until)?;
        let draft = self.storage.get_draft(&request.draft_id)?;
        require_account(allowed_accounts, &draft.account_id)?;
        if draft.revision != request.expected_revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if self.storage.draft_locked(&draft.id)? {
            return Err(AppError::new(ErrorCode::DraftLocked));
        }
        // The draft's sending address must still be one of the account's.
        let sender = self.resolve_sender(&draft.account_id, draft.sender_address.as_deref())?;
        let openpgp = match request.openpgp.filter(OpenPgpSendOptions::any) {
            Some(options) => Some(self.openpgp_send_material(&sender, &draft, options)?),
            None => None,
        };
        // Only what will be sent counts: regular attachments and the inline
        // images the body references. A reference without a row is dropped
        // from the sent body in `freeze`.
        let referenced = referenced_cids(&draft.body_html);
        let files: Vec<AttachmentFile> = self
            .storage
            .attachment_files(&draft.id)?
            .into_iter()
            .filter(|file| match &file.summary.content_id {
                Some(cid) if file.summary.inline => referenced.contains(cid),
                _ => true,
            })
            .collect();
        // Adding an attachment is checked too, but a forward may prefill past
        // the policy so the user can trim it rather than losing the draft
        // (sending.md section 16.8). Queueing is the authoritative check.
        let policy = self.attachment_policy(&draft.account_id)?;
        if u32::try_from(files.len()).unwrap_or(u32::MAX) > policy.max_count {
            return Err(AppError::new(ErrorCode::TooManyAttachments));
        }
        let total = files
            .iter()
            .fold(0_u64, |sum, file| sum.saturating_add(file.summary.size));
        if total > policy.max_total_bytes {
            return Err(AppError::new(ErrorCode::AttachmentTooLarge));
        }
        let message_id = new_message_id(&sender.address)?;
        Ok(SendPlan::Build(Box::new(SendBuild {
            draft,
            sender,
            message_id,
            canonical,
            files,
            blobs: self.storage.blobs.clone(),
            scheduled_at,
            watch_reply_until,
            now,
            openpgp,
        })))
    }

    /// Inserts the queue item and locks the draft in one transaction, which
    /// fails with `conflict` if the draft changed since [`Self::prepare_send`].
    #[cfg(test)]
    pub(crate) fn commit_send(
        &mut self,
        request: &QueueSendRequest,
        undo_send_seconds: u32,
        build: &SendBuild,
        frozen: Frozen,
        now: DateTime<Utc>,
    ) -> Result<(OutboxItem, Option<DraftChanged>), AppError> {
        let (item, locked, _) =
            self.commit_send_scoped(request, undo_send_seconds, build, frozen, now, None)?;
        Ok((item, locked))
    }

    pub(crate) fn commit_send_scoped(
        &mut self,
        request: &QueueSendRequest,
        undo_send_seconds: u32,
        build: &SendBuild,
        frozen: Frozen,
        now: DateTime<Utc>,
        allowed_accounts: Option<&[String]>,
    ) -> Result<(OutboxItem, Option<DraftChanged>, bool), AppError> {
        // Two callers can freeze the same draft while the store is unlocked.
        // The second commit must return the first item, even after it was sent.
        if let Some(item) = self.replay_send_scoped(request, allowed_accounts)? {
            return Ok((item, None, false));
        }
        let Frozen {
            built,
            recipients_preview,
            snapshot,
            preview,
            attachment_count,
        } = frozen;
        let draft = &build.draft;
        let id = new_id();
        let (item, resolved_reminder) = self.storage.insert_outbox(&NewOutbox {
            id: &id,
            draft_id: Some(&draft.id),
            account_id: &draft.account_id,
            client_mutation_id: &request.client_mutation_id,
            canonical: &build.canonical,
            message_id: &built.message_id,
            snapshot: &snapshot,
            frozen: Some(&FrozenDraft {
                revision: draft.revision,
                attachment_ids: build.files.iter().map(|f| f.summary.id.clone()).collect(),
            }),
            envelope: &built.envelope,
            subject: &draft.subject,
            recipients_preview: &recipients_preview,
            preview: &preview,
            attachment_count,
            not_before: build
                .scheduled_at
                .unwrap_or_else(|| now + chrono::Duration::seconds(i64::from(undo_send_seconds))),
            scheduled_at: build.scheduled_at,
            watch_reply_until: build.watch_reply_until,
            now,
        })?;
        let locked = DraftChanged {
            draft_id: draft.id.clone(),
            account_id: item.account_id.clone(),
            change: DraftChange::Locked,
        };
        Ok((item, Some(locked), resolved_reminder))
    }

    pub(crate) fn outbox_read(&self, id: &str) -> Result<OutboxItem, AppError> {
        validate_uuid(id, "outboxId")?;
        self.storage.outbox_read(id)
    }

    pub(crate) fn list_outbox(
        &self,
        account_id: Option<&str>,
        include_all: bool,
    ) -> Result<Vec<OutboxItem>, AppError> {
        if let Some(account_id) = account_id {
            validate_uuid(account_id, "accountId")?;
        }
        self.storage.list_outbox(account_id, include_all)
    }

    pub(crate) fn list_outbox_page(
        &self,
        account_ids: Option<&[String]>,
        states: Option<&[OutboxState]>,
        before: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<Vec<OutboxItem>, AppError> {
        if !(1..=101).contains(&limit) {
            return Err(AppError::validation("limit"));
        }
        self.storage
            .list_outbox_page(account_ids, states, before, limit)
    }

    pub(crate) fn outbox_cancel(&self, id: &str, now: DateTime<Utc>) -> Result<Changed, AppError> {
        validate_uuid(id, "outboxId")?;
        self.storage.cancel_queued(id, now)
    }

    /// Deletes a failed item and the draft behind it.
    pub(crate) fn outbox_delete_failed(&self, id: &str) -> Result<Option<DraftChanged>, AppError> {
        validate_uuid(id, "outboxId")?;
        self.storage.delete_failed(id)
    }

    /// Deletes an unsent (`queued` or `failed`) item and the draft behind it.
    pub(crate) fn outbox_delete(
        &self,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<(Option<DraftChanged>, Option<String>), AppError> {
        validate_uuid(id, "outboxId")?;
        self.storage.delete_unsent(id, now)
    }

    pub(crate) fn outbox_send_now_snapshot(
        &self,
        id: &str,
    ) -> Result<(OutboxItem, Option<(StoredBlob, BlobStore)>), AppError> {
        validate_uuid(id, "outboxId")?;
        self.storage.send_now_snapshot(id)
    }

    pub(crate) fn outbox_commit_send_now(
        &self,
        id: &str,
        new_snapshot: Option<&StoredBlob>,
        now: DateTime<Utc>,
    ) -> Result<OutboxItem, AppError> {
        validate_uuid(id, "outboxId")?;
        self.storage.commit_send_now(id, new_snapshot, now)
    }

    pub(crate) fn refresh_sending_snapshot(
        &self,
        id: &str,
        new_snapshot: &StoredBlob,
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        validate_uuid(id, "outboxId")?;
        self.storage.refresh_sending_snapshot(id, new_snapshot, now)
    }

    /// Removes a local Sent copy; `email_id` is its `local-sent:` id.
    pub(crate) fn remove_local_copy(
        &self,
        email_id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        let outbox_id = email_id
            .strip_prefix(crate::mail::LOCAL_SENT_PREFIX)
            .ok_or_else(|| AppError::validation("emailId"))?;
        validate_uuid(outbox_id, "emailId")?;
        self.storage.remove_local_copy(outbox_id, now)
    }

    pub(crate) fn retry_outbox_now(
        &self,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<OutboxItem, AppError> {
        validate_uuid(id, "outboxId")?;
        self.storage.retry_now(id, now)
    }

    /// Settles an `unknown` item. Replaying a mutation id returns the same
    /// result; the same id for another choice is a conflict.
    pub(crate) fn resolve_unknown(
        &mut self,
        request: &ResolveUnknownRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        validate_uuid(&request.id, "outboxId")?;
        validate_uuid(&request.client_mutation_id, "clientMutationId")?;
        let wanted = match request.resolution {
            UnknownResolution::MarkSent => OutboxResolution::MarkedSent,
            UnknownResolution::Resend => OutboxResolution::Resent,
        };
        let current = self.storage.outbox_read(&request.id)?;
        if let Some(settled) = current.resolution {
            return match self
                .storage
                .resolution_replay(&request.id, &request.client_mutation_id)?
            {
                Some(_) if settled == wanted => Ok(None),
                _ => Err(AppError::new(ErrorCode::Conflict)),
            };
        }
        let changed = match request.resolution {
            UnknownResolution::MarkSent => {
                self.storage
                    .mark_sent(&request.id, &request.client_mutation_id, now)?
            }
            UnknownResolution::Resend => self.storage.resend_unknown(
                &request.id,
                &request.client_mutation_id,
                &new_id(),
                &canonical_resend(&request.id)?,
                now,
            )?,
        };
        Ok(Some(changed))
    }

    /// Decides whether the worker may claim for this account. Only OAuth
    /// accounts with a due message pay for a snapshot load and plan; password
    /// accounts and idle outboxes return `NotRequired` after one cheap query.
    pub(crate) fn oauth_send_admission(
        &self,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<SendAdmission, AppError> {
        if !self.storage.has_due_outbox(id, now)? {
            return Ok(SendAdmission::NotRequired);
        }
        let account = self.storage.load(id)?.account;
        if !account.authentication.is_oauth() {
            return Ok(SendAdmission::NotRequired);
        }
        if self
            .oauth_shutdown
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Ok(SendAdmission::Paused);
        }
        let identities = self.storage.identities_of_account(id)?;
        let overrides = self.storage.alias_smtp_ids(id)?;
        let mut due = self.storage.db.prepare(
            "SELECT id, json_extract(envelope, '$.from'), authorization_blocked_at IS NOT NULL FROM outbox
             WHERE account_id = ?1 AND state = 'queued' AND not_before <= ?2
               AND (next_attempt_at IS NULL OR next_attempt_at <= ?2)
             ORDER BY authorization_blocked_at IS NOT NULL, COALESCE(next_attempt_at, not_before), created_at, id",
        )?;
        let mut rows = due.query(rusqlite::params![id, crate::send::clock::stamp(now)])?;
        while let Some(row) = rows.next()? {
            let from: String = row.get(1)?;
            if !uses_account_server(&identities, &overrides, &from) {
                return Ok(SendAdmission::Independent(row.get(0)?));
            }
            if !row.get::<_, bool>(2)? {
                // Preserve due order while authorization is healthy. If the
                // grant fails, dependent items are marked and wait their turn.
                break;
            }
        }
        // Check the grant the submission will actually use. Exhaustively match
        // `MailBackend` so adding or changing a backend forces revisiting send
        // admission instead of silently falling back to `smtp_plan`.
        use crate::accounts::backend::MailBackend;
        let submit = match account.connection.backend() {
            MailBackend::Graph => self.graph_plan(id).and_then(|plan| {
                plan.map(|plan| (plan.credential, plan.route))
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible).into())
            }),
            MailBackend::ImapSmtp | MailBackend::Pop3 => self
                .smtp_plan(id)
                .map(|plan| (plan.login.credential, plan.route)),
            MailBackend::Ews | MailBackend::Local => {
                Err(AppError::new(ErrorCode::Unsupported).into())
            }
        };
        match submit {
            Ok((credential, route)) => Ok(SendAdmission::Ready {
                revision: account.revision,
                credential,
                route,
            }),
            // Missing, undecodable or no longer trusted grants never recover on
            // their own: the user must reauthorize the mailbox.
            Err(PlanError::CredentialMissing | PlanError::CredentialUntrusted) => {
                Ok(SendAdmission::Blocked("authorizationRequired"))
            }
            Err(PlanError::Account(error))
                if matches!(
                    error.code,
                    ErrorCode::SecretMissing | ErrorCode::Unsupported
                ) =>
            {
                Ok(SendAdmission::Blocked("authorizationRequired"))
            }
            Err(PlanError::Account(error)) if error.code == ErrorCode::NotFound => Err(error),
            // Store or keychain trouble may clear without user action.
            Err(PlanError::Account(_)) => Ok(SendAdmission::Blocked("authorizationUnavailable")),
        }
    }
    pub(crate) fn record_oauth_send_blocked(
        &self,
        account_id: &str,
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<Changed>, AppError> {
        let identities = self.storage.identities_of_account(account_id)?;
        let overrides = self.storage.alias_smtp_ids(account_id)?;
        let queued = self.storage.list_outbox(Some(account_id), false)?;
        let dependent: Vec<_> = queued
            .iter()
            .filter(|item| {
                item.state == OutboxState::Queued
                    && crate::send::clock::parse_stamp(&item.not_before)
                        .is_none_or(|not_before| not_before <= now)
                    && uses_account_server(&identities, &overrides, &item.sender_email_address)
            })
            .map(|item| &item.id)
            .collect();
        let affected = self.storage.db.execute("UPDATE outbox SET last_error=?2, updated_at=?3, authorization_blocked_at=COALESCE(authorization_blocked_at,?3) WHERE id IN (SELECT value FROM json_each(?1)) AND state='queued' AND (last_error IS NULL OR json_extract(last_error,'$.reason') != ?4)", rusqlite::params![crate::storage::encode(&dependent)?, crate::storage::encode(&OutboxError::reason(reason))?, now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true), reason])?;
        if affected == 0 {
            return Ok(Vec::new());
        }
        Ok(self
            .storage
            .list_outbox(Some(account_id), false)?
            .into_iter()
            .filter(|item| {
                item.state == OutboxState::Queued
                    && crate::send::clock::parse_stamp(&item.not_before)
                        .is_none_or(|not_before| not_before <= now)
                    && uses_account_server(&identities, &overrides, &item.sender_email_address)
            })
            .map(|item| Changed::plain(item, None))
            .collect())
    }

    pub(crate) fn clear_oauth_send_blocked(
        &self,
        account_id: &str,
        now: DateTime<Utc>,
        only_item: Option<&str>,
    ) -> Result<Vec<Changed>, AppError> {
        let mut statement = self.storage.db.prepare("SELECT id,authorization_blocked_at,retry_started_at FROM outbox WHERE account_id=?1 AND state='queued' AND authorization_blocked_at IS NOT NULL AND (?2 IS NULL OR id=?2)")?;
        let rows = statement
            .query_map(rusqlite::params![account_id, only_item], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        let resumed_ids = rows
            .iter()
            .map(|(id, _, _)| id.clone())
            .collect::<std::collections::HashSet<_>>();
        for (id, blocked, started) in rows {
            let blocked = crate::send::clock::parse_stamp(&blocked).unwrap_or(now);
            let paused = (now - blocked).max(chrono::Duration::zero());
            let started = started
                .and_then(|value| crate::send::clock::parse_stamp(&value))
                .map(|value| (value + paused).to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
            self.storage.db.execute("UPDATE outbox SET authorization_blocked_at=NULL,retry_started_at=?2,last_error=NULL WHERE id=?1 AND state='queued'", rusqlite::params![id,started])?;
        }
        Ok(self
            .storage
            .list_outbox(Some(account_id), false)?
            .into_iter()
            .filter(|item| resumed_ids.contains(&item.id))
            .map(|item| Changed::plain(item, None))
            .collect())
    }

    /// The item a settled resolution led to, for replays.
    pub(crate) fn resolved_item(
        &self,
        request: &ResolveUnknownRequest,
    ) -> Result<OutboxItem, AppError> {
        self.storage
            .resolution_replay(&request.id, &request.client_mutation_id)?
            .ok_or_else(|| AppError::new(ErrorCode::Conflict))
    }

    pub(crate) fn recover_outbox(&mut self, now: DateTime<Utc>) -> Result<Vec<Changed>, AppError> {
        self.storage.recover_outbox(now)
    }

    /// One look at an account's queue: fail items whose sender changed, then
    /// take the next due one admitted by the worker.
    pub(crate) fn outbox_step(
        &mut self,
        account_id: &str,
        now: DateTime<Utc>,
        independent_item: Option<&str>,
    ) -> Result<Step, AppError> {
        let identities = match self.storage.identities_of_account(account_id) {
            Ok(identities) => identities,
            Err(error) if error.code == ErrorCode::NotFound => {
                return Ok(Step {
                    changed: Vec::new(),
                    next: Next::Gone,
                });
            }
            Err(error) => return Err(error),
        };
        let mut changed = self
            .storage
            .fail_changed_sender(account_id, &identities, now)?;
        if let Some(id) = independent_item
            && uses_account_server(
                &identities,
                &self.storage.alias_smtp_ids(account_id)?,
                &self.storage.outbox_read(id)?.sender_email_address,
            )
        {
            // An alias's settings changed during admission. Re-run the check
            // before consuming an attempt on the account server.
            return Ok(Step {
                changed,
                next: Next::Wait(Some(now)),
            });
        }
        let (claim, claimed) = self.storage.claim_next(account_id, now, independent_item)?;
        changed.extend(claimed);
        let next = match claim {
            Claim::Wait(at) => Next::Wait(at),
            Claim::Job(job) => Next::Job { job },
        };
        Ok(Step { changed, next })
    }

    /// Keeps the `SIZE` the server advertised on the last session. `None` (no
    /// usable `EHLO`) changes nothing; `Some(0)` is the protocol's "no stated
    /// limit" and stores nothing, so an older hint is cleared rather than kept.
    pub(crate) fn record_smtp_size(&self, account_id: &str, size: Option<u64>) {
        if let Some(size) = size {
            // Best effort: a failed hint write must not disturb settling the send.
            let _ = self.storage.set_smtp_size_limit(account_id, Some(size));
        }
    }

    pub(crate) fn outbox_data_started(&self, id: &str, now: DateTime<Utc>) -> Result<(), AppError> {
        self.storage.mark_data_started(id, now)
    }

    pub(crate) fn outbox_requeue(
        &self,
        id: &str,
        at: DateTime<Utc>,
        error: &OutboxError,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        self.storage.requeue(id, at, error, now)
    }

    pub(crate) fn outbox_fail(
        &self,
        id: &str,
        error: &OutboxError,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        self.storage.fail(id, error, now)
    }

    pub(crate) fn outbox_unknown(
        &self,
        id: &str,
        error: &OutboxError,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        self.storage.mark_unknown(id, error, now)
    }

    pub(crate) fn outbox_accept(
        &self,
        id: &str,
        reply: &ServerReplyInfo,
        now: DateTime<Utc>,
    ) -> Result<Option<Changed>, AppError> {
        self.storage.accept(id, reply, now)
    }
}

fn canonical_resend(id: &str) -> Result<String, AppError> {
    serde_json::to_string(&serde_json::json!({"op": "resend", "outboxId": id}))
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

#[cfg(test)]
impl AccountService {
    pub(crate) fn outbox_mutation_id(&self, id: &str) -> Result<String, AppError> {
        Ok(self.storage.db.query_row(
            "SELECT client_mutation_id FROM outbox WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Puts queued items into `sending` as a crashed worker would have left
    /// them; the flag says whether the body start mark was written.
    pub(crate) fn force_sending_for_tests(
        &mut self,
        items: &[(&str, bool)],
        now: DateTime<Utc>,
    ) -> Result<(), AppError> {
        let stamp = crate::send::clock::stamp(now);
        for (id, started) in items {
            self.storage.db.execute(
                "UPDATE outbox SET state = 'sending', attempts = 1,
                    data_started_at = CASE WHEN ?2 THEN ?3 END WHERE id = ?1",
                rusqlite::params![id, started, stamp],
            )?;
        }
        Ok(())
    }

    /// The stored list preview and attachment count of a queued item.
    #[cfg(test)]
    pub(crate) fn outbox_preview_for_test(&self, id: &str) -> (String, i64) {
        self.storage
            .db
            .query_row(
                "SELECT preview, attachment_count FROM outbox WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    #[cfg(test)]
    pub(crate) fn outbox_mime(&self, id: &str) -> Result<Vec<u8>, AppError> {
        let (hash, size): (String, i64) = self.storage.db.query_row(
            "SELECT snapshot_hash, snapshot_size FROM outbox WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        self.storage.blobs.read(&StoredBlob {
            sha256: hash,
            size: u64::try_from(size).unwrap_or(0),
        })
    }
}

#[cfg(test)]
mod tests {
    mod sent_folders;
    use std::sync::Arc;

    use chrono::TimeZone;
    use serde_json::json;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::*;
    use crate::accounts::sync_plan::tests::config;
    use crate::drafts::types::Draft;
    use crate::secrets::test_support::MemorySecrets;

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 23, 12, 0, 0).unwrap()
    }

    fn secs(seconds: i64) -> chrono::Duration {
        chrono::Duration::seconds(seconds)
    }

    fn id() -> String {
        Uuid::new_v4().to_string()
    }

    fn service(directory: &TempDir) -> AccountService {
        AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap()
    }

    fn account(service: &mut AccountService, email: &str) -> String {
        let mut value = config(json!({"kind":"direct"}));
        value["emailAddress"] = json!(email);
        service
            .create(serde_json::from_value(json!({"requestId": id(), "config": value})).unwrap())
            .unwrap()
            .id
    }

    fn draft(service: &mut AccountService, account_id: &str) -> Draft {
        service
            .draft_create(
                serde_json::from_value(json!({
                    "accountId": account_id,
                    "to": [{"name": null, "address": "li@example.org"}],
                    "cc": [], "bcc": [], "subject": "hi", "bodyHtml": "hello",
                    "clientMutationId": id(),
                }))
                .unwrap(),
                "",
                crate::drafts::types::DraftOrigin::User,
            )
            .unwrap()
    }

    fn request(draft: &Draft) -> QueueSendRequest {
        QueueSendRequest {
            draft_id: draft.id.clone(),
            expected_revision: draft.revision,
            client_mutation_id: id(),
            scheduled_at: None,
            watch_reply_until: None,
            openpgp: None,
        }
    }

    fn is_job(step: &Step) -> bool {
        matches!(step.next, Next::Job { .. })
    }

    #[test]
    fn primary_settings_are_frozen_with_the_envelope_and_mime() {
        let directory = TempDir::new().unwrap();
        let mut service = service(&directory);
        let account_id = account(&mut service, "primary@example.net");
        service
            .identity_save_primary(
                serde_json::from_value(json!({
                    "accountId": account_id, "replyTo": "replies@example.net",
                    "bcc": ["LI@EXAMPLE.ORG", "archive@example.net"],
                }))
                .unwrap(),
            )
            .unwrap();
        let draft = draft(&mut service, &account_id);
        assert_eq!(draft.sender_address, None);
        let (item, _) = service.queue_send(&request(&draft), 0, t0()).unwrap();
        service
            .identity_save_primary(
                serde_json::from_value(json!({
                    "accountId": account_id, "replyTo": null, "bcc": [],
                }))
                .unwrap(),
            )
            .unwrap();
        assert_eq!(service.get_draft(&draft.id).unwrap(), draft);
        let Next::Job { job, .. } = service.outbox_step(&account_id, t0(), None).unwrap().next
        else {
            panic!("the primary sender must be claimable")
        };
        assert_eq!(job.envelope.from, "primary@example.net");
        assert_eq!(
            job.envelope.recipients,
            ["li@example.org", "archive@example.net"]
        );
        assert_eq!(item.recipients, ["li@example.org"]);
        let raw = service.outbox_mime(&item.id).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("archive@example.net"));
        let parsed = mail_parser::MessageParser::default().parse(&raw).unwrap();
        assert!(parsed.bcc().is_none());
        assert_eq!(
            parsed.reply_to().unwrap().first().unwrap().address(),
            Some("replies@example.net")
        );
    }

    #[test]
    fn alias_envelopes_freeze_auto_bcc_and_only_wildcard_sends_enter_own_address_history() {
        for (alias, sender, wildcard) in [
            ("*@example.org", "Desk@example.org", true),
            ("Desk@example.org", "Desk@example.org", false),
        ] {
            let directory = TempDir::new().unwrap();
            let mut service = service(&directory);
            let account_id = account(&mut service, "primary@example.net");
            service
                .identity_save_primary(
                    serde_json::from_value(json!({
                        "accountId": account_id, "replyTo": "primary-replies@example.net",
                        "bcc": ["primary-archive@example.net"],
                    }))
                    .unwrap(),
                )
                .unwrap();
            let list = service.identity_save(serde_json::from_value(json!({
                "accountId": account_id, "address": alias,
                "bcc": ["TO@EXAMPLE.NET", "copy@example.net", "Bcc@example.net", "archive@example.net"],
            })).unwrap()).unwrap();
            let alias_id = list
                .iter()
                .find(|identity| !identity.is_primary)
                .unwrap()
                .id
                .as_deref()
                .unwrap();
            let create = |service: &mut AccountService| {
                service.draft_create(serde_json::from_value(json!({
                "accountId": account_id, "senderAddress": sender,
                "to": [{"address": "to@example.net"}], "cc": [{"address": "copy@example.net"}],
                "bcc": [{"address": "bcc@example.net"}], "subject": "hi", "bodyHtml": "hello",
                "clientMutationId": id(),
            })).unwrap(), "", crate::drafts::types::DraftOrigin::User).unwrap()
            };
            let draft = create(&mut service);
            let (item, _) = service.queue_send(&request(&draft), 0, t0()).unwrap();
            assert_eq!(item.recipient_count, 3);
            assert_eq!(service.get_draft(&draft.id).unwrap(), draft);
            service
                .identity_save(
                    serde_json::from_value(json!({
                        "accountId": account_id, "id": alias_id, "address": alias, "bcc": [],
                    }))
                    .unwrap(),
                )
                .unwrap();
            let Next::Job { job, .. } = service.outbox_step(&account_id, t0(), None).unwrap().next
            else {
                panic!("the configured sender must be claimable")
            };
            assert_eq!(job.envelope.from, sender);
            assert_eq!(job.envelope.from_wildcard, wildcard);
            assert_eq!(
                job.envelope.recipients,
                [
                    "to@example.net",
                    "copy@example.net",
                    "bcc@example.net",
                    "archive@example.net"
                ]
            );
            let raw = service.outbox_mime(&item.id).unwrap();
            assert!(!String::from_utf8_lossy(&raw).contains("archive@example.net"));
            let parsed = mail_parser::MessageParser::default().parse(&raw).unwrap();
            assert!(parsed.bcc().is_none());
            assert!(parsed.reply_to().is_none());
            let owned = |service: &AccountService| {
                service
                    .storage
                    .own_addresses(Some(std::slice::from_ref(&account_id)))
                    .unwrap()
            };
            assert_eq!(owned(&service).contains(&sender.to_lowercase()), !wildcard);
            service
                .outbox_accept(
                    &item.id,
                    &ServerReplyInfo {
                        code: Some(250),
                        text: "ok".into(),
                    },
                    t0(),
                )
                .unwrap()
                .unwrap();

            service
                .storage
                .db
                .execute(
                    "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, name,
                 role, selectable, attributes, unread_count, total_count, synced_at)
                 SELECT 'sent', id, mailbox_source_id, 'Sent', 'Sent', 'sent', 1, '[]', 0, 0, ''
                 FROM accounts WHERE id = ?1",
                    [&account_id],
                )
                .unwrap();
            assert!(service.mail_contacts("archive", None).unwrap().is_empty());
            let detail = service
                .get_email(&format!("local-sent:{}", item.id))
                .unwrap();
            assert_eq!(detail.summary.from.address, sender);
            assert_eq!(detail.summary.to.total, 3);
            assert_eq!(service.mail_contacts("bcc", None).unwrap().len(), 1);
            let recipients = [
                "archive@example.net".to_owned(),
                "bcc@example.net".to_owned(),
            ];
            assert_eq!(
                service
                    .storage
                    .known_correspondents(&account_id, &recipients)
                    .unwrap(),
                ["bcc@example.net"]
            );
            assert_eq!(
                service
                    .storage
                    .overview_sent_to(&Default::default(), &recipients)
                    .unwrap(),
                ["bcc@example.net"]
            );
            let overview = service
                .storage
                .overview_sent_recipients(&Default::default(), "2026-01", "2027-01")
                .unwrap();
            assert_eq!(overview.len(), 3);
            assert!(overview.iter().all(|r| r.address != "archive@example.net"));

            let pending = create(&mut service);
            let (pending_item, _) = service.queue_send(&request(&pending), 30, t0()).unwrap();
            assert_eq!(pending_item.recipient_count, 3);
            service.identity_delete(alias_id).unwrap();
            assert_eq!(owned(&service).contains(&sender.to_lowercase()), wildcard);
            let step = service
                .outbox_step(&account_id, t0() + secs(30), None)
                .unwrap();
            assert!(matches!(step.next, Next::Wait(None)));
            assert_eq!(step.changed.len(), 1);
            let failed = &step.changed[0].item;
            assert_eq!(failed.id, pending_item.id);
            assert_eq!(failed.state, OutboxState::Failed);
            assert_eq!(failed.error.as_ref().unwrap().reason, "accountChanged");
            assert!(!service.draft_locked(&pending.id).unwrap());
        }
    }

    #[test]
    fn cancel_and_start_cannot_both_win() {
        let directory = TempDir::new().unwrap();
        let mut service = service(&directory);
        let account_id = account(&mut service, "lin@example.com");

        // The worker claims first: cancel loses.
        let first = draft(&mut service, &account_id);
        let (item, _) = service.queue_send(&request(&first), 0, t0()).unwrap();
        assert!(is_job(
            &service.outbox_step(&account_id, t0(), None).unwrap()
        ));
        assert_eq!(
            service.outbox_cancel(&item.id, t0()).unwrap_err().code,
            ErrorCode::AlreadySending
        );
        assert_eq!(
            service.outbox_read(&item.id).unwrap().state,
            OutboxState::Sending
        );
        assert_eq!(
            service.retry_outbox_now(&item.id, t0()).unwrap_err().code,
            ErrorCode::AlreadySending
        );
    }

    #[test]
    fn a_canceled_item_is_never_claimed() {
        let directory = TempDir::new().unwrap();
        let mut service = service(&directory);
        let account_id = account(&mut service, "lin@example.com");
        let draft = draft(&mut service, &account_id);
        let (item, _) = service.queue_send(&request(&draft), 0, t0()).unwrap();
        let changed = service.outbox_cancel(&item.id, t0()).unwrap();
        assert_eq!(changed.item.state, OutboxState::Canceled);
        assert!(matches!(
            service.outbox_step(&account_id, t0(), None).unwrap().next,
            Next::Wait(None)
        ));
        // Canceling again, or retrying a canceled item, is a conflict.
        assert_eq!(
            service.outbox_cancel(&item.id, t0()).unwrap_err().code,
            ErrorCode::Conflict
        );
    }

    #[test]
    fn a_locked_draft_cannot_be_edited_or_deleted_until_released() {
        let directory = TempDir::new().unwrap();
        let mut service = service(&directory);
        let account_id = account(&mut service, "lin@example.com");
        let draft = draft(&mut service, &account_id);
        let (item, _) = service.queue_send(&request(&draft), 30, t0()).unwrap();
        let edit = || {
            serde_json::from_value::<crate::drafts::types::UpdateDraftRequest>(json!({
                "id": draft.id, "expectedRevision": draft.revision, "accountId": null,
                "to": [{"name": null, "address": "li@example.org"}], "cc": [], "bcc": [],
                "subject": "changed", "bodyHtml": "x",
            }))
            .unwrap()
        };
        assert_eq!(
            service.draft_update(edit()).unwrap_err().code,
            ErrorCode::DraftLocked
        );
        assert_eq!(
            service.draft_delete(&draft.id).unwrap_err().code,
            ErrorCode::DraftLocked
        );
        // A second queue item for the same draft is refused as well.
        assert_eq!(
            service
                .queue_send(&request(&draft), 0, t0())
                .unwrap_err()
                .code,
            ErrorCode::DraftLocked
        );
        let changed = service.outbox_cancel(&item.id, t0()).unwrap();
        assert_eq!(changed.draft.unwrap().change, DraftChange::Unlocked);
        assert_eq!(service.draft_update(edit()).unwrap().revision, 2);
    }

    #[test]
    fn recovery_requeues_without_a_body_mark_and_marks_unknown_with_one() {
        let directory = TempDir::new().unwrap();
        let mut service = service(&directory);
        let account_id = account(&mut service, "lin@example.com");
        let (a, b) = (
            draft(&mut service, &account_id),
            draft(&mut service, &account_id),
        );
        let (not_started, _) = service.queue_send(&request(&a), 0, t0()).unwrap();
        let (started, _) = service.queue_send(&request(&b), 0, t0() + secs(1)).unwrap();
        for _ in 0..2 {
            assert!(is_job(
                &service
                    .outbox_step(&account_id, t0() + secs(2), None)
                    .unwrap()
            ));
        }
        service
            .outbox_data_started(&started.id, t0() + secs(3))
            .unwrap();

        let changed = service.recover_outbox(t0() + secs(10)).unwrap();
        assert_eq!(changed.len(), 2);
        let queued = service.outbox_read(&not_started.id).unwrap();
        assert_eq!(queued.state, OutboxState::Queued);
        assert_eq!(queued.attempts, 0, "the interrupted try is not counted");
        assert_eq!(queued.data_started_at, None);
        let unknown = service.outbox_read(&started.id).unwrap();
        assert_eq!(unknown.state, OutboxState::Unknown);
        assert_eq!(unknown.attempts, 1);
        assert!(unknown.data_started_at.is_some());
        assert_eq!(unknown.error.unwrap().reason, "interrupted");
        // Idempotent.
        assert!(service.recover_outbox(t0() + secs(20)).unwrap().is_empty());
        // The unknown item still locks its draft.
        assert!(service.storage.draft_locked(&b.id).unwrap());
    }

    #[test]
    fn deleting_the_account_removes_its_queue_and_drafts() {
        let directory = TempDir::new().unwrap();
        let mut service = service(&directory);
        let account_id = account(&mut service, "lin@example.com");
        let draft = draft(&mut service, &account_id);
        service.queue_send(&request(&draft), 0, t0()).unwrap();
        // Account removal is not an operation yet; the connection rows have no
        // cascade of their own, so clear them as a future delete would.
        let db = &service.storage.db;
        for table in [
            "create_requests",
            "credential_journal",
            "mail_connections",
            "network_routes",
            "auth_profiles",
        ] {
            db.execute(
                &format!("DELETE FROM {table} WHERE account_id = ?1"),
                [&account_id],
            )
            .unwrap();
        }
        db.execute("DELETE FROM accounts WHERE id = ?1", [&account_id])
            .unwrap();
        let count: i64 = service
            .storage
            .db
            .query_row("SELECT count(*) FROM outbox", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
        assert!(matches!(
            service.outbox_step(&account_id, t0(), None).unwrap().next,
            Next::Gone
        ));
    }

    #[test]
    fn the_outbox_row_survives_its_draft() {
        let directory = TempDir::new().unwrap();
        let mut service = service(&directory);
        let account_id = account(&mut service, "lin@example.com");
        let draft = draft(&mut service, &account_id);
        let (item, _) = service.queue_send(&request(&draft), 0, t0()).unwrap();
        assert!(is_job(
            &service.outbox_step(&account_id, t0(), None).unwrap()
        ));
        let reply = ServerReplyInfo {
            code: Some(250),
            text: "ok".into(),
        };
        let changed = service
            .outbox_accept(&item.id, &reply, t0() + secs(1))
            .unwrap()
            .unwrap();
        assert_eq!(changed.draft.unwrap().change, DraftChange::Deleted);
        let kept = service.outbox_read(&item.id).unwrap();
        assert_eq!(kept.state, OutboxState::Accepted);
        assert_eq!(kept.draft_id, None, "the draft pointer is cleared with it");
        assert!(kept.accepted_at.is_some());
        assert_eq!(kept.server_reply, Some(reply));
        assert!(!service.outbox_mime(&item.id).unwrap().is_empty());
        assert_eq!(
            service.get_draft(&draft.id).unwrap_err().code,
            ErrorCode::NotFound
        );
    }

    #[test]
    fn queue_send_checks_revision_recipients_idempotency_and_undo_choices() {
        let directory = TempDir::new().unwrap();
        let mut service = service(&directory);
        let account_id = account(&mut service, "lin@example.com");
        let draft = draft(&mut service, &account_id);

        let stale = QueueSendRequest {
            expected_revision: 9,
            ..request(&draft)
        };
        assert_eq!(
            service.queue_send(&stale, 0, t0()).unwrap_err().code,
            ErrorCode::Conflict
        );
        assert_eq!(
            service
                .queue_send(&request(&draft), 7, t0())
                .unwrap_err()
                .field
                .as_deref(),
            Some("undoSendSeconds")
        );

        let ask = request(&draft);
        let (first, locked) = service.queue_send(&ask, 10, t0()).unwrap();
        assert!(locked.is_some());
        assert_eq!(first.state, OutboxState::Queued);
        assert_eq!(first.not_before, "2026-10-23T12:00:10.000Z");
        assert_eq!(first.recipients, ["li@example.org"]);
        let (again, locked) = service.queue_send(&ask, 10, t0() + secs(5)).unwrap();
        assert_eq!(again.id, first.id);
        assert!(locked.is_none(), "a replay changes nothing");
        // The same mutation id for another draft or revision is a conflict.
        let other = {
            let mut other = self::draft(&mut service, &account_id);
            other.revision = 1;
            other
        };
        let reused = QueueSendRequest {
            client_mutation_id: ask.client_mutation_id.clone(),
            ..request(&other)
        };
        assert_eq!(
            service.queue_send(&reused, 0, t0()).unwrap_err().code,
            ErrorCode::IdempotencyConflict
        );
        let rows: i64 = service
            .storage
            .db
            .query_row("SELECT count(*) FROM outbox", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn a_draft_without_recipients_is_not_queued() {
        let directory = TempDir::new().unwrap();
        let mut service = service(&directory);
        let account_id = account(&mut service, "lin@example.com");
        let empty = service
            .draft_create(
                serde_json::from_value(json!({
                    "accountId": account_id, "to": [], "cc": [], "bcc": [],
                    "subject": "", "bodyHtml": "", "clientMutationId": id(),
                }))
                .unwrap(),
                "",
                crate::drafts::types::DraftOrigin::User,
            )
            .unwrap();
        let error = service.queue_send(&request(&empty), 0, t0()).unwrap_err();
        assert_eq!(error.code, ErrorCode::Validation);
        assert_eq!(error.field.as_deref(), Some("draft.recipients"));
        assert!(!service.storage.draft_locked(&empty.id).unwrap());
    }
}
