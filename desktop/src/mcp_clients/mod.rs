//! Host-owned integration with local agent configurations. The webview selects
//! a known agent; it can never choose a file path, command, or import URL.
mod bridge_check;
mod config_edit;

use crate::{
    commands::{EmptyArgs, authorize, parse, respond},
    mcp_sidecar::McpClientConfig,
    state::DesktopState,
};
use base64::Engine;
use mailx_core::{ApiResult, AppError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Mutex};
use tauri::{State, WebviewWindow};
use tauri_plugin_opener::OpenerExt;

static CONFIG_WRITE: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum McpAgentId {
    ClaudeCode,
    Codex,
    Cursor,
    OpenCode,
    Hermes,
    Trae,
    KimiCode,
    Zcode,
    Antigravity,
    DeepseekHarness,
}
const AGENTS: [McpAgentId; 10] = [
    McpAgentId::ClaudeCode,
    McpAgentId::Codex,
    McpAgentId::Cursor,
    McpAgentId::OpenCode,
    McpAgentId::Hermes,
    McpAgentId::Trae,
    McpAgentId::KimiCode,
    McpAgentId::Zcode,
    McpAgentId::Antigravity,
    McpAgentId::DeepseekHarness,
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpAgent {
    id: McpAgentId,
    name: &'static str,
    method: &'static str,
    configuration: &'static str,
    available: bool,
    snippet: String,
    docs_url: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    config_path: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpSetupResult {
    state: &'static str,
    agent: McpAgent,
}

#[derive(Clone)]
struct Locations {
    home: PathBuf,
    codex: PathBuf,
    opencode: PathBuf,
    hermes: Result<PathBuf, ()>,
    kimi_code: Result<PathBuf, ()>,
    zcode: Result<PathBuf, ()>,
}

fn resolve_kimi_code_path(
    home: &std::path::Path,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<PathBuf, ()> {
    let Some(custom) = env("KIMI_CODE_HOME").filter(|v| !v.is_empty()) else {
        return Ok(home.join(".kimi-code").join("mcp.json"));
    };
    let text = custom.to_string_lossy();
    if text.trim() != text || text.contains('$') || text.contains('%') {
        return Err(());
    }
    let dir = PathBuf::from(custom);
    if !dir.is_absolute() {
        return Err(());
    }
    Ok(dir.join("mcp.json"))
}

fn resolve_zcode_path(
    home: &std::path::Path,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<PathBuf, ()> {
    // ZCode's user config is fixed at ~/.zcode/cli/config.json; an override
    // points at a different home we cannot safely identify here.
    if env("ZCODE_HOME").is_some_and(|v| !v.is_empty()) {
        return Err(());
    }
    Ok(home.join(".zcode").join("cli").join("config.json"))
}

fn resolve_hermes_path(
    home: &std::path::Path,
    windows: bool,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<PathBuf, ()> {
    for key in [
        "HERMES_PROFILE",
        "HERMES_CONFIG",
        "HERMES_CONFIG_PATH",
        "HERMES_DATA_DIR_SUFFIX",
    ] {
        if env(key).is_some_and(|v| !v.is_empty()) {
            return Err(());
        }
    }
    if env("HERMES_IGNORE_USER_CONFIG").is_some_and(|v| v == "1") {
        return Err(());
    }
    if let Some(backend) = env("HERMES_CONFIG_BACKEND").filter(|v| !v.is_empty())
        && backend != "file"
    {
        return Err(());
    }
    if let Some(custom) = env("HERMES_HOME") {
        let text = custom.to_string_lossy();
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            if trimmed != text || trimmed.contains('$') || trimmed.contains('%') {
                return Err(());
            }
            let dir = PathBuf::from(custom);
            if !dir.is_absolute() {
                return Err(());
            }
            return Ok(dir.join("config.yaml"));
        }
    }
    let dir = if windows {
        match env("LOCALAPPDATA") {
            Some(local_appdata) if !local_appdata.to_string_lossy().trim().is_empty() => {
                let text = local_appdata.to_string_lossy();
                if text.trim() != text {
                    return Err(());
                }
                let base = PathBuf::from(local_appdata);
                if !base.is_absolute() {
                    return Err(());
                }
                base.join("hermes")
            }
            _ => home.join("AppData").join("Local").join("hermes"),
        }
    } else {
        home.join(".hermes")
    };
    if let Some(active) = config_edit::read(&dir.join("active_profile"))? {
        let active = active.trim();
        if !active.is_empty() && active != "default" {
            return Err(());
        }
    }
    Ok(dir.join("config.yaml"))
}
impl Locations {
    fn current() -> Result<Self, ()> {
        let home = std::env::home_dir().ok_or(())?;
        let codex = std::env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"));
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        if !codex.is_absolute() || !config.is_absolute() {
            return Err(());
        }
        let hermes = resolve_hermes_path(&home, cfg!(windows), |key| std::env::var_os(key));
        let kimi_code = resolve_kimi_code_path(&home, |key| std::env::var_os(key));
        let zcode = resolve_zcode_path(&home, |key| std::env::var_os(key));
        Ok(Self {
            home,
            codex,
            opencode: config.join("opencode"),
            hermes,
            kimi_code,
            zcode,
        })
    }
    fn path(&self, id: McpAgentId) -> Result<Option<PathBuf>, ()> {
        Ok(match id {
            McpAgentId::ClaudeCode => {
                // The alternate location is not stable across Claude versions.
                // Do not write a guessed path when the client has an override.
                if std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|v| !v.is_empty()) {
                    return Err(());
                }
                Some(self.home.join(".claude.json"))
            }
            McpAgentId::Codex => Some(self.codex.join("config.toml")),
            McpAgentId::Cursor => Some(self.home.join(".cursor").join("mcp.json")),
            McpAgentId::OpenCode => {
                let json = self.opencode.join("opencode.json");
                let jsonc = self.opencode.join("opencode.jsonc");
                if json.exists() && jsonc.exists() {
                    return Err(());
                }
                Some(if json.exists() { json } else { jsonc })
            }
            McpAgentId::Hermes => Some(self.hermes.clone()?),
            McpAgentId::KimiCode => Some(self.kimi_code.clone()?),
            McpAgentId::Zcode => Some(self.zcode.clone()?),
            McpAgentId::Antigravity => Some(
                self.home
                    .join(".gemini")
                    .join("config")
                    .join("mcp_config.json"),
            ),
            _ => None,
        })
    }
}

fn hermes_interpolates(config: &McpClientConfig) -> bool {
    config.command.contains("${") || config.args.iter().any(|arg| arg.contains("${"))
}

fn entry(config: &McpClientConfig, id: McpAgentId) -> Value {
    if id == McpAgentId::OpenCode {
        let command: Vec<&str> = std::iter::once(config.command.as_str())
            .chain(config.args.iter().map(String::as_str))
            .collect();
        json!({"type":"local","command":command})
    } else {
        json!({"command":config.command,"args":config.args})
    }
}

fn json_path(id: McpAgentId, text: &str) -> Result<Vec<&'static str>, ()> {
    if id == McpAgentId::Zcode {
        return Ok(vec!["mcp", "servers", "mailx"]);
    }
    if id != McpAgentId::OpenCode {
        return Ok(vec!["mcpServers", "mailx"]);
    }
    let mcp = config_edit::json_entry(text, &["mcp"])?;
    // V1 stores server names directly under mcp. Keep an existing V1 layout.
    let legacy = mcp.as_ref().and_then(Value::as_object).is_some_and(|mcp| {
        !mcp.contains_key("servers")
            && mcp.values().any(|value| {
                matches!(
                    value.get("type").and_then(Value::as_str),
                    Some("local" | "remote")
                )
            })
    });
    Ok(if legacy {
        vec!["mcp", "mailx"]
    } else {
        vec!["mcp", "servers", "mailx"]
    })
}

fn current_entry(id: McpAgentId, text: &str) -> Result<Option<Value>, ()> {
    match id {
        McpAgentId::Codex => config_edit::toml_entry(text),
        McpAgentId::Hermes => config_edit::yaml_entry(text),
        _ => config_edit::json_entry(text, &json_path(id, text)?),
    }
}

fn same_connection(current: &Value, expected: &Value) -> bool {
    expected.as_object().is_some_and(|expected| {
        expected
            .iter()
            .all(|(key, value)| current.get(key) == Some(value))
    })
}

fn valid_transport(current: &Value, expected: &Value) -> bool {
    !config_edit::REMOTE_FIELDS
        .iter()
        .any(|key| current.get(key).is_some())
        && current.get("type").is_none_or(|value| {
            value
                == expected
                    .get("type")
                    .unwrap_or(&Value::String("stdio".into()))
        })
        && current
            .get("transport")
            .is_none_or(|value| value.as_str() == Some("stdio"))
}

fn matches_entry(current: &Value, expected: &Value) -> bool {
    same_connection(current, expected)
        && valid_transport(current, expected)
        && current.get("enabled") != Some(&Value::Bool(false))
        && current.get("disabled") != Some(&Value::Bool(true))
}

fn snippet(id: McpAgentId, config: &McpClientConfig, text: Option<&str>) -> String {
    let value = entry(config, id);
    if id == McpAgentId::Codex {
        return config_edit::edit_toml("", Some(&value)).unwrap_or_default();
    }
    if id == McpAgentId::Hermes {
        return config_edit::edit_yaml("", Some(&value)).unwrap_or_default();
    }
    if id == McpAgentId::DeepseekHarness {
        // A dedicated overlay, documented by the official MCP client example.
        // This is not the mcpServers format used by Claude/Cursor.
        return format!(
            "- insert:\n    - id: mailx-mcp\n      name: \"@deepseek-ai/dsh-mcp-client\"\n      config:\n        serverName: mailx\n        transport: stdio\n        command: {}\n        args: {}\n",
            serde_json::to_string(&config.command).unwrap_or_default(),
            serde_json::to_string(&config.args).unwrap_or_default()
        );
    }
    let wrapped = if matches!(id, McpAgentId::Zcode | McpAgentId::OpenCode) {
        if id == McpAgentId::OpenCode
            && text
                .and_then(|t| json_path(id, t).ok())
                .is_some_and(|p| p.len() == 2)
        {
            json!({"mcp":{"mailx":value}})
        } else {
            json!({"mcp":{"servers":{"mailx":value}}})
        }
    } else {
        json!({"mcpServers":{"mailx":value}})
    };
    serde_json::to_string_pretty(&wrapped).unwrap_or_default()
}

fn describe(id: McpAgentId, config: &McpClientConfig, locations: Option<&Locations>) -> McpAgent {
    let (name, method, docs_url) = match id {
        McpAgentId::ClaudeCode => (
            "Claude Code",
            "config",
            "https://code.claude.com/docs/en/mcp",
        ),
        McpAgentId::Codex => (
            "Codex",
            "config",
            "https://developers.openai.com/codex/mcp/",
        ),
        McpAgentId::Cursor => (
            "Cursor",
            "deeplink",
            "https://cursor.com/docs/mcp/install-links",
        ),
        McpAgentId::OpenCode => (
            "OpenCode",
            "config",
            "https://opencode.ai/docs/mcp-servers/",
        ),
        McpAgentId::Hermes => (
            "Hermes",
            "config",
            "https://hermes-agent.nousresearch.com/docs/user-guide/features/mcp",
        ),
        McpAgentId::Trae => (
            "Trae",
            "deeplink",
            "https://docs.trae.ai/ide/mcp-server-install-links",
        ),
        McpAgentId::KimiCode => (
            "Kimi Code",
            "config",
            "https://www.kimi.com/code/docs/en/kimi-code-cli/customization/mcp.html",
        ),
        McpAgentId::Zcode => ("ZCode", "config", "https://zcode.z.ai/docs/mcp-services"),
        McpAgentId::Antigravity => (
            "Antigravity",
            "config",
            "https://antigravity.google/docs/mcp",
        ),
        McpAgentId::DeepseekHarness => (
            "DeepSeek Harness",
            "manual",
            "https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/mcp/mcp-manager/README.md",
        ),
    };
    let path = locations.ok_or(()).and_then(|l| l.path(id));
    let contents = path
        .as_ref()
        .map_err(|_| ())
        .and_then(|p| p.as_ref().map_or(Ok(None), |p| config_edit::read(p)));
    let configuration = if method == "manual" {
        "manual"
    } else if id == McpAgentId::Hermes && hermes_interpolates(config) {
        "unavailable"
    } else if method == "deeplink" && id == McpAgentId::Trae {
        "missing"
    } else {
        match &contents {
            Err(()) => "unavailable",
            Ok(None) => "missing",
            Ok(Some(text)) => match current_entry(id, text) {
                Ok(None) => "missing",
                Ok(Some(current)) if matches_entry(&current, &entry(config, id)) => "configured",
                Ok(Some(_)) => "conflict",
                Err(()) => "unavailable",
            },
        }
    };
    let available = method == "deeplink" || (method != "manual" && configuration != "unavailable");
    let config_path = path.ok().flatten().map(|p| {
        if let Some(locations) = locations {
            p.strip_prefix(&locations.home)
                .map(|tail| format!("~/{}", tail.display()))
                .unwrap_or_else(|_| p.to_string_lossy().into_owned())
        } else {
            p.to_string_lossy().into_owned()
        }
    });
    McpAgent {
        id,
        name,
        method,
        configuration,
        available,
        snippet: snippet(id, config, contents.ok().flatten().as_deref()),
        docs_url,
        config_path,
    }
}

fn import_url(id: McpAgentId, config: &McpClientConfig) -> Option<String> {
    let encoded = base64::engine::general_purpose::STANDARD
        .encode(serde_json::to_vec(&entry(config, id)).ok()?);
    let encoded =
        percent_encoding::utf8_percent_encode(&encoded, percent_encoding::NON_ALPHANUMERIC);
    match id {
        McpAgentId::Cursor => Some(format!(
            "cursor://anysphere.cursor-deeplink/mcp/install?name=mailx&config={encoded}"
        )),
        McpAgentId::Trae => Some(format!(
            "trae://trae.ai-ide/mcp-import?type=stdio&name=mailx&config={encoded}"
        )),
        _ => None,
    }
}

fn modify(
    id: McpAgentId,
    config: &McpClientConfig,
    locations: &Locations,
    replace: bool,
    remove: bool,
) -> Result<&'static str, ()> {
    let _guard = CONFIG_WRITE.lock().map_err(|_| ())?;
    if id == McpAgentId::Hermes && hermes_interpolates(config) {
        return Ok("unavailable");
    }
    let Some(path) = locations.path(id)? else {
        return Ok("unavailable");
    };
    let before = config_edit::read(&path)?;
    let empty = if matches!(id, McpAgentId::Codex | McpAgentId::Hermes) {
        ""
    } else {
        "{}\n"
    };
    let text = before.as_deref().unwrap_or(empty);
    let current = current_entry(id, text)?;
    let mut expected = entry(config, id);
    if remove {
        let Some(ref current) = current else {
            return Ok("unchanged");
        };
        if !same_connection(current, &expected) || !valid_transport(current, &expected) {
            return Ok("conflict");
        }
    } else {
        if current
            .as_ref()
            .is_some_and(|current| matches_entry(current, &expected))
        {
            return Ok("unchanged");
        }
        if current.is_some() && !replace {
            return Ok("conflict");
        }
    }
    if !remove {
        // Explicit repair also re-enables this entry, preserving unrelated options.
        if current
            .as_ref()
            .is_some_and(|value| value.get("enabled").is_some())
        {
            expected["enabled"] = Value::Bool(true);
        }
        if current
            .as_ref()
            .is_some_and(|value| value.get("disabled").is_some())
        {
            expected["disabled"] = Value::Bool(false);
        }
    }
    let new_entry = (!remove).then_some(&expected);
    let after = match id {
        McpAgentId::Codex => config_edit::edit_toml(text, new_entry)?,
        McpAgentId::Hermes => config_edit::edit_yaml(text, new_entry)?,
        _ => config_edit::edit_json(text, &json_path(id, text)?, new_entry)?,
    };
    config_edit::write(&path, before.as_deref(), &after)?;
    Ok(if remove { "removed" } else { "configured" })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetupArgs {
    id: McpAgentId,
    #[serde(default)]
    replace: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentArgs {
    id: McpAgentId,
}

/// Returns true when at least one already-configured external MCP client points
/// to a different command or `--discovery` path than `data_dir` (for example
/// after migrating MailX's data storage directory).
pub(crate) fn any_agent_needs_refresh(data_dir: &std::path::Path) -> bool {
    let Ok(config) = crate::mcp_sidecar::current_client_config(data_dir) else {
        return false;
    };
    let locations = Locations::current();
    AGENTS
        .iter()
        .any(|id| describe(*id, &config, locations.as_ref().ok()).configuration == "conflict")
}

#[tauri::command]
pub(crate) async fn mcp_agents(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<Vec<McpAgent>>, ()> {
    let args = authorize(&window, "mcp_agents").and_then(|_| parse::<EmptyArgs>(request.body()));
    let result = match args {
        Err(error) => Err(error),
        Ok(_) => {
            let config = state
                .data_dir()
                .and_then(|dir| crate::mcp_sidecar::current_client_config(&dir));
            match config {
                Err(error) => Err(error),
                Ok(config) => tauri::async_runtime::spawn_blocking(move || {
                    let locations = Locations::current().ok();
                    AGENTS
                        .into_iter()
                        .map(|id| describe(id, &config, locations.as_ref()))
                        .collect()
                })
                .await
                .map_err(|_| AppError::new(ErrorCode::StorageUnavailable)),
            }
        }
    };
    Ok(respond(result))
}

#[tauri::command]
pub(crate) async fn mcp_agent_setup(
    app: tauri::AppHandle,
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<McpSetupResult>, ()> {
    let args =
        authorize(&window, "mcp_agent_setup").and_then(|_| parse::<SetupArgs>(request.body()));
    let result = match args {
        Err(error) => Err(error),
        Ok(args) => setup(&app, &state, args).await,
    };
    Ok(respond(result))
}
async fn setup(
    app: &tauri::AppHandle,
    state: &DesktopState,
    args: SetupArgs,
) -> Result<McpSetupResult, AppError> {
    let config = crate::mcp_sidecar::current_client_config(&state.data_dir()?)?;
    if let Some(url) = import_url(args.id, &config) {
        let state = if app.opener().open_url(url, None::<&str>).is_ok() {
            "handoff"
        } else {
            "unavailable"
        };
        let locations = Locations::current().ok();
        return Ok(McpSetupResult {
            state,
            agent: describe(args.id, &config, locations.as_ref()),
        });
    }
    tauri::async_runtime::spawn_blocking(move || {
        let locations = Locations::current().ok();
        let state = locations
            .as_ref()
            .and_then(|locations| modify(args.id, &config, locations, args.replace, false).ok())
            .unwrap_or("unavailable");
        McpSetupResult {
            state,
            agent: describe(args.id, &config, locations.as_ref()),
        }
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))
}

#[tauri::command]
pub(crate) async fn mcp_agent_remove(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<McpSetupResult>, ()> {
    let args =
        authorize(&window, "mcp_agent_remove").and_then(|_| parse::<AgentArgs>(request.body()));
    let result = match args {
        Err(error) => Err(error),
        Ok(args) => remove(&state, args.id).await,
    };
    Ok(respond(result))
}
async fn remove(state: &DesktopState, id: McpAgentId) -> Result<McpSetupResult, AppError> {
    let config = crate::mcp_sidecar::current_client_config(&state.data_dir()?)?;
    tauri::async_runtime::spawn_blocking(move || {
        let locations = Locations::current().ok();
        let state = locations
            .as_ref()
            .and_then(|locations| modify(id, &config, locations, false, true).ok())
            .unwrap_or("unavailable");
        McpSetupResult {
            state,
            agent: describe(id, &config, locations.as_ref()),
        }
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))
}

#[tauri::command]
pub(crate) async fn mcp_diagnose(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<bridge_check::McpDiagnostic>, ()> {
    let args = authorize(&window, "mcp_diagnose").and_then(|_| parse::<EmptyArgs>(request.body()));
    let result = match args {
        Err(error) => Err(error),
        Ok(_) => {
            if !state.mcp_enabled() {
                Ok(bridge_check::McpDiagnostic::failure("disabled"))
            } else {
                match state
                    .data_dir()
                    .and_then(|data_dir| crate::mcp_sidecar::current_client_config(&data_dir))
                {
                    Ok(config) => Ok(bridge_check::run(&config).await),
                    Err(_) => Ok(bridge_check::McpDiagnostic::failure("bridgeUnavailable")),
                }
            }
        }
    };
    Ok(respond(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    fn config() -> McpClientConfig {
        McpClientConfig {
            command: "/Applications/邮件 Work/mailx-mcp".into(),
            args: vec!["--discovery".into(), "/data/用户/mcp.json".into()],
            display: crate::mcp_sidecar::McpClientDisplay {
                command: "bridge".into(),
                discovery: "data".into(),
            },
        }
    }
    fn locations(home: &Path) -> Locations {
        Locations {
            home: home.into(),
            codex: home.join(".codex"),
            opencode: home.join(".config/opencode"),
            hermes: Ok(home.join(".hermes/config.yaml")),
            kimi_code: Ok(home.join(".kimi-code/mcp.json")),
            zcode: Ok(home.join(".zcode/cli/config.json")),
        }
    }
    #[test]
    fn zcode_uses_nested_servers_and_preserves_other_cli_settings() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.path(McpAgentId::Zcode).unwrap().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "{\"plugins\":{\"enabledPlugins\":{\"visualize@zcode-plugins-official\":true}},\"mcp\":{\"servers\":{\"other\":{\"command\":\"npx\",\"args\":[\"-y\",\"other\"]}}}}\n",
        )
        .unwrap();
        assert_eq!(
            describe(McpAgentId::Zcode, &config(), Some(&locations)).configuration,
            "missing"
        );
        assert_eq!(
            modify(McpAgentId::Zcode, &config(), &locations, false, false),
            Ok("configured")
        );
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(out.contains("\"visualize@zcode-plugins-official\""));
        assert!(out.contains("\"other\""));
        assert_eq!(
            current_entry(McpAgentId::Zcode, &out).unwrap(),
            Some(entry(&config(), McpAgentId::Zcode))
        );
        assert_eq!(
            describe(McpAgentId::Zcode, &config(), Some(&locations)).configuration,
            "configured"
        );
        assert_eq!(
            modify(McpAgentId::Zcode, &config(), &locations, false, false),
            Ok("unchanged")
        );
        let snippet = snippet(McpAgentId::Zcode, &config(), None);
        assert_eq!(
            serde_json::from_str::<Value>(&snippet).unwrap(),
            json!({"mcp":{"servers":{"mailx":entry(&config(), McpAgentId::Zcode)}}})
        );
        assert_eq!(
            modify(McpAgentId::Zcode, &config(), &locations, false, true),
            Ok("removed")
        );
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(out.contains("\"other\""));
        assert_eq!(current_entry(McpAgentId::Zcode, &out).unwrap(), None);
    }
    #[test]
    fn zcode_rejects_disabled_and_remote_entries() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.path(McpAgentId::Zcode).unwrap().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "{\"mcp\":{\"servers\":{\"mailx\":{\"type\":\"http\",\"url\":\"https://old.example/mcp\",\"enabled\":false,\"timeoutMs\":60000}}}}\n",
        )
        .unwrap();
        assert_eq!(
            describe(McpAgentId::Zcode, &config(), Some(&locations)).configuration,
            "conflict"
        );
        assert_eq!(
            modify(McpAgentId::Zcode, &config(), &locations, false, false),
            Ok("conflict")
        );
        assert_eq!(
            modify(McpAgentId::Zcode, &config(), &locations, true, false),
            Ok("configured")
        );
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(!out.contains("https://old.example/mcp"));
        let repaired: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            repaired["mcp"]["servers"]["mailx"]["enabled"],
            Value::Bool(true)
        );
        assert_eq!(repaired["mcp"]["servers"]["mailx"]["timeoutMs"], 60000);
        assert_eq!(
            describe(McpAgentId::Zcode, &config(), Some(&locations)).configuration,
            "configured"
        );
    }
    #[test]
    fn zcode_path_rejects_home_override_without_hiding_other_clients() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert_eq!(
            resolve_zcode_path(home, |_| None),
            Ok(home.join(".zcode/cli/config.json"))
        );
        assert_eq!(
            resolve_zcode_path(home, |key| (key == "ZCODE_HOME").then(|| "".into())),
            Ok(home.join(".zcode/cli/config.json"))
        );
        assert!(
            resolve_zcode_path(home, |key| {
                (key == "ZCODE_HOME").then(|| "/custom/zcode".into())
            })
            .is_err()
        );
        let mut locations = locations(home);
        locations.zcode = Err(());
        let agent = describe(McpAgentId::Zcode, &config(), Some(&locations));
        assert_eq!(agent.configuration, "unavailable");
        assert!(!agent.available);
        assert!(agent.config_path.is_none());
        assert_eq!(
            modify(McpAgentId::Zcode, &config(), &locations, true, false),
            Err(())
        );
        assert_eq!(
            describe(McpAgentId::Codex, &config(), Some(&locations)).configuration,
            "missing"
        );
    }
    #[test]
    fn preserves_existing_config_repeats_and_removes_only_mailx() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.codex.join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "# keep me\nmodel = \"example\"\n[mcp_servers.other]\ncommand = \"other\"\n",
        )
        .unwrap();
        assert_eq!(
            modify(McpAgentId::Codex, &config(), &locations, false, false),
            Ok("configured")
        );
        let first = std::fs::read_to_string(&path).unwrap();
        assert!(first.contains("# keep me"));
        assert_eq!(
            modify(McpAgentId::Codex, &config(), &locations, false, false),
            Ok("unchanged")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
        assert_eq!(
            modify(McpAgentId::Codex, &config(), &locations, false, true),
            Ok("removed")
        );
        assert!(
            std::fs::read_to_string(path)
                .unwrap()
                .contains("[mcp_servers.other]")
        );
    }
    #[test]
    fn repairs_remote_and_mixed_entries_without_losing_tool_policies() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.codex.join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path,"[mcp_servers.mailx]\nurl = \"https://old.example/mcp\"\nbearer_token_env_var = \"TOKEN\"\ntool_timeout_sec = 120\n").unwrap();
        assert_eq!(
            describe(McpAgentId::Codex, &config(), Some(&locations)).configuration,
            "conflict"
        );
        assert_eq!(
            modify(McpAgentId::Codex, &config(), &locations, false, false),
            Ok("conflict")
        );
        assert_eq!(
            modify(McpAgentId::Codex, &config(), &locations, true, false),
            Ok("configured")
        );
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(!out.contains("url ="));
        assert!(!out.contains("bearer_token_env_var"));
        assert!(out.contains("tool_timeout_sec = 120"));
        assert_eq!(
            describe(McpAgentId::Codex, &config(), Some(&locations)).configuration,
            "configured"
        );
        // A matching command/args must not mask a remaining remote URL.
        let mixed = out + "url = \"https://old.example/mcp\"\n";
        std::fs::write(&path, mixed).unwrap();
        assert_eq!(
            describe(McpAgentId::Codex, &config(), Some(&locations)).configuration,
            "conflict"
        );
        let path = locations.opencode.join("opencode.jsonc");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path,r#"{ // keep
            "mcp":{"servers":{"mailx":{"type":"remote","url":"https://old.example/mcp","headers":{"Authorization":"secret"},"timeout":{"execution":120000}}}}
        }"#).unwrap();
        assert_eq!(
            modify(McpAgentId::OpenCode, &config(), &locations, true, false),
            Ok("configured")
        );
        let out = std::fs::read_to_string(&path).unwrap();
        let saved = current_entry(McpAgentId::OpenCode, &out).unwrap().unwrap();
        assert_eq!(saved["type"], "local");
        assert!(saved.get("url").is_none());
        assert!(saved.get("headers").is_none());
        assert_eq!(saved["timeout"]["execution"], 120000);
        assert!(out.contains("// keep"));
        assert_eq!(
            describe(McpAgentId::OpenCode, &config(), Some(&locations)).configuration,
            "configured"
        );
    }
    #[test]
    fn another_data_directory_requires_explicit_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let a = config();
        let mut b = config();
        b.args[1] = "/other/mcp.json".into();
        assert_eq!(
            modify(McpAgentId::Codex, &a, &locations, false, false),
            Ok("configured")
        );
        assert_eq!(
            modify(McpAgentId::Codex, &b, &locations, false, false),
            Ok("conflict")
        );
        assert_eq!(
            modify(McpAgentId::Codex, &b, &locations, false, true),
            Ok("conflict")
        );
        assert_eq!(
            modify(McpAgentId::Codex, &b, &locations, true, false),
            Ok("configured")
        );
    }
    #[test]
    fn opencode_keeps_legacy_and_modern_layouts() {
        assert_eq!(
            json_path(
                McpAgentId::OpenCode,
                "{\"mcp\":{\"other\":{\"type\":\"local\"}}}"
            )
            .unwrap(),
            vec!["mcp", "mailx"]
        );
        assert_eq!(
            json_path(McpAgentId::OpenCode, "{\"mcp\":{\"servers\":{}}}").unwrap(),
            vec!["mcp", "servers", "mailx"]
        );
        assert_eq!(
            json_path(McpAgentId::OpenCode, "{}").unwrap(),
            vec!["mcp", "servers", "mailx"]
        );
    }
    #[test]
    fn official_import_links_roundtrip_unicode_paths_as_single_server() {
        for id in [McpAgentId::Cursor, McpAgentId::Trae] {
            let link = import_url(id, &config()).unwrap();
            let url = tauri::Url::parse(&link).unwrap();
            let encoded = url
                .query_pairs()
                .find(|(key, _)| key == "config")
                .unwrap()
                .1
                .into_owned();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap();
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value, entry(&config(), id));
            assert!(value.get("mcpServers").is_none());
        }
    }
    #[test]
    fn broken_client_configuration_does_not_hide_other_clients() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.codex.join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "invalid = [").unwrap();
        assert_eq!(
            describe(McpAgentId::Codex, &config(), Some(&locations)).configuration,
            "unavailable"
        );
        assert_eq!(
            describe(McpAgentId::Cursor, &config(), Some(&locations)).configuration,
            "missing"
        );
        assert_eq!(
            describe(McpAgentId::DeepseekHarness, &config(), Some(&locations)).method,
            "manual"
        );
        assert!(
            snippet(McpAgentId::DeepseekHarness, &config(), None)
                .contains("@deepseek-ai/dsh-mcp-client")
        );
    }
    #[test]
    fn hermes_preserves_siblings_repairs_conflicts_and_checks_paths() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.path(McpAgentId::Hermes).unwrap().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let initial = "# keep me\nmodel: anthropic/claude-sonnet-4\nmcp_servers:\n  # keep comment\n  other:\n    command: npx\n    args: [\"-y\", \"other\"]\n";
        std::fs::write(&path, initial).unwrap();
        assert_eq!(
            modify(McpAgentId::Hermes, &config(), &locations, false, false),
            Ok("configured")
        );
        let added = std::fs::read_to_string(&path).unwrap();
        assert!(added.contains("# keep me"));
        assert!(added.contains("# keep comment"));
        assert_eq!(
            describe(McpAgentId::Hermes, &config(), Some(&locations)).configuration,
            "configured"
        );
        assert_eq!(
            modify(McpAgentId::Hermes, &config(), &locations, false, false),
            Ok("unchanged")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), added);
        assert_eq!(
            modify(McpAgentId::Hermes, &config(), &locations, false, true),
            Ok("removed")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

        std::fs::write(
            &path,
            "mcp_servers:\n  mailx:\n    url: \"https://old.example/mcp\"\n    ssl_verify: false\n    enabled: false\n    timeout: 180\n    tools:\n      exclude: [mailx_outbox_send]\n",
        )
        .unwrap();
        assert_eq!(
            describe(McpAgentId::Hermes, &config(), Some(&locations)).configuration,
            "conflict"
        );
        assert_eq!(
            modify(McpAgentId::Hermes, &config(), &locations, false, false),
            Ok("conflict")
        );
        assert_eq!(
            modify(McpAgentId::Hermes, &config(), &locations, true, false),
            Ok("configured")
        );
        let repaired = std::fs::read_to_string(&path).unwrap();
        assert!(!repaired.contains("url:"));
        assert!(!repaired.contains("ssl_verify"));
        assert!(repaired.contains("enabled: true"));
        assert!(repaired.contains("timeout: 180"));
        assert!(repaired.contains("mailx_outbox_send"));
        assert_eq!(
            describe(McpAgentId::Hermes, &config(), Some(&locations)).configuration,
            "configured"
        );

        let mut interpolated = config();
        interpolated.args[1] = "/data/${HOME}/mcp.json".into();
        let unavailable = describe(McpAgentId::Hermes, &interpolated, Some(&locations));
        assert_eq!(unavailable.configuration, "unavailable");
        assert!(!unavailable.available);
        assert_eq!(
            modify(McpAgentId::Hermes, &interpolated, &locations, true, false),
            Ok("unavailable")
        );
    }
    #[test]
    fn hermes_path_respects_platform_defaults_overrides_and_active_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert_eq!(
            resolve_hermes_path(home, false, |_| None),
            Ok(home.join(".hermes/config.yaml"))
        );
        assert_eq!(
            resolve_hermes_path(home, true, |_| None),
            Ok(home.join("AppData/Local/hermes/config.yaml"))
        );
        let local_app = home.join("CustomLocal");
        assert_eq!(
            resolve_hermes_path(home, true, |key| {
                (key == "LOCALAPPDATA").then(|| local_app.as_os_str().to_owned())
            }),
            Ok(local_app.join("hermes/config.yaml"))
        );
        let custom_home = home.join("custom-hermes");
        assert_eq!(
            resolve_hermes_path(home, false, |key| {
                (key == "HERMES_HOME").then(|| custom_home.as_os_str().to_owned())
            }),
            Ok(custom_home.join("config.yaml"))
        );
        assert!(
            resolve_hermes_path(home, false, |key| {
                (key == "HERMES_HOME").then(|| "relative/hermes".into())
            })
            .is_err()
        );
        assert!(
            resolve_hermes_path(home, false, |key| {
                (key == "HERMES_PROFILE").then(|| "work".into())
            })
            .is_err()
        );
        assert!(
            resolve_hermes_path(home, false, |key| {
                (key == "HERMES_CONFIG_BACKEND").then(|| "remote".into())
            })
            .is_err()
        );
        assert_eq!(
            resolve_hermes_path(home, false, |key| {
                (key == "HERMES_CONFIG_BACKEND").then(|| "file".into())
            }),
            Ok(home.join(".hermes/config.yaml"))
        );
        std::fs::create_dir_all(home.join(".hermes")).unwrap();
        std::fs::write(home.join(".hermes/active_profile"), "default\n").unwrap();
        assert_eq!(
            resolve_hermes_path(home, false, |_| None),
            Ok(home.join(".hermes/config.yaml"))
        );
        std::fs::write(home.join(".hermes/active_profile"), "work\n").unwrap();
        assert!(resolve_hermes_path(home, false, |_| None).is_err());
    }
    #[test]
    fn kimi_code_writes_user_level_mcp_json_and_removes_only_mailx() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.path(McpAgentId::KimiCode).unwrap().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "{ // keep\n  \"mcpServers\": {\"other\": {\"command\": \"other\"}}\n}\n",
        )
        .unwrap();
        let agent = describe(McpAgentId::KimiCode, &config(), Some(&locations));
        assert_eq!(agent.configuration, "missing");
        assert!(
            agent
                .config_path
                .as_deref()
                .is_some_and(|path| path.starts_with('~') && path.ends_with("mcp.json"))
        );
        assert_eq!(
            agent.snippet,
            serde_json::to_string_pretty(
                &json!({"mcpServers":{"mailx":entry(&config(), McpAgentId::KimiCode)}})
            )
            .unwrap()
        );
        assert_eq!(
            modify(McpAgentId::KimiCode, &config(), &locations, false, false),
            Ok("configured")
        );
        let added = std::fs::read_to_string(&path).unwrap();
        assert!(added.contains("// keep"));
        assert!(added.contains("\"other\""));
        assert_eq!(
            current_entry(McpAgentId::KimiCode, &added).unwrap(),
            Some(entry(&config(), McpAgentId::KimiCode))
        );
        assert_eq!(
            describe(McpAgentId::KimiCode, &config(), Some(&locations)).configuration,
            "configured"
        );
        assert_eq!(
            modify(McpAgentId::KimiCode, &config(), &locations, false, false),
            Ok("unchanged")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), added);
        assert_eq!(
            modify(McpAgentId::KimiCode, &config(), &locations, false, true),
            Ok("removed")
        );
        let removed = std::fs::read_to_string(&path).unwrap();
        assert!(removed.contains("\"other\""));
        assert_eq!(current_entry(McpAgentId::KimiCode, &removed), Ok(None));
    }
    #[test]
    fn kimi_code_repairs_remote_entries_without_losing_tool_policies() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.path(McpAgentId::KimiCode).unwrap().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{\"mcpServers\":{\"mailx\":{\"command\":\"old\",\"args\":[],\"url\":\"https://old.example/mcp\",\"bearerTokenEnvVar\":\"KIMI_TOKEN\",\"environment_id\":\"remote-box\",\"enabled\":false,\"enabledTools\":[\"mailx_mail_search\"]}}}").unwrap();
        assert_eq!(
            describe(McpAgentId::KimiCode, &config(), Some(&locations)).configuration,
            "conflict"
        );
        assert_eq!(
            modify(McpAgentId::KimiCode, &config(), &locations, false, false),
            Ok("conflict")
        );
        assert_eq!(
            modify(McpAgentId::KimiCode, &config(), &locations, true, false),
            Ok("configured")
        );
        let out = std::fs::read_to_string(&path).unwrap();
        let saved = current_entry(McpAgentId::KimiCode, &out).unwrap().unwrap();
        assert!(saved.get("url").is_none());
        assert!(saved.get("bearerTokenEnvVar").is_none());
        assert!(saved.get("environment_id").is_none());
        assert_eq!(saved["enabled"], Value::Bool(true));
        assert_eq!(saved["enabledTools"], json!(["mailx_mail_search"]));
        assert_eq!(saved["command"], config().command);
        assert_eq!(saved["args"], json!(config().args));
        assert_eq!(
            describe(McpAgentId::KimiCode, &config(), Some(&locations)).configuration,
            "configured"
        );
    }
    #[test]
    fn kimi_code_path_respects_home_override_without_hiding_other_clients() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert_eq!(
            resolve_kimi_code_path(home, |_| None),
            Ok(home.join(".kimi-code/mcp.json"))
        );
        let custom = home.join("custom-kimi");
        assert_eq!(
            resolve_kimi_code_path(home, |key| {
                (key == "KIMI_CODE_HOME").then(|| custom.as_os_str().to_owned())
            }),
            Ok(custom.join("mcp.json"))
        );
        assert!(
            resolve_kimi_code_path(home, |key| {
                (key == "KIMI_CODE_HOME").then(|| "relative/kimi".into())
            })
            .is_err()
        );
        assert!(
            resolve_kimi_code_path(home, |key| {
                (key == "KIMI_CODE_HOME").then(|| "$HOME/kimi".into())
            })
            .is_err()
        );
        assert!(
            resolve_kimi_code_path(home, |key| {
                (key == "KIMI_CODE_HOME").then(|| "~/kimi".into())
            })
            .is_err()
        );
        assert!(
            resolve_kimi_code_path(home, |key| {
                (key == "KIMI_CODE_HOME").then(|| "  ".into())
            })
            .is_err()
        );
        let mut locations = locations(home);
        locations.kimi_code = Err(());
        let agent = describe(McpAgentId::KimiCode, &config(), Some(&locations));
        assert_eq!(agent.configuration, "unavailable");
        assert!(!agent.available);
        assert!(agent.config_path.is_none());
        assert_eq!(
            modify(McpAgentId::KimiCode, &config(), &locations, true, false),
            Err(())
        );
        assert_eq!(
            describe(McpAgentId::Codex, &config(), Some(&locations)).configuration,
            "missing"
        );
    }
    #[test]
    fn antigravity_writes_global_mcp_config_and_removes_only_mailx() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.path(McpAgentId::Antigravity).unwrap().unwrap();
        assert_eq!(
            path,
            dir.path()
                .join(".gemini")
                .join("config")
                .join("mcp_config.json")
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "{\n  \"mcpServers\": {\"other\": {\"command\": \"other\"}}\n}\n",
        )
        .unwrap();
        let agent = describe(McpAgentId::Antigravity, &config(), Some(&locations));
        assert_eq!(agent.configuration, "missing");
        assert!(
            agent
                .config_path
                .as_deref()
                .is_some_and(|p| p.starts_with('~') && p.ends_with("mcp_config.json"))
        );
        assert_eq!(
            agent.snippet,
            serde_json::to_string_pretty(
                &json!({"mcpServers":{"mailx":entry(&config(), McpAgentId::Antigravity)}})
            )
            .unwrap()
        );
        assert_eq!(
            modify(McpAgentId::Antigravity, &config(), &locations, false, false),
            Ok("configured")
        );
        let added = std::fs::read_to_string(&path).unwrap();
        assert!(added.contains("\"other\""));
        assert_eq!(
            current_entry(McpAgentId::Antigravity, &added).unwrap(),
            Some(entry(&config(), McpAgentId::Antigravity))
        );
        assert_eq!(
            describe(McpAgentId::Antigravity, &config(), Some(&locations)).configuration,
            "configured"
        );
        assert_eq!(
            modify(McpAgentId::Antigravity, &config(), &locations, false, false),
            Ok("unchanged")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), added);
        assert_eq!(
            modify(McpAgentId::Antigravity, &config(), &locations, false, true),
            Ok("removed")
        );
        let removed = std::fs::read_to_string(&path).unwrap();
        assert!(removed.contains("\"other\""));
        assert_eq!(current_entry(McpAgentId::Antigravity, &removed), Ok(None));
    }
    #[test]
    fn antigravity_repairs_remote_and_disabled_entries_without_losing_policies() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let path = locations.path(McpAgentId::Antigravity).unwrap().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "{\"mcpServers\":{\"mailx\":{\"serverUrl\":\"https://old.example/mcp\",\"sseUrl\":\"https://old.example/sse\",\"authProviderType\":\"google_credentials\",\"headers\":{\"Authorization\":\"Bearer old\"},\"disabled\":true,\"timeoutSeconds\":600,\"enabledTools\":[\"mailx_mail_search\"]}}}",
        )
        .unwrap();
        assert_eq!(
            describe(McpAgentId::Antigravity, &config(), Some(&locations)).configuration,
            "conflict"
        );
        assert_eq!(
            modify(McpAgentId::Antigravity, &config(), &locations, false, false),
            Ok("conflict")
        );
        assert_eq!(
            modify(McpAgentId::Antigravity, &config(), &locations, true, false),
            Ok("configured")
        );
        let out = std::fs::read_to_string(&path).unwrap();
        let saved = current_entry(McpAgentId::Antigravity, &out)
            .unwrap()
            .unwrap();
        assert!(saved.get("serverUrl").is_none());
        assert!(saved.get("sseUrl").is_none());
        assert!(saved.get("authProviderType").is_none());
        assert!(saved.get("headers").is_none());
        assert_eq!(saved["disabled"], Value::Bool(false));
        assert_eq!(saved["timeoutSeconds"], 600);
        assert_eq!(saved["enabledTools"], json!(["mailx_mail_search"]));
        assert_eq!(saved["command"], config().command);
        assert_eq!(saved["args"], json!(config().args));
        assert_eq!(
            describe(McpAgentId::Antigravity, &config(), Some(&locations)).configuration,
            "configured"
        );
    }
}
