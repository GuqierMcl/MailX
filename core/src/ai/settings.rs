//! The `ai` section of the settings file. Only the AI commands change it
//! (`SettingsStore::update_ai`); the general settings patch does not accept it.
//! Secrets never live here.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use super::{
    thinking::AiThinkingOverride,
    validation::{
        CUSTOM_PROVIDER_ID, MAX_CONFIGURED_MODELS, MAX_CONNECTIONS, MAX_CONTEXT_LENGTH,
        MAX_CUSTOM_HEADERS, MAX_OUTPUT_LENGTH, MAX_TEMPERATURE, MAX_TOP_P, MIN_CONTEXT_LENGTH,
        MIN_OUTPUT_LENGTH, MIN_TEMPERATURE, MIN_TOP_P, clean_model_name, normalize_base_url,
        normalize_header_name, normalize_name, valid_model_id, valid_provider_id,
    },
};
use crate::{AppError, settings::ServiceRoute};

/// A finite floating-point sampling parameter (`temperature` or `top_p`),
/// rounded to four decimal places with `-0.0` canonicalized to `0.0` so
/// settings equality (`Eq`) and serialization remain deterministic.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(transparent)]
pub struct SamplingFloat(f64);

impl SamplingFloat {
    pub fn new(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        let rounded = (value * 10_000.0).round() / 10_000.0;
        if !rounded.is_finite() {
            return None;
        }
        let normalized = if rounded == 0.0 { 0.0 } else { rounded };
        Some(Self(normalized))
    }

    pub fn get(self) -> f64 {
        self.0
    }

    pub(crate) fn in_range(self, min: f64, max: f64) -> Option<Self> {
        (self.0 >= min && self.0 <= max).then_some(self)
    }
}

