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
                if let Ok(Some(snapshot)) = ctx
                    .run_settings(move |store| store.remove_account_from_profiles(&account_id))
                    .await
                {
                    if let Ok(core) = ctx.core() {
                        core.set_archive_policy(
                            snapshot.settings.mail.archive_mode,
                            snapshot.settings.mail.account_archive_modes.clone(),
                        );
                        core.notify_profiles_dirty();
                        core.notify_e2ee_dirty(
                            mailx_core::e2ee_sync::model::record_kinds::PREF_MAIL,
                            "singleton",
                            false,
                        );
                    }
                    ctx.on_settings_updated(&snapshot);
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
