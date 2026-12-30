//! Built-in assistant run, consent, conversation history, and email summary commands.

use mailx_core::{AppError, AssistantPurpose, ErrorCode, StartRun};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmailIdArgs, EmptyArgs, HostRpcContext, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunIdArgs {
    pub run_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssistantRespondArgs {
    pub run_id: String,
    pub request_id: String,
    pub approved: bool,
    #[serde(default)]
    pub run_rule_now: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssistantListArgs {
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssistantGrantConsentArgs {
    #[serde(default)]
    pub purpose: Option<AssistantPurpose>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationIdArgs {
    pub conversation_id: String,
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "assistant_start" => Some(
            async {
                let args: WriteArgs<StartRun> = parse_args(payload)?;
                to_json(ctx.assistant()?.start(args.request).await?)
            }
            .await,
        ),
        "assistant_cancel" => Some(
            async {
                let args: RunIdArgs = parse_args(payload)?;
                ctx.assistant()?.cancel(&args.run_id)?;
                Ok(Value::Null)
            }
            .await,
        ),
        "assistant_snapshot" => Some(
            async {
                let args: RunIdArgs = parse_args(payload)?;
                to_json(ctx.assistant()?.snapshot(&args.run_id)?)
            }
            .await,
        ),
        "assistant_respond" => Some(
            async {
                let args: AssistantRespondArgs = parse_args(payload)?;
                ctx.assistant()?.respond_with_options(
                    &args.run_id,
                    &args.request_id,
                    args.approved,
                    args.run_rule_now,
                )?;
                Ok(Value::Null)
            }
            .await,
        ),
        "assistant_grant_consent" => Some(
            async {
                let args: AssistantGrantConsentArgs = if payload.is_null() {
                    AssistantGrantConsentArgs::default()
                } else {
                    parse_args(payload)?
                };
                let consent = ctx
                    .assistant()?
                    .grant_consent_for(args.purpose.unwrap_or_default())
                    .await?;
                ctx.on_assistant_consent_changed();
                to_json(consent)
            }
            .await,
        ),
        "assistant_revoke_consent" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                let result = match ctx.assistant() {
                    Ok(assistant) => assistant.revoke_consent(),
                    Err(error) if error.code == ErrorCode::CoreNotReady => {
                        ctx.run_settings(|store| {
                            store.update_assistant(|assistant| {
                                assistant.consented = None;
                                assistant.summary_consented = None;
                                Ok(())
                            })
                        })
                        .await
                    }
                    Err(error) => Err(error),
                };
                result?;
                ctx.on_assistant_consent_changed();
                Ok(Value::Null)
            }
            .await,
        ),
        "assistant_list_conversations" => Some(
            async {
                let args: AssistantListArgs = parse_args(payload)?;
                to_json(
                    ctx.assistant()?
                        .list_conversations(args.limit, args.cursor)
                        .await?,
                )
            }
            .await,
        ),
        "assistant_get_conversation" => Some(
            async {
                let args: ConversationIdArgs = parse_args(payload)?;
                to_json(
                    ctx.assistant()?
                        .mail_conversation(&args.conversation_id)
                        .await?,
                )
            }
            .await,
        ),
        "assistant_delete_conversation" => Some(
            async {
                let args: ConversationIdArgs = parse_args(payload)?;
                ctx.assistant()?
                    .delete_conversation(&args.conversation_id)
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "assistant_clear_conversations" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                ctx.assistant()?.clear_conversations().await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "assistant_email_summary" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                to_json(ctx.assistant()?.email_summary(&args.email_id).await?)
            }
            .await,
        ),
        "assistant_clear_email_summaries" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.assistant()?.clear_email_summaries().await?)
            }
            .await,
        ),
        _ => None,
    }
}
