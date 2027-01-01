//! Draft operations on the account store: validation, idempotency, revisions.
use std::collections::HashMap;

use chrono::{FixedOffset, Local, Offset};
use uuid::Uuid;

use super::{AccountService, new_id, now, validate_email_id, validate_uuid};
use crate::{
    AppError, AttachmentOrigin, ErrorCode,
    drafts::{
        attachments::ForwardedFile,
        compose::{self, Composed, SourceHeaders},
        types::*,
        validate::{self, DraftContent},
        variables::fill,
    },
    mail::{BodyState, EmailDetail},
    storage::{
        attachments::NewAttachment,
        bodies::{BlobStore, StoredBlob},
        drafts::NewDraft,
    },
};

/// Optional recipient/subject overrides applied atomically inside
/// `create_draft_from_source` (used by the tool layer's `draft_reply`).
#[derive(Clone, Debug, Default)]
pub(crate) struct ReplyDraftOverrides {
    pub to: Option<Vec<crate::mail::MailAddress>>,
    pub cc: Option<Vec<crate::mail::MailAddress>>,
    pub bcc: Option<Vec<crate::mail::MailAddress>>,
    pub subject: Option<String>,
}

impl ReplyDraftOverrides {
    pub(crate) fn is_empty(&self) -> bool {
        self.to.is_none() && self.cc.is_none() && self.bcc.is_none() && self.subject.is_none()
    }
}

/// Everything `create_draft_from_source` builds the draft from, read while the
/// store lock was released.
pub(crate) struct SourceMessage<'a> {
    pub detail: &'a EmailDetail,
    pub headers: &'a SourceHeaders,
    /// What a forward carries over from the message, already in the blob store;
    /// empty for replies and for messages without files.
    pub forwarded: &'a [ForwardedFile],
    /// Live `compose.signatureDivider` preference.
    pub signature_divider: bool,
    /// Sendable account resolved before reading raw MIME so inline `Content-ID`s
    /// and the stored draft belong to the same account.
    pub send_account_id: &'a str,
}

/// What `create_draft_from` needs from the store before it touches any file.
pub(crate) enum DraftSource {
    /// The mutation id already created a draft for this very request.
    Existing(Box<Draft>),
    Fresh {
        detail: Box<EmailDetail>,
        send_account_id: String,
        account_address: String,
        message_id: Option<String>,
        raw: Option<(BlobStore, StoredBlob)>,
        envelope_recipients: Vec<crate::mail::MailAddress>,
    },
}

fn canonical(value: serde_json::Value) -> Result<String, AppError> {
    serde_json::to_string(&value).map_err(|_| AppError::new(ErrorCode::Internal))
}

fn content_json(content: &DraftContent) -> serde_json::Value {
    serde_json::json!({
        "to": content.to, "cc": content.cc, "bcc": content.bcc,
        "subject": content.subject, "bodyHtml": content.body_html,
    })
}

/// A requested sending address as it takes part in idempotency: addresses
/// are matched without case or surrounding space, so the canonical form is too.
fn canonical_address(address: &str) -> String {
    address.trim().to_ascii_lowercase()
}

/// Whether the caller supplied body text or images of its own.
fn has_written_body(content: &DraftContent) -> bool {
    !content.body_text.trim().is_empty()
        || !crate::drafts::body::referenced_cids(&content.body_html).is_empty()
}

impl AccountService {
    pub(crate) fn check_account(&self, account_id: &str) -> Result<(), AppError> {
        validate_uuid(account_id, "accountId")?;
        if self.storage.account_exists(account_id)? {
            Ok(())
        } else {
            Err(AppError::new(ErrorCode::NotFound))
        }
    }

    fn sendable_account_ids(&self, among: Option<&[String]>) -> Result<Vec<String>, AppError> {
        let mut sendable = Vec::new();
        for id in self.storage.account_ids()? {
            if among.is_some_and(|allowed| !allowed.iter().any(|item| item == &id)) {
                continue;
            }
            if self.storage.account_capabilities(&id)?.supports_send {
                sendable.push(id);
            }
        }
        Ok(sendable)
    }

    /// An explicit account, else `default_account_id` if it names a sendable
    /// account, else the sendable account the user last sent from, else the
    /// first sendable account in `list` order (sending.md section 4).
    fn resolve_account(
        &self,
        requested: Option<&str>,
        default_account_id: &str,
    ) -> Result<String, AppError> {
        self.resolve_account_in(requested, default_account_id, None)
    }