impl PartialEq for SamplingFloat {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for SamplingFloat {}

impl<'de> Deserialize<'de> for SamplingFloat {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = f64::deserialize(deserializer)?;
        Self::new(raw).ok_or_else(|| serde::de::Error::custom("sampling parameter must be finite"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AiProtocol {
    /// `/models` and `/chat/completions` with a Bearer key.
    OpenaiCompatible,
    /// `/models` and `/messages` with `x-api-key`.
    Anthropic,
}

/// User-added custom model or per-model parameter overrides on a connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AiModelConfig {
    pub id: String,
    /// Custom display name; `None` uses the provider/catalog name, else `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    /// Custom context window override in tokens (`1024..=10_000_000`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context_length: Option<u32>,
    /// Custom max output tokens override (`256..=1_000_000`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_length: Option<u32>,
    /// Custom tool-calling capability override (`None` = auto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool_call: Option<bool>,
    /// Custom thinking capability override (`None` = auto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thinking: Option<AiThinkingOverride>,
    /// Custom sampling temperature override (`0.0..=2.0`; `None` omits the field).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub temperature: Option<SamplingFloat>,
    /// Custom nucleus sampling (`top_p`) override (`0.0..=1.0`; `None` omits the field).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub top_p: Option<SamplingFloat>,
}

impl AiModelConfig {
    pub(crate) fn normalized(self) -> Option<Self> {
        let id = self.id.trim().to_owned();
        if !valid_model_id(&id) {
            return None;
        }
        let name = match self.name {
            Some(raw) if raw.trim().is_empty() => None,
            Some(raw) => Some(clean_model_name(&raw)?),
            None => None,
        };
        if let Some(context) = self.context_length
            && !(MIN_CONTEXT_LENGTH..=MAX_CONTEXT_LENGTH).contains(&context)
        {
            return None;
        }
        if let Some(output) = self.output_length
            && !(MIN_OUTPUT_LENGTH..=MAX_OUTPUT_LENGTH).contains(&output)
        {
            return None;
        }
        let thinking = match self.thinking {
            Some(override_) => Some(override_.normalized()?),
            None => None,
        };
        let temperature = match self.temperature {
            Some(value) => Some(value.in_range(MIN_TEMPERATURE, MAX_TEMPERATURE)?),
            None => None,
        };
        let top_p = match self.top_p {
            Some(value) => Some(value.in_range(MIN_TOP_P, MAX_TOP_P)?),
            None => None,
        };
        Some(Self {
            id,
            name,
            context_length: self.context_length,
            output_length: self.output_length,
            tool_call: self.tool_call,
            thinking,
            temperature,
            top_p,
        })
    }
}

/// One provider, one key, one address. The same provider may be connected
/// several times.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AiConnection {
    /// Generated by the core.
    pub id: String,
    /// A catalog id, or `custom`.
    pub provider_id: String,
    pub name: String,
    pub protocol: AiProtocol,
    /// Normalized: no trailing `/`; the version segment is part of it.
    pub base_url: String,
    /// Goes through the AI proxy when one is set; otherwise connects directly.
    pub use_proxy: bool,
    /// Names of custom HTTP headers whose values are kept in `SecretStore`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub header_names: Vec<String>,
    /// User-added custom models and per-model parameter overrides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<AiModelConfig>,
}

/// A model of one connection, as it looked when it was chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AiModelRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning: Option<super::ModelThinking>,
    pub connection_id: String,
    pub model_id: String,
    pub name: String,
    pub context_length: Option<u32>,
    pub output_length: Option<u32>,
    /// Whether the model supports tool calls, when the catalog knew. `None`
    /// (unknown, and every older settings file) is treated as "try".
    #[serde(default)]
    #[ts(optional)]
    pub tool_call: Option<bool>,
    /// Custom sampling temperature override (`None` lets the server decide).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub temperature: Option<SamplingFloat>,
    /// Custom `top_p` override (`None` lets the server decide).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub top_p: Option<SamplingFloat>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct AiSettings {
    pub connections: Vec<AiConnection>,
    pub default_model: Option<AiModelRef>,
    /// The model that translates mail; `None` follows `default_model`.
    pub translation_model: Option<AiModelRef>,
    /// The AI proxy, shared by every connection that uses it and by the
    /// catalog and icon downloads.
    pub route: ServiceRoute,
}

impl AiConnection {
    /// Checks and canonicalizes the fields; `None` for a connection that cannot be kept.
    pub(crate) fn normalized(self) -> Option<Self> {
        Uuid::parse_str(&self.id).ok()?;
        let mut seen_headers = HashSet::new();
        let header_names: Vec<String> = self
            .header_names
            .into_iter()
            .filter_map(|name| normalize_header_name(&name))
            .filter(|name| seen_headers.insert(name.to_ascii_lowercase()))
            .take(MAX_CUSTOM_HEADERS)
            .collect();
        let mut seen_models = HashSet::new();
        let models: Vec<AiModelConfig> = self
            .models
            .into_iter()
            .filter_map(AiModelConfig::normalized)
            .filter(|model| seen_models.insert(model.id.clone()))
            .take(MAX_CONFIGURED_MODELS)
            .collect();
        Some(Self {
            provider_id: if valid_provider_id(&self.provider_id) {
                self.provider_id
            } else {
                CUSTOM_PROVIDER_ID.to_owned()
            },
            name: normalize_name(&self.name)?,
            base_url: normalize_base_url(&self.base_url)?,
            header_names,
            models,
            ..self
        })
    }
}

impl AiModelRef {
    pub(crate) fn normalized(self) -> Option<Self> {
        let name = clean_model_name(&self.name).unwrap_or_else(|| self.model_id.clone());
        let temperature = self
            .temperature
            .and_then(|value| value.in_range(MIN_TEMPERATURE, MAX_TEMPERATURE));
        let top_p = self
            .top_p
            .and_then(|value| value.in_range(MIN_TOP_P, MAX_TOP_P));
        valid_model_id(&self.model_id).then_some(Self {
            name,
            temperature,
            top_p,
            ..self
        })
    }
}

impl AiSettings {
    /// Validates client input. Errors name the offending field.
    pub(crate) fn normalized(self) -> Result<Self, AppError> {
        if self.connections.len() > MAX_CONNECTIONS {
            return Err(AppError::validation("ai.connections"));
        }
        self.route.validate("ai.route")?;
        let mut ids = HashSet::new();
        let mut connections = Vec::with_capacity(self.connections.len());
        for connection in self.connections {
            let connection = connection
                .normalized()
                .ok_or_else(|| AppError::validation("ai.connections"))?;
            if !ids.insert(connection.id.clone()) {
                return Err(AppError::validation("ai.connections"));
            }
            connections.push(connection);
        }
        let checked = |model: Option<AiModelRef>, field: &str| match model {
            Some(model) => {
                let model = model
                    .normalized()
                    .ok_or_else(|| AppError::validation(field))?;
                if !ids.contains(&model.connection_id) {
                    return Err(AppError::validation(field));
                }
                Ok(Some(model))
            }
            None => Ok(None),
        };
        let default_model = checked(self.default_model, "ai.defaultModel")?;
        let translation_model = checked(self.translation_model, "ai.translationModel")?;
        Ok(Self {
            connections,
            default_model,
            translation_model,
            route: self.route,
        })
    }

