//! Local mail category catalog commands shared across hosts.
use mailx_core::{
    AppError, CreateMailCategoryRequest, ListMailCategoriesRequest, MailChangeSource,
    ReorderMailCategoriesRequest, UpdateMailCategoryRequest,
};
use serde_json::Value;

use crate::{HostRpcContext, IdArgs, WriteArgs, parse_args, to_json};

pub async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "categories_list" => Some(
            async {
                let args: ListMailCategoriesRequest = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.list_mail_categories(&args))
                        .await?,
                )
            }
            .await,
        ),
        "categories_create" => Some(
            async {
                let args: WriteArgs<CreateMailCategoryRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.create_mail_category(&args.request, MailChangeSource::User)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "categories_update" => Some(
            async {
                let args: WriteArgs<UpdateMailCategoryRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.update_mail_category(&args.request, MailChangeSource::User)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "categories_delete" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                ctx.run_core(move |core| {
                    core.delete_mail_category(&args.id, MailChangeSource::User)
                })
                .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "categories_reorder" => Some(
            async {
                let args: WriteArgs<ReorderMailCategoriesRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.reorder_mail_categories(
                            &args.request.category_ids,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
