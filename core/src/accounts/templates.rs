//! Template management and applying templates to drafts (sending.md 17.10).
use std::collections::{HashMap, HashSet};

use super::{
    AccountService, new_id, now,
    signatures::{PreparedSignatureImage, sniff_image_type},
    validate_uuid,
};
use crate::{
    AppError, AttachmentOrigin, Draft, ErrorCode, MailAddress,
    drafts::{
        attachments::{sanitize_file_name, sniff_media_type},
        body::{
            normalize_template, referenced_cids, replace_user_region, rewrite_cids,
            untouched_fingerprint, user_region_html,
        },
        templates::{
            AccountTemplateMode, ApplyDraftTemplateRequest, DraftTemplateSelection,
            MAX_TEMPLATE_ATTACHMENT_BYTES, MAX_TEMPLATE_ATTACHMENTS, MAX_TEMPLATE_IMAGE_BYTES,
            MAX_TEMPLATE_IMAGES, MAX_TEMPLATE_NAME_BYTES, SaveTemplateFromDraftRequest,
            SaveTemplateRequest, SetAccountTemplateRequest, SetDefaultTemplateRequest,
            StagedTemplateAttachment, TemplatesState,
        },
        types::DraftKind,
        validate::{self, DraftContent, MAX_SUBJECT_BYTES},
        variables::{OriginalValues, VariableValues, fill, fill_subject},
    },
    identities::sender_identity,
    mail::render::validate_upload,
    smtp::message::new_content_id,
    storage::{
        attachments::NewAttachment,
        bodies::StoredBlob,
        templates::{NewTemplateAttachment, NewTemplateImage, SaveTemplateRow},
    },
};

/// A template ready to go into a draft: its subject and HTML with every known
/// variable filled in, the draft's own Content-IDs, and copies of its files.
pub(crate) struct PreparedTemplate {
    pub id: String,
    pub subject: String,
    pub body_html: String,
    pub images: Vec<PreparedSignatureImage>,
    /// Regular attachments, each under a new id for the draft.
    pub files: Vec<(String, String, String, StoredBlob)>,
}

impl PreparedTemplate {
    pub(crate) fn attachments(&self) -> Vec<NewAttachment<'_>> {
        let images = self.images.iter().map(|img| NewAttachment {
            id: &img.id,
            content_id: Some(&img.content_id),
            file_name: &img.file_name,
            media_type: &img.media_type,
            blob: &img.blob,
            origin: AttachmentOrigin::User,
            from_template: false,
        });
        let files = self
            .files
            .iter()
            .map(|(id, file_name, media_type, blob)| NewAttachment {
                id,
                content_id: None,
                file_name,
                media_type,
                blob,
                origin: AttachmentOrigin::User,
                from_template: true,
            });
        images.chain(files).collect()
    }
}

/// One image kept for a template: id, file name, media type, blob, Content-ID.
type KeptImage = (String, String, String, StoredBlob, String);

fn clean_template_name(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_TEMPLATE_NAME_BYTES
        || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::validation("template.name"));
    }
    Ok(trimmed.to_owned())
}

fn clean_template_subject(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_SUBJECT_BYTES || trimmed.chars().any(char::is_control) {
        return Err(AppError::validation("template.subject"));
    }
    Ok(trimmed.to_owned())
}

/// Reply-all has no global default of its own: it follows reply.
fn has_global_default(kind: DraftKind) -> bool {
    kind != DraftKind::ReplyAll
}

/// Checks a template's regular attachments against its limits.
fn check_attachment_limits<'a>(sizes: impl Iterator<Item = &'a u64>) -> Result<(), AppError> {
    let (count, total) = sizes.fold((0usize, 0u64), |(count, total), size| {
        (count + 1, total.saturating_add(*size))
    });
    if count > MAX_TEMPLATE_ATTACHMENTS {
        return Err(AppError::new(ErrorCode::TooManyAttachments));
    }
    if total > MAX_TEMPLATE_ATTACHMENT_BYTES {
        return Err(AppError::new(ErrorCode::AttachmentTooLarge));
    }
    Ok(())
}

