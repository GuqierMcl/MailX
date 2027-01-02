//! Builds what the user is asked to confirm. Everything shown comes from the
//! core's current data (the draft, the queue item, the emails), looked up
//! under the run's grant; the model's arguments only say which records. This
//! blocks on storage, so it runs on a blocking thread.
use std::{collections::HashSet, path::Path};

use serde_json::Value;

use super::types::{
    ConfirmAction, ConfirmAttachment, ConfirmCategoryChange, ConfirmCategoryWarning,
    ConfirmDraftChange, ConfirmRuleActions, ConfirmRuleChange, ConfirmRuleWarning,
    ConfirmTemplateChange, ConfirmWarning, ConfirmationDetails, ConfirmationRequest,
    OrganizeChange,
};
use crate::{
    AppError, DraftOrigin, ErrorCode, MailxCore, RunMailRuleRequest,
    accounts::backend::MailBackend,
    mail::{FolderOrigin, FolderRole, action_items::ActionItemStatus},
    storage::folders::validate_folder_segment_name,
    tools::{
        Grant, drafts as draft_tools, organize as organize_tools, reminders as reminder_tools,
        rules as rule_tools,
    },
};

/// Characters of the body shown on a send confirmation.
pub(crate) const BODY_PREVIEW_CHARS: usize = 300;
/// Subjects listed for an organize confirmation.
const MAX_SUBJECTS: usize = 5;
const MAX_SUBJECT_CHARS: usize = 200;

fn not_found() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

fn str_arg<'a>(arguments: &'a Value, field: &str) -> Option<&'a str> {
    arguments.get(field).and_then(Value::as_str)
}

fn recipient_arg_addresses(arguments: &Value, field: &str) -> Vec<String> {
    arguments
        .get(field)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("address").and_then(Value::as_str))
        .map(str::trim)
        .filter(|addr| !addr.is_empty())
        .take(50)
        .map(|addr| clip(addr, MAX_SUBJECT_CHARS))
        .collect()
}

fn reply_override_addresses(arguments: &Value, field: &str) -> Vec<String> {
    if arguments
        .get(field)
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        return vec!["—".to_owned()];
    }
    recipient_arg_addresses(arguments, field)
}

fn append_template_addrs(target: &mut Vec<String>, preset: &[crate::MailAddress]) {
    if preset.is_empty() {
        return;
    }
    if target.len() == 1 && target[0] == "—" {
        target.clear();
    }
    for entry in preset {
        let addr = entry.address.trim();
        if addr.is_empty() {
            continue;
        }
        if !target
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(addr))
        {
            target.push(clip(addr, MAX_SUBJECT_CHARS));
        }
    }
}

