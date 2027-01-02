//! Shared fixtures. Also included by `mcp-bridge/tests` via `#[path]`.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use mailx_core::MailxCore;
use mailx_core::events::CoreEvent;
use mailx_core::secrets::{SecretStore, SecretStoreError, SecretValue};
use mailx_core::tools::{McpActivityLog, ToolAudit, ToolCallRecord, Tools};
use mailx_mcp_server::{DEFAULT_MAX_CONNECTIONS, McpConfig};
use serde_json::json;

pub const DEFAULT_TOOL_COUNT: usize = 49;

struct FixtureAudit(McpActivityLog);

impl ToolAudit for FixtureAudit {
    fn record(&self, record: &ToolCallRecord) {
        self.0.record_tool_call(record, "mailx_");
    }
}

#[derive(Default)]
struct MemorySecrets(Mutex<HashMap<String, SecretValue>>);

impl SecretStore for MemorySecrets {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(key.into(), value.clone());
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub tools: Arc<Tools>,
    pub account_id: String,
    pub activity_log: McpActivityLog,
}

impl Fixture {
    /// A real core on a fresh data directory with one account that points at
    /// a closed local port, so nothing ever touches the network.
    pub async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core = MailxCore::open(
            dir.path(),
            Arc::new(MemorySecrets::default()),
            tokio::runtime::Handle::current(),
            Arc::new(|_: &CoreEvent| {}),
        )
        .unwrap();
        let account = core
            .create_account(
                serde_json::from_value(json!({
                    "requestId": "00000000-0000-4000-8000-000000000001",
                    "config": {
                        "displayName": "Test", "emailAddress": "test@example.test", "providerId": null,
                        "imap": {"host": "127.0.0.1", "port": 1, "tls": "implicit", "username": "test"},
                        "smtp": {"host": "127.0.0.1", "port": 1, "tls": "implicit", "username": "test"},
                        "authentication": {"kind": "password", "mode": "shared", "password": {"action": "replace", "value": "x"}},
                        "route": {"kind": "direct"}
                    }
                }))
                .unwrap(),
            )
            .unwrap();
        let default_account = account.id.clone();
        let activity_log = McpActivityLog::new();
        let tools = Arc::new(
            Tools::new(core, move || default_account.clone())
                .with_undo_send_seconds(|| Ok(30))
                .with_audit(Arc::new(FixtureAudit(activity_log.clone()))),
        );
        Self {
            dir,
            tools,
            account_id: account.id,
            activity_log,
        }
    }

    pub fn data_dir(&self) -> &Path {
        self.dir.path()
    }

    pub fn config(&self) -> McpConfig {
        McpConfig {
            data_dir: self.dir.path().to_path_buf(),
            tools: Arc::clone(&self.tools),
            allow_trash: false,
            read_html: false,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            excluded_accounts: Vec::new(),
            activity_log: Some(self.activity_log.clone()),
        }
    }
}
