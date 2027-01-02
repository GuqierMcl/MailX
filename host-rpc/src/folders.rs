//! Folder listing, unified local/remote folder management, and local import undo commands.

use mailx_core::{
    AppError, DeleteFolderStrategy, FolderPreferencePatch, FolderRole, MailSettings, OfflineWindow,
    SettingsPatch,
};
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
pub struct FolderTransferArgs {
    pub folder_id: String,
    #[serde(default)]
    pub job_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelFolderTransferArgs {
    pub job_id: String,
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
    if ctx.independent_mail_backups()
        && matches!(
            command,
            "folders_offline_status"
                | "folders_offline_estimate"
                | "folders_offline_download"
                | "folders_offline_retry"
        )
    {
        return Some(Err(AppError::new(mailx_core::ErrorCode::Unsupported)));
    }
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
                // Check field presence, including null and mixed preference patches.
                if ctx.independent_mail_backups() && payload.get("keepOffline").is_some() {
                    return Err(AppError::new(mailx_core::ErrorCode::Unsupported));
                }
                let args: FolderPreferencePatch = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.set_folder_preferences(&args))
                    .await?;
                ctx.on_badge_changed();
                to_json(updated)
            }
            .await,
        ),
        "folders_offline_status" => Some(
            async {
                let _: crate::EmptyArgs = parse_args(payload)?;
                to_json(ctx.core()?.folder_offline_statuses().await?)
            }
            .await,
        ),
        "folders_offline_estimate" => Some(
            async {
                let args: FolderIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.folder_offline_estimate(&args.folder_id))
                        .await?,
                )
            }
            .await,
        ),
        "folders_offline_download" => Some(
            async {
                let args: FolderIdArgs = parse_args(payload)?;
                to_json(
                    ctx.core()?
                        .start_folder_offline_download(&args.folder_id)
                        .await?,
                )
            }
            .await,
        ),
        "folders_offline_retry" => Some(
            async {
                let args: AccountIdArgs = parse_args(payload)?;
                to_json(ctx.core()?.retry_account_offline(&args.account_id).await?)
            }
            .await,
        ),
        "folders_offline_clear" => Some(
            async {
                let args: FolderIdArgs = parse_args(payload)?;
                let folder = ctx
                    .core()?
                    .clear_folder_offline_cache(&args.folder_id)
                    .await?;
                ctx.on_badge_changed();
                to_json(folder)
            }
            .await,
        ),
        "folders_offline_clear_all" => Some(
            async {
                let _: crate::EmptyArgs = parse_args(payload)?;
                // Reset global `offline_window` to `Off` BEFORE clearing cache
                // so the worker cannot immediately refill folders; also heal
                // any stale in-memory window if settings already say `Off`.
                let current = ctx.run_settings(|store| store.get()).await?;
                if current.settings.mail.offline_window != OfflineWindow::Off {
                    let next_mail = MailSettings {
                        offline_window: OfflineWindow::Off,
                        ..current.settings.mail
                    };
                    crate::settings::apply_settings_patch(
                        ctx,
                        SettingsPatch {
                            mail: Some(next_mail),
                            ..Default::default()
                        },
                    )
                    .await?;
                } else {
                    let rev = current.revision;
                    let _ = ctx
                        .run_core(move |core| core.set_offline_window(OfflineWindow::Off, rev))
                        .await;
                }
                let summary = ctx.core()?.clear_all_offline_cache().await?;
                ctx.on_badge_changed();
                to_json(summary)
            }
            .await,
        ),
        "folders_offline_storage" => Some(
            async {
                let _: crate::EmptyArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.folder_offline_storage())
                        .await?,
                )
            }
            .await,
        ),
        "folders_export_mbox" => Some(
            async {
                let args: FolderTransferArgs = parse_args(payload)?;
                to_json(
                    ctx.core()?
                        .prepare_and_fetch_folder_export(&args.folder_id, args.job_id.as_deref())
                        .await?,
                )
            }
            .await,
        ),
        "folders_backup_to_local" => Some(
            async {
                let args: FolderTransferArgs = parse_args(payload)?;
                let core = ctx.core()?;
                if ctx.independent_mail_backups() {
                    return Err(AppError::new(mailx_core::ErrorCode::Unsupported));
                }
                let outcome = core
                    .backup_folder_to_local(&args.folder_id, args.job_id.as_deref())
                    .await?;
                ctx.on_badge_changed();
                to_json(outcome)
            }
            .await,
        ),
        "folders_transfer_cancel" => Some(
            async {
                let args: CancelFolderTransferArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.cancel_folder_transfer(&args.job_id))
                        .await?,
                )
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use mailx_core::secrets::{SecretStore, SecretStoreError, SecretValue};
    use mailx_core::{
        AiService, AppError, Assistant, ErrorCode, MailSettings, MailxCore, OfflineWindow,
        SettingsPatch, SettingsSnapshot, SettingsStore,
    };
    use serde_json::json;
    use uuid::Uuid;

    use crate::{HostRpcContext, RpcScope, dispatch};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("mailx-host-rpc-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Default)]
    struct MemorySecrets(Mutex<HashMap<String, SecretValue>>);

    impl SecretStore for MemorySecrets {
        fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }

        fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
            self.0.lock().unwrap().insert(key.into(), value.clone());
            Ok(())
        }

        fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    struct TestCtx {
        core: MailxCore,
        store: SettingsStore,
        updated: Mutex<Vec<SettingsSnapshot>>,
        badge_changes: AtomicUsize,
    }

    impl HostRpcContext for TestCtx {
        fn core(&self) -> Result<MailxCore, AppError> {
            Ok(self.core.clone())
        }

        async fn run_core<T, F>(&self, op: F) -> Result<T, AppError>
        where
            T: Send + 'static,
            F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static,
        {
            op(&self.core)
        }

        async fn run_settings<T, F>(&self, op: F) -> Result<T, AppError>
        where
            T: Send + 'static,
            F: FnOnce(&SettingsStore) -> Result<T, AppError> + Send + 'static,
        {
            op(&self.store)
        }

        fn ai(&self) -> Result<Arc<AiService>, AppError> {
            Err(AppError::new(ErrorCode::StorageUnavailable))
        }

        fn assistant(&self) -> Result<Assistant, AppError> {
            Err(AppError::new(ErrorCode::StorageUnavailable))
        }

        fn on_settings_updated(&self, snapshot: &SettingsSnapshot) {
            self.updated.lock().unwrap().push(snapshot.clone());
        }

        fn on_badge_changed(&self) {
            self.badge_changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn folders_offline_clear_all_resets_offline_window_and_notifies_host() {
        let dir = TempDir::new();
        let store = SettingsStore::open(&dir.0).unwrap();
        let core = MailxCore::open(
            &dir.0,
            Arc::new(MemorySecrets::default()),
            tokio::runtime::Handle::current(),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        )
        .unwrap();

        let initial = store.get().unwrap();
        let enabled = store
            .patch(SettingsPatch {
                mail: Some(MailSettings {
                    offline_window: OfflineWindow::Days30,
                    ..initial.settings.mail
                }),
                ..Default::default()
            })
            .unwrap();
        core.set_offline_window(OfflineWindow::Days30, enabled.revision)
            .unwrap();

        let ctx = TestCtx {
            core,
            store,
            updated: Mutex::new(Vec::new()),
            badge_changes: AtomicUsize::new(0),
        };

        dispatch(
            &ctx,
            RpcScope::Main,
            "e2ee_sync_save_config",
            json!({
                "request": {
                    "backend": {
                        "kind": "webdav",
                        "url": "https://dav.example.com/mailx",
                        "remotePath": "vault.json",
                        "username": "u",
                        "password": { "action": "keep" }
                    },
                    "categories": {
                        "accounts": true,
                        "secrets": false,
                        "composeAssets": true,
                        "organize": true,
                        "preferences": true,
                        "networkRoutes": false,
                        "offlineCache": false
                    },
                    "autoSync": false
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(ctx.core.e2ee_sync().status().unwrap().pending_changes, 0);

        // With `offlineCache: false`, resetting `offline_window` must NOT dirty `PREF_MAIL`.
        let result = dispatch(&ctx, RpcScope::Main, "folders_offline_clear_all", json!({}))
            .await
            .unwrap();
        assert_eq!(result["totalMessages"], 0);
        assert_eq!(result["totalBytes"], 0);

        let persisted = ctx.store.get().unwrap();
        assert_eq!(persisted.settings.mail.offline_window, OfflineWindow::Off);
        assert_eq!(ctx.core.e2ee_sync().status().unwrap().pending_changes, 0);

        assert_eq!(ctx.updated.lock().unwrap().len(), 1);
        assert_eq!(
            ctx.updated.lock().unwrap()[0].settings.mail.offline_window,
            OfflineWindow::Off
        );
        assert_eq!(ctx.badge_changes.load(Ordering::SeqCst), 2);

        // When offline_window is already Off, clear_all heals core without a spurious settings update.
        let second = dispatch(&ctx, RpcScope::Main, "folders_offline_clear_all", json!({}))
            .await
            .unwrap();
        assert_eq!(second["totalMessages"], 0);
        assert_eq!(second["totalBytes"], 0);
        assert_eq!(ctx.updated.lock().unwrap().len(), 1);
        assert_eq!(ctx.badge_changes.load(Ordering::SeqCst), 3);

        // With `offlineCache: true`, resetting `offline_window` marks `PREF_OFFLINE` dirty.
        ctx.store
            .patch(SettingsPatch {
                mail: Some(MailSettings {
                    offline_window: OfflineWindow::Days30,
                    ..ctx.store.get().unwrap().settings.mail
                }),
                ..Default::default()
            })
            .unwrap();
        dispatch(
            &ctx,
            RpcScope::Main,
            "e2ee_sync_save_config",
            json!({
                "request": {
                    "backend": {
                        "kind": "webdav",
                        "url": "https://dav.example.com/mailx",
                        "remotePath": "vault.json",
                        "username": "u",
                        "password": { "action": "keep" }
                    },
                    "categories": {
                        "accounts": true,
                        "secrets": false,
                        "composeAssets": true,
                        "organize": true,
                        "preferences": true,
                        "networkRoutes": false,
                        "offlineCache": true
                    },
                    "autoSync": false
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(ctx.core.e2ee_sync().status().unwrap().pending_changes, 0);
        dispatch(&ctx, RpcScope::Main, "folders_offline_clear_all", json!({}))
            .await
            .unwrap();
        assert_eq!(ctx.core.e2ee_sync().status().unwrap().pending_changes, 1);
    }
}