fn merge_preview_template_recipients(
    core: &MailxCore,
    account_id: Option<&str>,
    kind: crate::DraftKind,
    use_account_default: bool,
    arguments: &Value,
    (to, cc, bcc): (&mut Vec<String>, &mut Vec<String>, &mut Vec<String>),
) {
    if arguments.get("includeTemplate").and_then(Value::as_bool) == Some(false) {
        return;
    }
    let Ok(state) = core.templates_state() else {
        return;
    };
    let template_id = str_arg(arguments, "templateId").or_else(|| {
        if use_account_default {
            account_id.and_then(|aid| state.effective_template_id(aid, kind))
        } else {
            None
        }
    });
    let Some(template_id) = template_id else {
        return;
    };
    let Some(template) = state.templates.iter().find(|t| t.id == template_id) else {
        return;
    };
    append_template_addrs(to, &template.to);
    append_template_addrs(cc, &template.cc);
    append_template_addrs(bcc, &template.bcc);
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The draft the call names, if it is in the grant's scope.
fn scoped_draft(
    core: &MailxCore,
    grant: &Grant,
    arguments: &Value,
) -> Result<crate::Draft, AppError> {
    let id = str_arg(arguments, "draftId").ok_or_else(|| AppError::validation("draftId"))?;
    let draft = core.get_draft(id)?;
    if grant.accounts.permits(&draft.account_id) {
        Ok(draft)
    } else {
        Err(not_found())
    }
}

fn scoped_outbox(
    core: &MailxCore,
    grant: &Grant,
    arguments: &Value,
) -> Result<crate::OutboxItem, AppError> {
    let id = str_arg(arguments, "outboxId").ok_or_else(|| AppError::validation("outboxId"))?;
    let item = core.outbox_read(id)?;
    if grant.accounts.permits(&item.account_id) {
        Ok(item)
    } else {
        Err(not_found())
    }
}

/// `seen` holds the lowercased addresses of the mail the assistant read or
/// searched in this run.
#[cfg(test)]
pub(crate) fn build(
    core: &MailxCore,
    grant: &Grant,
    tool: &str,
    arguments: &Value,
    seen: &HashSet<String>,
) -> Result<ConfirmationRequest, AppError> {
    build_with_pinned(core, grant, tool, arguments, seen).map(|(req, _)| req)
}

/// Builds the user-facing confirmation card plus any pinned execution snapshot
/// (such as exact candidate message IDs for category archive or draft revision
/// for saving a template from a draft).
pub(crate) fn build_with_pinned(
    core: &MailxCore,
    grant: &Grant,
    tool: &str,
    arguments: &Value,
    seen: &HashSet<String>,
) -> Result<
    (
        ConfirmationRequest,
        Option<crate::tools::context::PinnedApproval>,
    ),
    AppError,
> {
    let mut pinned = None;
    let (action, details) = match tool {
        "outbox_send" => {
            if str_arg(arguments, "action") == Some("retry") {
                let item = scoped_outbox(core, grant, arguments)?;
                (ConfirmAction::Send, outbox_details(item, true))
            } else {
                (
                    ConfirmAction::Send,
                    send_details(core, grant, arguments, seen)?,
                )
            }
        }
        "outbox_cancel" => {
            let item = scoped_outbox(core, grant, arguments)?;
            (ConfirmAction::CancelSend, outbox_details(item, false))
        }
        "mail_archive" if arguments.get("category").and_then(Value::as_str).is_some() => {
            let (details, arch_pinned) = archive_category_details(core, grant, arguments)?;
            pinned = Some(arch_pinned);
            (ConfirmAction::Organize, details)
        }
        "mail_flags"
        | "mail_archive"
        | "mail_set_aside"
        | "mail_move"
        | "mail_folder_create"
        | "mail_save_to_local"
        | "mail_tags"
        | "mail_set_category"
        | "mail_snooze"
        | "mail_watch_reply"
        | "reminders_dismiss"
        | "action_item_set_status"
        | "accounts_refresh_sync" => (
            ConfirmAction::Organize,
            organize_details(core, grant, tool, arguments)?,
        ),
        "draft_create" => {
            let mut to = recipient_arg_addresses(arguments, "to");
            let mut cc = recipient_arg_addresses(arguments, "cc");
            let mut bcc = recipient_arg_addresses(arguments, "bcc");
            let account_id =
                str_arg(arguments, "accountId").filter(|id| grant.accounts.permits(id));
            merge_preview_template_recipients(
                core,
                account_id,
                crate::DraftKind::New,
                true,
                arguments,
                (&mut to, &mut cc, &mut bcc),
            );
            (
                ConfirmAction::AiDraft,
                ConfirmationDetails::Draft {
                    subject: clip(
                        str_arg(arguments, "subject").unwrap_or_default(),
                        MAX_SUBJECT_CHARS,
                    ),
                    origin: DraftOrigin::Ai,
                    change: ConfirmDraftChange::Create,
                    to,
                    cc,
                    bcc,
                },
            )
        }
        "draft_reply" => {
            let id =
                str_arg(arguments, "emailId").ok_or_else(|| AppError::validation("emailId"))?;
            let mail = core.get_email(id)?;
            if !grant.accounts.permits(&mail.summary.account_id) {
                return Err(not_found());
            }
            let subject = str_arg(arguments, "subject")
                .map(|s| clip(s, MAX_SUBJECT_CHARS))
                .unwrap_or_else(|| clip(&mail.summary.subject, MAX_SUBJECT_CHARS));
            let mode = str_arg(arguments, "mode").unwrap_or("reply");
            let (kind, use_default_template) = match mode {
                "replyAll" => (crate::DraftKind::ReplyAll, true),
                "forward" => (crate::DraftKind::Forward, true),
                "editAsNew" => (crate::DraftKind::New, false),
                _ => (crate::DraftKind::Reply, true),
            };
            let mut to = reply_override_addresses(arguments, "to");
            let mut cc = reply_override_addresses(arguments, "cc");
            let mut bcc = reply_override_addresses(arguments, "bcc");
            merge_preview_template_recipients(
                core,
                Some(&mail.summary.account_id),
                kind,
                use_default_template,
                arguments,
                (&mut to, &mut cc, &mut bcc),
            );
            (
                ConfirmAction::AiDraft,
                ConfirmationDetails::Draft {
                    subject,
                    origin: DraftOrigin::Ai,
                    change: ConfirmDraftChange::Create,
                    to,
                    cc,
                    bcc,
                },
            )
        }
        "draft_update" | "draft_delete" | "draft_attachments" => {
            let draft = scoped_draft(core, grant, arguments)?;
            let adding = str_arg(arguments, "action") != Some("remove");
            let change = match tool {
                "draft_attachments" if !adding => ConfirmDraftChange::AttachmentRemoved {
                    file_name: clip(
                        &draft
                            .attachments
                            .iter()
                            .find(|attachment| {
                                str_arg(arguments, "attachmentId") == Some(attachment.id.as_str())
                            })
                            .ok_or_else(not_found)?
                            .file_name,
                        MAX_SUBJECT_CHARS,
                    ),
                },
                "draft_update" => {
                    let mut fields: Vec<String> = Vec::new();
                    for field in [
                        "to",
                        "cc",
                        "bcc",
                        "subject",
                        "bodyHtml",
                        "bodyMarkdown",
                        "richHtml",
                    ] {
                        if arguments.get(field).is_some_and(|v| !v.is_null()) {
                            let label = match field {
                                "bodyHtml" | "bodyMarkdown" | "richHtml" => "body",
                                other => other,
                            };
                            if !fields.iter().any(|existing| existing == label) {
                                fields.push(label.to_owned());
                            }
                        }
                    }
                    ConfirmDraftChange::Update { fields }
                }
                "draft_delete" => ConfirmDraftChange::Delete,
                "draft_attachments" => ConfirmDraftChange::AttachmentAdded {
                    file_name: clip(&added_file_name(arguments), MAX_SUBJECT_CHARS),
                },
                _ => return Err(AppError::validation("tool")),
            };
            let action = match draft.origin {
                DraftOrigin::Ai => ConfirmAction::AiDraft,
                DraftOrigin::User | DraftOrigin::Mcp => ConfirmAction::UserDraft,
            };
            (
                action,
                ConfirmationDetails::Draft {
                    subject: clip(&draft.subject, MAX_SUBJECT_CHARS),
                    origin: draft.origin,
                    change,
                    to: Vec::new(),
                    cc: Vec::new(),
                    bcc: Vec::new(),
                },
            )
        }
        "rules_upsert" => (
            ConfirmAction::Rule,
            rule_upsert_details(core, grant, arguments)?,
        ),
        "rules_delete" => (
            ConfirmAction::Rule,
            rule_existing_details(core, grant, arguments, ConfirmRuleChange::Delete)?,
        ),
        "rules_run" => (
            ConfirmAction::Rule,
            rule_existing_details(core, grant, arguments, ConfirmRuleChange::Run)?,
        ),
        "categories_upsert" => (
            ConfirmAction::Category,
            category_upsert_details(core, grant, arguments)?,
        ),
        "templates_save" => {
            let (details, tmpl_pinned) = template_save_details(core, grant, arguments)?;
            pinned = tmpl_pinned;
            (ConfirmAction::Template, details)
        }
        _ => return Err(AppError::new(ErrorCode::Internal)),
    };
    Ok((
        ConfirmationRequest {
            action,
            tool: tool.to_owned(),
            details,
        },
        pinned,
    ))
}

/// The name the file will carry: `fileName`, else the path's last part.
fn added_file_name(arguments: &Value) -> String {
    str_arg(arguments, "fileName")
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            str_arg(arguments, "filePath")
                .and_then(|path| Path::new(path).file_name())
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

fn outbox_details(item: crate::OutboxItem, retry: bool) -> ConfirmationDetails {
    ConfirmationDetails::Outbox {
        retry,
        sender_address: item.sender_email_address,
        subject: clip(&item.subject, MAX_SUBJECT_CHARS),
        recipients: item.recipients,
        recipient_count: item.recipient_count,
    }
}

fn send_details(
    core: &MailxCore,
    grant: &Grant,
    arguments: &Value,
    seen: &HashSet<String>,
) -> Result<ConfirmationDetails, AppError> {
    let draft = scoped_draft(core, grant, arguments)?;
    let identity = core
        .account_identities()?
        .into_iter()
        .find(|account| account.id == draft.account_id)
        .ok_or_else(not_found)?;
    let addresses: Vec<String> = {
        let mut all: Vec<String> = draft
            .to
            .iter()
            .chain(&draft.cc)
            .chain(&draft.bcc)
            .map(|recipient| recipient.address.trim().to_lowercase())
            .collect();
        all.sort();
        all.dedup();
        all
    };
    let known: HashSet<String> = core
        .known_correspondents(&draft.account_id, &addresses)?
        .into_iter()
        .collect();
    let mut warnings = Vec::new();
    if addresses.iter().any(|address| !known.contains(address)) {
        warnings.push(ConfirmWarning::NewRecipient);
    }
    if addresses.iter().any(|address| !seen.contains(address)) {
        warnings.push(ConfirmWarning::NotInConversation);
    }
    let attachments: Vec<ConfirmAttachment> = draft
        .attachments
        .iter()
        .filter(|attachment| !attachment.inline)
        .map(|attachment| ConfirmAttachment {
            file_name: clip(&attachment.file_name, MAX_SUBJECT_CHARS),
            size: attachment.size,
        })
        .collect();
    if !attachments.is_empty() {
        warnings.push(ConfirmWarning::HasAttachments);
    }
    let scheduled_at = match str_arg(arguments, "scheduledAt")
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => Some(crate::accounts::outbox::validate_scheduled_at(
            value,
            chrono::Utc::now(),
        )?),
        None => None,
    };
    Ok(ConfirmationDetails::Send {
        account_name: identity.display_name,
        account_address: identity.email_address,
        to: draft.to,
        cc: draft.cc,
        bcc: draft.bcc,
        subject: clip(&draft.subject, MAX_SUBJECT_CHARS),
        body_preview: clip(draft.body_text.trim(), BODY_PREVIEW_CHARS),
        attachments,
        warnings,
        scheduled_at,
    })
}

fn archive_category_details(
    core: &MailxCore,
    grant: &Grant,
    arguments: &Value,
) -> Result<(ConfirmationDetails, crate::tools::context::PinnedApproval), AppError> {
    let category_raw = arguments
        .get("category")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::validation("category"))?;
    if arguments.get("emailIds").is_some_and(|v| !v.is_null()) {
        return Err(AppError::validation("emailIds"));
    }
    if arguments.get("archive").and_then(Value::as_bool) != Some(true) {
        return Err(AppError::validation("archive"));
    }
    let account_id = match arguments.get("accountId") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.as_str()),
        Some(_) => return Err(AppError::validation("accountId")),
    };
    let unread_only = match arguments.get("unreadOnly") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(AppError::validation("unreadOnly")),
    };
    let (cat, items, capped) = organize_tools::query_category_archive_candidates(
        core,
        grant,
        category_raw,
        account_id,
        unread_only,
    )
    .map_err(tool_error_to_app)?;
    let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
    let email_ids: Vec<String> = items.iter().map(|m| m.id.clone()).collect();
    let subjects = items
        .iter()
        .take(MAX_SUBJECTS)
        .map(|m| clip(&m.subject, MAX_SUBJECT_CHARS))
        .collect();
    Ok((
        ConfirmationDetails::Organize {
            change: OrganizeChange::ArchiveCategory {
                category_name: clip(
                    &organize_tools::category_display_name(&cat),
                    MAX_SUBJECT_CHARS,
                ),
                category_id: cat.id,
                capped,
            },
            count,
            subjects,
        },
        crate::tools::context::PinnedApproval::ArchiveCategory { email_ids, capped },
    ))
}

