//! Expand file sources only for supported deployment parameters.

use std::collections::HashMap;
use std::path::Path;

use crate::secret_store::read_first_line;

pub fn collect_process_env() -> Result<HashMap<String, String>, String> {
    let raw: HashMap<String, String> = std::env::vars().collect();
    expand_file_vars(raw)
}

/// Recovery depends only on the instance inputs, even when a Web provider is offline.
pub(crate) fn recovery_env(use_env_dir: bool) -> Result<HashMap<String, String>, String> {
    let mut names = vec!["MAILX_MASTER_KEY", "MAILX_BRAND_NAME"];
    if use_env_dir {
        names.push("MAILX_DATA_DIR");
    }
    selected_env(&names)
}

/// Maintenance commands only read files for settings they actually use.
pub(crate) fn selected_env(names: &[&str]) -> Result<HashMap<String, String>, String> {
    let mut vars = HashMap::new();
    for &name in names {
        for key in [name.to_owned(), format!("{name}_FILE")] {
            if let Some(value) = std::env::var_os(&key) {
                let value = value
                    .into_string()
                    .map_err(|_| format!("invalid UTF-8 in {key}"))?;
                vars.insert(key, value);
            }
        }
    }
    expand_file_vars(vars)
}

pub fn expand_file_vars(
    mut vars: HashMap<String, String>,
) -> Result<HashMap<String, String>, String> {
    // A broken optional export mount must never select another directory or
    // prevent the mailbox from starting. Keep padding until path validation.
    if let Some(raw) = vars.get("MAILX_EXPORT_DIR_FILE") {
        let value = crate::config::trim_data_path(raw, "MAILX_EXPORT_DIR_FILE")
            .ok()
            .filter(|path| !path.is_empty())
            .and_then(|path| read_first_line(Path::new(path)).ok())
            .map(|line| line.to_string())
            .unwrap_or_default();
        vars.insert("MAILX_EXPORT_DIR".into(), value);
    }
    // Keep the two master key sources distinct until their exclusivity is checked.
    for name in [
        "MAILX_BIND",
        "MAILX_BODY_BIND",
        "MAILX_BODY_ORIGIN",
        "MAILX_DATA_DIR",
        "MAILX_STATIC_DIR",
        "MAILX_BRAND_NAME",
        "MAILX_APP_TITLE",
        "MAILX_APP_DESCRIPTION",
        "MAILX_CUSTOM_STATIC_DIR",
        "MAILX_CUSTOM_ICON_URL",
        "MAILX_CUSTOM_ICON_DARK_URL",
        "MAILX_CUSTOM_APPLE_TOUCH_ICON_URL",
        "MAILX_CUSTOM_OG_IMAGE_URL",
    ] {
        let key = format!("{name}_FILE");
        let Some(raw) = vars.get(&key) else {
            continue;
        };
        let data_dir = name == "MAILX_DATA_DIR";
        let path = if data_dir {
            crate::config::trim_data_path(raw, &key)?
        } else {
            raw.trim()
        };
        if path.is_empty() {
            if data_dir {
                return Err("MAILX_DATA_DIR_FILE must name a readable file".into());
            }
            continue;
        }
        let value = read_first_line(Path::new(path)).map_err(|e| format!("{key}: {e}"))?;
        let value = if data_dir {
            value.as_str()
        } else {
            value.trim()
        };
        vars.insert(name.to_owned(), value.to_owned());
    }
    Ok(vars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_current_file_sources_and_ignores_unknown_files() {
        let temp = tempfile::tempdir().unwrap();
        let origin = temp.path().join("origin");
        std::fs::write(&origin, "https://body.example.test\n").unwrap();
        let vars = HashMap::from([
            (
                "MAILX_BODY_ORIGIN_FILE".into(),
                origin.to_string_lossy().into_owned(),
            ),
            (
                "MAILX_AUTH_MODE_FILE".into(),
                temp.path().join("missing").to_string_lossy().into_owned(),
            ),
            ("MAILX_MAX_ACTIVE_USERS_FILE".into(), "missing".into()),
            ("MAILX_IDLE_EVICT_SECS_FILE".into(), "missing".into()),
            ("MAILX_PUBLIC_ORIGIN_FILE".into(), "missing".into()),
            ("MAILX_ALLOWED_PRIVATE_HOSTS_FILE".into(), "missing".into()),
            ("MAILX_TRUSTED_PROXIES_FILE".into(), "missing".into()),
        ]);
        let expanded = expand_file_vars(vars).unwrap();
        assert_eq!(expanded["MAILX_BODY_ORIGIN"], "https://body.example.test");
        assert!(!expanded.contains_key("MAILX_AUTH_MODE"));
    }
}
