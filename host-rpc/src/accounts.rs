//! Account management and connection verification commands.

use mailx_core::{
    AppError, CancelConnectionVerification, CancelDraftVerification, CreateAccountRequest,
    CreateOAuthTokenAccountRequest, DiscoverEwsSettings, ReauthorizeOAuthTokenAccount,
    RemoveAccountRequest, SetAccountIconRequest, UpdateAccountRouteRequest,
    UpdateConnectionRequest, UpdateProfileRequest, VerifyAccountConnection, VerifyDraftConnection,
    VerifyOAuthTokenAccount,
};
use serde_json::Value;

use crate::{AccountIdArgs, EmptyArgs, HostRpcContext, WriteArgs, parse_args, to_json};

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "accounts_list" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.accounts_list()).await?)
            }
            .await,
        ),
        "accounts_get" => Some(
            async {
                let args: AccountIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.get_account(&args.account_id))
                        .await?,
                )
            }
            .await,
        ),
        "accounts_create" => Some(
            async {
                let args: WriteArgs<CreateAccountRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.create_account(args.request))
                        .await?,
                )
            }
            .await,
        ),
        "accounts_remove" => Some(
            async {
                let args: WriteArgs<RemoveAccountRequest> = parse_args(payload)?;
                let removed = ctx
                    .run_core(move |core| core.remove_account(args.request))
                    .await?;
                ctx.on_account_revoked(&removed.account_id);
                let account_id = removed.account_id.clone();
                // Deletion already committed. A failed preference write must
                // not report the account deletion as failed.
                if let Ok(Some(cleaned)) = ctx
                    .run_settings(move |store| store.remove_account_references(&account_id))
                    .await
                {
                    if let Ok(core) = ctx.core() {
                        if cleaned.archive_modes_changed {
                            core.set_archive_policy(
                                cleaned.snapshot.settings.mail.archive_mode,
                                cleaned.snapshot.settings.mail.account_archive_modes.clone(),
                            );
                            core.notify_e2ee_dirty(
                                mailx_core::e2ee_sync::model::record_kinds::PREF_MAIL,
                                "singleton",
                                false,
                            );
                        }
                        if cleaned.profiles_changed {
                            core.notify_profiles_dirty();
                        }
                        if cleaned.account_order_changed {
                            core.notify_account_order_dirty();
                        }
                        if cleaned.account_groups_changed {
                            core.notify_account_groups_dirty();
                        }
                    }
                    ctx.on_settings_updated(&cleaned.snapshot);
                }
                to_json(removed)
            }
            .await,
        ),
        "accounts_update_connection" => Some(
            async {
                let args: WriteArgs<UpdateConnectionRequest> = parse_args(payload)?;
                let account = ctx
                    .run_core(move |core| core.update_account_connection(args.request))
                    .await?;
                ctx.on_account_revoked(&account.id);
                to_json(account)
            }
            .await,
        ),
        "accounts_update_profile" => Some(
            async {
                let args: WriteArgs<UpdateProfileRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.update_account_profile(args.request))
                        .await?,
                )
            }
            .await,
        ),
        "accounts_set_icon" => Some(
            async {
                let args: WriteArgs<SetAccountIconRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.set_account_icon(args.request))
                        .await?,
                )
            }
            .await,
        ),
        "accounts_get_icon" => Some(
            async {
                let args: AccountIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.get_account_icon(&args.account_id))
                        .await?,
                )
            }
            .await,
        ),
        "accounts_update_route" => Some(
            async {
                let args: WriteArgs<UpdateAccountRouteRequest> = parse_args(payload)?;
                let account = ctx
                    .run_core(move |core| core.update_account_route(args.request))
                    .await?;
                ctx.on_account_revoked(&account.id);
                to_json(account)
            }
            .await,
        ),
        "accounts_verify_connection" => Some(
            async {
                let args: WriteArgs<VerifyAccountConnection> = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(Box::pin(core.verify_account_connection(args.request)).await?)
            }
            .await,
        ),
        "accounts_cancel_verification" => Some(
            async {
                let args: WriteArgs<CancelConnectionVerification> = parse_args(payload)?;
                ctx.core()?
                    .cancel_account_connection_verification(args.request)?;
                Ok(Value::Null)
            }
            .await,
        ),
        "accounts_verify_draft_connection" => Some(
            async {
                let args: WriteArgs<VerifyDraftConnection> = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(Box::pin(core.verify_draft_connection(args.request)).await?)
            }
            .await,
        ),
        "accounts_cancel_draft_verification" => Some(
            async {
                let args: WriteArgs<CancelDraftVerification> = parse_args(payload)?;
                ctx.core()?.cancel_draft_verification(args.request)?;
                Ok(Value::Null)
            }
            .await,
        ),
        "accounts_discover_ews_settings" => Some(
            async {
                let args: WriteArgs<DiscoverEwsSettings> = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(Box::pin(core.discover_ews_settings(args.request)).await?)
            }
            .await,
        ),
        "accounts_oauth_token_verify" => Some(
            async {
                let args: WriteArgs<VerifyOAuthTokenAccount> = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(Box::pin(core.verify_oauth_token_account(args.request)).await?)
            }
            .await,
        ),
        "accounts_oauth_token_create" => Some(
            async {
                let args: WriteArgs<CreateOAuthTokenAccountRequest> = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(Box::pin(core.create_oauth_token_account(args.request)).await?)
            }
            .await,
        ),
        "accounts_oauth_token_reauthorize" => Some(
            async {
                let args: WriteArgs<ReauthorizeOAuthTokenAccount> = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(Box::pin(core.reauthorize_oauth_token_account(args.request)).await?)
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
    use std::sync::{Arc, Mutex};

    use mailx_core::secrets::{SecretStore, SecretStoreError, SecretValue};
    use mailx_core::{
        AccountConfigInput, AccountGroup, AiService, AppError, Assistant, AuthenticationInput,
        ConnectionConfig, CreateAccountRequest, ErrorCode, LayoutSettingsPatch, MailConnection,
        MailProfile, MailxCore, PasswordAuthenticationInput, ProfilesSettingsPatch, RouteInput,
        SecretUpdate, SettingsPatch, SettingsSnapshot, SettingsStore, TlsMode,
    };
    use serde_json::json;
    use uuid::Uuid;

    use crate::{HostRpcContext, RpcScope, dispatch};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("mailx-host-rpc-acc-{}", Uuid::new_v4()));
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
    }

    fn create_test_account(core: &MailxCore, email: &str) -> mailx_core::Account {
        let endpoint = |host: &str, port| ConnectionConfig {
            host: host.into(),
            port,
            tls: TlsMode::Implicit,
            username: email.into(),
            trusted_certificate: None,
        };
        core.create_account(CreateAccountRequest {
            request_id: Uuid::new_v4().to_string(),
            config: AccountConfigInput {
                display_name: email.into(),
                color: None,
                sender_name: None,
                use_provider_icon: true,
                sync_window: None,
                sync_interval: None,
                offline_window: None,
                email_address: email.into(),
                provider_id: None,
                connection: MailConnection::ImapSmtp {
                    imap: endpoint("imap.example.test", 993),
                    smtp: endpoint("smtp.example.test", 465),
                },
                authentication: AuthenticationInput::Password {
                    credentials: PasswordAuthenticationInput::Shared {
                        password: SecretUpdate::Replace {
                            value: SecretValue::new("fixture-password".into()),
                        },
                    },
                },
                route: RouteInput::Direct,
            },
        })
        .unwrap()
    }

    #[tokio::test]
    async fn accounts_remove_cleans_profiles_account_order_groups_and_tree_order() {
        let dir = TempDir::new();
        let store = SettingsStore::open(&dir.0).unwrap();
        let core = MailxCore::open(
            &dir.0,
            Arc::new(MemorySecrets::default()),
            tokio::runtime::Handle::current(),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        )
        .unwrap();

        let grouped = create_test_account(&core, "grouped@example.test");
        let flat = create_test_account(&core, "flat@example.test");
        let grouped_id = Uuid::parse_str(&grouped.id).unwrap();
        let flat_id = Uuid::parse_str(&flat.id).unwrap();
        let group_id = Uuid::new_v4();

        store
            .patch(SettingsPatch {
                profiles: Some(ProfilesSettingsPatch {
                    profiles: Some(vec![MailProfile {
                        id: Uuid::new_v4(),
                        name: "Work".into(),
                        color: "#2563eb".into(),
                        account_ids: vec![grouped_id, flat_id],
                        default_sender_account_id: Some(grouped_id),
                    }]),
                    ..Default::default()
                }),
                layout: Some(LayoutSettingsPatch {
                    account_order: Some(vec![grouped.id.clone(), flat.id.clone()]),
                    account_groups: Some(vec![AccountGroup {
                        id: group_id,
                        name: "Work Group".into(),
                        color: Some("#2563eb".into()),
                        account_ids: vec![grouped_id],
                    }]),
                    account_tree_order: Some(vec![
                        format!("group:{group_id}"),
                        format!("account:{flat_id}"),
                    ]),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();

        let ctx = TestCtx {
            core,
            store,
            updated: Mutex::new(Vec::new()),
        };

        dispatch(
            &ctx,
            RpcScope::Main,
            "accounts_remove",
            json!({
                "request": {
                    "accountId": grouped.id,
                    "expectedRevision": grouped.revision,
                    "confirmAuthoritativeDestroy": true
                }
            }),
        )
        .await
        .unwrap();

        let after_grouped = ctx.store.get().unwrap().settings;
        assert_eq!(
            after_grouped.profiles.profiles[0].account_ids,
            vec![flat_id]
        );
        assert_eq!(
            after_grouped.profiles.profiles[0].default_sender_account_id,
            None
        );
        assert_eq!(after_grouped.layout.account_order, vec![flat.id.clone()]);
        assert!(
            after_grouped.layout.account_groups[0]
                .account_ids
                .is_empty()
        );
        assert_eq!(
            after_grouped.layout.account_tree_order,
            vec![format!("group:{group_id}"), format!("account:{flat_id}")]
        );
        assert_eq!(ctx.updated.lock().unwrap().len(), 1);

        dispatch(
            &ctx,
            RpcScope::Main,
            "accounts_remove",
            json!({
                "request": {
                    "accountId": flat.id,
                    "expectedRevision": flat.revision,
                    "confirmAuthoritativeDestroy": true
                }
            }),
        )
        .await
        .unwrap();

        let after_flat = ctx.store.get().unwrap().settings;
        assert!(after_flat.profiles.profiles[0].account_ids.is_empty());
        assert_eq!(after_flat.layout.account_order.len(), 0);
        assert_eq!(
            after_flat.layout.account_tree_order,
            vec![format!("group:{group_id}")]
        );
        assert_eq!(ctx.updated.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn apply_settings_patch_strips_local_container_account_from_account_groups() {
        let dir = TempDir::new();
        let store = SettingsStore::open(&dir.0).unwrap();
        let core = MailxCore::open(
            &dir.0,
            Arc::new(MemorySecrets::default()),
            tokio::runtime::Handle::current(),
            Arc::new(|_: &mailx_core::CoreEvent| {}),
        )
        .unwrap();
        let remote = create_test_account(&core, "remote@example.test");
        core.create_local_folder("Archive", None).unwrap();
        let local_account = core
            .accounts_list()
            .unwrap()
            .into_iter()
            .find(|acc| {
                matches!(
                    acc.authentication,
                    mailx_core::AccountAuthenticationSummary::Local
                )
            })
            .expect("local container account should exist");
        let remote_id = Uuid::parse_str(&remote.id).unwrap();
        let local_id = Uuid::parse_str(&local_account.id).unwrap();
        let group_id = Uuid::new_v4();
        let ctx = TestCtx {
            core,
            store,
            updated: Mutex::new(Vec::new()),
        };

        let snapshot = crate::settings::apply_settings_patch(
            &ctx,
            SettingsPatch {
                layout: Some(LayoutSettingsPatch {
                    account_groups: Some(vec![AccountGroup {
                        id: group_id,
                        name: "Remote Only".into(),
                        color: None,
                        account_ids: vec![remote_id, local_id],
                    }]),
                    account_tree_order: Some(vec![
                        format!("account:{local_id}"),
                        format!("group:{group_id}"),
                    ]),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(
            snapshot.settings.layout.account_groups[0].account_ids,
            vec![remote_id]
        );
        assert_eq!(
            snapshot.settings.layout.account_tree_order,
            vec![format!("group:{group_id}")]
        );
    }
}
