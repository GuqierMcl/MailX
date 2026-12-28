//! Draft lifecycle and attachment metadata/removal commands.

use mailx_core::{
    AppError, CreateDraftFromRequest, CreateDraftRequest, RemoveAttachmentRequest,
    UpdateDraftRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::{AccountIdArgs, HostRpcContext, IdArgs, RpcScope, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DraftListArgs {
    #[serde(default)]
    pub account_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteDraftArgs {
    id: String,
    #[serde(default, deserialize_with = "revision_if_present")]
    expected_revision: Option<u32>,
}

// Only an omitted revision requests an unconditional list deletion.
fn revision_if_present<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<u32>, D::Error> {
    u32::deserialize(de).map(Some)
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    scope: RpcScope,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "drafts_create" => Some(
            async {
                let args: WriteArgs<CreateDraftRequest> = parse_args(payload)?;
                let default_account = ctx
                    .run_settings(|store| store.get())
                    .await?
                    .settings
                    .compose
                    .default_account_id;
                to_json(
                    ctx.run_core(move |core| core.draft_create(args.request, &default_account))
                        .await?,
                )
            }
            .await,
        ),
        "drafts_create_from" => Some(
            async {
                let args: WriteArgs<CreateDraftFromRequest> = parse_args(payload)?;
                let locale = ctx
                    .run_settings(|store| store.get())
                    .await?
                    .effective_locale;
                to_json(
                    ctx.run_core(move |core| {
                        core.create_draft_from_localized(args.request, locale)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "drafts_list" => Some(
            async {
                let args: DraftListArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.draft_list(args.account_id.as_deref()))
                        .await?,
                )
            }
            .await,
        ),
        "drafts_get" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                scope.check_draft("drafts_get", &args.id)?;
                to_json(ctx.run_core(move |core| core.get_draft(&args.id)).await?)
            }
            .await,
        ),
        "drafts_update" => Some(
            async {
                let args: WriteArgs<UpdateDraftRequest> = parse_args(payload)?;
                scope.check_draft("drafts_update", &args.request.id)?;
                let draft = ctx
                    .run_core(move |core| core.draft_update(args.request))
                    .await?;
                ctx.on_draft_updated(&draft);
                to_json(draft)
            }
            .await,
        ),
        "drafts_delete" => Some(
            async {
                let args: DeleteDraftArgs = parse_args(payload)?;
                scope.check_draft("drafts_delete", &args.id)?;
                ctx.run_core(move |core| match args.expected_revision {
                    Some(revision) => core.delete_draft_at_revision(&args.id, revision),
                    None => core.draft_delete(&args.id),
                })
                .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "attachments_remove" => Some(
            async {
                let args: WriteArgs<RemoveAttachmentRequest> = parse_args(payload)?;
                scope.check_draft("attachments_remove", &args.request.draft_id)?;
                to_json(
                    ctx.run_core(move |core| core.remove_attachment(args.request))
                        .await?,
                )
            }
            .await,
        ),
        "attachments_policy" => Some(
            async {
                let args: AccountIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.attachment_policy(&args.account_id))
                        .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
