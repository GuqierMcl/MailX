//! Runtime configuration and fail-closed validation for `mailx-server`.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use url::Url;
use zeroize::Zeroizing;

use crate::env_loader::collect_process_env;

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub body_bind_addr: SocketAddr,
    pub body_origin: String,
    pub separate_body_listener: bool,
    pub data_dir: PathBuf,
    pub export_dir: Option<PathBuf>,
    pub external_key_path: Option<PathBuf>,
    pub static_dir: Option<PathBuf>,
    pub web_branding: crate::web_branding::WebBrandingConfig,
    pub(crate) master_key: MasterKeySource,
}

#[derive(Clone)]
pub(crate) enum MasterKeySource {
    Local,
    External(Zeroizing<[u8; 32]>),
}

impl std::fmt::Debug for MasterKeySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Local => "Local",
            Self::External(_) => "External",
        })
    }
}

impl MasterKeySource {
    pub(crate) fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let raw = match (get("MAILX_MASTER_KEY"), get("MAILX_MASTER_KEY_FILE")) {
            (None, None) => return Ok(Self::Local),
            (Some(_), Some(_)) => {
                return Err("Set only one of MAILX_MASTER_KEY and MAILX_MASTER_KEY_FILE".into());
            }
            (Some(value), None) => Zeroizing::new(value),
            (None, Some(path)) => {
                let path = Path::new(trim_data_path(&path, "MAILX_MASTER_KEY_FILE")?);
                if !path.is_file() {
                    return Err("MAILX_MASTER_KEY_FILE must name a readable key file".into());
                }
                crate::secret_store::read_first_line(path)
                    .map_err(|e| format!("MAILX_MASTER_KEY_FILE: {e}"))?
            }
        };
        parse_key_32(&raw)
            .map(Self::External)
            .map_err(|e| format!("invalid external master key: {e}"))
    }
}

pub(crate) fn parse_key_32(raw: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let trimmed = raw.trim();
    if trimmed.len() == 64
        && let Ok(decoded) = hex::decode(trimmed)
        && decoded.len() == 32
    {
        let mut arr = Zeroizing::new([0_u8; 32]);
        arr.copy_from_slice(&decoded);
        return Ok(arr);
    }
    let b64_clean = trimmed.trim_end_matches('=');
    if let Ok(decoded) = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(b64_clean)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(b64_clean))
        && decoded.len() == 32
    {
        let mut arr = Zeroizing::new([0_u8; 32]);
        arr.copy_from_slice(&decoded);
        return Ok(arr);
    }
    Err("expected 32 bytes encoded as 64-char hex or base64/base64url".to_owned())
}

pub(crate) fn normalize_origin(raw: &str, name: &str) -> Result<String, String> {
    let raw = raw.trim();
    let Some((_, authority)) = raw.split_once("://") else {
        return Err(format!("{name} must include a scheme and host"));
    };
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if raw.len() > 2048
        || authority.is_empty()
        || authority.ends_with(':')
        || authority.contains(['@', '/', '\\', '?', '#'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(format!("{name} must be a bare origin"));
    }
    let parsed = Url::parse(raw).map_err(|_| format!("invalid {name}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(format!("{name} must be an http:// or https:// origin"));
    }
    if parsed.port() == Some(0) {
        return Err(format!("{name} must not use port 0"));
    }
    Ok(parsed.origin().ascii_serialization())
}

pub(crate) fn parse_data_dir(raw: &str, name: &str) -> Result<PathBuf, String> {
    let trimmed = trim_data_path(raw, name)?;
    if trimmed.is_empty() {
        return Err(format!("{name} must name a directory"));
    }
    Ok(PathBuf::from(trimmed))
}

// A padded directory or a padded file naming that directory may select a
// different instance. Only trim if the literal path does not exist.
pub(crate) fn trim_data_path<'a>(raw: &'a str, name: &str) -> Result<&'a str, String> {
    let trimmed = raw.trim();
    if raw != trimmed {
        match std::fs::symlink_metadata(raw) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            // Whitespace before a Windows drive letter makes the literal path invalid.
            #[cfg(windows)]
            Err(error) if error.kind() == std::io::ErrorKind::InvalidFilename => {}
            Err(error) => return Err(format!("cannot inspect {name}: {error}")),
            Ok(_) => {
                return Err(format!(
                    "{name} names an existing path with leading or trailing whitespace"
                ));
            }
        }
    }
    if trimmed.chars().any(char::is_control) {
        return Err(format!("{name} must not contain control characters"));
    }
    Ok(trimmed)
}