/// Keeps the images `body_html` references, in order, and checks the limits.
fn keep_referenced(
    body_html: &str,
    mut by_cid: HashMap<String, (String, String, String, StoredBlob)>,
) -> Result<Vec<KeptImage>, AppError> {
    let mut kept = Vec::new();
    let mut total: u64 = 0;
    for cid in referenced_cids(body_html) {
        if let Some((id, file_name, media_type, blob)) = by_cid.remove(&cid) {
            total = total.saturating_add(blob.size);
            kept.push((id, file_name, media_type, blob, cid));
        }
    }
    if kept.len() > MAX_TEMPLATE_IMAGES {
        return Err(AppError::new(ErrorCode::TooManyAttachments));
    }
    if total > MAX_TEMPLATE_IMAGE_BYTES {
        return Err(AppError::new(ErrorCode::AttachmentTooLarge));
    }
    Ok(kept)
}

impl AccountService {
    pub fn templates_state(&self) -> Result<TemplatesState, AppError> {
        self.storage.templates_state()
    }

    /// Safe re-encoded preview bytes for an inline image on a saved template.
    pub fn template_image_preview(
        &self,
        template_id: &str,
        image_id: &str,
    ) -> Result<(String, Vec<u8>), AppError> {
        validate_uuid(template_id, "templateId")?;
        validate_uuid(image_id, "imageId")?;
        let (_, images, _) = self.storage.get_template(template_id)?;
        let row = images
            .into_iter()
            .find(|item| item.summary.id == image_id)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let bytes = self.storage.blobs.read(&row.blob)?;
        let validated = validate_upload(&bytes, &row.summary.media_type)
            .map_err(|_| AppError::new(ErrorCode::UnsupportedImage))?;
        Ok((validated.mime_type, validated.bytes))
    }

