//! Collects process environment variables and expands `MAILX_*_FILE` secret files.

use std::collections::HashMap;
use std::path::Path;

use crate::secret_store::read_trimmed_first_line;

const ENV_PREFIX: &str = "MAILX_";
const FILE_SUFFIX: &str = "_FILE";

pub fn collect_process_env() -> Result<HashMap<String, String>, String> {
    let raw: HashMap<String, String> = std::env::vars().collect();
    expand_file_vars(raw)
}

pub fn expand_file_vars(
    mut vars: HashMap<String, String>,
) -> Result<HashMap<String, String>, String> {
    let mut overrides = Vec::new();
    for (key, value) in &vars {
        if key.starts_with(ENV_PREFIX)
            && let Some(base_key) = key.strip_suffix(FILE_SUFFIX)
        {
            let trimmed_path = value.trim();
            if !trimmed_path.is_empty() {
                let first_line = read_trimmed_first_line(Path::new(trimmed_path))
                    .map_err(|e| format!("{key}: {e}"))?;
                overrides.push((base_key.to_owned(), first_line));
            }
        }
    }
    for (base_key, val) in overrides {
        vars.insert(base_key, val);
    }
    Ok(vars)
}
