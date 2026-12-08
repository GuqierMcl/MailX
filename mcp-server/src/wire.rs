//! The one conversion from the shared tool layer to rmcp's wire model.
//!
//! The local MCP server (over IPC) and the remote MCP server (over Streamable
//! HTTP) expose the same `mailx_core::tools` descriptors to clients. Both build
//! `rmcp` tools from a [`ToolDescriptor`] the same way, so the mapping — names,
//! schemas, MCP annotations and `mailx/*` metadata — lives here rather than in
//! each host. A tool's advertised contract then cannot drift between the local
//! and remote endpoints.

use std::sync::Arc;

use mailx_core::tools::ToolDescriptor;
use rmcp::model::{MetaObject, Tool, ToolAnnotations};
use serde_json::{Map, Value, json};

use crate::handler::TOOL_PREFIX;

/// Converts a tool descriptor into the tool an MCP client sees.
pub fn to_tool(descriptor: &ToolDescriptor) -> Tool {
    let mut meta = Map::new();
    meta.insert(
        "mailx/requiredActions".to_owned(),
        serde_json::to_value(&descriptor.required_actions).unwrap_or(Value::Null),
    );
    meta.insert(
        "mailx/limits".to_owned(),
        serde_json::to_value(descriptor.limits).unwrap_or(Value::Null),
    );
    meta.insert(
        "mailx/writesLocalData".to_owned(),
        json!(descriptor.annotations.writes_local_data),
    );
    meta.insert(
        "mailx/writesServerData".to_owned(),
        json!(descriptor.annotations.writes_server_data),
    );
    Tool::new(
        format!("{TOOL_PREFIX}{}", descriptor.id),
        descriptor.description,
        object(&descriptor.input_schema),
    )
    .with_title(descriptor.title)
    .with_raw_output_schema(object(&descriptor.output_schema))
    .with_annotations(
        ToolAnnotations::new()
            .read_only(descriptor.annotations.read_only)
            .destructive(descriptor.annotations.destructive)
            .idempotent(descriptor.annotations.idempotent)
            .open_world(descriptor.annotations.open_world),
    )
    .with_meta(MetaObject(meta))
}

fn object(value: &Value) -> Arc<Map<String, Value>> {
    Arc::new(value.as_object().cloned().unwrap_or_default())
}
