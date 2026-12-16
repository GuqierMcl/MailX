//! Folder listing, unified local/remote folder management, and local import undo commands.

use mailx_core::{AppError, DeleteFolderStrategy, FolderPreferencePatch, FolderRole};
use serde::Deserialize;
use serde_json::Value;

use crate::{AccountIdArgs, BatchIdArgs, HostRpcContext, parse_args, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateFolderArgs {
    pub account_id: String,
    pub name: String,
    #[serde(default)]
    pub parent_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameFolderArgs {
    pub folder_id: String,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteFolderArgs {
    pub folder_id: String,
    pub strategy: DeleteFolderStrategy,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateLocalFolderArgs {
    pub name: String,
    #[serde(default)]
    pub parent_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameLocalFolderArgs {
    pub folder_id: String,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FolderIdArgs {
    pub folder_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetFolderRoleOverrideArgs {
    pub account_id: String,
    pub role: FolderRole,
    #[serde(default)]
    pub folder_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReorderPinnedFoldersArgs {
    pub folder_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReorderFoldersArgs {
    pub account_id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub folder_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResetFolderOrderArgs {
    pub account_id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "folders_list" => Some(
            async {
                let args: AccountIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.mail_folders(&args.account_id))
                        .await?,
                )
            }
            .await,
        ),
        "folders_create" => Some(
            async {
                let args: CreateFolderArgs = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(
                    core.create_folder(&args.account_id, &args.name, args.parent_id.as_deref())
                        .await?,
                )
            }
            .await,
        ),
        "folders_rename" => Some(
            async {
                let args: RenameFolderArgs = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(core.rename_folder(&args.folder_id, &args.name).await?)
            }
            .await,
        ),
        "folders_delete" => Some(
            async {
                let args: DeleteFolderArgs = parse_args(payload)?;
                let core = ctx.core()?;
                let outcome = core.delete_folder(&args.folder_id, args.strategy).await?;
                ctx.on_badge_changed();
                to_json(outcome)
            }
            .await,
        ),
        "folders_empty" => Some(
            async {
                let args: FolderIdArgs = parse_args(payload)?;
                let core = ctx.core()?;
                let outcome = core.empty_folder(&args.folder_id).await?;
                ctx.on_badge_changed();
                to_json(outcome)
            }
            .await,
        ),
        "folders_role_overrides_get" => Some(
            async {
                let args: AccountIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.folder_role_overrides(&args.account_id))
                        .await?,
                )
            }
            .await,
        ),
        "folders_role_overrides_set" => Some(
            async {
                let args: SetFolderRoleOverrideArgs = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| {
                        core.set_folder_role_override(
                            &args.account_id,
                            args.role,
                            args.folder_id.as_deref(),
                        )
                    })
                    .await?;
                ctx.on_badge_changed();
                to_json(updated)
            }
            .await,
        ),
        "folders_preferences_set" => Some(
            async {
                let args: FolderPreferencePatch = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.set_folder_preferences(&args))
                    .await?;
                ctx.on_badge_changed();
                to_json(updated)
            }
            .await,
        ),
        "folders_pinned_reorder" => Some(
            async {
                let args: ReorderPinnedFoldersArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.reorder_pinned_folders(&args.folder_ids))
                    .await?;
                to_json(())
            }
            .await,
        ),
        "folders_reorder" => Some(
            async {
                let args: ReorderFoldersArgs = parse_args(payload)?;
                ctx.run_core(move |core| {
                    core.reorder_folders(
                        &args.account_id,
                        args.parent_id.as_deref(),
                        &args.folder_ids,
                    )
                })
                .await?;
                to_json(())
            }
            .await,
        ),
        "folders_order_reset" => Some(
            async {
                let args: ResetFolderOrderArgs = parse_args(payload)?;
                ctx.run_core(move |core| {
                    core.reset_folder_order(&args.account_id, args.parent_id.as_deref())
                })
                .await?;
                to_json(())
            }
            .await,
        ),
        "folders_create_local" => Some(
            async {
                let args: CreateLocalFolderArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.create_local_folder(&args.name, args.parent_id.as_deref())
                    })
                    .await?,
                )
            }
            .await,
        ),
        "folders_rename_local" => Some(
            async {
                let args: RenameLocalFolderArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.rename_local_folder(&args.folder_id, &args.name))
                        .await?,
                )
            }
            .await,
        ),
        "folders_delete_local" => Some(
            async {
                let args: FolderIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.delete_local_folder(&args.folder_id))
                        .await?,
                )
            }
            .await,
        ),
        "local_import_undo" => Some(
            async {
                let args: BatchIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.undo_local_import(&args.batch_id))
                        .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
