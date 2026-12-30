//! Builds what the user is asked to confirm. Everything shown comes from the
//! core's current data (the draft, the queue item, the emails), looked up
//! under the run's grant; the model's arguments only say which records. This
//! blocks on storage, so it runs on a blocking thread.
use std::{collections::HashSet, path::Path};

use serde_json::Value;

use super::types::{
    ConfirmAction, ConfirmAttachment, ConfirmDraftChange, ConfirmRuleActions, ConfirmRuleChange,
    ConfirmRuleWarning, ConfirmWarning, ConfirmationDetails, ConfirmationRequest, OrganizeChange,
};
use crate::{
    AppError, DraftOrigin, ErrorCode, MailxCore, RunMailRuleRequest,
    mail::action_items::ActionItemStatus,
    tools::{Grant, reminders as reminder_tools, rules as rule_tools},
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
pub(crate) fn build(
    core: &MailxCore,
    grant: &Grant,
    tool: &str,
    arguments: &Value,
    seen: &HashSet<String>,
) -> Result<ConfirmationRequest, AppError> {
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
        "mail_flags"
        | "mail_archive"
        | "mail_set_aside"
        | "mail_tags"
        | "mail_snooze"
        | "mail_watch_reply"
        | "reminders_dismiss"
        | "action_item_set_status"
        | "accounts_refresh_sync" => (
            ConfirmAction::Organize,
            organize_details(core, grant, tool, arguments)?,
        ),
        "draft_create" => (
            ConfirmAction::AiDraft,
            ConfirmationDetails::Draft {
                subject: clip(
                    str_arg(arguments, "subject").unwrap_or_default(),
                    MAX_SUBJECT_CHARS,
                ),
                origin: DraftOrigin::Ai,
                change: ConfirmDraftChange::Create,
            },
        ),
        "draft_reply" => {
            let id =
                str_arg(arguments, "emailId").ok_or_else(|| AppError::validation("emailId"))?;
            let mail = core.get_email(id)?;
            if !grant.accounts.permits(&mail.summary.account_id) {
                return Err(not_found());
            }
            (
                ConfirmAction::AiDraft,
                ConfirmationDetails::Draft {
                    subject: clip(&mail.summary.subject, MAX_SUBJECT_CHARS),
                    origin: DraftOrigin::Ai,
                    change: ConfirmDraftChange::Create,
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
                "draft_update" => ConfirmDraftChange::Update {
                    fields: ["to", "cc", "bcc", "subject", "bodyHtml"]
                        .into_iter()
                        .filter(|field| arguments.get(*field).is_some_and(|v| !v.is_null()))
                        .map(|field| if field == "bodyHtml" { "body" } else { field })
                        .map(str::to_owned)
                        .collect(),
                },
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
        _ => return Err(AppError::new(ErrorCode::Internal)),
    };
    Ok(ConfirmationRequest {
        action,
        tool: tool.to_owned(),
        details,
    })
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

fn organize_details(
    core: &MailxCore,
    grant: &Grant,
    tool: &str,
    arguments: &Value,
) -> Result<ConfirmationDetails, AppError> {
    let change = match tool {
        // One tool now covers both directions.
        "mail_archive" => match arguments
            .get("archive")
            .and_then(serde_json::Value::as_bool)
        {
            Some(false) => OrganizeChange::Unarchive,
            _ => OrganizeChange::Archive,
        },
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
