//! Shared calendar/task action-item reading, formatting and status persistence commands.

use mailx_core::{ActionItemExportInput, ActionItemStatus, AppError, MailxCore};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmailIdArgs, HostRpcContext, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EmailActionItemsArgs {
    pub email_id: String,
    #[serde(default)]
    pub time_zone: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetActionStatusArgs {
    pub email_id: String,
    pub item_id: String,
    pub status: ActionItemStatus,
    pub move_batch: Option<mailx_core::MoveBatchKey>,
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "mail_get_calendar_items" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(core.email_calendar_items(args.email_id).await?)
            }
            .await,
        ),
        "mail_format_action_item_text" => Some(
            parse_args::<WriteArgs<ActionItemExportInput>>(payload)
                .and_then(|args| MailxCore::format_action_item_task_text(&args.request))
                .map(Value::String),
        ),
        "mail_set_action_item_status" => Some(
            async {
                let args: SetActionStatusArgs = parse_args(payload)?;
                let core = ctx.core()?;
                if let Some(batch) = args.move_batch {
                    if args.status != ActionItemStatus::Pending {
                        return Err(AppError::validation("status"));
                    }
                    core.unlink_move_action(
                        mailx_core::MoveOriginal {
                            batch,
                            email_id: args.email_id,
                        },
                        &args.item_id,
                    )?;
                } else {
                    core.set_action_item_status(args.email_id, args.item_id, args.status)
                        .await?;
                }
                Ok(Value::Null)
            }
            .await,
        ),
        "assistant_email_action_items" => Some(
            async {
                let args: EmailActionItemsArgs = parse_args(payload)?;
                to_json(
                    ctx.assistant()?
                        .email_action_items(&args.email_id, args.time_zone.as_deref())
                        .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
