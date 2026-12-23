//! Assistant-only MCP endpoint. Never dispatch an unknown name to mail tools.
use std::{pin::Pin, sync::Arc, time::Duration};

use mailx_core::{
    AppError,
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
    ) -> Result<CallToolResponse, McpError> {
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
        let failure = |message: &str| {
            CallToolResult::error(vec![ContentBlock::text(message.to_owned())]).into()
        };
        let Ok(_guard) = self.active.try_lock() else {
            return Ok(failure("assistant busy"));
        };
        match tokio::time::timeout(Duration::from_secs(90), (self.run)(input.task, input.text))
            .await
        {
            Ok(Ok(text)) => Ok(CallToolResult::structured(json!({"text":text})).into()),
            Ok(Err(_)) => Ok(failure(
                "preview unavailable; check the assistant and model consent in MailX",
            )),
            Err(_) => Ok(failure("preview timed out")),
        }
    }
}
