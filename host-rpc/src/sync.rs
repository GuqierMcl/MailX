//! Sync state, refresh, and backfill commands.

use mailx_core::{AppError, BackfillControlAction};
use serde::Deserialize;
use serde_json::Value;

use crate::{AccountIdArgs, EmptyArgs, HostRpcContext, parse_args, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FolderLoadOlderArgs {
    pub folder_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackfillControlArgs {
    pub account_id: String,
    pub action: BackfillControlAction,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FocusSyncFolderArgs {
    pub folder_id: Option<String>,
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "sync_states" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| Ok(core.sync_states())).await?)
            }
            .await,
        ),
        "sync_refresh" => Some(
            async {
                let args: AccountIdArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.accounts_refresh_sync(&args.account_id))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "sync_backfill_tasks" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.backfill_tasks()).await?)
            }
            .await,
        ),
        "sync_load_older_folder" => Some(
            async {
                let args: FolderLoadOlderArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.load_older_folder(&args.folder_id))
                        .await?,
                )
            }
            .await,
        ),
        "sync_control_backfill" => Some(
            async {
                let args: BackfillControlArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.control_backfill(&args.account_id, args.action))
                        .await?,
                )
            }
            .await,
        ),
        "sync_focus_folder" => Some(
            async {
                let args: FocusSyncFolderArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.focus_sync_folder(args.folder_id.as_deref()))
                        .await?,
                )
            }
            .await,
        ),
        "sync_network_online" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                ctx.run_core(|core| {
                    core.notify_network_online();
                    Ok(())
                })
                .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        _ => None,
    }
}
