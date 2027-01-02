//! Settings retrieval and patch commands with synchronized core/host side effects.

use mailx_core::secrets::SecretValue;
use mailx_core::{AccountAuthenticationSummary, AppError, SettingsPatch, SettingsSnapshot};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkPasswordArgs {
    pub password: SecretValue,
}

/// Applies a [`SettingsPatch`] through `ctx`, propagating mail settings
/// (`mark_read_on_archive_or_delete`, `offline_window`, `sync_window`),
/// revoking remote-image grants when restricted, and notifying the host.
pub async fn apply_settings_patch<C: HostRpcContext>(
    ctx: &C,
    mut patch: SettingsPatch,
) -> Result<SettingsSnapshot, AppError> {
    let changes_security = patch.security.is_some();
    let changes_mail = patch.mail.is_some();
    let changes_network = patch.network.is_some();
    let needs_local_filter = patch.layout.as_ref().is_some_and(|layout| {
        layout.account_groups.is_some() || layout.account_tree_order.is_some()
    });
    if let Some(profiles) = patch
        .profiles
        .as_ref()
        .and_then(|section| section.profiles.as_ref())
        .filter(|profiles| !profiles.is_empty())
    {
        let accounts = ctx.run_core(|core| core.accounts_list()).await?;
        for profile in profiles {
            if profile.account_ids.iter().any(|id| {
                let id = id.to_string();
                !accounts.iter().any(|account| {
                    account.id == id
                        && !matches!(account.authentication, AccountAuthenticationSummary::Local)
                })
            }) {
                return Err(AppError::validation("profiles.accountIds"));
            }
            if profile.default_sender_account_id.is_some_and(|id| {
                let id = id.to_string();
                !accounts
                    .iter()
                    .any(|account| account.id == id && account.can_send())
            }) {
                return Err(AppError::validation("profiles.defaultSenderAccountId"));
            }
        }
    }
    if needs_local_filter && let Ok(accounts) = ctx.run_core(|core| core.accounts_list()).await {
        let local_uuids: std::collections::HashSet<uuid::Uuid> = accounts
            .into_iter()
            .filter(|account| matches!(account.authentication, AccountAuthenticationSummary::Local))
            .filter_map(|account| uuid::Uuid::parse_str(&account.id).ok())
            .collect();
        if !local_uuids.is_empty()
            && let Some(layout) = patch.layout.as_mut()
        {
            if let Some(groups) = layout.account_groups.as_mut() {
                for group in groups {
                    group.account_ids.retain(|id| !local_uuids.contains(id));
                }
            }
            if let Some(tree_order) = layout.account_tree_order.as_mut() {
                tree_order.retain(|token| {
                    let Some(rest) = token.trim().strip_prefix("account:") else {
                        return true;
                    };
                    let Ok(parsed) = uuid::Uuid::parse_str(rest.trim()) else {
                        return true;
                    };
                    !local_uuids.contains(&parsed)
                });
            }
        }
    }
    let sync_patch_for_dirty = patch.clone();
    let (previous_settings, snapshot) = ctx
        .run_settings(move |store| store.patch_with_previous_settings(patch))
        .await?;
    let previous_security = previous_settings.security.clone();
    if let Ok(core) = ctx.core() {
        core.notify_settings_patch_dirty_with_previous(
            &sync_patch_for_dirty,
            Some(&previous_settings),
        );
    }
    if changes_security
        && previous_security.remote_images_restricted_by(&snapshot.settings.security)
    {
        ctx.on_remote_images_revoked();
    }
    if changes_network {
        let network = snapshot.settings.network.clone();
        if let Ok(changed) = ctx
            .run_core(move |core| core.apply_network_settings(network))
            .await
            && changed
        {
            ctx.on_remote_images_revoked();
        }
    }
    if changes_mail {
        let window = snapshot.settings.mail.sync_window;
        let interval = snapshot.settings.mail.sync_interval;
        let mark_read_on_archive_or_delete = snapshot.settings.mail.mark_read_on_archive_or_delete;
        let unread_counts_main_list_only = snapshot.settings.mail.unread_counts_main_list_only;
        let archive_mode = snapshot.settings.mail.archive_mode;
        let account_archive_modes = snapshot.settings.mail.account_archive_modes.clone();
        let offline_window = snapshot.settings.mail.offline_window;
        let subject_change_threading = snapshot.settings.mail.subject_change_threading;
        let revision = snapshot.revision;
        let _ = ctx
            .run_core(move |core| {
                core.set_mark_read_on_archive_or_delete(mark_read_on_archive_or_delete);
                core.set_unread_counts_main_list_only(unread_counts_main_list_only);
                core.set_archive_policy(archive_mode, account_archive_modes);
                let _ = core.set_offline_window(offline_window, revision);
                let _ = core.set_sync_window(window);
                let _ = core.set_subject_change_threading(subject_change_threading);
                core.set_sync_interval(interval);
                Ok(())
            })
            .await;
        ctx.on_badge_changed();
    }
    ctx.on_settings_updated(&snapshot);
    Ok(snapshot)
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "settings_get" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_settings(|store| store.get()).await?)
            }
            .await,
        ),
        "settings_update" => Some(
            async {
                let args: WriteArgs<SettingsPatch> = parse_args(payload)?;
                to_json(apply_settings_patch(ctx, args.request).await?)
            }
            .await,
        ),
        "network_proxy_password" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.network_proxy_password()).await?)
            }
            .await,
        ),
        "network_set_proxy_password" => Some(
            async {
                let args: NetworkPasswordArgs = parse_args(payload)?;
                let state = ctx
                    .run_core(move |core| core.set_network_proxy_password(args.password))
                    .await?;
                ctx.on_remote_images_revoked();
                to_json(state)
            }
            .await,
        ),
        "network_remove_proxy_password" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                let state = ctx
                    .run_core(|core| core.remove_network_proxy_password())
                    .await?;
                ctx.on_remote_images_revoked();
                to_json(state)
            }
            .await,
        ),
        "network_test_route" => Some(
            async {
                let args: WriteArgs<mailx_core::NetworkRouteTestInput> = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(core.test_network_route(args.request).await?)
            }
            .await,
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use mailx_core::{
        AiService, AppError, ErrorCode, MailxCore, RemoteImagePolicy, SecuritySettings,
        SettingsPatch, SettingsStore, assistant::Assistant,
    };

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("mailx-host-rpc-settings-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct SettingsOnlyCtx {
        store: SettingsStore,
        revocations: AtomicUsize,
    }

    impl HostRpcContext for SettingsOnlyCtx {
        fn core(&self) -> Result<MailxCore, AppError> {
            Err(AppError::new(ErrorCode::StorageUnavailable))
        }

        async fn run_core<T, F>(&self, _op: F) -> Result<T, AppError>
        where
            T: Send + 'static,
            F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static,
        {
            Err(AppError::new(ErrorCode::StorageUnavailable))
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

        fn on_remote_images_revoked(&self) {
            self.revocations.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn revokes_remote_images_only_when_permissions_narrow() {
        let dir = TempDir::new();
        let ctx = SettingsOnlyCtx {
            store: SettingsStore::open(&dir.0).unwrap(),
            revocations: AtomicUsize::new(0),
        };

        // Expanding trust in Ask mode must NOT revoke open document grants.
        apply_settings_patch(
            &ctx,
            SettingsPatch {
                security: Some(SecuritySettings {
                    remote_images: RemoteImagePolicy::Ask,
                    sender_avatars: false,
                    trusted_image_senders: vec!["alice@example.com".into()],
                    trusted_image_domains: vec!["news.example.com".into()],
                }),
                ..SettingsPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(ctx.revocations.load(Ordering::SeqCst), 0);

        // Removing a trusted sender in Ask mode MUST revoke active grants.
        apply_settings_patch(
            &ctx,
            SettingsPatch {
                security: Some(SecuritySettings {
                    remote_images: RemoteImagePolicy::Ask,
                    sender_avatars: false,
                    trusted_image_senders: vec![],
                    trusted_image_domains: vec!["news.example.com".into()],
                }),
                ..SettingsPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(ctx.revocations.load(Ordering::SeqCst), 1);

        // Switching to Automatic does not revoke; switching back to Ask does.
        apply_settings_patch(
            &ctx,
            SettingsPatch {
                security: Some(SecuritySettings {
                    remote_images: RemoteImagePolicy::Automatic,
                    sender_avatars: false,
                    trusted_image_senders: vec![],
                    trusted_image_domains: vec!["news.example.com".into()],
                }),
                ..SettingsPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(ctx.revocations.load(Ordering::SeqCst), 1);

        apply_settings_patch(
            &ctx,
            SettingsPatch {
                security: Some(SecuritySettings {
                    remote_images: RemoteImagePolicy::Ask,
                    sender_avatars: false,
                    trusted_image_senders: vec![],
                    trusted_image_domains: vec!["news.example.com".into()],
                }),
                ..SettingsPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(ctx.revocations.load(Ordering::SeqCst), 2);

        // Switching to Never revokes.
        apply_settings_patch(
            &ctx,
            SettingsPatch {
                security: Some(SecuritySettings {
                    remote_images: RemoteImagePolicy::Never,
                    sender_avatars: false,
                    trusted_image_senders: vec![],
                    trusted_image_domains: vec!["news.example.com".into()],
                }),
                ..SettingsPatch::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(ctx.revocations.load(Ordering::SeqCst), 3);
    }
}
