//! Call records for hosts. The core has no logging backend, so the layer
//! hands each finished call to a host-provided sink; records never contain
//! mail content, tool arguments or results.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::error::ToolErrorCode;

const MAX_ACTIVITY_ENTRIES: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCallRecord {
    pub request_id: String,
    /// `builtinAgent` or `localMcp`.
    pub principal_kind: &'static str,
    /// Run or connection id.
    pub principal_id: String,
    /// Self-reported MCP client name, display only.
    pub client_name: Option<String>,
    /// As requested, truncated; may name no registered tool.
    pub tool_id: String,
    /// Account and email ids the call touched.
    pub resource_ids: Vec<String>,
    /// `None` on success.
    pub error: Option<ToolErrorCode>,
}

/// Privacy-safe summary of one MCP tool invocation held strictly in memory.
/// Never stores mail content, subjects, addresses, file paths, resource IDs,
/// or raw tool arguments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct McpActivityEntry {
    pub timestamp: String,
    pub client_label: Option<String>,
    pub tool_id: String,
    pub resource_count: usize,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error_code: Option<String>,
}

/// Bounded in-memory ring buffer of recent MCP tool calls (newest first).
/// Cleared when MCP is turned off and never persisted to disk.
#[derive(Clone, Default)]
pub struct McpActivityLog {
    entries: Arc<Mutex<VecDeque<McpActivityEntry>>>,
}

impl McpActivityLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, entry: McpActivityEntry) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.push_front(entry);
            while guard.len() > MAX_ACTIVITY_ENTRIES {
                guard.pop_back();
            }
        }
    }

    /// Records a finished [`ToolCallRecord`] if and only if it originated from
    /// an MCP principal (`principal_kind == "localMcp"`).
    pub fn record_tool_call(&self, record: &ToolCallRecord, tool_prefix: &str) {
        if record.principal_kind != "localMcp" {
            return;
        }
        let tool_id = if record.tool_id.starts_with(tool_prefix) {
            record.tool_id.clone()
        } else {
            format!("{tool_prefix}{}", record.tool_id)
        };
        let error_code = record.error.and_then(|code| {
            serde_json::to_value(code)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
        });
        self.record(McpActivityEntry {
            timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            client_label: record.client_name.clone(),
            tool_id,
            resource_count: record.resource_ids.len(),
            ok: record.error.is_none(),
            error_code,
        });
    }

    pub fn snapshot(&self) -> Vec<McpActivityEntry> {
        self.entries
            .lock()
            .map(|guard| guard.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.clear();
        }
    }
}

pub trait ToolAudit: Send + Sync {
    fn record(&self, record: &ToolCallRecord);
}

/// Drops every record.
pub struct NoAudit;

impl ToolAudit for NoAudit {
    fn record(&self, _record: &ToolCallRecord) {}
}
