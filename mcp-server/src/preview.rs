//! Assistant-only MCP endpoint. Never dispatch an unknown name to mail tools.
use std::{pin::Pin, sync::Arc, time::Duration};

use mailx_core::{
    AppError, ErrorCode,
    assistant::{MAX_MESSAGE_CHARS, PreviewTask},
};
use rmcp::{
    ErrorData as McpError,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Tool,
        ToolAnnotations,
    },
};
use serde_json::{Value, json};

const NAME: &str = "mailx_assistant_preview";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    task: PreviewTask,
    text: String,
}

pub(crate) fn tool() -> Tool {
    let schema = json!({
        "type": "object", "additionalProperties": false,
        "required": ["task", "text"],
        "properties": {
            "task": {"type":"string", "enum":["summary", "reply"]},
            "text": {"type":"string", "minLength":1, "maxLength":MAX_MESSAGE_CHARS}
        }
    });
    Tool::new(NAME, "Send supplied text to the configured MailX assistant model for a summary or reply preview. May incur costs. Does not read mail, save drafts or send.",
        Arc::new(schema.as_object().unwrap().clone()))
        .with_raw_output_schema(Arc::new(json!({
            "type":"object", "required":["text"], "properties":{"text":{"type":"string"}}, "additionalProperties":false
        }).as_object().unwrap().clone()))
        .with_annotations(ToolAnnotations::new().read_only(true).destructive(false).idempotent(false).open_world(true))
}

type Reply = Pin<Box<dyn Future<Output = Result<String, AppError>> + Send>>;

pub(crate) struct Preview {
    run: Box<dyn Fn(PreviewTask, String) -> Reply + Send + Sync>,
    // Shared across all clients. Never queue a burst of paid requests.
    active: tokio::sync::Mutex<()>,
}

impl Preview {
    pub(crate) fn new<F, Fut>(run: F) -> Self
    where
        F: Fn(PreviewTask, String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<String, AppError>> + Send + 'static,
    {
        Self {
            run: Box::new(move |task, text| Box::pin(run(task, text))),
            active: tokio::sync::Mutex::new(()),
        }
    }

    pub(crate) async fn call(
        &self,
        request: CallToolRequestParams,
        cancelled: impl Future<Output = ()> + Send,
        mut audit: crate::audit::PreviewAudit,
    ) -> Result<CallToolResponse, McpError> {
        audit.outcome = "invalidParams".into();
        if request.name != NAME {
            return Err(McpError::invalid_params("unknown assistant tool", None));
        }
        let invalid = || McpError::invalid_params("expected task and non-empty bounded text", None);
        let input: Input =
            serde_json::from_value(Value::Object(request.arguments.unwrap_or_default()))
                .map_err(|_| invalid())?;
        if input.text.trim().is_empty() || input.text.chars().count() > MAX_MESSAGE_CHARS {
            return Err(invalid());
        }
        let Ok(_guard) = self.active.try_lock() else {
            audit.outcome = "assistantBusy".into();
            return Ok(failure(ErrorCode::AssistantBusy));
        };
        audit.outcome = "cancelled".into();
        let result = tokio::select! {
            biased;
            _ = cancelled => return Err(McpError::internal_error("request cancelled", None)),
            _ = tokio::time::sleep(Duration::from_secs(90)) => Err(ErrorCode::AiTimeout),
            result = async { (self.run)(input.task,input.text).await } => result.map_err(|error| error.code),
        };
        match result {
            Ok(text) => {
                audit.outcome = "ok".into();
                Ok(CallToolResult::structured(json!({"text":text})).into())
            }
            Err(code) => {
                audit.outcome = format!("error:{code:?}");
                Ok(failure(code))
            }
        }
    }
}

fn failure(code: ErrorCode) -> CallToolResponse {
    // Rebuild from the stable code, never forward free-form fields.
    let message = match code {
        ErrorCode::AssistantDisabled => {
            "Check the MailX assistant and consent for its chat model.".to_owned()
        }
        _ => AppError::new(code).message,
    };
    let payload = json!({"code":code,"message":message});
    CallToolResult::error(vec![ContentBlock::text(payload.to_string())]).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> CallToolRequestParams {
        CallToolRequestParams::new(NAME).with_arguments(
            json!({"task":"summary","text":"sensitive"})
                .as_object()
                .unwrap()
                .clone(),
        )
    }

    fn audit() -> crate::audit::PreviewAudit {
        crate::audit::StderrAudit.preview("session", None, "1")
    }

    fn error(result: CallToolResponse) -> Value {
        let CallToolResponse::Complete(body) = result else {
            panic!("expected result")
        };
        let v = serde_json::to_value(body).unwrap();
        assert_eq!(v["isError"], true);
        assert!(v.get("structuredContent").is_none());
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_busy_and_cancellation_release_the_slot() {
        let preview = Preview::new(|_, _| std::future::pending());
        let start = tokio::time::Instant::now();
        let first = preview.call(input(), std::future::pending(), audit());
        tokio::pin!(first);
        tokio::select! {
            biased;
            _ = &mut first => panic!("pending model completed"),
            () = std::future::ready(()) => {}
        }
        let busy = preview
            .call(input(), std::future::pending(), audit())
            .await
            .unwrap();
        assert_eq!(error(busy)["code"], "assistantBusy");
        assert_eq!(error(first.await.unwrap())["code"], "aiTimeout");
        assert_eq!(start.elapsed(), Duration::from_secs(90));
        assert!(
            preview
                .call(input(), std::future::ready(()), audit())
                .await
                .is_err()
        );
        assert!(preview.active.try_lock().is_ok());
    }

    #[tokio::test]
    async fn provider_errors_only_expose_stable_codes_and_local_messages() {
        for code in [
            ErrorCode::AiProxy,
            ErrorCode::AiRateLimited,
            ErrorCode::AiQuotaExceeded,
            ErrorCode::AiNetwork,
            ErrorCode::AiTimeout,
            ErrorCode::AiInvalidResponse,
        ] {
            let preview = Preview::new(move |_, text| async move {
                let mut err = AppError::new(code);
                err.message = text;
                Err(err)
            });
            let reply = error(
                preview
                    .call(input(), std::future::pending(), audit())
                    .await
                    .unwrap(),
            );
            assert_eq!(
                reply,
                json!({"code":code,"message":AppError::new(code).message})
            );
        }
    }
}