    pub fn save_template(
        &mut self,
        request: SaveTemplateRequest,
    ) -> Result<TemplatesState, AppError> {
        let is_new = request.id.is_none();
        let id = match request.id {
            Some(existing) => {
                validate_uuid(&existing, "template.id")?;
                existing
            }
            None => new_id(),
        };
        let name = clean_template_name(&request.name)?;
        let subject = clean_template_subject(&request.subject)?;
        let body = normalize_template(&request.body_html)?;
        let referenced: HashSet<String> = referenced_cids(&body.html).into_iter().collect();

        let mut by_cid = HashMap::new();
        let mut files: Vec<(String, String, String, StoredBlob)> = Vec::new();
        if !is_new {
            let (_, existing, existing_files) = self.storage.get_template(&id)?;
            for row in existing_files {
                let keep = request
                    .kept_attachments
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&row.summary.id));
                if keep {
                    files.push((
                        row.summary.id,
                        row.summary.file_name,
                        row.summary.media_type,
                        row.blob,
                    ));
                }
            }
            for row in existing {
                by_cid.insert(
                    row.summary.content_id,
                    (
                        row.summary.id,
                        row.summary.file_name,
                        row.summary.media_type,
                        row.blob,
                    ),
                );
            }
        }
        for staged in request.staged_images {
            if !referenced.contains(&staged.content_id) {
                continue;
            }
            validate_uuid(&staged.id, "stagedImage.id")?;
            let file_name = sanitize_file_name(&staged.file_name)
                .ok_or_else(|| AppError::validation("stagedImage.fileName"))?;
            let blob = StoredBlob {
                sha256: staged.blob_hash,
                size: staged.size,
            };
            // The blob must exist and still be an image the editor accepts.
            let raw = self.storage.blobs.read(&blob)?;
            let media_type = sniff_image_type(&raw)?;
            validate_upload(&raw, media_type)
                .map_err(|_| AppError::new(ErrorCode::UnsupportedImage))?;
            by_cid.insert(
                staged.content_id,
                (staged.id, file_name, media_type.to_owned(), blob),
            );
        }
        for staged in request.staged_attachments {
            files.push(self.check_staged_attachment(staged)?);
        }
        check_attachment_limits(files.iter().map(|(_, _, _, blob)| &blob.size))?;
        let kept = keep_referenced(&body.html, by_cid)?;
        self.store_template(
            &id, is_new, &name, &subject, &body.html, &body.text, &kept, &files,
        )?;
        self.storage.templates_state()
    }

    /// Stores a file picked for a template and returns what the save request
    /// carries for it.
    pub fn prepare_template_attachment(
        &self,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<StagedTemplateAttachment, AppError> {
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_TEMPLATE_ATTACHMENT_BYTES {
            return Err(AppError::new(ErrorCode::AttachmentTooLarge));
        }
        let file_name =
            sanitize_file_name(file_name).ok_or_else(|| AppError::validation("fileName"))?;
        let media_type = sniff_media_type(bytes, &file_name);
        let blob = self.storage.blobs.put(bytes)?;
        Ok(StagedTemplateAttachment {
            id: new_id(),
            file_name,
            media_type,
            size: blob.size,
            blob_hash: blob.sha256,
        })
    }

    fn check_staged_attachment(
        &self,
        staged: StagedTemplateAttachment,
    ) -> Result<(String, String, String, StoredBlob), AppError> {
        validate_uuid(&staged.id, "stagedAttachment.id")?;
        let file_name = sanitize_file_name(&staged.file_name)
            .ok_or_else(|| AppError::validation("stagedAttachment.fileName"))?;
        let blob = StoredBlob {
            sha256: staged.blob_hash,
            size: staged.size,
        };
        // The blob must exist; the type is read from the bytes, not the request.
        let raw = self.storage.blobs.read(&blob)?;
        let media_type = sniff_media_type(&raw, &file_name);
        Ok((staged.id, file_name, media_type, blob))
    }

    #[allow(clippy::too_many_arguments)]
    fn store_template(
        &mut self,
        id: &str,
        is_new: bool,
        name: &str,
        subject: &str,
        body_html: &str,
        body_text: &str,
        kept: &[KeptImage],
        files: &[(String, String, String, StoredBlob)],
    ) -> Result<(), AppError> {
        let rows: Vec<NewTemplateImage<'_>> = kept
            .iter()
            .map(
                |(img_id, file_name, media_type, blob, cid)| NewTemplateImage {
                    id: img_id,
                    file_name,
                    media_type,
                    blob,
                    content_id: cid,
                },
            )
            .collect();
        let attachments: Vec<NewTemplateAttachment<'_>> = files
            .iter()
            .map(|(id, file_name, media_type, blob)| NewTemplateAttachment {
                id,
                file_name,
                media_type,
                blob,
            })
            .collect();
        self.storage.save_template(&SaveTemplateRow {
            id,
            is_new,
            name,
            subject,
            body_html,
            body_text,
            images: &rows,
            attachments: &attachments,
            now: &now(),
        })
    }

    /// Saves what the user wrote above the signature and quote as a new
    /// template, with the images it shows. New mail keeps its subject.
    pub fn save_template_from_draft(
        &mut self,
        request: SaveTemplateFromDraftRequest,
    ) -> Result<TemplatesState, AppError> {
        validate_uuid(&request.draft_id, "draftId")?;
        let name = clean_template_name(&request.name)?;
        let draft = self.storage.get_draft(&request.draft_id)?;
        let subject = if draft.kind == DraftKind::New {
            clean_template_subject(&draft.subject)?
        } else {
            String::new()
        };
        // Values the draft filled from a template become variables again, so
        // the new template asks for them when it is applied.
        let body = normalize_template(&crate::drafts::variables::to_template(&user_region_html(
            &draft.body_html,
            draft.kind,
        )))?;
        let mut by_cid = HashMap::new();
        let mut files = Vec::new();
        for file in self.storage.attachment_files(&request.draft_id)? {
            let summary = file.summary;
            match summary.content_id.filter(|_| summary.inline) {
                Some(cid) => {
                    by_cid.insert(
                        cid,
                        (new_id(), summary.file_name, summary.media_type, file.blob),
                    );
                }
                // A forward's originals belong to that one message, not to a template.
                None if request.include_attachments
                    && !summary.inline
                    && summary.origin != AttachmentOrigin::Forwarded =>
                {
                    files.push((new_id(), summary.file_name, summary.media_type, file.blob));
                }
                None => {}
            }
        }
        check_attachment_limits(files.iter().map(|(_, _, _, blob)| &blob.size))?;
        let kept = keep_referenced(&body.html, by_cid)?;
        self.store_template(
            &new_id(),
            true,
            &name,
            &subject,
            &body.html,
            &body.text,
            &kept,
            &files,
        )?;
        self.storage.templates_state()
    }

    pub fn delete_template(&mut self, id: &str) -> Result<TemplatesState, AppError> {
        validate_uuid(id, "templateId")?;
        self.storage.delete_template(id)?;
        self.storage.templates_state()
    }

    pub fn set_default_template(
        &mut self,
        request: SetDefaultTemplateRequest,
    ) -> Result<TemplatesState, AppError> {
        if !has_global_default(request.kind) {
            return Err(AppError::validation("kind"));
        }
        if let Some(id) = request.template_id.as_deref() {
            validate_uuid(id, "templateId")?;
        }
        self.storage
            .set_default_template(request.kind, request.template_id.as_deref())?;
        self.storage.templates_state()
    }

    pub fn set_account_default_template(
        &mut self,
        request: SetAccountTemplateRequest,
    ) -> Result<TemplatesState, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        if let AccountTemplateMode::Specific { template_id } = &request.selection {
            validate_uuid(template_id, "templateId")?;
        }
        self.storage
            .set_account_template(&request.account_id, request.kind, &request.selection)?;
        self.storage.templates_state()
    }

    /// The template a draft from `account_id` sent from `sender` starts with:
    /// the address's own override for this kind, else its reply override for
    /// reply-all, else the account's (sending.md section 17.10).
    pub(crate) fn identity_template_id(
        &self,
        account_id: &str,
        sender: Option<&str>,
        kind: DraftKind,
    ) -> Result<Option<String>, AppError> {
        let identities = self.storage.identities_of_account(account_id)?;
        let identity = match sender {
            Some(address) => sender_identity(&identities, address),
            None => identities.iter().find(|identity| identity.is_primary),
        };
        if let Some(identity) = identity {
            let own = |kind: DraftKind| {
                identity
                    .template
                    .iter()
                    .find(|item| item.kind == kind)
                    .map(|item| &item.selection)
            };
            let selection = own(kind).or_else(|| {
                (kind == DraftKind::ReplyAll)
                    .then(|| own(DraftKind::Reply))
                    .flatten()
            });
            match selection {
                Some(AccountTemplateMode::None) => return Ok(None),
                Some(AccountTemplateMode::Specific { template_id }) => {
                    return Ok(Some(template_id.clone()));
                }
                _ => {}
            }
        }
        self.storage.account_template_id(account_id, kind)
    }

    /// The template a new draft starts with. `Default` gives way to text the
    /// caller already supplied (an MCP or AI draft); `Specific` goes above it.
    pub(crate) fn prepare_template_for_draft(
        &self,
        account_id: &str,
        sender: Option<&str>,
        kind: DraftKind,
        selection: Option<&DraftTemplateSelection>,
        has_body: bool,
        values: &VariableValues,
    ) -> Result<Option<PreparedTemplate>, AppError> {
        let id = match selection.unwrap_or(&DraftTemplateSelection::Default) {
            DraftTemplateSelection::None => return Ok(None),
            DraftTemplateSelection::Default if has_body => return Ok(None),
            DraftTemplateSelection::Default => {
                match self.identity_template_id(account_id, sender, kind)? {
                    Some(id) => id,
                    None => return Ok(None),
                }
            }
            DraftTemplateSelection::Specific { template_id } => {
                validate_uuid(template_id, "templateId")?;
                template_id.clone()
            }
        };
        self.materialize_template(account_id, &id, values).map(Some)
    }

    /// What the variables of a draft from `account_id`, sending from `sender`
    /// (`None`: the primary address), to `to` stand for; `original` is the
    /// message a reply or forward answers. My name and address are the ones
    /// `From` will carry (an alias's own name, else the account's).
    pub(crate) fn variable_values(
        &self,
        account_id: &str,
        sender: Option<&str>,
        to: &[MailAddress],
        original: Option<&crate::mail::EmailSummary>,
    ) -> Result<VariableValues, AppError> {
        // An alias that is gone fills in as the primary address: editing must
        // not fail because of it (queueing still refuses the draft).
        let resolved = match self.resolve_sender(account_id, sender) {
            Err(error) if error.code == ErrorCode::SenderUnavailable => {
                self.resolve_sender(account_id, None)?
            }
            other => other?,
        };
        let my_name = match resolved.name.filter(|name| !name.trim().is_empty()) {
            Some(name) => name,
            None => self
                .storage
                .account_display_name(account_id)?
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| resolved.address.clone()),
        };
        let offset = super::drafts::local_offset();
        Ok(VariableValues {
            to: to.to_vec(),
            my_name,
            my_email: resolved.address,
            today: VariableValues::today_local(),
            original: original.map(|summary| OriginalValues {
                sender: summary
                    .from
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map_or_else(|| summary.from.address.clone(), str::to_owned),
                subject: summary.subject.replace(['\r', '\n'], " "),
                date: VariableValues::original_date(&summary.received_at, offset),
            }),
        })
    }

    /// The values for an existing draft: its recipients, sender and source.
    pub(crate) fn draft_variable_values(&self, draft: &Draft) -> Result<VariableValues, AppError> {
        let original = draft
            .source_email_id
            .as_deref()
            .and_then(|id| self.storage.get_email(id).ok())
            .map(|detail| detail.summary);
        self.variable_values(
            &draft.account_id,
            draft.sender_address.as_deref(),
            &draft.to,
            original.as_ref(),
        )
    }

    fn materialize_template(
        &self,
        account_id: &str,
        template_id: &str,
        values: &VariableValues,
    ) -> Result<PreparedTemplate, AppError> {
        let (template, images, files) = self.storage.get_template(template_id)?;
        let (sender, _) = self.storage.account_sender(account_id)?;
        let referenced: HashSet<String> =
            referenced_cids(&template.body_html).into_iter().collect();
        let mut mapping = HashMap::new();
        let mut prepared = Vec::new();
        for row in images {
            if !referenced.contains(&row.summary.content_id) {
                continue;
            }
            let content_id = new_content_id(&sender)?;
            mapping.insert(row.summary.content_id, content_id.clone());
            prepared.push(PreparedSignatureImage {
                id: new_id(),
                content_id,
                file_name: row.summary.file_name,
                media_type: row.summary.media_type,
                blob: row.blob,
            });
        }
        Ok(PreparedTemplate {
            body_html: fill(&rewrite_cids(&template.body_html, &mapping), values),
            id: template.id,
            subject: fill_subject(&template.subject, values),
            images: prepared,
            files: files
                .into_iter()
                .map(|row| {
                    (
                        new_id(),
                        row.summary.file_name,
                        row.summary.media_type,
                        row.blob,
                    )
                })
                .collect(),
        })
    }

    /// Replaces what the user wrote with a template (or an empty line) in one
    /// revision step. New mail also takes the template's subject when its
    /// subject is empty or still the one the app put there.
    pub fn draft_apply_template(
        &mut self,
        request: ApplyDraftTemplateRequest,
    ) -> Result<Draft, AppError> {
        validate_uuid(&request.draft_id, "draftId")?;
        if let Some(id) = request.template_id.as_deref() {
            validate_uuid(id, "templateId")?;
        }
        let draft = self.storage.get_draft(&request.draft_id)?;
        if self.storage.draft_locked(&request.draft_id)? {
            return Err(AppError::new(ErrorCode::DraftLocked));
        }
        if draft.revision != request.expected_revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let untouched = draft.is_untouched();
        let values = self.draft_variable_values(&draft)?;
        let prepared = request
            .template_id
            .as_deref()
            .map(|id| self.materialize_template(&draft.account_id, id, &values))
            .transpose()?;
        let body_html = replace_user_region(
            &draft.body_html,
            prepared.as_ref().map(|t| t.body_html.as_str()),
            draft.kind,
        );
        let template_subject = prepared.as_ref().map(|t| t.subject.as_str()).unwrap_or("");
        // The subject the previous template set, if the user has not changed
        // it: the untouched fingerprint covers the subject, so an untouched
        // draft's subject is still the app's. Its variables may have been
        // filled for another sender, so it is not compared with a fresh fill.
        let subject_from_template = untouched && draft.template_id.is_some();
        let subject = if draft.kind != DraftKind::New {
            draft.subject
        } else if draft.subject.trim().is_empty() || subject_from_template {
            template_subject.to_owned()
        } else {
            draft.subject
        };
        let content = validate::normalize(
            DraftContent {
                to: draft.to,
                cc: draft.cc,
                bcc: draft.bcc,
                subject,
                body_html,
                body_text: String::new(),
            },
            &self.storage.source_signature_ids()?,
        )?;
        let template_files = prepared.as_ref().map_or(0, |t| t.files.len());
        let fingerprint =
            untouched_fingerprint(&content.subject, &content.body_html, template_files);
        let policy = self.attachment_policy(&draft.account_id)?;
        let rows = prepared
            .as_ref()
            .map(PreparedTemplate::attachments)
            .unwrap_or_default();
        self.storage.apply_draft_template(
            &request.draft_id,
            request.expected_revision,
            &content,
            &rows,
            policy,
            &now(),
            prepared.as_ref().map(|t| t.id.as_str()),
            &fingerprint,
        )
    }
}
