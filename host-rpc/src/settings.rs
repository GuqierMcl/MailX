//! Settings retrieval and patch commands with synchronized core/host side effects.

use mailx_core::{
    AccountAuthenticationSummary, AppError, RemoteImagePolicy, SettingsPatch, SettingsSnapshot,
};
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, WriteArgs, parse_args, to_json};

/// Applies a [`SettingsPatch`] through `ctx`, propagating mail settings
/// (`mark_read_on_archive_or_delete`, `prefetch_inbox_bodies`, `sync_window`),
/// revoking remote-image grants when restricted, and notifying the host.
pub async fn apply_settings_patch<C: HostRpcContext>(
    ctx: &C,
    patch: SettingsPatch,
) -> Result<SettingsSnapshot, AppError> {
    let changes_security = patch.security.is_some();
    let changes_mail = patch.mail.is_some();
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
    let snapshot = ctx.run_settings(move |store| store.patch(patch)).await?;
    if changes_security && snapshot.settings.security.remote_images != RemoteImagePolicy::Automatic
    {
        ctx.on_remote_images_revoked();
    }
    let mut prefetch_started = false;
    if changes_mail {
        let window = snapshot.settings.mail.sync_window;
        let mark_read_on_archive_or_delete = snapshot.settings.mail.mark_read_on_archive_or_delete;
        let unread_counts_main_list_only = snapshot.settings.mail.unread_counts_main_list_only;
        let prefetch = snapshot.settings.mail.prefetch_inbox_bodies;
        let revision = snapshot.revision;
        if let Ok(started) = ctx
            .run_core(move |core| {
                core.set_mark_read_on_archive_or_delete(mark_read_on_archive_or_delete);
                core.set_unread_counts_main_list_only(unread_counts_main_list_only);
                let changed = core.set_inbox_prefetch(prefetch, revision)?;
                let _ = core.set_sync_window(window);
                Ok(changed && prefetch)
            })
            .await
        {
            prefetch_started = started;
        }
        ctx.on_badge_changed();
    }
    ctx.on_settings_updated(&snapshot, prefetch_started);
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
        _ => None,
    }
}