fn organize_details(
    core: &MailxCore,
    grant: &Grant,
    tool: &str,
    arguments: &Value,
) -> Result<ConfirmationDetails, AppError> {
    let change = match tool {
        // Category mode is handled by `archive_category_details` in `build_with_pinned`.
        "mail_archive" => match arguments
            .get("archive")
            .and_then(serde_json::Value::as_bool)
        {
            Some(false) => OrganizeChange::Unarchive,
            _ => OrganizeChange::Archive,
        },
        "mail_set_category" => {
            let (category_id, category_name) = match arguments.get("category") {
                None | Some(Value::Null) => (None, None),
                Some(Value::String(raw)) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty()
                        || trimmed.chars().count() > 64
                        || trimmed.chars().any(char::is_control)
                    {
                        return Err(AppError::validation("category"));
                    }
                    let cat = core
                        .find_mail_category_by_id_or_name(trimmed)?
                        .filter(|c| c.enabled)
                        .ok_or_else(|| AppError::validation("category"))?;
                    let name = clip(
                        &organize_tools::category_display_name(&cat),
                        MAX_SUBJECT_CHARS,
                    );
                    (Some(cat.id), Some(name))
                }
                Some(_) => return Err(AppError::validation("category")),
            };
            OrganizeChange::SetCategory {
                category_id,
                category_name,
            }
        }
        "mail_set_aside" => match arguments
            .get("setAside")
            .and_then(serde_json::Value::as_bool)
        {
            Some(false) => OrganizeChange::UnsetAside,
            _ => OrganizeChange::SetAside,
        },
        "mail_tags" => {
            let resolve_labels = |key: &str| -> Vec<String> {
                arguments
                    .get(key)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .take(20)
                    .map(|raw| {
                        core.find_mail_tag_by_id_or_name(raw)
                            .ok()
                            .flatten()
                            .map_or_else(|| clip(raw, crate::MAX_TAG_NAME_CHARS), |tag| tag.name)
                    })
                    .collect()
            };
            OrganizeChange::Tags {
                add: resolve_labels("addTags"),
                remove: resolve_labels("removeTags"),
            }
        }
        "mail_snooze" => {
            let until = match arguments.get("snoozedUntil") {
                None | Some(Value::Null) => None,
                Some(Value::String(raw)) => Some(
                    reminder_tools::validate_future_rfc3339(raw, "snoozedUntil")
                        .map_err(|_| AppError::validation("snoozedUntil"))?,
                ),
                Some(_) => return Err(AppError::validation("snoozedUntil")),
            };
            OrganizeChange::Snooze { until }
        }
        "mail_watch_reply" => {
            let due_at = match arguments.get("dueAt") {
                None | Some(Value::Null) => None,
                Some(Value::String(raw)) => Some(
                    reminder_tools::validate_future_rfc3339(raw, "dueAt")
                        .map_err(|_| AppError::validation("dueAt"))?,
                ),
                Some(_) => return Err(AppError::validation("dueAt")),
            };
            OrganizeChange::WatchReply { due_at }
        }
        "reminders_dismiss" => OrganizeChange::DismissReminders,
        "action_item_set_status" => {
            let status = str_arg(arguments, "status")
                .and_then(ActionItemStatus::from_db)
                .ok_or_else(|| AppError::validation("status"))?;
            let items = arguments
                .get("items")
                .and_then(Value::as_array)
                .ok_or_else(|| AppError::validation("items"))?;
            if items.is_empty() || items.len() > reminder_tools::MAX_ACTION_ITEM_BATCH {
                return Err(AppError::validation("items"));
            }
            let mut count = 0u32;
            let mut item_count = 0u32;
            let mut subjects = Vec::new();
            let mut seen_emails = HashSet::new();
            let mut seen_pairs = HashSet::new();
            for entry in items {
                let Some(email_id) = entry.get("emailId").and_then(Value::as_str) else {
                    continue;
                };
                let Some(item_id) = entry.get("itemId").and_then(Value::as_str) else {
                    continue;
                };
                if !seen_pairs.insert((email_id, item_id)) {
                    continue;
                }
                let Ok(mail) = core.email_summary(email_id) else {
                    continue;
                };
                if !grant.accounts.permits(&mail.account_id) {
                    continue;
                }
                item_count = item_count.saturating_add(1);
                if seen_emails.insert(email_id) {
                    count = count.saturating_add(1);
                    if subjects.len() < MAX_SUBJECTS {
                        subjects.push(clip(&mail.subject, MAX_SUBJECT_CHARS));
                    }
                }
            }
            return Ok(ConfirmationDetails::Organize {
                change: OrganizeChange::ActionItemStatus { status, item_count },
                count,
                subjects,
            });
        }
        "mail_move" => {
            let target_folder_id = str_arg(arguments, "targetFolderId")
                .ok_or_else(|| AppError::validation("targetFolderId"))?;
            if target_folder_id.is_empty()
                || target_folder_id.chars().count() > 128
                || target_folder_id.chars().any(char::is_control)
            {
                return Err(AppError::validation("targetFolderId"));
            }
            let explicit_account_id = match arguments.get("accountId") {
                None | Some(Value::Null) => None,
                Some(Value::String(id)) => {
                    if id.is_empty() || id.chars().count() > 128 || id.chars().any(char::is_control)
                    {
                        return Err(AppError::validation("accountId"));
                    }
                    Some(id.as_str())
                }
                Some(_) => return Err(AppError::validation("accountId")),
            };
            let source_folder_id = match arguments.get("sourceFolderId") {
                None | Some(Value::Null) => None,
                Some(Value::String(id)) => {
                    if id.is_empty() || id.chars().count() > 128 || id.chars().any(char::is_control)
                    {
                        return Err(AppError::validation("sourceFolderId"));
                    }
                    Some(id.as_str())
                }
                Some(_) => return Err(AppError::validation("sourceFolderId")),
            };
            if let Some(explicit) = explicit_account_id
                && !grant.accounts.permits(explicit)
            {
                return Err(not_found());
            }
            let target_loc = core.folder_location(target_folder_id)?;
            if !grant.accounts.permits(&target_loc.account_id) {
                return Err(not_found());
            }
            if let Some(explicit) = explicit_account_id
                && explicit != target_loc.account_id
            {
                return Err(not_found());
            }
            let account_id = target_loc.account_id.as_str();
            if source_folder_id == Some(target_folder_id) {
                return Err(AppError::validation("targetFolderId"));
            }
            let ids = arguments
                .get("emailIds")
                .and_then(Value::as_array)
                .ok_or_else(|| AppError::validation("emailIds"))?;
            if ids.is_empty() || ids.len() > organize_tools::MAX_ORGANIZE_BATCH {
                return Err(AppError::validation("emailIds"));
            }
            let backend = core.account_backend(account_id)?;
            let folders = core.mail_folders_light(account_id)?;
            let target_meta = folders
                .iter()
                .find(|f| f.id == target_folder_id)
                .ok_or_else(not_found)?;
            let is_filing_target = |f: &crate::Folder| {
                f.selectable
                    && !f.virtual_summary
                    && matches!(
                        f.role,
                        FolderRole::Inbox | FolderRole::Archive | FolderRole::Other
                    )
            };
            let is_tool_source = |f: &crate::Folder| {
                f.selectable
                    && !f.virtual_summary
                    && matches!(
                        f.role,
                        FolderRole::Inbox
                            | FolderRole::Archive
                            | FolderRole::Other
                            | FolderRole::Trash
                    )
            };
            if !is_filing_target(target_meta) {
                return Err(AppError::validation("input"));
            }
            if let Some(sid) = source_folder_id {
                let source_meta = folders.iter().find(|f| f.id == sid).ok_or_else(not_found)?;
                if !is_tool_source(source_meta) {
                    return Err(AppError::validation("input"));
                }
            }
            if target_meta.origin == FolderOrigin::Local {
                if !matches!(backend, MailBackend::Local | MailBackend::Pop3) {
                    return Err(AppError::validation("targetFolderId"));
                }
            } else if matches!(backend, MailBackend::Local | MailBackend::Pop3) {
                return Err(AppError::validation("targetFolderId"));
            }
            let target_folder =
                folder_display_path(&folders, target_folder_id).ok_or_else(not_found)?;
            let (account_name, account_address) = scope_account_info(core, Some(account_id));
            let mut count = 0u32;
            let mut subjects = Vec::new();
            let mut seen_ids = HashSet::with_capacity(ids.len());
            let mut distinct_sources: Vec<String> = Vec::new();
            for value in ids {
                let Some(id) = value.as_str() else {
                    return Err(AppError::validation("emailIds"));
                };
                if id.is_empty()
                    || id.chars().count() > 128
                    || id.chars().any(char::is_control)
                    || id.starts_with("local-sent:")
                    || !seen_ids.insert(id)
                {
                    return Err(AppError::validation("emailIds"));
                }
                let mail = core.email_summary(id)?;
                if mail.account_id != account_id || !grant.accounts.permits(&mail.account_id) {
                    return Err(not_found());
                }
                if mail.folder_id == target_folder_id {
                    return Err(AppError::validation("targetFolderId"));
                }
                if let Some(sid) = source_folder_id {
                    if mail.folder_id != sid {
                        return Err(AppError::validation("emailIds"));
                    }
                } else {
                    let src_meta = folders
                        .iter()
                        .find(|f| f.id == mail.folder_id)
                        .ok_or_else(not_found)?;
                    if !is_tool_source(src_meta) {
                        return Err(AppError::validation("input"));
                    }
                }
                if !distinct_sources
                    .iter()
                    .any(|existing| existing == &mail.folder_id)
                {
                    distinct_sources.push(mail.folder_id.clone());
                }
                count = count.saturating_add(1);
                if subjects.len() < MAX_SUBJECTS {
                    subjects.push(clip(&mail.subject, MAX_SUBJECT_CHARS));
                }
            }
            let source_folder = if let Some(sid) = source_folder_id {
                folder_display_path(&folders, sid).ok_or_else(not_found)?
            } else {
                distinct_sources
                    .iter()
                    .filter_map(|fid| folder_display_path(&folders, fid))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Ok(ConfirmationDetails::Organize {
                change: OrganizeChange::Move {
                    account_name,
                    account_address: account_address.unwrap_or_default(),
                    source_folder: clip(&source_folder, MAX_SUBJECT_CHARS),
                    target_folder: clip(&target_folder, MAX_SUBJECT_CHARS),
                },
                count,
                subjects,
            });
        }
        "mail_folder_create" => {
            let account_id =
                str_arg(arguments, "accountId").ok_or_else(|| AppError::validation("accountId"))?;
            if account_id.is_empty()
                || account_id.chars().count() > 128
                || account_id.chars().any(char::is_control)
            {
                return Err(AppError::validation("accountId"));
            }
            if !grant.accounts.permits(account_id) {
                return Err(not_found());
            }
            let raw_name = str_arg(arguments, "name")
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty() && s.chars().count() <= 255 && !s.chars().any(char::is_control)
                })
                .ok_or_else(|| AppError::validation("name"))?;
            let backend = core.account_backend(account_id)?;
            if backend == MailBackend::Pop3 {
                return Err(AppError::validation("accountId"));
            }
            let parent_id = match arguments.get("parentId") {
                None | Some(Value::Null) => None,
                Some(Value::String(pid)) => {
                    if pid.is_empty()
                        || pid.chars().count() > 128
                        || pid.chars().any(char::is_control)
                    {
                        return Err(AppError::validation("parentId"));
                    }
                    Some(pid.as_str())
                }
                Some(_) => return Err(AppError::validation("parentId")),
            };
            let (account_name, account_address_opt) = scope_account_info(core, Some(account_id));
            if account_name.is_none() && account_address_opt.is_none() {
                return Err(not_found());
            }
            let folders = core.mail_folders_light(account_id)?;
            let is_local = backend == MailBackend::Local;
            let clean_name = if is_local {
                let cleaned = validate_folder_segment_name(raw_name, None)
                    .map_err(|_| AppError::validation("name"))?;
                if let Some(pid) = parent_id {
                    let parent = folders.iter().find(|f| f.id == pid).ok_or_else(not_found)?;
                    if parent.origin != FolderOrigin::Local
                        || !parent.selectable
                        || parent.no_inferiors
                        || parent.role == FolderRole::Trash
                    {
                        return Err(AppError::validation("parentId"));
                    }
                }
                if folders.iter().any(|f| {
                    f.origin == FolderOrigin::Local
                        && f.parent_id.as_deref() == parent_id
                        && f.name.eq_ignore_ascii_case(&cleaned)
                }) {
                    return Err(AppError::validation("name"));
                }
                cleaned
            } else {
                let plan = core
                    .prepare_remote_folder_create_check(account_id, raw_name, parent_id)
                    .map_err(|error| match error.code {
                        ErrorCode::NotFound => not_found(),
                        ErrorCode::Unsupported
                        | ErrorCode::FolderAlreadyExists
                        | ErrorCode::Validation => AppError::validation("input"),
                        _ => error,
                    })?;
                plan.display_name
            };
            let parent_folder = match parent_id {
                None => None,
                Some(pid) => {
                    let path = folder_display_path(&folders, pid).ok_or_else(not_found)?;
                    Some(clip(&path, MAX_SUBJECT_CHARS))
                }
            };
            let account_address = account_address_opt.unwrap_or_default();
            return Ok(ConfirmationDetails::Organize {
                change: OrganizeChange::CreateFolder {
                    account_name,
                    account_address,
                    parent_folder,
                    folder_name: clip(&clean_name, MAX_SUBJECT_CHARS),
                    is_local,
                },
                count: 0,
                subjects: Vec::new(),
            });
        }
        "mail_save_to_local" => {
            let target_folder_id = str_arg(arguments, "targetFolderId")
                .ok_or_else(|| AppError::validation("targetFolderId"))?;
            if target_folder_id.is_empty()
                || target_folder_id.chars().count() > 128
                || target_folder_id.chars().any(char::is_control)
            {
                return Err(AppError::validation("targetFolderId"));
            }
            let ids = arguments
                .get("emailIds")
                .and_then(Value::as_array)
                .ok_or_else(|| AppError::validation("emailIds"))?;
            if ids.is_empty() || ids.len() > organize_tools::MAX_SAVE_TO_LOCAL_BATCH {
                return Err(AppError::validation("emailIds"));
            }
            let mut validated_ids = Vec::with_capacity(ids.len());
            let mut seen_ids = HashSet::with_capacity(ids.len());
            for value in ids {
                let Some(id) = value.as_str() else {
                    return Err(AppError::validation("emailIds"));
                };
                if id.is_empty()
                    || id.chars().count() > 128
                    || id.chars().any(char::is_control)
                    || id.starts_with("local-sent:")
                    || !seen_ids.insert(id)
                {
                    return Err(AppError::validation("emailIds"));
                }
                validated_ids.push(id);
            }
            // Scope-check target folder's owning account BEFORE checking
            // origin/role so an out-of-scope folder id never acts as an
            // existence or role oracle.
            let target = core.folder_location(target_folder_id)?;
            if !grant.accounts.permits(&target.account_id) {
                return Err(not_found());
            }
            if target.origin != FolderOrigin::Local
                || !target.selectable
                || target.role != FolderRole::Other
            {
                return Err(AppError::validation("targetFolderId"));
            }
            let folders = core.mail_folders_light(&target.account_id)?;
            let target_folder =
                folder_display_path(&folders, target_folder_id).ok_or_else(not_found)?;
            let mut count = 0u32;
            let mut subjects = Vec::new();
            for id in validated_ids {
                let mail = core.email_summary(id)?;
                if !grant.accounts.permits(&mail.account_id) {
                    return Err(not_found());
                }
                if mail.account_id == target.account_id {
                    return Err(AppError::validation("emailIds"));
                }
                count = count.saturating_add(1);
                if subjects.len() < MAX_SUBJECTS {
                    subjects.push(clip(&mail.subject, MAX_SUBJECT_CHARS));
                }
            }
            return Ok(ConfirmationDetails::Organize {
                change: OrganizeChange::SaveToLocal {
                    target_folder: clip(&target_folder, MAX_SUBJECT_CHARS),
                },
                count,
                subjects,
            });
        }
        "accounts_refresh_sync" => OrganizeChange::Refresh,
        _ => OrganizeChange::Flags {
            is_read: arguments.get("isRead").and_then(Value::as_bool),
            is_starred: arguments.get("isStarred").and_then(Value::as_bool),
        },
    };
    let mut count = 0u32;
    let mut subjects = Vec::new();
    if tool == "reminders_dismiss" {
        let rids = arguments.get("reminderIds").and_then(Value::as_array);
        let eids = arguments.get("emailIds").and_then(Value::as_array);
        let total = rids
            .map_or(0, Vec::len)
            .saturating_add(eids.map_or(0, Vec::len));
        if total == 0 || total > reminder_tools::MAX_REMINDER_BATCH {
            return Err(AppError::validation("input"));
        }
        let mut seen_reminders = HashSet::new();
        if let Some(rids) = rids {
            for id in rids.iter().filter_map(Value::as_str) {
                if !seen_reminders.insert(id.to_owned()) {
                    continue;
                }
                let Ok(Some((acct, subject))) = core.resolve_tool_reminder_subject(id) else {
                    continue;
                };
                if !grant.accounts.permits(&acct) {
                    continue;
                }
                count = count.saturating_add(1);
                if subjects.len() < MAX_SUBJECTS {
                    subjects.push(clip(&subject, MAX_SUBJECT_CHARS));
                }
            }
        }
        let mut seen_emails = HashSet::new();
        if let Some(eids) = eids {
            for id in eids.iter().filter_map(Value::as_str) {
                if !seen_emails.insert(id.to_owned()) {
                    continue;
                }
                let Ok((acct, subject)) = core.watchable_email_account_id(id) else {
                    continue;
                };
                if !grant.accounts.permits(&acct) {
                    continue;
                }
                count = count.saturating_add(1);
                if subjects.len() < MAX_SUBJECTS {
                    subjects.push(clip(
                        subject.as_deref().unwrap_or_default(),
                        MAX_SUBJECT_CHARS,
                    ));
                }
            }
        }
    } else if tool == "mail_watch_reply" {
        let ids = arguments
            .get("emailIds")
            .and_then(Value::as_array)
            .ok_or_else(|| AppError::validation("emailIds"))?;
        for id in ids.iter().filter_map(Value::as_str).take(50) {
            let Ok((acct, subject)) = core.watchable_email_account_id(id) else {
                continue;
            };
            if !grant.accounts.permits(&acct) {
                continue;
            }
            count = count.saturating_add(1);
            if subjects.len() < MAX_SUBJECTS {
                subjects.push(clip(
                    subject.as_deref().unwrap_or_default(),
                    MAX_SUBJECT_CHARS,
                ));
            }
        }
    } else if tool != "accounts_refresh_sync" {
        let ids = arguments
            .get("emailIds")
            .and_then(Value::as_array)
            .ok_or_else(|| AppError::validation("emailIds"))?;
        // The tools take at most 50 ids; anything longer fails there.
        for id in ids.iter().filter_map(Value::as_str).take(50) {
            let Ok(mail) = core.email_summary(id) else {
                continue;
            };
            if !grant.accounts.permits(&mail.account_id) {
                continue;
            }
            count += 1;
            if subjects.len() < MAX_SUBJECTS {
                subjects.push(clip(&mail.subject, MAX_SUBJECT_CHARS));
            }
        }
    }
    Ok(ConfirmationDetails::Organize {
        change,
        count,
        subjects,
    })
}

