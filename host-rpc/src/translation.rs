//! Email translation status, execution, cancellation, cache, and credential commands.

use mailx_core::secrets::SecretValue;
use mailx_core::settings::{AiConsent, TranslationProviderId, TranslationSettings};
use mailx_core::{AiModelTarget, AppError, ErrorCode};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmailIdArgs, EmptyArgs, HostRpcContext, parse_args, to_json, valid_email_id};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranslateArgs {
    pub email_id: String,
    #[serde(default)]
    pub target_language: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetTranslationKeyArgs {
    pub provider: TranslationProviderId,
    pub key: SecretValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveTranslationKeyArgs {
    pub provider: TranslationProviderId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetTranslationProxyPasswordArgs {
    pub password: SecretValue,
}

async fn translation_inputs<C: HostRpcContext>(
    ctx: &C,
) -> Result<(TranslationSettings, String), AppError> {
    let snapshot = ctx.run_settings(|store| store.get()).await?;
    let language = serde_json::to_value(snapshot.effective_locale)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| AppError::new(ErrorCode::Internal))?;
    Ok((snapshot.settings.translation, language))
}

async fn translation_ai_target<C: HostRpcContext>(
    ctx: &C,
    settings: &TranslationSettings,
) -> Result<Option<AiModelTarget>, AppError> {
    if settings.provider != Some(TranslationProviderId::Ai) {
        return Ok(None);
    }
    match ctx.ai()?.translation_target().await {
        Ok(target) => Ok(Some(target)),
        Err(error) if error.code == ErrorCode::AiNotConfigured => {
            Err(AppError::new(ErrorCode::TranslationNotConfigured))
        }
        Err(error) => Err(error),
    }
}

async fn translation_ai_binding<C: HostRpcContext>(
    ctx: &C,
    settings: &TranslationSettings,
) -> Result<Option<AiConsent>, AppError> {
    if settings.provider != Some(TranslationProviderId::Ai) {
        return Ok(None);
    }
    ctx.ai()?.translation_binding().await
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "translation_status" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                let (settings, language) = translation_inputs(ctx).await?;
                let ai = translation_ai_binding(ctx, &settings).await?;
                let core = ctx.core()?;
                to_json(
                    core.translation_status(args.email_id, settings, language, ai)
                        .await?,
                )
            }
            .await,
        ),
        "translation_translate" => Some(
            async {
                let args: TranslateArgs = parse_args(payload)?;
                let (settings, language) = translation_inputs(ctx).await?;
                let ai = translation_ai_target(ctx, &settings).await?;
                let core = ctx.core()?;
                to_json(
                    core.translate_email(
                        args.email_id,
                        settings,
                        language,
                        args.target_language,
                        ai,
                    )
                    .await?,
                )
            }
            .await,
        ),
        "translation_cancel" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                if !valid_email_id(&args.email_id) {
                    return Err(AppError::validation("emailId"));
                }
                ctx.core()?.cancel_translation(&args.email_id);
                Ok(Value::Null)
            }
            .await,
        ),
        "translation_clear" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                ctx.core()?.clear_translation(args.email_id).await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "translation_clear_all" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                ctx.core()?.clear_translations().await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "translation_cache_stats" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.core()?.translation_cache_stats().await?)
            }
            .await,
        ),
        "translation_keys" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.core()?.translation_keys().await?)
            }
            .await,
        ),
        "translation_set_key" => Some(
            async {
                let args: SetTranslationKeyArgs = parse_args(payload)?;
                let core = ctx.core()?;
                let provider = args.provider;
                core.set_translation_key(provider, args.key).await?;
                core.notify_e2ee_dirty(
                    mailx_core::e2ee_sync::model::record_kinds::SECRET_TRANSLATION,
                    provider.as_str(),
                    false,
                );
                to_json(core.translation_keys().await?)
            }
            .await,
        ),
        "translation_remove_key" => Some(
            async {
                let args: RemoveTranslationKeyArgs = parse_args(payload)?;
                let core = ctx.core()?;
                let provider = args.provider;
                core.remove_translation_key(provider).await?;
                core.notify_e2ee_dirty(
                    mailx_core::e2ee_sync::model::record_kinds::SECRET_TRANSLATION,
                    provider.as_str(),
                    true,
                );
                to_json(core.translation_keys().await?)
            }
            .await,
        ),
        "translation_proxy_password" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.core()?.translation_proxy_password().await?)
            }
            .await,
        ),
        "translation_set_proxy_password" => Some(
            async {
                let args: SetTranslationProxyPasswordArgs = parse_args(payload)?;
                to_json(
                    ctx.core()?
                        .set_translation_proxy_password(args.password)
                        .await?,
                )
            }
            .await,
        ),
        "translation_remove_proxy_password" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.core()?.remove_translation_proxy_password().await?)
            }
            .await,
        ),
        "translation_test" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                let (settings, _) = translation_inputs(ctx).await?;
                let ai = translation_ai_target(ctx, &settings).await?;
                let core = ctx.core()?;
                to_json(Box::pin(core.test_translation(settings, ai)).await?)
            }
            .await,
        ),
        _ => None,
    }
}
