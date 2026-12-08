//! Outbox queue, send, retry, cancel, and local Sent copy commands.

use mailx_core::{AppError, QueueSendRequest, ResolveUnknownRequest, UnknownResolution};
use serde::Deserialize;
use serde_json::Value;

use crate::{
    EmailIdArgs, HostRpcContext, IdArgs, RpcScope, local_copy_outbox_id, parse_args, to_json,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutboxListArgs {
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub include_all: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolveArgs {
    pub id: String,
    pub choice: UnknownResolution,
    pub client_mutation_id: String,
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    scope: RpcScope,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "outbox_queue_send" => Some(
            async {
                let args: QueueSendRequest = parse_args(payload)?;
                scope.check_draft("outbox_queue_send", &args.draft_id)?;
                let caller = scope.caller();
                let undo = ctx
                    .run_settings(|store| store.get())
                    .await?
                    .settings
                    .compose
                    .undo_send_seconds;
                to_json(
                    ctx.run_core(move |core| core.queue_send(caller, args, undo))
                        .await?,
                )
            }
            .await,
        ),
        "outbox_list" => Some(
            async {
                let args: OutboxListArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.list_outbox(args.account_id.as_deref(), args.include_all)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "outbox_get" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                to_json(ctx.run_core(move |core| core.outbox_read(&args.id)).await?)
            }
            .await,
        ),
        "outbox_cancel" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.outbox_cancel(&args.id))
                        .await?,
                )
            }
            .await,
        ),
        "outbox_delete_failed" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.outbox_delete_failed(&args.id))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "outbox_delete" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.outbox_delete(&args.id))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "outbox_send_now" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.outbox_send_now(&args.id))
                        .await?,
                )
            }
            .await,
        ),
        "outbox_retry_now" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.retry_outbox_now(&args.id))
                        .await?,
                )
            }
            .await,
        ),
        "outbox_retry_sent_copy" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.retry_sent_copy(&args.id))
                        .await?,
                )
            }
            .await,
        ),
        "outbox_resolve_unknown" => Some(
            async {
                let args: ResolveArgs = parse_args(payload)?;
                let caller = scope.caller();
                to_json(
                    ctx.run_core(move |core| {
                        core.resolve_unknown(
                            caller,
                            ResolveUnknownRequest {
                                id: args.id,
                                resolution: args.choice,
                                client_mutation_id: args.client_mutation_id,
                            },
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "outbox_remove_local_copy" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                local_copy_outbox_id(&args.email_id)
                    .ok_or_else(|| AppError::validation("emailId"))?;
                ctx.run_core(move |core| core.remove_local_copy(&args.email_id))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        _ => None,
    }
}