fn folder_display_path(folders: &[crate::Folder], folder_id: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    let mut current = folder_id;
    let mut depth = 0usize;
    while depth < 16 {
        let Some(folder) = folders.iter().find(|f| f.id == current) else {
            if depth == 0 {
                return None;
            }
            break;
        };
        parts.push(folder.name.as_str());
        match folder.parent_id.as_deref() {
            Some(parent_id) => {
                current = parent_id;
                depth += 1;
            }
            None => break,
        }
    }
    parts.reverse();
    Some(parts.join(" / "))
}

fn scope_account_info(
    core: &MailxCore,
    account_id: Option<&str>,
) -> (Option<String>, Option<String>) {
    let Some(acct_id) = account_id else {
        return (None, None);
    };
    let Ok(identities) = core.account_identities() else {
        return (None, None);
    };
    let Some(found) = identities.into_iter().find(|item| item.id == acct_id) else {
        return (None, None);
    };
    let name = found.display_name.trim().to_owned();
    (
        (!name.is_empty()).then_some(name),
        Some(found.email_address),
    )
}

fn rule_warnings(
    actions: &ConfirmRuleActions,
    touches_global: bool,
    has_excluded_accounts: bool,
    change: ConfirmRuleChange,
) -> Vec<ConfirmRuleWarning> {
    let mut warnings = Vec::new();
    if change != ConfirmRuleChange::Delete {
        if actions.move_to_trash {
            warnings.push(ConfirmRuleWarning::MoveToTrash);
        }
        if actions.mute_notification {
            warnings.push(ConfirmRuleWarning::MuteNotification);
        }
        if actions.skip_inbox {
            warnings.push(ConfirmRuleWarning::SkipInbox);
        }
    }
    if touches_global && change != ConfirmRuleChange::Run {
        if has_excluded_accounts {
            warnings.push(ConfirmRuleWarning::GlobalAffectsExcludedAccounts);
        } else {
            warnings.push(ConfirmRuleWarning::GlobalAllAccounts);
        }
    }
    warnings
}