    fn resolve_account_in(
        &self,
        requested: Option<&str>,
        default_account_id: &str,
        among: Option<&[String]>,
    ) -> Result<String, AppError> {
        if let Some(id) = requested {
            self.check_account(id)?;
            return Ok(id.to_owned());
        }
        let sendable = self.sendable_account_ids(among)?;
        let default_account_id = default_account_id.trim();
        if Uuid::parse_str(default_account_id).is_ok()
            && sendable.iter().any(|id| id == default_account_id)
        {
            return Ok(default_account_id.to_owned());
        }
        for recent in self.storage.recent_sender_accounts()? {
            if sendable.iter().any(|id| id == &recent) {
                return Ok(recent);
            }
        }
        sendable
            .into_iter()
            .next()
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    /// Replays `client_mutation_id` if it was used before: the same request
    /// returns the draft as it was created (and edited since); any other
    /// content is an idempotency conflict.
    fn replay(&self, client_mutation_id: &str, canonical: &str) -> Result<Option<Draft>, AppError> {
        match self.storage.draft_by_mutation(client_mutation_id)? {
            None => Ok(None),
            Some((draft, saved)) if saved == canonical => Ok(Some(draft)),
            Some(_) => Err(AppError::new(ErrorCode::IdempotencyConflict)),
        }
    }

    /// Accounts that have sent (not undone), the most recent first.
    pub(crate) fn recent_sender_accounts(&self) -> Result<Vec<String>, AppError> {
        self.storage.recent_sender_accounts()
    }

    /// `default_account_id` is the `compose.defaultAccountId` setting; the
    /// settings store is not part of this service, so the host passes it in.
    pub fn draft_create(
        &mut self,
        request: CreateDraftRequest,
        default_account_id: &str,
        origin: DraftOrigin,
    ) -> Result<Draft, AppError> {
        self.draft_create_with_divider(
            request,
            default_account_id,
            origin,
            crate::settings::ComposeSettings::default().signature_divider,
        )
    }

    /// Like [`Self::draft_create`], using the caller's live
    /// `compose.signatureDivider` preference.
    pub fn draft_create_with_divider(
        &mut self,
        request: CreateDraftRequest,
        default_account_id: &str,
        origin: DraftOrigin,
        signature_divider: bool,
    ) -> Result<Draft, AppError> {
        validate_uuid(&request.client_mutation_id, "clientMutationId")?;
        let source_signature_ids = self.storage.source_signature_ids()?;
        let base_content = validate::normalize(
            DraftContent {
                to: request.to,
                cc: request.cc,
                bcc: request.bcc,
                subject: request.subject,
                body_html: request.body_html,
                body_text: String::new(),
            },
            &source_signature_ids,
        )?;
        let mut canonical_value = serde_json::json!({
            "op": "create", "accountId": request.account_id, "content": content_json(&base_content),
            "signature": request.signature, "template": request.template,
        });
        if let Some(sender) = &request.sender_address {
            canonical_value["senderAddress"] = serde_json::json!(canonical_address(sender));
        }
        let canonical = canonical(canonical_value)?;
        if let Some(draft) = self.replay(&request.client_mutation_id, &canonical)? {
            return Ok(draft);
        }
        let account_id = match (&request.account_id, &request.sender_address) {
            // The account that owns the address sends it.
            (None, Some(address)) => self.account_of_address(address, None)?,
            _ => self.resolve_account(request.account_id.as_deref(), default_account_id)?,
        };
        let sender = self.draft_sender(&account_id, request.sender_address.as_deref())?;
        let has_body = has_written_body(&base_content);
        // A subject from the caller (a mailto link, an agent) is content too.
        let app_made = !has_body && base_content.subject.trim().is_empty();
        let loaded_template = self.load_template_for_draft(
            &account_id,
            sender.as_deref(),
            DraftKind::New,
            request.template.as_ref(),
            has_body,
        )?;
        let mut content = base_content;
        let (to, cc, bcc, template_recipients) = super::templates::merge_template_recipients(
            DraftKind::New,
            content.to,
            content.cc,
            content.bcc,
            &DraftTemplateRecipients::default(),
            loaded_template.as_ref().map(|item| &item.template),
            &[],
        );
        content.to = to;
        content.cc = cc;
        content.bcc = bcc;
        let values = self.variable_values(&account_id, sender.as_deref(), &content.to, None)?;
        let template = loaded_template
            .map(|item| self.materialize_loaded_template(&account_id, item, &values))
            .transpose()?;
        if let Some(template) = &template {
            content.body_html = if has_body {
                format!("{}{}", template.body_html, content.body_html)
            } else {
                template.body_html.clone()
            };
            if content.subject.trim().is_empty() {
                content.subject = template.subject.clone();
            }
        }
        let sig_images = match self.prepare_signature_for_draft(
            &account_id,
            sender.as_deref(),
            DraftKind::New,
            request.signature.as_ref(),
            signature_divider,
        )? {
            Some((block, images)) if !block.is_empty() => {
                content.body_html = crate::drafts::body::apply_signature_to_html(
                    &content.body_html,
                    Some(&block),
                    DraftKind::New,
                );
                images
            }
            _ => Vec::new(),
        };
        let content = validate::normalize(content, &source_signature_ids)?;
        // Content the app made on its own: until it changes, nothing is written.
        let template_files = template.as_ref().map_or(0, |t| t.files.len());
        let fingerprint = app_made.then(|| {
            crate::drafts::body::untouched_fingerprint(
                &content.subject,
                &content.body_html,
                template_files,
                template_recipients.len(),
            )
        });
        let id = new_id();
        let now = now();
        let mut attachments: Vec<NewAttachment<'_>> = template
            .as_ref()
            .map(|template| template.attachments())
            .unwrap_or_default();
        attachments.extend(sig_images.iter().map(|img| NewAttachment {
            id: &img.id,
            content_id: Some(&img.content_id),
            file_name: &img.file_name,
            media_type: &img.media_type,
            blob: &img.blob,
            origin: AttachmentOrigin::User,
            from_template: false,
        }));
        self.storage.insert_draft_with(
            &NewDraft {
                id: &id,
                account_id: &account_id,
                sender_address: sender.as_deref(),
                kind: DraftKind::New,
                origin,
                source_email_id: None,
                source_subject: None,
                content: &content,
                in_reply_to: None,
                references: None,
                now: &now,
                client_mutation_id: &request.client_mutation_id,
                canonical: &canonical,
                template_id: template.as_ref().map(|template| template.id.as_str()),
                untouched_fingerprint: fingerprint.as_deref(),
                template_recipients: &template_recipients,
            },
            &attachments,
        )
    }

    fn validate_quoted_text(request: &CreateDraftFromRequest) -> Result<(), AppError> {
        let Some(raw) = request.quoted_text.as_deref() else {
            return Ok(());
        };
        if !matches!(request.kind, DraftKind::Reply | DraftKind::ReplyAll)
            || raw.trim().is_empty()
            || raw.len() > 1_000_000
        {
            return Err(AppError::validation("quotedText"));
        }
        Ok(())
    }

    fn from_canonical(
        request: &CreateDraftFromRequest,
        intro_html: Option<&str>,
        overrides: &ReplyDraftOverrides,
    ) -> Result<String, AppError> {
        let mut value = serde_json::json!({
            "op": "createFrom", "emailId": request.email_id, "kind": request.kind.as_str(),
            "signature": request.signature, "template": request.template,
        });
        if let Some(sender) = &request.sender_address {
            value["senderAddress"] = serde_json::json!(canonical_address(sender));
        }
        if let Some(quoted) = &request.quoted_text {
            value["quotedText"] = serde_json::json!(quoted);
        }
        if let Some(intro) = intro_html
            && !intro.is_empty()
        {
            value["bodyHtml"] = serde_json::json!(intro);
        }
        if let Some(to) = &overrides.to {
            value["to"] = serde_json::json!(to);
        }
        if let Some(cc) = &overrides.cc {
            value["cc"] = serde_json::json!(cc);
        }
        if let Some(bcc) = &overrides.bcc {
            value["bcc"] = serde_json::json!(bcc);
        }
        if let Some(subject) = &overrides.subject {
            value["subject"] = serde_json::json!(subject);
        }
        canonical(value)
    }

    /// The sending address of a reply or forward: the one asked for, else
    /// the account's address the message came from or was sent to, else the
    /// account default (identities.md section 5). Editing a message as new
    /// sends from the account address the original `From` belongs to, else
    /// the account default: a received message is not answered from an alias
    /// it happened to be addressed to.
    fn reply_sender(
        &self,
        request: &CreateDraftFromRequest,
        detail: &EmailDetail,
        headers: &SourceHeaders,
        identities: &[crate::SenderIdentity],
    ) -> Result<Option<String>, AppError> {
        if let Some(requested) = request.sender_address.as_deref() {
            return Self::select_draft_sender(identities, Some(requested));
        }
        if request.kind == DraftKind::New {
            if let Some((identity, candidate)) =
                crate::identities::pick(identities, [detail.summary.from.address.as_str()])
                && (!identity.is_wildcard || self.storage.wildcard_followup(&detail.summary)?)
            {
                return Ok((!identity.is_primary).then(|| identity.concrete_address(&candidate)));
            }
            return Self::select_draft_sender(identities, None);
        }
        // Other people at a wildcard domain may write to this account.
        if let Some((identity, candidate)) =
            crate::identities::pick(identities, [detail.summary.from.address.as_str()])
            && (!identity.is_wildcard || self.storage.wildcard_followup(&detail.summary)?)
        {
            return Ok((!identity.is_primary).then(|| identity.concrete_address(&candidate)));
        }
        let recipients = detail
            .to
            .iter()
            .chain(&detail.cc)
            .map(|entry| entry.address.as_str())
            .chain(headers.delivered_to.iter().map(String::as_str));
        if let Some((identity, candidate)) = crate::identities::pick(identities, recipients) {
            return Ok((!identity.is_primary).then(|| identity.concrete_address(&candidate)));
        }
        Self::select_draft_sender(identities, None)
    }

    /// Resolves which sendable account owns a draft created from a source
    /// message. Sendable source accounts keep ownership; non-sendable sources
    /// (local folders, receive-only POP3) fall back to a sendable account
    /// within `among` (if scoped), returning `NotFound` when none exists.
    fn resolve_source_send_account(
        &self,
        source_account_id: &str,
        default_account_id: &str,
        sender_address: Option<&str>,
        among: Option<&[String]>,
    ) -> Result<String, AppError> {
        if self
            .storage
            .account_capabilities(source_account_id)?
            .supports_send
        {
            if among.is_some_and(|allowed| !allowed.iter().any(|item| item == source_account_id)) {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            return Ok(source_account_id.to_owned());
        }
        let sendable = self.sendable_account_ids(among)?;
        if sendable.is_empty() {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        match sender_address {
            Some(address) => self.account_of_address(address, Some(&sendable)),
            None => self.resolve_account_in(None, default_account_id, Some(&sendable)),
        }
    }

    /// First half of `create_draft_from`: validate, replay, and gather what
    /// must be read from disk. Does no file I/O itself.
    pub(crate) fn draft_source(
        &self,
        request: &CreateDraftFromRequest,
        default_account_id: &str,
        among: Option<&[String]>,
        intro_html: Option<&str>,
        overrides: &ReplyDraftOverrides,
    ) -> Result<DraftSource, AppError> {
        validate_uuid(&request.client_mutation_id, "clientMutationId")?;
        validate_email_id(&request.email_id)?;
        Self::validate_quoted_text(request)?;
        if !overrides.is_empty() {
            // Validate override headers before doing any raw MIME I/O.
            validate::normalize_headers(DraftContent {
                to: overrides.to.clone().unwrap_or_default(),
                cc: overrides.cc.clone().unwrap_or_default(),
                bcc: overrides.bcc.clone().unwrap_or_default(),
                subject: overrides.subject.clone().unwrap_or_default(),
                body_html: String::new(),
                body_text: String::new(),
            })?;
        }
        if let Some(draft) = self.replay(
            &request.client_mutation_id,
            &Self::from_canonical(request, intro_html, overrides)?,
        )? {
            return Ok(DraftSource::Existing(Box::new(draft)));
        }
        // Visible messages only: a deleted, stale or unselectable one is NotFound.
        let detail = self.storage.get_email(&request.email_id)?;
        if detail.summary.body_state != BodyState::Ready || detail.body.is_none() {
            return Err(AppError::new(ErrorCode::BodyNotCached));
        }
        let send_account_id = self.resolve_source_send_account(
            &detail.summary.account_id,
            default_account_id,
            request.sender_address.as_deref(),
            among,
        )?;
        let account_address = self.storage.account_address(&send_account_id)?;
        let identity = self.storage.body_identity(&request.email_id)?;
        let raw = self
            .storage
            .body_stamp(&identity)?
            .map(|(blob, _)| (self.storage.blobs.clone(), blob));
        let envelope_recipients = if request.kind == DraftKind::New {
            self.storage
                .local_sent_explicit_recipients(&request.email_id)?
        } else {
            Vec::new()
        };
        Ok(DraftSource::Fresh {
            message_id: self.storage.message_id_header(&request.email_id)?,
            envelope_recipients,
            send_account_id,
            account_address,
            detail: Box::new(detail),
            raw,
        })
    }

    /// Second half: build the content (no I/O) and store it, with its
    /// attachments in the same transaction.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_draft_from_source(
        &mut self,
        request: &CreateDraftFromRequest,
        source: &SourceMessage<'_>,
        offset: FixedOffset,
        locale: crate::SupportedLocale,
        origin: DraftOrigin,
        intro_html: Option<&str>,
        overrides: &ReplyDraftOverrides,
    ) -> Result<(Draft, bool), AppError> {
        let canonical = Self::from_canonical(request, intro_html, overrides)?;
        // The lock was released while the raw MIME was read: an identical
        // request may have created the draft meanwhile. Check replay before
        // validating the account again so committed mutations stay idempotent.
        if let Some(draft) = self.replay(&request.client_mutation_id, &canonical)? {
            return Ok((draft, false));
        }
        let SourceMessage {
            detail,
            headers,
            forwarded,
            signature_divider,
            send_account_id,
        } = source;
        if !self
            .storage
            .account_capabilities(send_account_id)?
            .supports_send
        {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        let source_signature_ids = self.storage.source_signature_ids()?;
        let text = detail
            .body
            .as_ref()
            .and_then(|body| body.text.as_deref())
            .unwrap_or_default();
        let identity = self.storage.body_identity(&request.email_id)?;
        let cached = self.storage.body_cache(&identity)?;
        // A forward and an edit-as-new draft keep the original's inline
        // images: the body writes each kept one with the draft's own
        // Content-ID, so it resolves in the composer and on the way out.
        let images: HashMap<String, String> = forwarded
            .iter()
            .filter_map(|file| file.content_id.clone())
            .collect();
        let edit_as_new = request.kind == crate::DraftKind::New;
        let original = if let Some(selected) = request.quoted_text.as_deref() {
            crate::drafts::body::quote_selected_text(selected)
        } else if edit_as_new {
            crate::drafts::body::edit_cached_source(
                cached
                    .as_ref()
                    .filter(|_| headers.has_html)
                    .and_then(|body| body.rendered.sanitized_html.as_deref()),
                cached
                    .as_ref()
                    .map(|body| body.rendered.links.as_slice())
                    .unwrap_or_default(),
                text,
                &images,
            )
        } else if request.kind == crate::DraftKind::Forward {
            crate::drafts::body::quote_cached_source_for_forward(
                cached
                    .as_ref()
                    .filter(|_| headers.has_html)
                    .and_then(|body| body.rendered.sanitized_html.as_deref()),
                cached
                    .as_ref()
                    .map(|body| body.rendered.links.as_slice())
                    .unwrap_or_default(),
                text,
                locale,
                &images,
            )
        } else {
            crate::drafts::body::quote_cached_source(
                cached
                    .as_ref()
                    .filter(|_| headers.has_html)
                    .and_then(|body| body.rendered.sanitized_html.as_deref()),
                cached
                    .as_ref()
                    .map(|body| body.rendered.links.as_slice())
                    .unwrap_or_default(),
                text,
                locale,
            )
        };
        let identities = self.storage.identities_of_account(send_account_id)?;
        let sender = self.reply_sender(request, detail, headers, &identities)?;
        let own: Vec<String> = identities
            .into_iter()
            .filter(|identity| !identity.is_wildcard)
            .map(|identity| identity.address)
            .chain(sender.iter().cloned())
            .collect();
        let Composed {
            content,
            in_reply_to,
            references,
        } = compose::compose(
            detail,
            &original.html,
            request.kind,
            &own,
            headers,
            offset,
            locale,
        );
        // The caller's own text and optional recipient/subject overrides apply
        // atomically before template merging and normalization.
        let mut content = content;
        if let Some(to) = &overrides.to {
            content.to = to.clone();
        }
        if let Some(cc) = &overrides.cc {
            content.cc = cc.clone();
        }
        if let Some(bcc) = &overrides.bcc {
            content.bcc = bcc.clone();
        }
        if let Some(subject) = &overrides.subject {
            content.subject = subject.clone();
        }
        let has_intro = intro_html.is_some_and(|intro| !intro.trim().is_empty());
        let has_custom_input = has_intro || !overrides.is_empty();
        if let Some(intro) = intro_html {
            content.body_html = format!("{intro}{}", content.body_html);
        }
        // A template goes first, above any supplied text and the quote. An
        // edit-as-new draft already has the original's structure and
        // signature: no default template or signature is added again.
        let no_default = edit_as_new.then_some(&crate::DraftTemplateSelection::None);
        let loaded_template = self.load_template_for_draft(
            send_account_id,
            sender.as_deref(),
            request.kind,
            request.template.as_ref().or(no_default),
            has_intro,
        )?;
        let (to, cc, bcc, template_recipients) = super::templates::merge_template_recipients(
            request.kind,
            content.to,
            content.cc,
            content.bcc,
            &DraftTemplateRecipients::default(),
            loaded_template.as_ref().map(|item| &item.template),
            &own,
        );
        content.to = to;
        content.cc = cc;
        content.bcc = bcc;
        let values = self.variable_values(
            send_account_id,
            sender.as_deref(),
            &content.to,
            Some(&detail.summary),
        )?;
        let template = loaded_template
            .map(|item| self.materialize_loaded_template(send_account_id, item, &values))
            .transpose()?;
        if let Some(template) = &template {
            content.body_html = format!("{}{}", template.body_html, content.body_html);
        }
        let no_signature = edit_as_new.then_some(&crate::DraftSignatureSelection::None);
        let sig_images = match self.prepare_signature_for_draft(
            send_account_id,
            sender.as_deref(),
            request.kind,
            request.signature.as_ref().or(no_signature),
            *signature_divider,
        )? {
            Some((block, images)) if !block.is_empty() => {
                content.body_html = crate::drafts::body::apply_signature_to_html(
                    &content.body_html,
                    Some(&block),
                    request.kind,
                );
                images
            }
            _ => Vec::new(),
        };
        let content = validate::normalize(content, &source_signature_ids)?;
        let template_files = template.as_ref().map_or(0, |t| t.files.len());
        // An edit-as-new draft is the user's own content from the start, not
        // app-made: it must never be treated as an untouched blank new mail.
        let fingerprint = (!has_custom_input && !edit_as_new).then(|| {
            crate::drafts::body::untouched_fingerprint(
                &content.subject,
                &content.body_html,
                template_files,
                template_recipients.len(),
            )
        });
        // The message may have been removed while the raw MIME was read.
        self.storage.get_email(&request.email_id)?;
        let id = new_id();
        let now = now();
        let ids: Vec<String> = forwarded.iter().map(|_| new_id()).collect();
        // Files an edit-as-new draft starts with are the user's own mail
        // content, not a forward's prefills: the composer lists them as
        // ordinary attachments and a saved template counts them normally.
        let carried_origin = if edit_as_new {
            AttachmentOrigin::User
        } else {
            AttachmentOrigin::Forwarded
        };
        let mut attachments: Vec<NewAttachment<'_>> = forwarded
            .iter()
            .zip(&ids)
            .map(|(file, id)| NewAttachment {
                id,
                content_id: file.content_id.as_ref().map(|(_, new)| new.as_str()),
                file_name: &file.file_name,
                media_type: &file.media_type,
                blob: &file.blob,
                origin: carried_origin,
                from_template: false,
            })
            .collect();
        if let Some(template) = &template {
            attachments.extend(template.attachments());
        }
        attachments.extend(sig_images.iter().map(|img| NewAttachment {
            id: &img.id,
            content_id: Some(&img.content_id),
            file_name: &img.file_name,
            media_type: &img.media_type,
            blob: &img.blob,
            origin: AttachmentOrigin::User,
            from_template: false,
        }));
        let draft = self.storage.insert_draft_with(
            &NewDraft {
                id: &id,
                account_id: send_account_id,
                sender_address: sender.as_deref(),
                kind: request.kind,
                origin,
                // A local Sent copy is no `messages` row to point at.
                source_email_id: Some(request.email_id.as_str())
                    .filter(|id| !id.starts_with(crate::mail::LOCAL_SENT_PREFIX)),
                source_subject: matches!(request.kind, DraftKind::Reply | DraftKind::ReplyAll)
                    .then(|| detail.summary.subject.as_str()),
                content: &content,
                in_reply_to: in_reply_to.as_deref(),
                references: references.as_deref(),
                now: &now,
                client_mutation_id: &request.client_mutation_id,
                canonical: &canonical,
                template_id: template.as_ref().map(|template| template.id.as_str()),
                untouched_fingerprint: fingerprint.as_deref(),
                template_recipients: &template_recipients,
            },
            &attachments,
        )?;
        Ok((draft, original.truncated))
    }

    pub fn get_draft(&self, id: &str) -> Result<Draft, AppError> {
        validate_uuid(id, "draftId")?;
        self.storage.get_draft(id)
    }

    pub fn draft_list(&self, account_id: Option<&str>) -> Result<Vec<DraftSummary>, AppError> {
        if let Some(account_id) = account_id {
            validate_uuid(account_id, "accountId")?;
        }
        self.storage.draft_list(account_id)
    }

    pub(crate) fn list_drafts_page(
        &self,
        account_ids: &[String],
        origin: Option<&str>,
        query: Option<&str>,
        after: Option<(&str, &str)>,
        limit: u32,
    ) -> Result<Vec<DraftSummary>, AppError> {
        self.storage
            .list_drafts_page(account_ids, origin, query, after, limit)
    }

    pub fn draft_update(&mut self, request: UpdateDraftRequest) -> Result<Draft, AppError> {
        validate_uuid(&request.id, "draftId")?;
        let source_signature_ids = self.storage.source_signature_ids()?;
        let current = self.storage.get_draft(&request.id)?;
        let unchanged_body = request.body_html == current.body_html;
        let content = DraftContent {
            to: request.to,
            cc: request.cc,
            bcc: request.bcc,
            subject: request.subject,
            body_html: request.body_html,
            body_text: current.body_text.clone(),
        };
        let content = if unchanged_body {
            validate::normalize_headers(content)?
        } else {
            validate::normalize(content, &source_signature_ids)?
        };
        if let Some(account_id) = &request.account_id {
            self.check_account(account_id)?;
        }
        // `sender` is `None` to keep the sending address, else the new value
        // (`Some(None)` being the primary address).
        let account_changed = request
            .account_id
            .as_deref()
            .is_some_and(|account_id| account_id != current.account_id);
        let target_account = request.account_id.as_deref().unwrap_or(&current.account_id);
        let sender = match &request.sender_address {
            Some(None) => {
                // Still checks the account exists.
                self.storage.identities_of_account(target_account)?;
                Some(None)
            }
            // Saving the address the draft already has keeps it, even if the
            // alias is gone: the composer saves its whole state each time, and
            // edits must not fail because of it. Queueing still refuses it.
            Some(Some(address))
                if !account_changed
                    && current
                        .sender_address
                        .as_deref()
                        .is_some_and(|saved| saved.eq_ignore_ascii_case(address.trim())) =>
            {
                None
            }
            Some(Some(address)) => Some(self.draft_sender(target_account, Some(address))?),
            None if account_changed => Some(self.draft_sender(target_account, None)?),
            None => None,
        };
        // Variables still waiting for a recipient get their value as soon as
        // the draft has one (sending.md 17.11), from the address it sends from.
        let template_files = current.template_files();
        let pruned_template_recipients =
            current
                .template_recipients
                .pruned(&content.to, &content.cc, &content.bcc);
        let active_template_recipients = pruned_template_recipients.len();
        let was_untouched = current
            .untouched_fingerprint
            .as_deref()
            .is_some_and(|saved| {
                saved
                    == crate::drafts::body::untouched_fingerprint(
                        &content.subject,
                        &content.body_html,
                        template_files,
                        active_template_recipients,
                    )
            });
        let mut refreshed_fingerprint = None;
        // Variables follow the draft: a chip gets its value once there is a
        // recipient, and a filled value the user has not edited follows the
        // new recipients or sender (sending.md 17.11). Unchanged fields need
        // no lookups, which keeps every autosave cheap.
        let sender_changed = sender.is_some() || account_changed;
        let follows = (sender_changed || content.to != current.to || !unchanged_body)
            && content.body_html.contains("data-mailx-var");
        let content = if follows {
            let sender_address = match &sender {
                Some(next) => next.as_deref(),
                None => current.sender_address.as_deref(),
            };
            let original = current
                .source_email_id
                .as_deref()
                .and_then(|id| self.storage.get_email(id).ok())
                .map(|detail| detail.summary);
            let values = self.variable_values(
                target_account,
                sender_address,
                &content.to,
                original.as_ref(),
            )?;
            let filled = fill(&content.body_html, &values);
            if filled == content.body_html {
                content
            } else {
                let content = validate::normalize(
                    DraftContent {
                        body_html: filled,
                        ..content
                    },
                    &source_signature_ids,
                )?;
                if was_untouched {
                    refreshed_fingerprint = Some(crate::drafts::body::untouched_fingerprint(
                        &content.subject,
                        &content.body_html,
                        template_files,
                        active_template_recipients,
                    ));
                }
                content
            }
        } else {
            content
        };
        // A draft held by the send queue is the snapshot's source; editing it
        // now would suggest the queued mail changes.
        if self.storage.draft_locked(&request.id)? {
            return Err(AppError::new(ErrorCode::DraftLocked));
        }
        self.storage.draft_update(
            &request.id,
            request.expected_revision,
            request.account_id.as_deref(),
            sender.as_ref().map(Option::as_deref),
            &content,
            &now(),
            refreshed_fingerprint.as_deref(),
            &pruned_template_recipients,
            request.detach_thread,
        )
    }

    /// Recover abandoned drafts after the outbox has settled interrupted sends.
    pub fn purge_blank_drafts(&mut self) -> Result<(), AppError> {
        self.purge_blank_drafts_before(None)
    }

    pub(crate) fn purge_blank_drafts_before(
        &mut self,
        retain_since: Option<chrono::DateTime<chrono::Utc>>,
    ) -> Result<(), AppError> {
        self.storage.purge_blank_drafts(retain_since)
    }

    /// Whether the outbox holds the draft (queued or sending).
    pub fn draft_locked(&self, id: &str) -> Result<bool, AppError> {
        validate_uuid(id, "draftId")?;
        self.storage.draft_locked(id)
    }

    pub fn draft_delete(&mut self, id: &str) -> Result<(), AppError> {
        validate_uuid(id, "draftId")?;
        if self.storage.draft_locked(id)? {
            return Err(AppError::new(ErrorCode::DraftLocked));
        }
        self.storage.draft_delete(id)
    }
}

/// The offset of the machine's local time zone right now.
pub(crate) fn local_offset() -> FixedOffset {
    Local::now().offset().fix()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::*;
    use crate::accounts::sync_plan::tests::config;
    use crate::secrets::test_support::MemorySecrets;

    fn service(dir: &TempDir) -> AccountService {
        AccountService::open(dir.path(), Arc::new(MemorySecrets::default())).unwrap()
    }

    fn create_imap_account(service: &mut AccountService, email: &str) -> String {
        let mut value = config(json!({"kind": "direct"}));
        value["emailAddress"] = json!(email);
        service
            .create(
                serde_json::from_value(json!({
                    "requestId": Uuid::new_v4().to_string(),
                    "config": value,
                }))
                .unwrap(),
            )
            .unwrap()
            .id
    }

    fn create_receive_only_pop3_account(service: &mut AccountService, email: &str) -> String {
        let value = json!({
            "backend": "pop3",
            "providerId": null,
            "displayName": "Receive Only POP3",
            "emailAddress": email,
            "pop3": {
                "host": "pop.example.com",
                "port": 995,
                "tls": "implicit",
                "username": email,
            },
            "authentication": {
                "kind": "password",
                "mode": "pop3",
                "password": {"action": "replace", "value": "mail-secret"},
            },
            "route": {"kind": "direct"},
        });
        service
            .create(
                serde_json::from_value(json!({
                    "requestId": Uuid::new_v4().to_string(),
                    "config": value,
                }))
                .unwrap(),
            )
            .unwrap()
            .id
    }

    fn blank_request() -> CreateDraftRequest {
        serde_json::from_value(json!({
            "accountId": null,
            "to": [{"name": null, "address": "bob@example.com"}],
            "cc": [],
            "bcc": [],
            "subject": "Hello",
            "bodyHtml": "<p>Hi</p>",
            "clientMutationId": Uuid::new_v4().to_string(),
        }))
        .unwrap()
    }

    #[test]
    fn automatic_sender_resolution_skips_local_and_receive_only_accounts() {
        let dir = TempDir::new().unwrap();
        let mut service = service(&dir);
        let local_id = service.ensure_local_account().unwrap();
        let pop3_id = create_receive_only_pop3_account(&mut service, "pop@example.com");

        // Only non-sendable accounts exist -> automatic resolution must fail with NotFound.
        let err = service
            .draft_create(blank_request(), &pop3_id, DraftOrigin::User)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NotFound);

        let err = service
            .draft_create(blank_request(), &local_id, DraftOrigin::User)
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NotFound);

        // Once a sendable account exists, both empty default and receive-only default fall back to it.
        let sendable_id = create_imap_account(&mut service, "send@example.com");
        let draft = service
            .draft_create(blank_request(), &pop3_id, DraftOrigin::User)
            .unwrap();
        assert_eq!(draft.account_id, sendable_id);

        let draft = service
            .draft_create(blank_request(), "", DraftOrigin::User)
            .unwrap();
        assert_eq!(draft.account_id, sendable_id);
    }
}
