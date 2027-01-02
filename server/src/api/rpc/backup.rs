//! Owner-only commands. The account's current binding and idempotency keys
//! are checked under the core writer, including when two Web sessions race.
use super::{
    AppError, EmptyArgs, ErrorCode, InstanceRuntime, RequestError, Value, parse_args, to_json,
};
use crate::body_server::BodySession;
use mailx_core::{BackupChange, BackupCopyRef, BackupQuery, BackupSelection};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WindowUpdate {
    account_id: String,
    mailbox_source_id: String,
    #[serde(deserialize_with = "Option::deserialize")]
    expected: Option<mailx_core::OfflineWindow>,
    #[serde(deserialize_with = "Option::deserialize")]
    window: Option<mailx_core::OfflineWindow>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    account_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Impact {
    account_id: String,
    change: BackupChange,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Coverage {
    selection: BackupSelection,
    offset: usize,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Start {
    request_id: String,
    selection: BackupSelection,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Runs {
    binding: mailx_core::BackupBinding,
    before: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Run {
    run_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Failures {
    run_id: String,
    #[serde(default)]
    after: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Read {
    copy: BackupCopyRef,
    #[serde(default)]
    decrypt: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batches {
    before: Option<String>,
    id: Option<String>,
}

fn authorize<T>(
    auth: &crate::auth::AuthStore,
    hash: &str,
    checked: &crate::access::Access,
    commit: &dyn Fn() -> Result<T, AppError>,
) -> Result<T, AppError> {
    auth.with_active_session(hash, |_| {
        if &auth.settings().values.access != checked {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        commit()
    })
    .map_err(|_| AppError::new(ErrorCode::Internal))?
    .ok_or_else(|| AppError::new(ErrorCode::NotFound))?
}

pub(super) async fn dispatch(
    runtime: &Arc<InstanceRuntime>,
    session: BodySession<'_>,
    command: &str,
    payload: Value,
) -> Result<Value, RequestError> {
    let result = match command {
        "mail_backup_prepare_mbox" => {
            let args: BackupQuery = parse_args(payload)?;
            runtime.backup_exports.issue(session.hash, args)
        }
        "mail_backup_export_status" => {
            let args: crate::api::backup_download::StatusRequest = parse_args(payload)?;
            runtime.backup_exports.status(session.hash, args)
        }
        "mail_backup_retention" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| {
                        let settings = core.backup_retention()?;
                        let impact = core.backup_expired_counts()?;
                        if settings != core.backup_retention()? {
                            return Err(AppError::new(ErrorCode::Conflict));
                        }
                        Ok(serde_json::json!({"settings":settings,"impact":impact}))
                    })
                    .await?,
            )
        }
        "mail_backup_retention_preview" => {
            let choice = parse_args(payload)?;
            let hash = session.hash.to_owned();
            to_json(
                runtime
                    .run_blocking(move |core| core.preview_backup_retention(&hash, choice))
                    .await?,
            )
        }
        "mail_backup_retention_confirm" => {
            let request = parse_args(payload)?;
            let hash = session.hash.to_owned();
            let checked = session.access.clone();
            let core = runtime.core.clone();
            let updated = session
                .state
                .run_auth(move |auth| {
                    Ok(core.confirm_backup_retention(&hash, request, |commit| {
                        authorize(auth, &hash, &checked, commit)
                    }))
                })
                .await
                .map_err(RequestError::Auth)??;
            to_json(updated)
        }
        "mail_backup_cleanup_preview" => {
            let selection = parse_args(payload)?;
            let hash = session.hash.to_owned();
            to_json(
                runtime
                    .run_blocking(move |core| core.preview_backup_cleanup(&hash, selection))
                    .await?,
            )
        }
        "mail_backup_cleanup_confirm" => {
            let decision = parse_args(payload)?;
            let hash = session.hash.to_owned();
            let checked = session.access.clone();
            let core = runtime.core.clone();
            let batch = session
                .state
                .run_auth(move |auth| {
                    Ok(
                        core.confirm_backup_cleanup_checked(&hash, decision, |commit| {
                            authorize(auth, &hash, &checked, commit)
                        }),
                    )
                })
                .await
                .map_err(RequestError::Auth)??;
            to_json(batch)
        }
        "mail_backup_batches" => {
            let args: Batches = parse_args(payload)?;
            if args.id.is_some() && args.before.is_some() {
                return Err(AppError::validation("before").into());
            }
            to_json(
                runtime
                    .run_blocking(move |core| match args.id {
                        Some(id) => core.mail_backup_batch(&id),
                        None => core.mail_backup_batches(args.before.as_deref()),
                    })
                    .await?,
            )
        }
        "mail_backup_restore" => {
            let request = parse_args(payload)?;
            let hash = session.hash.to_owned();
            let checked = session.access.clone();
            let core = runtime.core.clone();
            let batch = session
                .state
                .run_auth(move |auth| {
                    auth.with_active_session(&hash, |_| {
                        if auth.settings().values.access != checked {
                            return Err(AppError::new(ErrorCode::NotFound));
                        }
                        core.restore_mail_backup(&hash, request)
                    })
                })
                .await
                .map_err(RequestError::Auth)?
                .ok_or(RequestError::Auth(crate::auth::AuthError::Unauthenticated))??;
            to_json(batch)
        }
        "mail_backup_choose" => {
            let choice: mailx_core::BackupChoice = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| core.choose_mail_backup(choice))
                    .await?,
            )
        }
        "mail_backup_policy" => {
            let args: Scope = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| core.mail_backup_policy(&args.account_id))
                    .await?,
            )
        }
        "mail_backup_update_policy" => {
            let update: mailx_core::BackupPolicyUpdate = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| core.update_mail_backup_policy(update))
                    .await?,
            )
        }
        "mail_backup_search_removed" => {
            let query: mailx_core::BackupSearch = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| core.search_removed_mail(query))
                    .await?,
            )
        }
        "mail_backup_update_window" => {
            let args: WindowUpdate = parse_args(payload)?;
            runtime
                .run_blocking(move |core| {
                    core.update_reading_cache_window(
                        &args.account_id,
                        &args.mailbox_source_id,
                        args.expected,
                        args.window,
                    )
                })
                .await?;
            Ok(Value::Null)
        }
        "mail_backup_reading_cache" => {
            let args: Scope = parse_args(payload)?;
            to_json(runtime.core.reading_cache_status(args.account_id).await?)
        }
        "mail_backup_scope" => {
            let args: Scope = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| core.mail_backup_scope(&args.account_id))
                    .await?,
            )
        }
        "mail_backup_impact" => {
            let args: Impact = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| {
                        core.mail_backup_impact(&args.account_id, args.change)
                    })
                    .await?,
            )
        }
        "mail_backup_coverage" => {
            let args: Coverage = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| {
                        core.mail_backup_coverage(args.selection, args.offset)
                    })
                    .await?,
            )
        }
        "mail_backup_preview" => {
            let selection: BackupSelection = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| core.preview_mail_backup(selection))
                    .await?,
            )
        }
        "mail_backup_start" => {
            let args: Start = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| {
                        let id = core.start_mail_backup(&args.request_id, args.selection)?;
                        core.mail_backup_run(&id)
                    })
                    .await?,
            )
        }
        "mail_backup_runs" => {
            let args: Runs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| {
                        core.mail_backup_runs(&args.binding, args.before.as_deref())
                    })
                    .await?,
            )
        }
        "mail_backup_run" | "mail_backup_cancel" | "mail_backup_retry" => {
            let args: Run = parse_args(payload)?;
            let cancel = command == "mail_backup_cancel";
            let retry = command == "mail_backup_retry";
            to_json(
                runtime
                    .run_blocking(move |core| {
                        if cancel {
                            core.cancel_mail_backup(&args.run_id)?;
                        } else if retry {
                            core.retry_mail_backup(&args.run_id)?;
                        }
                        core.mail_backup_run(&args.run_id)
                    })
                    .await?,
            )
        }
        "mail_backup_failures" => {
            let args: Failures = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| core.mail_backup_failures(&args.run_id, &args.after))
                    .await?,
            )
        }
        "mail_backup_sources" => {
            let _: EmptyArgs = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(|core| core.mail_backup_sources())
                    .await?,
            )
        }
        "mail_backup_library" => {
            let args: BackupQuery = parse_args(payload)?;
            to_json(
                runtime
                    .run_blocking(move |core| core.mail_backup_library(args))
                    .await?,
            )
        }
        "mail_backup_read" => {
            let args: Read = parse_args(payload)?;
            let (detail, binding) = runtime
                .run_blocking(move |core| core.prepare_backup_body(args.copy, args.decrypt))
                .await?;
            let token = runtime.body_store.prepare_backup(session, binding).await?;
            to_json(serde_json::json!({"detail":detail,"documentToken":token.document_token}))
        }
        _ => Err(AppError::new(ErrorCode::Unsupported)),
    };
    if result.is_ok()
        && matches!(
            command,
            "mail_backup_choose"
                | "mail_backup_cleanup_confirm"
                | "mail_backup_restore"
                | "mail_backup_start"
                | "mail_backup_cancel"
                | "mail_backup_retry"
                | "mail_backup_update_policy"
                | "mail_backup_update_window"
        )
    {
        runtime.emit_sse("mail-backup", serde_json::json!({}));
    }
    result.map_err(Into::into)
}