fn rule_upsert_details(
    core: &MailxCore,
    grant: &Grant,
    arguments: &Value,
) -> Result<ConfirmationDetails, AppError> {
    let input: rule_tools::UpsertRuleInput =
        serde_json::from_value(arguments.clone()).map_err(|_| AppError::validation("request"))?;
    let prepared = rule_tools::prepare_rule_upsert(core, grant, false, &input, false).map_err(
        |err| match err.code {
            crate::tools::ToolErrorCode::NotFound => AppError::new(ErrorCode::NotFound),
            crate::tools::ToolErrorCode::NotPermitted => AppError::new(ErrorCode::Forbidden),
            crate::tools::ToolErrorCode::InvalidInput => AppError::validation("request"),
            _ => AppError::new(ErrorCode::Internal),
        },
    )?;
    let change = if prepared.existing.is_some() {
        ConfirmRuleChange::Update
    } else {
        ConfirmRuleChange::Create
    };
    let scoped = rule_tools::scoped_accounts_for(&grant.accounts);
    let preview = core.preview_mail_rule_scoped(
        &RunMailRuleRequest {
            rule_id: None,
            draft: Some(prepared.preview_draft()),
            include_archived: false,
        },
        scoped.as_deref(),
    )?;
    let (scope_account_name, scope_account_address) =
        scope_account_info(core, prepared.account_id.as_deref());
    let actions = ConfirmRuleActions {
        tag_names: prepared.existing_tag_names,
        new_tag_names: prepared.new_tag_names,
        skip_inbox: prepared.skip_inbox,
        folder_name: prepared.move_to_folder_name,
        mark_read: prepared.mark_read,
        mark_starred: prepared.mark_starred,
        mute_notification: prepared.mute_notification,
        move_to_trash: prepared.move_to_trash,
        category_id: prepared.set_category,
        category_name: prepared.set_category_name,
        stop_processing: prepared.stop_processing,
    };
    let touches_global = prepared.account_id.is_none()
        || prepared
            .existing
            .as_ref()
            .is_some_and(|r| r.account_id.is_none());
    let has_excluded = matches!(grant.accounts, crate::tools::AccountScope::Only(_));
    let warnings = rule_warnings(&actions, touches_global, has_excluded, change);
    Ok(ConfirmationDetails::Rule {
        change,
        rule_name: clip(&prepared.name, MAX_SUBJECT_CHARS),
        scope_account_name,
        scope_account_address,
        match_mode: Some(prepared.match_mode),
        conditions: prepared.conditions,
        actions,
        preview_matched: preview.total_matched,
        preview_actionable: preview.actionable_count,
        preview_capped: preview.capped,
        preview_subjects: preview
            .samples
            .into_iter()
            .take(MAX_SUBJECTS)
            .map(|sample| clip(&sample.subject, MAX_SUBJECT_CHARS))
            .collect(),
        can_run_now: preview.actionable_count > 0,
        warnings,
    })
}

