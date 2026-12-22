//! Reasoning controls advertised by one provider. A model name is never a capability.
use super::settings::{AiConnection, AiProtocol};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex},
};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingLevel {
    Default,
    None,
    Enabled,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
    Budget(u32),
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct ThinkingCapabilities {
    pub toggle: bool,
    pub efforts: Vec<ThinkingLevel>,
    pub min_budget: Option<u32>,
    pub max_budget: Option<u32>,
}

/// User-declared thinking capabilities for a custom or overridden model.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum AiThinkingOverride {
    /// Explicitly disables thinking controls for this model.
    Unsupported,
    /// Open/close switch (`thinking` or `enable_thinking`).
    Toggle,
    /// Discrete effort levels (`none`, `low`, `medium`, `high`, `max`, ...).
    Effort {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        levels: Vec<ThinkingLevel>,
    },
    /// Token budget (Anthropic `budget_tokens`, at least 1024).
    Budget {
        #[serde(rename = "minBudget")]
        min_budget: u32,
        #[serde(default, rename = "maxBudget", skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        max_budget: Option<u32>,
    },
}

fn default_effort_levels() -> Vec<ThinkingLevel> {
    vec![
        ThinkingLevel::None,
        ThinkingLevel::Low,
        ThinkingLevel::Medium,
        ThinkingLevel::High,
        ThinkingLevel::Max,
    ]
}

fn is_valid_effort(level: ThinkingLevel) -> bool {
    matches!(
        level,
        ThinkingLevel::None
            | ThinkingLevel::Minimal
            | ThinkingLevel::Low
            | ThinkingLevel::Medium
            | ThinkingLevel::High
            | ThinkingLevel::Xhigh
            | ThinkingLevel::Max
            | ThinkingLevel::Ultra
    )
}

impl AiThinkingOverride {
    pub(crate) fn normalized(self) -> Option<Self> {
        match self {
            Self::Unsupported => Some(Self::Unsupported),
            Self::Toggle => Some(Self::Toggle),
            Self::Effort { levels } => {
                let mut clean = Vec::new();
                for level in levels {
                    if !is_valid_effort(level) {
                        return None;
                    }
                    if !clean.contains(&level) {
                        clean.push(level);
                    }
                }
                if clean.is_empty() {
                    clean = default_effort_levels();
                }
                Some(Self::Effort { levels: clean })
            }
            Self::Budget {
                min_budget,
                max_budget,
            } => {
                if min_budget < 1024 {
                    return None;
                }
                if let Some(max) = max_budget
                    && max < min_budget
                {
                    return None;
                }
                Some(Self::Budget {
                    min_budget,
                    max_budget,
                })
            }
        }
    }

    pub(crate) fn to_capabilities(&self, protocol: AiProtocol) -> ThinkingCapabilities {
        match self {
            Self::Unsupported => ThinkingCapabilities::default(),
            Self::Toggle => ThinkingCapabilities {
                toggle: true,
                efforts: Vec::new(),
                min_budget: (protocol == AiProtocol::Anthropic).then_some(1024),
                max_budget: None,
            },
            Self::Effort { levels } => {
                let efforts: Vec<ThinkingLevel> = levels
                    .iter()
                    .copied()
                    .filter(|level| is_valid_effort(*level))
                    .collect();
                ThinkingCapabilities {
                    toggle: false,
                    efforts: if efforts.is_empty() {
                        default_effort_levels()
                    } else {
                        efforts
                    },
                    min_budget: None,
                    max_budget: None,
                }
            }
            Self::Budget {
                min_budget,
                max_budget,
            } => ThinkingCapabilities {
                toggle: protocol != AiProtocol::Anthropic,
                efforts: Vec::new(),
                min_budget: Some((*min_budget).max(1024)),
                max_budget: *max_budget,
            },
        }
    }
}

fn integer(v: Option<&Value>) -> Option<u32> {
    u32::try_from(v?.as_u64()?).ok().filter(|n| *n > 0)
}

impl ThinkingCapabilities {
    fn add_efforts(&mut self, values: &Value) {
        for item in values.as_array().into_iter().flatten() {
            let value = item.get("effort").unwrap_or(item);
            if value.is_string()
                && let Ok(level) = serde_json::from_value(value.clone())
                && !matches!(level, ThinkingLevel::Default | ThinkingLevel::Enabled)
                && !self.efforts.contains(&level)
            {
                self.efforts.push(level);
            }
        }
    }

    pub(crate) fn catalog(reasoning: Option<bool>, options: &Value) -> Self {
        let mut caps = Self::default();
        if reasoning == Some(false) {
            return caps;
        }
        for option in options.as_array().into_iter().flatten() {
            match option["type"].as_str() {
                Some("toggle") => caps.toggle = true,
                Some("effort") => caps.add_efforts(&option["values"]),
                Some("budget_tokens") => {
                    let min = integer(option.get("min")).unwrap_or(1024).max(1024);
                    let max = integer(option.get("max"));
                    if max.is_none_or(|n| n >= min) {
                        caps.min_budget = Some(min);
                        caps.max_budget = max;
                    }
                }
                _ => {}
            }
        }
        caps
    }

