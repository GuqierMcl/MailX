//! Everything one AI call needs, resolved from the settings: where it goes,
//! what it signs with and which model it asks. Built by `AiService`; the
//! translation clients only consume it.

use std::fmt;

use super::settings::AiProtocol;
use crate::{net::NetRoute, secrets::SecretValue, settings::AiConsent};

pub struct AiModelTarget {
    /// The connection id and normalized base URL; what consent binds to.
    pub binding: AiConsent,
    /// The catalog id of the provider (`"deepseek"`, `"custom"`).
    pub(crate) provider_id: String,
    pub(crate) protocol: AiProtocol,
    pub(crate) model_id: String,
    /// The model's output limit in tokens, when the catalog knows it.
    pub(crate) output_length: Option<u32>,
    /// The model's context window in tokens, when known.
    pub(crate) context_length: Option<u32>,
    pub(crate) thinking: Option<super::thinking::RequestedThinking>,
    /// Whether the model supports tool calls; `None` when unknown.
    pub(crate) tool_call: Option<bool>,
    /// Optional user-configured sampling temperature (`None` lets the server decide).
    pub(crate) temperature: Option<f64>,
    /// Optional user-configured nucleus sampling (`None` lets the server decide).
    pub(crate) top_p: Option<f64>,
    /// Empty for a connection without a key (local servers).
    pub(crate) key: SecretValue,
    /// Custom HTTP request headers stored in `SecretStore`.
    pub(crate) headers: Vec<(String, SecretValue)>,
    pub(crate) route: NetRoute,
}

impl fmt::Debug for AiModelTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiModelTarget")
            .field("binding", &self.binding)
            .field("provider_id", &self.provider_id)
            .field("protocol", &self.protocol)
            .field("model_id", &self.model_id)
            .field("output_length", &self.output_length)
            .field("header_count", &self.headers.len())
            .finish_non_exhaustive()
    }
}

impl AiModelTarget {
    pub(crate) fn with_context_length(mut self, context_length: Option<u32>) -> Self {
        self.context_length = context_length;
        self
    }

    pub(crate) fn with_thinking(
        mut self,
        thinking: Option<super::thinking::RequestedThinking>,
    ) -> Self {
        self.thinking = thinking;
        self
    }

    pub(crate) fn with_tool_call(mut self, tool_call: Option<bool>) -> Self {
        self.tool_call = tool_call;
        self
    }

    pub(crate) fn with_sampling(mut self, temperature: Option<f64>, top_p: Option<f64>) -> Self {
        self.temperature = temperature;
        self.top_p = top_p;
        self
    }

    pub(crate) fn with_headers(mut self, headers: Vec<(String, SecretValue)>) -> Self {
        self.headers = headers;
        self
    }

    pub(crate) fn exposed_headers(&self) -> Vec<(String, String)> {
        self.headers
            .iter()
            .map(|(name, value)| (name.clone(), value.expose_secret().to_owned()))
            .collect()
    }

    pub(crate) fn new(
        binding: AiConsent,
        provider_id: String,
        protocol: AiProtocol,
        model_id: String,
        output_length: Option<u32>,
        key: String,
        route: NetRoute,
    ) -> Self {
        Self {
            binding,
            provider_id,
            protocol,
            model_id,
            output_length,
            context_length: None,
            thinking: None,
            tool_call: None,
            temperature: None,
            top_p: None,
            key: SecretValue::new(key),
            headers: Vec::new(),
            route,
        }
    }
}
