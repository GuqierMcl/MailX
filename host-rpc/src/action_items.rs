//! Shared calendar/task action-item reading and status persistence commands.

use mailx_core::{ActionItemStatus, AppError};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmailIdArgs, HostRpcContext, parse_args, to_json};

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
        "mail_set_action_item_status" => Some(
            async {
                let args: SetActionStatusArgs = parse_args(payload)?;
                let core = ctx.core()?;
                core.set_action_item_status(args.email_id, args.item_id, args.status)
                    .await?;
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