fn rule_existing_details(
    core: &MailxCore,
    grant: &Grant,
    arguments: &Value,
    change: ConfirmRuleChange,
) -> Result<ConfirmationDetails, AppError> {
    let id = str_arg(arguments, "ruleId")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::validation("ruleId"))?;
    let rule =
        rule_tools::find_visible_rule(core, &grant.accounts, id).map_err(|err| match err.code {
            crate::tools::ToolErrorCode::NotFound => not_found(),
            crate::tools::ToolErrorCode::InvalidInput => AppError::validation("ruleId"),
            crate::tools::ToolErrorCode::NotPermitted => AppError::new(ErrorCode::Forbidden),
            _ => AppError::new(ErrorCode::Internal),
        })?;
    let scoped = rule_tools::scoped_accounts_for(&grant.accounts);
    let tags_by_id: std::collections::HashMap<String, String> = core
        .list_mail_tags_for_accounts(scoped.as_deref())?
        .into_iter()
        .map(|t| (t.id, t.name))
        .collect();
    let tag_names = rule
        .actions
        .tag_ids
        .iter()
        .filter_map(|tid| tags_by_id.get(tid).cloned())
        .collect();
    let category_name = rule.actions.set_category.as_ref().and_then(|cat| {
        core.find_mail_category_by_id_or_name(cat.as_str())
            .ok()
            .flatten()
            .map(|c| {
                if c.is_builtin && c.name.trim().is_empty() {
                    match c.id.as_str() {
                        "personal" => "Personal".to_owned(),
                        "notifications" => "Notifications".to_owned(),
                        "newsletters" => "Newsletters".to_owned(),
                        _ => c.id.0,
                    }
                } else {
                    c.name
                }
            })
    });
    let folder_name = rule_tools::resolve_folder_name(core, &rule);
    let (scope_account_name, scope_account_address) =
        scope_account_info(core, rule.account_id.as_deref());
    let actions = ConfirmRuleActions {
        tag_names,
        new_tag_names: Vec::new(),
        skip_inbox: rule.actions.skip_inbox,
        folder_name,
        mark_read: rule.actions.mark_read,
        mark_starred: rule.actions.mark_starred,
        mute_notification: rule.actions.mute_notification,
        move_to_trash: rule.actions.move_to_trash,
        category_id: rule.actions.set_category.clone(),
        category_name,
        stop_processing: rule.stop_processing,
    };
    let (preview_matched, preview_actionable, preview_capped, preview_subjects) =
        if change == ConfirmRuleChange::Run {
            let include_archived = arguments
                .get("includeArchived")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let preview = core.preview_mail_rule_scoped(
                &RunMailRuleRequest {
                    rule_id: Some(rule.id.clone()),
                    draft: None,
                    include_archived,
                },
                scoped.as_deref(),
            )?;
            (
                preview.total_matched,
                preview.actionable_count,
                preview.capped,
                preview
                    .samples
                    .into_iter()
                    .take(MAX_SUBJECTS)
                    .map(|sample| clip(&sample.subject, MAX_SUBJECT_CHARS))
                    .collect(),
            )
        } else {
            (0, 0, false, Vec::new())
        };
    let has_excluded = matches!(grant.accounts, crate::tools::AccountScope::Only(_));
    let warnings = rule_warnings(&actions, rule.account_id.is_none(), has_excluded, change);
    Ok(ConfirmationDetails::Rule {
        change,
        rule_name: clip(&rule.name, MAX_SUBJECT_CHARS),
        scope_account_name,
        scope_account_address,
        match_mode: Some(rule.match_mode),
        conditions: rule.conditions,
        actions,
        preview_matched,
        preview_actionable,
        preview_capped,
        preview_subjects,
        can_run_now: false,
        warnings,
    })
}

