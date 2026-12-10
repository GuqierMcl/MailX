//! Email signature management and draft application commands.

use mailx_core::{
    AppError, ApplyDraftSignatureRequest, SaveSignatureRequest, SetAccountSignatureRequest,
    SetDefaultSignatureRequest,
};
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, IdArgs, RpcScope, WriteArgs, parse_args, to_json};

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    scope: RpcScope,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "signatures_list" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.signatures_state()).await?)
            }
            .await,
        ),
        "signatures_save" => Some(
            async {
                let args: WriteArgs<SaveSignatureRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.save_signature(args.request))
                    .await?;
                ctx.on_signatures_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "signatures_delete" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.delete_signature(&args.id))
                    .await?;
                ctx.on_signatures_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "signatures_set_default" => Some(
            async {
                let args: WriteArgs<SetDefaultSignatureRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.set_default_signature(args.request))
                    .await?;
                ctx.on_signatures_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "signatures_set_account_default" => Some(
            async {
                let args: WriteArgs<SetAccountSignatureRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.set_account_default_signature(args.request))
                    .await?;
                ctx.on_signatures_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "drafts_apply_signature" => Some(
            async {
                let args: WriteArgs<ApplyDraftSignatureRequest> = parse_args(payload)?;
                scope.check_draft("drafts_apply_signature", &args.request.draft_id)?;
                to_json(
                    ctx.run_core(move |core| core.draft_apply_signature(args.request))
                        .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
