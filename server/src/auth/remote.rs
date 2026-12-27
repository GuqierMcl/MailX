//! The remote transport is configured independently of workspace tool permissions.
use serde::{Deserialize, Serialize};

use super::AuthError;
use super::binding::Binding;
use super::settings::{InstanceSettings, SecretEdit};
use crate::access::normalize_hosts;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum RemoteMcp {
    Disabled {},
    Builtin {
        dcr_allowed_hosts: Option<Vec<String>>,
    },
    ExternalOidc {
        introspection_client_id: Option<String>,
    },
}

impl RemoteMcp {
    pub(crate) fn enabled(&self) -> bool {
        !matches!(self, Self::Disabled {})
    }

    pub(crate) fn builtin(&self) -> bool {
        matches!(self, Self::Builtin { .. })
    }

    pub(crate) fn external(&self) -> bool {
        matches!(self, Self::ExternalOidc { .. })
    }

    pub(crate) fn mode(&self) -> &'static str {
        match self {
            Self::Disabled {} => "disabled",
            Self::Builtin { .. } => "builtin",
            Self::ExternalOidc { .. } => "external_oidc",
        }
    }

    pub(crate) fn dcr_hosts(&self) -> Option<&[String]> {
        match self {
            Self::Builtin { dcr_allowed_hosts } => dcr_allowed_hosts.as_deref(),
            _ => None,
        }
    }

    pub(crate) fn introspection_id(&self) -> Option<&str> {
        match self {
            Self::ExternalOidc {
                introspection_client_id,
            } => introspection_client_id.as_deref(),
            _ => None,
        }
    }

    pub(super) fn normalize(
        &mut self,
        origin: &str,
        binding: Option<&Binding>,
    ) -> Result<(), AuthError> {
        if self.enabled() && origin.is_empty() {
            return Err(AuthError::InvalidSetting("mcpOrigin"));
        }
        match self {
            Self::Builtin {
                dcr_allowed_hosts: Some(hosts),
            } => {
                if hosts.is_empty() {
                    return Err(AuthError::InvalidSetting("dcrAllowedHosts"));
                }
                normalize_hosts(hosts, "dcrAllowedHosts")?;
            }
            Self::ExternalOidc {
                introspection_client_id,
            } => {
                let linked = binding
                    .filter(|b| b.verified)
                    .ok_or(AuthError::InvalidSetting("mcpOidc"))?;
                if let Some(id) = introspection_client_id {
                    *id = id.trim().to_owned();
                    if id.is_empty()
                        || id.len() > 512
                        || id.chars().any(char::is_control)
                        || *id == linked.client.client_id
                    {
                        return Err(AuthError::InvalidSetting("introspectionClientId"));
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }
}

impl InstanceSettings {
    pub(super) fn update_remote_mcp(
        &mut self,
        mut remote: RemoteMcp,
        edit: Option<SecretEdit>,
    ) -> Result<bool, AuthError> {
        remote.normalize(&self.values.access.public_origin, self.oidc.as_ref())?;
        let secret = match (remote.external(), edit) {
            (true, Some(action)) => {
                let previous = self.secrets.introspection.as_ref().filter(|_| {
                    remote.introspection_id() == self.values.remote_mcp.introspection_id()
                });
                action.resolve(previous, "introspectionSecret")?
            }
            (false, None) => None,
            _ => return Err(AuthError::InvalidSetting("introspectionSecret")),
        };
        if secret.is_some() != remote.introspection_id().is_some() {
            return Err(AuthError::InvalidSetting("introspectionSecret"));
        }
        if self.values.remote_mcp == remote && self.secrets.introspection == secret {
            return Ok(false);
        }
        self.values.remote_mcp = remote;
        self.secrets.introspection = secret;
        Ok(true)
    }

    pub(crate) fn mcp_resource(&self) -> String {
        format!("{}/mcp", self.values.access.public_origin)
    }
}
