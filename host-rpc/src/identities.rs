//! Sender identity (alias) management and SMTP verification commands.

use mailx_core::{
    AppError, IdentitySmtpTarget, SaveIdentityRequest, SaveIdentitySmtpRequest,
    SavePrimaryIdentityRequest, SetDefaultIdentityRequest, VerifyIdentitySmtp,
};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, IdArgs, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DismissIdentitySuggestionArgs {
    pub account_id: String,
    pub address: String,
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "identities_list" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.identities_list()).await?)
            }
            .await,
        ),
        "identities_save" => Some(
            async {
                let args: WriteArgs<SaveIdentityRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.identity_save(args.request))
                    .await?;
                ctx.on_identities_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "identities_save_smtp" => Some(
            async {
                let args: WriteArgs<SaveIdentitySmtpRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.identity_save_smtp(args.request))
                    .await?;
                ctx.on_identities_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "identities_remove_smtp" => Some(
            async {
                let args: WriteArgs<IdentitySmtpTarget> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.identity_remove_smtp(args.request))
                    .await?;
                ctx.on_identities_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "identities_verify_smtp" => Some(
            async {
                let args: WriteArgs<VerifyIdentitySmtp> = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(Box::pin(core.verify_identity_smtp(args.request)).await?)
            }
            .await,
        ),
        "identities_save_primary" => Some(
            async {
                let args: WriteArgs<SavePrimaryIdentityRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.identity_save_primary(args.request))
                    .await?;
                ctx.on_identities_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "identities_suggestions" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.identities_suggestions()).await?)
            }
            .await,
        ),
        "identities_dismiss_suggestion" => Some(
            async {
                let args: DismissIdentitySuggestionArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.identities_dismiss_suggestion(&args.account_id, &args.address)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "identities_delete" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.identity_delete(&args.id))
                    .await?;
                ctx.on_identities_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "identities_set_default" => Some(
            async {
                let args: WriteArgs<SetDefaultIdentityRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.identity_set_default(args.request))
                    .await?;
                ctx.on_identities_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        _ => None,
    }
}
