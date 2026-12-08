//! Local mail tag management commands shared across hosts.
use mailx_core::{
    AppError, CreateMailTagRequest, MailChangeSource, ReorderMailTagsRequest, UpdateMailTagRequest,
};
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, IdArgs, WriteArgs, parse_args, to_json};

pub async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "tags_list" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.list_mail_tags()).await?)
            }
            .await,
        ),
        "tags_create" => Some(
            async {
                let args: WriteArgs<CreateMailTagRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.create_mail_tag(&args.request, MailChangeSource::User)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "tags_update" => Some(
            async {
                let args: WriteArgs<UpdateMailTagRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.update_mail_tag(&args.request, MailChangeSource::User)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "tags_delete" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.delete_mail_tag(&args.id, MailChangeSource::User))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "tags_reorder" => Some(
            async {
                let args: WriteArgs<ReorderMailTagsRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.reorder_mail_tags(&args.request.tag_ids, MailChangeSource::User)
                    })
                    .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
