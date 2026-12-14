//! AI provider connection, model selection, catalog, and test commands.

use mailx_core::secrets::SecretValue;
use mailx_core::settings::ServiceRoute;
use mailx_core::{
    AiModelRef, AiModelSource, AppError, RemoveAiModel, SaveAiConnection, SaveAiModel,
};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, IdArgs, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiDefaultModelArgs {
    pub model: Option<AiModelRef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiRouteArgs {
    pub route: ServiceRoute,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiPasswordArgs {
    pub password: SecretValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiCatalogArgs {
    pub refresh: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AiListModelsArgs {
    pub connection_id: String,
    pub source: AiModelSource,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AiTestArgs {
    pub connection_id: String,
    pub model_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AiProviderArgs {
    pub provider_id: String,
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "ai_state" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.ai()?.state().await?)
            }
            .await,
        ),
        "ai_save_connection" => Some(
            async {
                let args: WriteArgs<SaveAiConnection> = parse_args(payload)?;
                let saved = ctx.ai()?.save_connection(args.request).await?;
                if let Ok(core) = ctx.core() {
                    core.notify_ai_dirty(Some(&saved.connection_id), false);
                }
                to_json(saved)
            }
            .await,
        ),
        "ai_remove_connection" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                let res = ctx.ai()?.remove_connection(&args.id).await?;
                if let Ok(core) = ctx.core() {
                    core.notify_ai_dirty(Some(&args.id), true);
                }
                to_json(res)
            }
            .await,
        ),
        "ai_save_model" => Some(
            async {
                let args: WriteArgs<SaveAiModel> = parse_args(payload)?;
                let res = ctx.ai()?.save_model(args.request).await?;
                if let Ok(core) = ctx.core() {
                    core.notify_ai_dirty(None, false);
                }
                to_json(res)
            }
            .await,
        ),
        "ai_remove_model" => Some(
            async {
                let args: RemoveAiModel = parse_args(payload)?;
                let res = ctx
                    .ai()?
                    .remove_model(&args.connection_id, &args.model_id)
                    .await?;
                if let Ok(core) = ctx.core() {
                    core.notify_ai_dirty(None, false);
                }
                to_json(res)
            }
            .await,
        ),
        "ai_set_default_model" => Some(
            async {
                let args: AiDefaultModelArgs = parse_args(payload)?;
                let res = ctx.ai()?.set_default_model(args.model).await?;
                if let Ok(core) = ctx.core() {
                    core.notify_ai_dirty(None, false);
                }
                to_json(res)
            }
            .await,
        ),
        "ai_set_translation_model" => Some(
            async {
                let args: AiDefaultModelArgs = parse_args(payload)?;
                let res = ctx.ai()?.set_translation_model(args.model).await?;
                if let Ok(core) = ctx.core() {
                    core.notify_ai_dirty(None, false);
                }
                to_json(res)
            }
            .await,
        ),
        "ai_set_route" => Some(
            async {
                let args: AiRouteArgs = parse_args(payload)?;
                let res = ctx.ai()?.set_route(args.route).await?;
                if let Ok(core) = ctx.core() {
                    core.notify_ai_dirty(None, false);
                }
                to_json(res)
            }
            .await,
        ),
        "ai_set_proxy_password" => Some(
            async {
                let args: AiPasswordArgs = parse_args(payload)?;
                let res = ctx.ai()?.set_proxy_password(args.password).await?;
                if let Ok(core) = ctx.core() {
                    core.notify_e2ee_dirty(
                        mailx_core::e2ee_sync::model::record_kinds::SECRET_NETWORK,
                        "ai",
                        false,
                    );
                }
                to_json(res)
            }
            .await,
        ),
        "ai_remove_proxy_password" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                let res = ctx.ai()?.remove_proxy_password().await?;
                if let Ok(core) = ctx.core() {
                    core.notify_e2ee_dirty(
                        mailx_core::e2ee_sync::model::record_kinds::SECRET_NETWORK,
                        "ai",
                        true,
                    );
                }
                to_json(res)
            }
            .await,
        ),
        "ai_catalog" => Some(
            async {
                let args: AiCatalogArgs = parse_args(payload)?;
                to_json(ctx.ai()?.catalog(args.refresh).await?)
            }
            .await,
        ),
        "ai_list_models" => Some(
            async {
                let args: AiListModelsArgs = parse_args(payload)?;
                to_json(
                    ctx.ai()?
                        .list_models(&args.connection_id, args.source)
                        .await?,
                )
            }
            .await,
        ),
        "ai_test" => Some(
            async {
                let args: AiTestArgs = parse_args(payload)?;
                let ai = ctx.ai()?;
                to_json(Box::pin(ai.test(&args.connection_id, &args.model_id)).await?)
            }
            .await,
        ),
        "ai_provider_icon" => Some(
            async {
                let args: AiProviderArgs = parse_args(payload)?;
                to_json(ctx.ai()?.provider_icon(&args.provider_id).await?)
            }
            .await,
        ),
        _ => None,
    }
}