fn tool_error_to_app(err: crate::tools::ToolError) -> AppError {
    match err.code {
        crate::tools::ToolErrorCode::NotFound => AppError::new(ErrorCode::NotFound),
        crate::tools::ToolErrorCode::NotPermitted => AppError::new(ErrorCode::Forbidden),
        crate::tools::ToolErrorCode::InvalidInput => AppError::validation("request"),
        crate::tools::ToolErrorCode::Conflict => AppError::new(ErrorCode::Conflict),
        _ => AppError::new(ErrorCode::Internal),
    }
}

fn category_upsert_details(
    core: &MailxCore,
    grant: &Grant,
    arguments: &Value,
) -> Result<ConfirmationDetails, AppError> {
    let input: organize_tools::UpsertCategoryInput =
        serde_json::from_value(arguments.clone()).map_err(|_| AppError::validation("request"))?;
    let prepared = organize_tools::prepare_category_upsert(core, grant, false, &input)
        .map_err(tool_error_to_app)?;
    let change = if prepared.existing.is_some() {
        ConfirmCategoryChange::Update
    } else {
        ConfirmCategoryChange::Create
    };
    let mut warnings = Vec::new();
    if prepared.mute_notifications {
        warnings.push(ConfirmCategoryWarning::MuteNotification);
    }
    if prepared.fold_in_focused && prepared.effective_auto_rule.is_some() {
        warnings.push(ConfirmCategoryWarning::FoldInFocused);
    }
    if !prepared.enabled {
        warnings.push(ConfirmCategoryWarning::DisablesCategory);
    }
    if prepared.affects_excluded_accounts {
        warnings.push(ConfirmCategoryWarning::GlobalAffectsExcludedAccounts);
    }
    let (auto_rule_senders, auto_rule_keywords, scope_accounts) = match prepared.effective_auto_rule
    {
        Some(rule) => {
            let accounts = rule
                .account_ids
                .iter()
                .map(|aid| match scope_account_info(core, Some(aid)) {
                    (Some(name), Some(addr)) => format!("{name} <{addr}>"),
                    (None, Some(addr)) => addr,
                    _ => aid.clone(),
                })
                .collect();
            (rule.senders_and_domains, rule.subject_keywords, accounts)
        }
        None => (Vec::new(), Vec::new(), Vec::new()),
    };
    Ok(ConfirmationDetails::Category {
        change,
        category_id: prepared.existing.map(|c| c.id),
        name: clip(&prepared.name, MAX_SUBJECT_CHARS),
        icon: prepared.icon,
        color: prepared.color,
        enabled: prepared.enabled,
        fold_in_focused: prepared.fold_in_focused,
        mute_notifications: prepared.mute_notifications,
        auto_rule_senders,
        auto_rule_keywords,
        scope_accounts,
        warnings,
    })
}