    pub(crate) fn provider(entry: &Value) -> Option<Self> {
        if entry["reasoning"] == false {
            return Some(Self::default());
        }
        let mut caps = Self::catalog(None, &entry["reasoning_options"]);
        caps.add_efforts(&entry["reasoning_levels"]);
        caps.add_efforts(&entry["supported_reasoning_levels"]);
        (caps != Self::default()).then_some(caps)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ModelThinking {
    pub scope: String,
    pub owner: Option<String>,
    pub capabilities: ThinkingCapabilities,
}

impl ModelThinking {
    pub(crate) fn new(
        c: &AiConnection,
        id: &str,
        owner: Option<String>,
        capabilities: ThinkingCapabilities,
    ) -> Option<Self> {
        if capabilities == ThinkingCapabilities::default() {
            return None;
        }
        let scope = Self::scope(c, id, owner.as_deref());
        Some(Self {
            scope,
            owner,
            capabilities,
        })
    }
    fn scope(c: &AiConnection, id: &str, owner: Option<&str>) -> String {
        json!([c.id, c.base_url, c.protocol, c.provider_id, owner, id]).to_string()
    }
}

pub(crate) type Rejections = Arc<Mutex<HashMap<String, HashSet<ThinkingLevel>>>>;
pub(crate) struct RequestedThinking {
    metadata: ModelThinking,
    level: ThinkingLevel,
    provider: String,
    output_limit: Option<u32>,
    rejected: Rejections,
}

impl RequestedThinking {
    pub(crate) fn resolve(
        c: &AiConnection,
        model: &super::AiModelRef,
        preferences: Option<&BTreeMap<String, ThinkingLevel>>,
        fallback: ThinkingLevel,
        rejected: Rejections,
    ) -> Option<Self> {
        let metadata = model.reasoning.as_ref()?;
        if metadata.scope != ModelThinking::scope(c, &model.model_id, metadata.owner.as_deref()) {
            return None;
        }
        let level = preferences
            .and_then(|p| p.get(&metadata.scope))
            .copied()
            .unwrap_or(fallback);
        (level != ThinkingLevel::Default).then(|| Self {
            metadata: metadata.clone(),
            level,
            provider: c.provider_id.clone(),
            output_limit: model.output_length,
            rejected,
        })
    }
    pub(crate) fn remember_rejection(&self) {
        self.rejected
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(self.metadata.scope.clone())
            .or_default()
            .insert(self.level);
    }
    pub(crate) fn body(&self, protocol: AiProtocol, plain: &Value) -> Option<Value> {
        use ThinkingLevel::*;
        if self
            .rejected
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&self.metadata.scope)
            .is_some_and(|levels| levels.contains(&self.level))
        {
            return Option::None;
        }
        let caps = &self.metadata.capabilities;
        let effort = caps.efforts.contains(&self.level);
        let is_budget = matches!(self.level, Budget(n) if caps.min_budget.is_some_and(|min| n>=min) && caps.max_budget.is_none_or(|max| n<=max));
        let can_switch =
            caps.toggle || (protocol == AiProtocol::Anthropic && caps.min_budget.is_some());
        if !(effort || can_switch && matches!(self.level, Enabled | None) || is_budget) {
            return Option::None;
        }
        let mut body = plain.clone();
        match protocol {
            AiProtocol::OpenaiCompatible => {
                if is_budget {
                    return Option::None;
                }
                if caps.toggle {
                    let enabled = self.level != None;
                    if matches!(
                        self.provider.as_str(),
                        "alibaba" | "alibaba-cn" | "dashscope"
                    ) {
                        body["enable_thinking"] = json!(enabled);
                    } else {
                        body["thinking"] =
                            json!({"type": if enabled { "enabled" } else { "disabled" }});
                    }
                }
                if effort && !(self.level == None && caps.toggle) {
                    body["reasoning_effort"] = json!(self.level);
                }
            }
            AiProtocol::Anthropic => {
                if self.level == None {
                    return Option::None;
                }
                let tokens = match self.level {
                    Budget(n) => n,
                    Enabled | Minimal | Low => caps.min_budget.unwrap_or(1024),
                    Medium => 2048,
                    High => 4096,
                    Xhigh | Max | Ultra => 8192,
                    Default | None => return Option::None,
                };
                let min = caps.min_budget.unwrap_or(1024).max(1024);
                let answer_tokens = integer(body.get("max_tokens"))?;
                let output_limit = self.output_limit.unwrap_or(answer_tokens);
                // Preserve the plain request's answer allowance when the model has room,
                // and leave up to 1024 visible tokens when both share a tight output cap.
                let reserve = answer_tokens.clamp(1, 1024);
                let limit = output_limit
                    .saturating_sub(reserve)
                    .min(caps.max_budget.unwrap_or(u32::MAX));
                if limit < min {
                    return Option::None;
                }
                let budget = tokens.clamp(min, limit);
                body["max_tokens"] = json!(answer_tokens.saturating_add(budget).min(output_limit));
                body["thinking"] = json!({"type":"enabled","budget_tokens":budget});
                // Anthropic's extended thinking API rejects custom sampling overrides.
                if let Some(obj) = body.as_object_mut() {
                    obj.remove("temperature");
                    obj.remove("top_p");
                }
            }
        }
        Some(body)
    }
}

#[cfg(test)]
mod tests;