    /// For stored files: drops what cannot be used instead of failing, and
    /// clears a default model whose connection is gone.
    pub(crate) fn sanitized(self) -> Self {
        let mut ids = HashSet::new();
        let connections: Vec<AiConnection> = self
            .connections
            .into_iter()
            .filter_map(AiConnection::normalized)
            .filter(|connection| ids.insert(connection.id.clone()))
            .take(MAX_CONNECTIONS)
            .collect();
        let usable = |model: Option<AiModelRef>| {
            model
                .and_then(AiModelRef::normalized)
                .filter(|model| connections.iter().any(|c| c.id == model.connection_id))
        };
        let default_model = usable(self.default_model);
        let translation_model = usable(self.translation_model);
        Self {
            connections,
            default_model,
            translation_model,
            route: self.route.sanitized(),
        }
    }
}

/// Drops `ai` fields of the wrong type, and connections that do not parse, so
/// a hand-edited file loses only the broken part instead of the whole file.
pub(crate) fn repair_ai(value: &mut serde_json::Value) {
    let Some(section) = value.as_object_mut() else {
        return;
    };
    if let Some(route) = section.get_mut("route").and_then(|v| v.as_object_mut())
        && route.get("username").is_some_and(|v| !v.is_string())
    {
        route.remove("username");
    }
    section.retain(|key, v| match key.as_str() {
        "connections" => v.is_array(),
        "defaultModel" | "translationModel" => {
            v.is_null() || serde_json::from_value::<AiModelRef>(v.clone()).is_ok()
        }
        "route" => serde_json::from_value::<ServiceRoute>(v.clone()).is_ok(),
        _ => true,
    });
    if let Some(connections) = section
        .get_mut("connections")
        .and_then(|v| v.as_array_mut())
    {
        for entry in connections.iter_mut() {
            if let Some(obj) = entry.as_object_mut() {
                if obj.get("headerNames").is_some_and(|v| {
                    !v.is_array()
                        || v.as_array()
                            .is_some_and(|a| !a.iter().all(|s| s.is_string()))
                }) {
                    obj.remove("headerNames");
                }
                if let Some(models) = obj.get_mut("models") {
                    if let Some(arr) = models.as_array_mut() {
                        arr.retain(|m| serde_json::from_value::<AiModelConfig>(m.clone()).is_ok());
                    } else {
                        obj.remove("models");
                    }
                }
            }
        }
        connections.retain(|v| serde_json::from_value::<AiConnection>(v.clone()).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection(id: &str, name: &str, url: &str) -> AiConnection {
        AiConnection {
            id: id.into(),
            provider_id: "openai".into(),
            name: name.into(),
            protocol: AiProtocol::OpenaiCompatible,
            base_url: url.into(),
            use_proxy: false,
            header_names: Vec::new(),
            models: Vec::new(),
        }
    }

    fn id() -> String {
        Uuid::new_v4().to_string()
    }

    #[test]
    fn sanitizing_drops_bad_connections_and_dangling_defaults() {
        let good = connection(&id(), " Mine ", "https://api.openai.com/v1/");
        let gone = connection(&id(), "Gone", "https://example.com/v1");
        let settings = AiSettings {
            connections: vec![
                good.clone(),
                connection("not-a-uuid", "Bad id", "https://example.com/v1"),
                connection(&id(), "  ", "https://example.com/v1"),
                connection(&id(), "Bad url", "ftp://example.com"),
                good.clone(),
            ],
            default_model: Some(AiModelRef {
                connection_id: gone.id.clone(),
                model_id: "m".into(),
                name: "M".into(),
                context_length: None,
                output_length: None,
                reasoning: Default::default(),
                tool_call: None,
                temperature: None,
                top_p: None,
            }),
            translation_model: None,
            route: ServiceRoute::Proxy {
                proxy_kind: crate::accounts::types::ProxyKind::Socks5,
                host: String::new(),
                port: 1080,
                username: String::new(),
            },
        };
        let sanitized = settings.sanitized();
        assert_eq!(sanitized.connections.len(), 1);
        assert_eq!(sanitized.connections[0].name, "Mine");
        assert_eq!(
            sanitized.connections[0].base_url,
            "https://api.openai.com/v1"
        );
        assert_eq!(sanitized.default_model, None);
        assert_eq!(sanitized.route, ServiceRoute::Inherit);
    }

    #[test]
    fn tool_call_survives_normalizing_and_older_files_load_without_it() {
        let json = |extra: &str| {
            format!(
                r#"{{"connectionId":"c","modelId":"m","name":"M","contextLength":null,"outputLength":null{extra}}}"#
            )
        };
        let old: AiModelRef = serde_json::from_str(&json("")).unwrap();
        assert_eq!(old.tool_call, None);
        let new: AiModelRef = serde_json::from_str(&json(r#","toolCall":false"#)).unwrap();
        assert_eq!(new.tool_call, Some(false));
        let kept = new.clone().normalized().unwrap();
        assert_eq!(kept.tool_call, Some(false));
        let text = serde_json::to_string(&kept).unwrap();
        assert!(text.contains(r#""toolCall":false"#), "{text}");
        assert_eq!(serde_json::from_str::<AiModelRef>(&text).unwrap(), kept);
    }

    #[test]
    fn normalizing_rejects_bad_input_with_the_field_name() {
        let ok = connection(&id(), "A", "https://example.com/v1");
        let settings = |connections: Vec<AiConnection>| AiSettings {
            connections,
            ..AiSettings::default()
        };
        assert!(settings(vec![ok.clone()]).normalized().is_ok());
        assert_eq!(
            settings(vec![ok.clone(), ok.clone()])
                .normalized()
                .unwrap_err()
                .field
                .as_deref(),
            Some("ai.connections")
        );
        let many = (0..21)
            .map(|i| connection(&id(), &format!("c{i}"), "https://example.com/v1"))
            .collect();
        assert!(settings(many).normalized().is_err());
        let dangling = AiSettings {
            default_model: Some(AiModelRef {
                connection_id: id(),
                model_id: "m".into(),
                name: "m".into(),
                context_length: None,
                output_length: None,
                reasoning: Default::default(),
                tool_call: None,
                temperature: None,
                top_p: None,
            }),
            ..AiSettings::default()
        };
        assert_eq!(
            dangling.normalized().unwrap_err().field.as_deref(),
            Some("ai.defaultModel")
        );
    }

    #[test]
    fn repair_keeps_the_usable_parts_of_a_damaged_section() {
        let good = serde_json::to_value(connection(&id(), "A", "https://example.com/v1")).unwrap();
        let mut value = serde_json::json!({
            "connections": [good, {"id": 3}, "x", {"id": "a"}],
            "defaultModel": {"connectionId": 5},
            "route": {"kind": "weird"},
            "extra": 1,
        });
        repair_ai(&mut value);
        let settings: AiSettings = serde_json::from_value(value).unwrap();
        assert_eq!(settings.connections.len(), 1);
        assert_eq!(settings.default_model, None);
        assert_eq!(settings.route, ServiceRoute::Inherit);

        let mut value = serde_json::json!({"connections": "nope"});
        repair_ai(&mut value);
        assert!(
            serde_json::from_value::<AiSettings>(value)
                .unwrap()
                .connections
                .is_empty()
        );
    }

    #[test]
    fn sampling_float_rounds_normalizes_and_validates_bounds() {
        assert_eq!(SamplingFloat::new(f64::NAN), None);
        assert_eq!(SamplingFloat::new(f64::INFINITY), None);
        assert_eq!(SamplingFloat::new(1e305), None);
        assert_eq!(SamplingFloat::new(f64::MAX), None);
        assert_eq!(SamplingFloat::new(-0.0), SamplingFloat::new(0.0));
        assert_eq!(
            SamplingFloat::new(0.123456).map(SamplingFloat::get),
            Some(0.1235)
        );

        let cfg = |temperature: Option<f64>, top_p: Option<f64>| AiModelConfig {
            id: "m".into(),
            name: None,
            context_length: None,
            output_length: None,
            tool_call: None,
            thinking: None,
            temperature: temperature.and_then(SamplingFloat::new),
            top_p: top_p.and_then(SamplingFloat::new),
        };
        let ok = cfg(Some(0.7), Some(0.9)).normalized().unwrap();
        assert_eq!(ok.temperature.map(SamplingFloat::get), Some(0.7));
        assert_eq!(ok.top_p.map(SamplingFloat::get), Some(0.9));
        assert!(cfg(Some(2.0), Some(1.0)).normalized().is_some());
        assert!(cfg(Some(0.0), Some(0.0)).normalized().is_some());
        assert!(cfg(Some(-0.1), None).normalized().is_none());
        assert!(cfg(Some(2.1), None).normalized().is_none());
        assert!(cfg(None, Some(-0.01)).normalized().is_none());
        assert!(cfg(None, Some(1.01)).normalized().is_none());
    }
}
