//! Composer writing-assist commands with draft-scoped run ownership checks.

use mailx_core::{AppError, AssistantPurpose, ComposeTask, ErrorCode, RunKind, StartRun};
use serde::Deserialize;
use serde_json::Value;

use crate::assistant::RunIdArgs;
use crate::{EmptyArgs, HostRpcContext, RpcScope, WriteArgs, parse_args, parse_draft_id, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComposeAssistRequest {
    pub draft_id: String,
    pub task: ComposeTask,
}

/// A compose run this scope may follow: any for `Main`, its own draft's for a
/// composer. Anything else reads as unknown (`NotFound`).
pub fn owned_run(scope: RpcScope, run_draft: Option<String>) -> Result<(), AppError> {
    let own = match (scope, run_draft) {
        (_, None) => false,
        (RpcScope::Main, Some(_)) => true,
        (RpcScope::Composer { draft_id }, Some(draft)) => parse_draft_id(&draft) == Some(draft_id),
    };
    if own {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::NotFound))
    }
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    scope: RpcScope,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "compose_assist_state" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.assistant()?.compose_state().await?)
            }
            .await,
        ),
        "compose_assist_grant_consent" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                let consent = ctx
                    .assistant()?
                    .grant_consent_for(AssistantPurpose::Summary)
                    .await?;
                ctx.on_assistant_consent_changed();
                to_json(consent)
            }
            .await,
        ),
        "compose_assist_start" => Some(
            async {
                let args: WriteArgs<ComposeAssistRequest> = parse_args(payload)?;
                scope.check_draft("compose_assist_start", &args.request.draft_id)?;
                let ComposeAssistRequest { draft_id, task } = args.request;
                to_json(
                    ctx.assistant()?
                        .start(StartRun {
                            kind: RunKind::ComposeAssist { draft_id, task },
                        })
                        .await?,
                )
            }
            .await,
        ),
        "compose_assist_cancel" => Some(
            async {
                let args: RunIdArgs = parse_args(payload)?;
                let assistant = ctx.assistant()?;
                owned_run(scope, assistant.compose_run_draft(&args.run_id))?;
                assistant.cancel(&args.run_id)?;
                Ok(Value::Null)
            }
            .await,
        ),
        "compose_assist_snapshot" => Some(
            async {
                let args: RunIdArgs = parse_args(payload)?;
                let assistant = ctx.assistant()?;
                owned_run(scope, assistant.compose_run_draft(&args.run_id))?;
                to_json(assistant.snapshot(&args.run_id)?)
            }
            .await,
        ),
        _ => None,
    }
}