impl ServerConfig {
    pub fn from_env() -> Result<Self, String> {
        let map = collect_process_env()?;
        Self::from_lookup(|key| map.get(key).cloned())
    }

    pub fn healthcheck_addr() -> Result<SocketAddr, String> {
        let vars = crate::env_loader::selected_env(&["MAILX_BIND"])?;
        let mut addr = parse_bind_addr(
            vars.get("MAILX_BIND").map(String::as_str),
            "MAILX_BIND",
            8080,
        )?;
        if addr.ip().is_unspecified() {
            addr.set_ip(if addr.is_ipv4() {
                std::net::Ipv4Addr::LOCALHOST.into()
            } else {
                std::net::Ipv6Addr::LOCALHOST.into()
            });
        }
        Ok(addr)
    }

    pub fn from_lookup<F>(get: F) -> Result<Self, String>
    where
        F: Fn(&str) -> Option<String>,
    {
        let get_trimmed = |key: &str| -> Option<String> {
            get(key)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };

        let bind_addr = parse_bind_addr(get("MAILX_BIND").as_deref(), "MAILX_BIND", 8080)?;
        let raw_body_bind = get_trimmed("MAILX_BODY_BIND");
        let body_bind_addr = parse_bind_addr(raw_body_bind.as_deref(), "MAILX_BODY_BIND", 8081)?;

        let lo = std::net::Ipv4Addr::LOCALHOST;
        let raw_body_origin = get_trimmed("MAILX_BODY_ORIGIN");
        let separate_body_listener = raw_body_origin.is_some() || raw_body_bind.is_some();
        let body_origin = if separate_body_listener {
            let origin = normalize_origin(
                &raw_body_origin
                    .unwrap_or_else(|| format!("http://{lo}:{}", body_bind_addr.port())),
                "MAILX_BODY_ORIGIN",
            )?;
            if origin == format!("http://{lo}:{}", bind_addr.port()) {
                return Err("MAILX_BODY_ORIGIN must differ from the main listener".to_owned());
            }
            origin
        } else {
            String::new()
        };

        let data_dir = match get("MAILX_DATA_DIR") {
            Some(raw) => parse_data_dir(&raw, "MAILX_DATA_DIR")?,
            None => PathBuf::from("data"),
        };
        let static_dir: Option<PathBuf> = get_trimmed("MAILX_STATIC_DIR").map(Into::into);
        let web_branding = crate::web_branding::WebBrandingConfig::from_lookup(&get_trimmed)?;

        let master_key = MasterKeySource::from_lookup(&get)?;

        Ok(Self {
            bind_addr,
            body_bind_addr,
            body_origin,
            separate_body_listener,
            data_dir,
            export_dir: get("MAILX_EXPORT_DIR")
                .as_deref()
                .and_then(|raw| parse_data_dir(raw, "MAILX_EXPORT_DIR").ok()),
            external_key_path: get_trimmed("MAILX_MASTER_KEY_FILE").map(Into::into),
            static_dir,
            web_branding,
            master_key,
        })
    }
}

