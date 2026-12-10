//! Email template management and draft application commands.

use mailx_core::{
    AppError, ApplyDraftTemplateRequest, SaveTemplateFromDraftRequest, SaveTemplateRequest,
    SetAccountTemplateRequest, SetDefaultTemplateRequest,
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
        "templates_list" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.templates_state()).await?)
            }
            .await,
        ),
        "templates_save" => Some(
            async {
                let args: WriteArgs<SaveTemplateRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.save_template(args.request))
                    .await?;
                ctx.on_templates_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "templates_save_from_draft" => Some(
            async {
                let args: WriteArgs<SaveTemplateFromDraftRequest> = parse_args(payload)?;
                scope.check_draft("templates_save_from_draft", &args.request.draft_id)?;
                let updated = ctx
                    .run_core(move |core| core.save_template_from_draft(args.request))
                    .await?;
                ctx.on_templates_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "templates_delete" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.delete_template(&args.id))
                    .await?;
                ctx.on_templates_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "templates_set_default" => Some(
            async {
                let args: WriteArgs<SetDefaultTemplateRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.set_default_template(args.request))
                    .await?;
                ctx.on_templates_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "templates_set_account_default" => Some(
            async {
                let args: WriteArgs<SetAccountTemplateRequest> = parse_args(payload)?;
                let updated = ctx
                    .run_core(move |core| core.set_account_default_template(args.request))
                    .await?;
                ctx.on_templates_changed(&updated);
                to_json(updated)
            }
            .await,
        ),
        "drafts_apply_template" => Some(
            async {
                let args: WriteArgs<ApplyDraftTemplateRequest> = parse_args(payload)?;
                scope.check_draft("drafts_apply_template", &args.request.draft_id)?;
                to_json(
                    ctx.run_core(move |core| core.draft_apply_template(args.request))
                        .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