fn format_mail_addresses(list: &[crate::MailAddress]) -> Vec<String> {
    list.iter()
        .take(50)
        .map(|entry| {
            let addr = entry.address.trim();
            match entry
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
                Some(name) => clip(&format!("{name} <{addr}>"), MAX_SUBJECT_CHARS),
                None => clip(addr, MAX_SUBJECT_CHARS),
            }
        })
        .collect()
}

fn template_save_details(
    core: &MailxCore,
    grant: &Grant,
    arguments: &Value,
) -> Result<
    (
        ConfirmationDetails,
        Option<crate::tools::context::PinnedApproval>,
    ),
    AppError,
> {
    let input: draft_tools::SaveTemplateInput =
        serde_json::from_value(arguments.clone()).map_err(|_| AppError::validation("request"))?;
    let prepared =
        draft_tools::prepare_template_save(core, grant, false, input).map_err(tool_error_to_app)?;
    match prepared {
        draft_tools::PreparedTemplateSaveKind::FromDraft {
            request,
            draft_revision,
            source_draft_subject,
            preview_subject,
            to,
            cc,
            bcc,
            variables,
            body_preview,
        } => Ok((
            ConfirmationDetails::Template {
                change: ConfirmTemplateChange::FromDraft,
                name: clip(&request.name, MAX_SUBJECT_CHARS),
                subject: clip(&preview_subject, MAX_SUBJECT_CHARS),
                to: format_mail_addresses(&to),
                cc: format_mail_addresses(&cc),
                bcc: format_mail_addresses(&bcc),
                variables,
                body_preview: clip(&body_preview, BODY_PREVIEW_CHARS),
                source_draft_subject: Some(clip(&source_draft_subject, MAX_SUBJECT_CHARS)),
            },
            Some(crate::tools::context::PinnedApproval::TemplateFromDraft {
                draft_id: request.draft_id,
                revision: draft_revision,
            }),
        )),
        draft_tools::PreparedTemplateSaveKind::Direct {
            request,
            is_update,
            variables,
            body_preview,
        } => Ok((
            ConfirmationDetails::Template {
                change: if is_update {
                    ConfirmTemplateChange::Update
                } else {
                    ConfirmTemplateChange::Create
                },
                name: clip(&request.name, MAX_SUBJECT_CHARS),
                subject: clip(&request.subject, MAX_SUBJECT_CHARS),
                to: format_mail_addresses(&request.to),
                cc: format_mail_addresses(&request.cc),
                bcc: format_mail_addresses(&request.bcc),
                variables,
                body_preview: clip(&body_preview, BODY_PREVIEW_CHARS),
                source_draft_subject: None,
            },
            None,
        )),
    }
}
