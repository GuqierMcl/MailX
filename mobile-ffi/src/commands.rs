//! Command dispatcher bridging mobile JSON-RPC invocations onto `MailxCore`.

use mailx_core::{
    Activity, AppError, CancelConnectionVerification, CancelDraftVerification,
    CreateAccountRequest, EmailListQuery, ErrorCode, MailChangeSource, MarkReadScope, MessageFlag,
    RemoveAccountRequest, SettingsPatch, UpdateConnectionRequest, UpdateProfileRequest,
    VerificationCodeCopyOutcome, VerifyAccountConnection, VerifyDraftConnection,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{HostHandles, build_host_status};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AccountIdArgs {
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EmailIdArgs {
    email_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EmailIdsArgs {
    email_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArchiveEmailsArgs {
    email_ids: Vec<String>,
    #[serde(default)]
    partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UndoArchiveArgs {
    undo_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MoveEmailsArgs {
    email_ids: Vec<String>,
    target_folder_id: String,
    #[serde(default)]
    partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteEmailsArgs {
    email_ids: Vec<String>,
    #[serde(default)]
    confirmed_permanent: bool,
    #[serde(default)]
    partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UndoBatchArgs {
    batch_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareBodyArgs {
    email_id: String,
    #[serde(default)]
    load_remote_images: bool,
    #[serde(default)]
    origin_prefix: Option<String>,
    #[serde(default)]
    dark_mode: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TokenArgs {
    token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ResolveLinkArgs {
    email_id: String,
    token: String,
    index: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetFlagArgs {
    email_id: String,
    flag: String,
    value: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetEmailsFlagArgs {
    email_ids: Vec<String>,
    flag: String,
    value: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetActivityArgs {
    activity: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerificationCodeStatusArgs {
    email_id: String,
    #[serde(default = "default_true")]
    allow_fetch: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerificationCodeCopyArgs {
    email_id: String,
    recognition_id: String,
    #[serde(default)]
    trash_after_copy: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MobileVerificationCodeCopy {
    code: String,
    outcome: VerificationCodeCopyOutcome,
}

fn default_true() -> bool {
    true
}

fn parse_payload<T: serde::de::DeserializeOwned>(payload_str: &str) -> Result<T, AppError> {
    serde_json::from_str(payload_str).map_err(|_| AppError::validation("payload"))
}

fn parse_flag(flag: &str) -> Result<MessageFlag, AppError> {
    match flag {
        "read" => Ok(MessageFlag::Read),
        "starred" => Ok(MessageFlag::Starred),
        _ => Err(AppError::validation("flag")),
    }
}

fn to_json<T: Serialize>(value: T) -> Result<Value, AppError> {
    serde_json::to_value(value).map_err(|_| AppError::new(ErrorCode::Internal))
}

pub(crate) fn dispatch(
    host: HostHandles,
    command: &str,
    payload_str: &str,
) -> Result<Value, AppError> {
    match command {
        // Host & lifecycle
        "host_status" => to_json(build_host_status(
            &host.data_dir,
            &host.settings,
            &host.core,
        )?),
        "app_set_activity" => {
            let args: SetActivityArgs = parse_payload(payload_str)?;
            let activity = match args.activity.as_str() {
                "foreground" | "active" => Activity::Active,
                "background" => Activity::Background,
                _ => return Err(AppError::validation("activity")),
            };
            host.core.set_activity(activity);
            Ok(json!({ "ok": true }))
        }

        // Accounts & connection verification
        "accounts_list" => to_json(host.core.accounts_list()?),
        "accounts_get" => {
            let args: AccountIdArgs = parse_payload(payload_str)?;
            to_json(host.core.get_account(&args.account_id)?)
        }
        "accounts_create" => {
            let req: CreateAccountRequest = parse_payload(payload_str)?;
            to_json(host.core.create_account(req)?)
        }
        "accounts_update_profile" => {
            let req: UpdateProfileRequest = parse_payload(payload_str)?;
            to_json(host.core.update_account_profile(req)?)
        }
        "accounts_update_connection" => {
            let req: UpdateConnectionRequest = parse_payload(payload_str)?;
            let account = host.core.update_account_connection(req)?;
            host.body_protocol.revoke_account(&account.id);
            to_json(account)
        }
        "accounts_remove" => {
            let req: RemoveAccountRequest = parse_payload(payload_str)?;
            let removed = host.core.remove_account(req)?;
            host.body_protocol.revoke_account(&removed.account_id);
            to_json(removed)
        }
        "accounts_verify_draft" => {
            let req: VerifyDraftConnection = parse_payload(payload_str)?;
            let report = host
                .runtime
                .block_on(host.core.verify_draft_connection(req))?;
            to_json(report)
        }
        "accounts_cancel_draft_verification" => {
            let req: CancelDraftVerification = parse_payload(payload_str)?;
            host.core.cancel_draft_verification(req)?;
            Ok(json!({ "ok": true }))
        }
        "accounts_verify_saved" => {
            let req: VerifyAccountConnection = parse_payload(payload_str)?;
            let report = host
                .runtime
                .block_on(host.core.verify_account_connection(req))?;
            to_json(report)
        }
        "accounts_cancel_saved_verification" => {
            let req: CancelConnectionVerification = parse_payload(payload_str)?;
            host.core.cancel_account_connection_verification(req)?;
            Ok(json!({ "ok": true }))
        }

        // Sync
        "accounts_refresh_sync" => {
            let args: AccountIdArgs = parse_payload(payload_str)?;
            host.core.accounts_refresh_sync(&args.account_id)?;
            Ok(json!({ "ok": true }))
        }
        "sync_states" => to_json(host.core.sync_states()),

        // Folders, list/search, reading & isolated body protocol
        "folders_list" => {
            let args: AccountIdArgs = parse_payload(payload_str)?;
            to_json(host.core.mail_folders(&args.account_id)?)
        }
        "emails_list" => {
            let query: EmailListQuery = parse_payload(payload_str)?;
            to_json(host.core.list_emails(&query)?)
        }
        "email_get" => {
            let args: EmailIdArgs = parse_payload(payload_str)?;
            to_json(host.core.get_email(&args.email_id)?)
        }
        "mail_conversation" => {
            let args: EmailIdArgs = parse_payload(payload_str)?;
            to_json(host.core.mail_conversation(&args.email_id)?)
        }
        "email_fetch_body" => {
            let args: EmailIdArgs = parse_payload(payload_str)?;
            let detail = host.runtime.block_on(host.core.fetch_body(args.email_id))?;
            to_json(detail)
        }
        "email_request_previews" => {
            let args: EmailIdsArgs = parse_payload(payload_str)?;
            host.core.request_previews(args.email_ids);
            Ok(json!({ "ok": true }))
        }
        "email_prepare_body" => {
            let args: PrepareBodyArgs = parse_payload(payload_str)?;
            let prepared = host.runtime.block_on(host.body_protocol.prepare(
                &host.core,
                &host.settings,
                args.email_id,
                args.load_remote_images,
                args.origin_prefix.as_deref(),
                args.dark_mode,
            ))?;
            to_json(prepared)
        }
        "email_release_body" => {
            let args: TokenArgs = parse_payload(payload_str)?;
            host.body_protocol.release(&args.token);
            Ok(json!({ "ok": true }))
        }
        "email_resolve_link" => {
            let args: ResolveLinkArgs = parse_payload(payload_str)?;
            let url = host.runtime.block_on(host.body_protocol.resolve_link(
                &host.core,
                &args.email_id,
                &args.token,
                args.index,
            ))?;
            Ok(json!({ "url": url }))
        }

        // Triage & organize
        "email_set_flag" => {
            let args: SetFlagArgs = parse_payload(payload_str)?;
            let flag = parse_flag(&args.flag)?;
            let outcome = host
                .core
                .set_message_flag(&args.email_id, flag, args.value)?;
            let status = match outcome {
                mailx_core::FlagChange::Unchanged => "unchanged",
                mailx_core::FlagChange::Queued => "queued",
                mailx_core::FlagChange::LocalOnly => "localOnly",
            };
            Ok(json!({ "status": status }))
        }
        "emails_set_flag" => {
            let args: SetEmailsFlagArgs = parse_payload(payload_str)?;
            let flag = parse_flag(&args.flag)?;
            to_json(
                host.core
                    .set_emails_flag(&args.email_ids, flag, args.value)?,
            )
        }
        "mail_mark_scope_read" => {
            let scope: MarkReadScope = parse_payload(payload_str)?;
            to_json(host.core.mark_scope_read(scope)?)
        }
        "email_archive" => {
            let args: ArchiveEmailsArgs = parse_payload(payload_str)?;
            to_json(host.core.change_email_archive_partial(
                &args.email_ids,
                true,
                args.partial,
                MailChangeSource::User,
            )?)
        }
        "email_unarchive" => {
            let args: ArchiveEmailsArgs = parse_payload(payload_str)?;
            to_json(host.core.change_email_archive_partial(
                &args.email_ids,
                false,
                args.partial,
                MailChangeSource::User,
            )?)
        }
        "email_undo_archive" => {
            let args: UndoArchiveArgs = parse_payload(payload_str)?;
            host.core.undo_archive(&args.undo_token)?;
            Ok(json!({ "ok": true }))
        }
        "email_move" => {
            let args: MoveEmailsArgs = parse_payload(payload_str)?;
            to_json(
                host.core
                    .move_emails(&args.email_ids, &args.target_folder_id, args.partial)?,
            )
        }
        "email_undo_move" => {
            let args: UndoBatchArgs = parse_payload(payload_str)?;
            host.core.undo_move(&args.batch_id)?;
            Ok(json!({ "ok": true }))
        }
        "email_delete" => {
            let args: DeleteEmailsArgs = parse_payload(payload_str)?;
            to_json(host.core.delete_emails_partial(
                &args.email_ids,
                args.confirmed_permanent,
                args.partial,
            )?)
        }
        "email_undo_delete" => {
            let args: UndoBatchArgs = parse_payload(payload_str)?;
            host.core.undo_delete(&args.batch_id)?;
            Ok(json!({ "ok": true }))
        }

        // Verification codes (OTP)
        "verification_code_status" => {
            let args: VerificationCodeStatusArgs = parse_payload(payload_str)?;
            let status = host.runtime.block_on(
                host.core
                    .verification_code_status(args.email_id, args.allow_fetch),
            )?;
            to_json(status)
        }
        "verification_code_cached_status" => {
            let args: EmailIdArgs = parse_payload(payload_str)?;
            to_json(host.core.cached_verification_code_status(&args.email_id)?)
        }
        "verification_code_copy" => {
            let args: VerificationCodeCopyArgs = parse_payload(payload_str)?;
            let mut copied = String::new();
            let outcome = host.core.copy_verification_code(
                &args.email_id,
                &args.recognition_id,
                args.trash_after_copy,
                |code| {
                    copied = code.to_owned();
                    Ok(())
                },
            )?;
            to_json(MobileVerificationCodeCopy {
                code: copied,
                outcome,
            })
        }

        // Settings
        "settings_get" => to_json(host.settings.get()?),
        "settings_patch" => {
            let patch: SettingsPatch = parse_payload(payload_str)?;
            let snapshot = host.settings.patch(patch)?;
            let _ = host
                .core
                .set_sync_window(snapshot.settings.mail.sync_window);
            host.core.set_mark_read_on_archive_or_delete(
                snapshot.settings.mail.mark_read_on_archive_or_delete,
            );
            to_json(snapshot)
        }

        _ => Err(AppError::validation("command")),
    }
}