fn parse_bind_addr(raw: Option<&str>, name: &str, default_port: u16) -> Result<SocketAddr, String> {
    match raw.map(str::trim).filter(|v| !v.is_empty()) {
        Some(raw) => raw.parse().map_err(|e| format!("invalid {name}: {e}")),
        None => Ok(SocketAddr::from((
            std::net::Ipv4Addr::UNSPECIFIED,
            default_port,
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn export_and_key_paths_do_not_select_a_different_padded_file() {
        let dir = tempfile::tempdir().unwrap();
        let padded = dir.path().join("export ");
        std::fs::create_dir(&padded).unwrap();
        let config = |key: &str, value: &str| {
            ServerConfig::from_lookup(|name| (name == key).then(|| value.to_owned()))
        };
        for raw in [padded.to_str().unwrap(), "/a\tb"] {
            assert!(
                config("MAILX_EXPORT_DIR", raw)
                    .unwrap()
                    .export_dir
                    .is_none()
            );
        }
        let file = dir.path().join("path");
        std::fs::write(&file, format!("{}\r\n", padded.display())).unwrap();
        let expand = |path: &Path| {
            crate::env_loader::expand_file_vars(std::collections::HashMap::from([
                (
                    "MAILX_EXPORT_DIR_FILE".into(),
                    path.to_string_lossy().into_owned(),
                ),
                ("MAILX_EXPORT_DIR".into(), "/exports".into()),
            ]))
            .unwrap()
        };
        assert!(
            config("MAILX_EXPORT_DIR", &expand(&file)["MAILX_EXPORT_DIR"])
                .unwrap()
                .export_dir
                .is_none()
        );
        let ambiguous = dir.path().join("path ");
        std::fs::write(&ambiguous, "other").unwrap();
        std::fs::write(&file, "ab".repeat(32)).unwrap();
        assert!(config("MAILX_MASTER_KEY_FILE", ambiguous.to_str().unwrap()).is_err());
        for path in [ambiguous, dir.path().join("missing")] {
            assert_eq!(expand(&path)["MAILX_EXPORT_DIR"], "");
        }
    }
    #[test]
    fn data_directory_defaults_only_when_omitted() {
        let config = ServerConfig::from_lookup(|_| None).unwrap();
        assert_eq!(config.data_dir, Path::new("data"));
        for input in ["", " \t"] {
            let result = ServerConfig::from_lookup(|name| {
                (name == "MAILX_DATA_DIR").then(|| input.to_owned())
            });
            assert!(result.unwrap_err().contains("MAILX_DATA_DIR"));
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("data-dir");
        std::fs::write(&file, "  \n/persistent").unwrap();
        let env = crate::env_loader::expand_file_vars(std::collections::HashMap::from([(
            "MAILX_DATA_DIR_FILE".into(),
            file.to_string_lossy().into_owned(),
        )]))
        .unwrap();
        assert!(
            ServerConfig::from_lookup(|key| env.get(key).cloned())
                .unwrap_err()
                .contains("MAILX_DATA_DIR")
        );
    }

    #[test]
    fn key_supports_hex_and_base64url_and_fails_closed_otherwise() {
        let hex_val = "ab".repeat(32);
        let cfg = ServerConfig::from_lookup(|k| (k == "MAILX_MASTER_KEY").then(|| hex_val.clone()))
            .unwrap();
        assert!(matches!(cfg.master_key, MasterKeySource::External(ref key) if key[0] == 0xab));

        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([9_u8; 32]);
        let cfg2 =
            ServerConfig::from_lookup(|k| (k == "MAILX_MASTER_KEY").then(|| b64.clone())).unwrap();
        assert!(matches!(cfg2.master_key, MasterKeySource::External(ref key) if **key == [9; 32]));
        assert!(!cfg2.separate_body_listener);
        assert!(cfg2.body_origin.is_empty());

        assert!(
            ServerConfig::from_lookup(|k| (k == "MAILX_MASTER_KEY").then(|| "short".to_owned()))
                .is_err()
        );
    }

    #[test]
    fn configuration_leaves_instance_creation_to_startup() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("fresh");
        let config = ServerConfig::from_lookup(|name| {
            (name == "MAILX_DATA_DIR").then(|| data_dir.to_string_lossy().into_owned())
        })
        .unwrap();
        assert!(matches!(config.master_key, MasterKeySource::Local));
        assert!(!data_dir.exists());
    }

    #[test]
    fn invalid_or_conflicting_external_keys_never_select_local_generation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        let load = |value: Option<&str>| {
            ServerConfig::from_lookup(|name| match name {
                "MAILX_MASTER_KEY_FILE" => Some(path.to_string_lossy().into_owned()),
                "MAILX_MASTER_KEY" => value.map(str::to_owned),
                _ => None,
            })
        };
        assert!(load(None).is_err());
        std::fs::write(&path, "  \n").unwrap();
        assert!(load(None).is_err());
        std::fs::write(&path, "cd".repeat(32)).unwrap();
        assert!(load(Some(&"ab".repeat(32))).is_err());
        let key = load(None).unwrap().master_key;
        assert!(matches!(key, MasterKeySource::External(ref key) if **key == [0xcd; 32]));
        assert_eq!(format!("{key:?}"), "External");
    }

    #[test]
    fn separate_body_origin_must_be_a_distinct_bare_origin() {
        let config = |raw: &str| {
            ServerConfig::from_lookup(|k| (k == "MAILX_BODY_ORIGIN").then(|| raw.to_owned()))
        };
        let cfg = config("https://mail-body.example.net").unwrap();
        assert!(cfg.separate_body_listener);
        for bad in [
            "http://127.0.0.1:8080",
            "https://a@b.test",
            "https://b.test/x/..",
            "https://b.test?x",
        ] {
            assert!(config(bad).is_err());
        }
        for port_zero in [
            format!("{}://mail-body.example.net:0", "https"),
            format!("{}://127.0.0.1:0", "http"),
        ] {
            assert!(config(&port_zero).is_err(), "{port_zero}");
            assert!(
                normalize_origin(&port_zero, "publicOrigin").is_err(),
                "{port_zero}"
            );
        }
    }
}
