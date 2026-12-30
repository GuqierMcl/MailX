//! Incoming mail automation rule commands shared across hosts.
use mailx_core::{
    AiMailRuleDraftRequest, AppError, ReorderMailRulesRequest, RunMailRuleRequest,
    UpsertMailRuleRequest,
};
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, IdArgs, WriteArgs, parse_args, to_json};

pub async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "rules_list" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.list_mail_rules()).await?)
            }
            .await,
        ),
        "rules_upsert" => Some(
            async {
                let args: WriteArgs<UpsertMailRuleRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.upsert_mail_rule(&args.request))
                        .await?,
                )
            }
            .await,
        ),
        "rules_delete" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.delete_mail_rule(&args.id))
                        .await?,
                )
            }
            .await,
        ),
        "rules_reorder" => Some(
            async {
                let args: WriteArgs<ReorderMailRulesRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.reorder_mail_rules(&args.request.rule_ids))
                        .await?,
                )
            }
            .await,
        ),
        "rules_preview" => Some(
            async {
                let args: WriteArgs<RunMailRuleRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.preview_mail_rule(&args.request))
                        .await?,
                )
            }
            .await,
        ),
        "rules_run" => Some(
            async {
                let args: WriteArgs<RunMailRuleRequest> = parse_args(payload)?;
                let outcome = ctx
                    .run_core(move |core| core.run_mail_rule(&args.request))
                    .await?;
                if outcome.applied_count > 0 {
                    ctx.on_badge_changed();
                }
                to_json(outcome)
            }
            .await,
        ),
        "rules_ai_draft" => Some(
            async {
                let args: WriteArgs<AiMailRuleDraftRequest> = parse_args(payload)?;
                to_json(
                    ctx.assistant()?
                        .generate_mail_rule_draft(args.request)
                        .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
