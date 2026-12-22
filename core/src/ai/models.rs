//! The models a provider reports, enriched from the cached catalog, the
//! catalog's own list of presets, per-connection disk caches, and user model
//! overrides/custom entries.

use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use super::{
    catalog::{CatalogData, CatalogModel, CatalogProvider},
    client::ProviderModel,
    settings::{AiConnection, AiModelConfig, AiModelRef, SamplingFloat},
    thinking::{AiThinkingOverride, ModelThinking},
    validation::CUSTOM_PROVIDER_ID,
};

const MODEL_CACHE_VERSION: u32 = 1;
const MODEL_CACHE_DIR: &str = "models";
const MAX_MODEL_CACHE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AiModelSource {
    /// The provider's own live `/models` list.
    Provider,
    /// Preset from the catalog, not a listing from the connection.
    Catalog,
    /// Zero-network local view: custom models + cached provider models (or catalog fallback).
    Local,
    /// User-added custom model saved on the connection.
    Custom,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AiModel {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning: Option<ModelThinking>,
    pub id: String,
    pub name: String,
    pub context_length: Option<u32>,
    pub output_length: Option<u32>,
    /// `None` when nobody says.
    pub tool_call: Option<bool>,
    /// Custom sampling temperature override, when configured on the connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub temperature: Option<SamplingFloat>,
    /// Custom `top_p` override, when configured on the connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub top_p: Option<SamplingFloat>,
    /// Display-only attribution reported by the list endpoint, never a route.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub owned_by: Option<String>,
    pub source: AiModelSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AiTestResult {
    pub latency_ms: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedModelList {
    version: u32,
    pub fetched_at: i64,
    /// `None` when `/models` returned 404/405 (listing unsupported).
    pub models: Option<Vec<ProviderModel>>,
}

impl CachedModelList {
    pub(crate) fn new(fetched_at: i64, models: Option<Vec<ProviderModel>>) -> Self {
        Self {
            version: MODEL_CACHE_VERSION,
            fetched_at,
            models,
        }
    }
}

fn cache_path(cache_directory: &Path, connection_id: &str) -> Option<PathBuf> {
    let parsed = Uuid::parse_str(connection_id).ok()?;
    Some(
        cache_directory
            .join(MODEL_CACHE_DIR)
            .join(format!("{parsed}.json")),
    )
}

pub(crate) fn read_model_cache(
    cache_directory: &Path,
    connection_id: &str,
) -> Option<CachedModelList> {
    let path = cache_path(cache_directory, connection_id)?;
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_MODEL_CACHE_BYTES {
        return None;
    }
    let data: CachedModelList = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    (data.version == MODEL_CACHE_VERSION).then_some(data)
}

pub(crate) fn write_model_cache(
    cache_directory: &Path,
    connection_id: &str,
    data: &CachedModelList,
) -> std::io::Result<()> {
    let Some(path) = cache_path(cache_directory, connection_id) else {
        return Ok(());
    };
    let dir = path.parent().expect("model cache file has parent");
    fs::create_dir_all(dir)?;
    let temporary = dir.join(format!(".{connection_id}.{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec(data).map_err(std::io::Error::other)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub(crate) fn remove_model_cache(cache_directory: &Path, connection_id: &str) {
    if let Some(path) = cache_path(cache_directory, connection_id) {
        let _ = fs::remove_file(path);
    }
}

fn known_in_provider<'a>(
    catalog: Option<&'a CatalogProvider>,
    id: &str,
) -> Option<&'a CatalogModel> {
    catalog?.models.iter().find(|model| model.id == id)
}

/// The provider's list, with the catalog's names and limits filled in. For
/// catalog providers, models the provider's own catalog marks non-text are
/// dropped. For `custom` connections, cross-catalog ID matching fills missing
/// metadata without dropping entries. The provider's name and context window
/// take precedence when supplied.
pub(crate) fn enrich(
    connection: &AiConnection,
    listed: Vec<ProviderModel>,
    catalog: Option<&CatalogData>,
) -> Vec<AiModel> {
    let is_custom = connection.provider_id == CUSTOM_PROVIDER_ID;
    let same_provider = (!is_custom)
        .then(|| catalog.and_then(|data| data.provider(&connection.provider_id)))
        .flatten();
    listed
        .into_iter()
        .filter_map(|model| {
            let extra = if is_custom {
                catalog.and_then(|data| data.find_model(CUSTOM_PROVIDER_ID, &model.id))
            } else {
                let exact = known_in_provider(same_provider, &model.id);
                if exact.is_some_and(|extra| !extra.text) {
                    return None;
                }
                exact
            };
            Some(AiModel {
                name: model
                    .name
                    .or_else(|| extra.map(|extra| extra.name.clone()))
                    .unwrap_or_else(|| model.id.clone()),
                context_length: model
                    .context_length
                    .or_else(|| extra.and_then(|m| m.context)),
                output_length: extra.and_then(|extra| extra.output),
                tool_call: extra.and_then(|extra| extra.tool_call),
                temperature: None,
                top_p: None,
                reasoning: model
                    .reasoning
                    .or_else(|| extra.map(|m| m.reasoning.clone()))
                    .and_then(|caps| {
                        ModelThinking::new(connection, &model.id, model.owned_by.clone(), caps)
                    }),
                owned_by: model.owned_by,
                source: AiModelSource::Provider,
                id: model.id,
            })
        })
        .collect()
}

/// Text-capable presets for this provider, if there are any in the catalog.
pub(crate) fn from_catalog(
    connection: &AiConnection,
    catalog: Option<&CatalogProvider>,
) -> Vec<AiModel> {
    catalog
        .into_iter()
        .flat_map(|provider| &provider.models)
        .filter(|model| model.text)
        .map(|model| AiModel {
            id: model.id.clone(),
            name: model.name.clone(),
            context_length: model.context,
            output_length: model.output,
            tool_call: model.tool_call,
            temperature: None,
            top_p: None,
            reasoning: ModelThinking::new(connection, &model.id, None, model.reasoning.clone()),
            owned_by: None,
            source: AiModelSource::Catalog,
        })
        .collect()
}

fn apply_override(connection: &AiConnection, mut model: AiModel, cfg: &AiModelConfig) -> AiModel {
    if let Some(name) = &cfg.name {
        model.name = name.clone();
    }
    if let Some(context) = cfg.context_length {
        model.context_length = Some(context);
    }
    if let Some(output) = cfg.output_length {
        model.output_length = Some(output);
    }
    if let Some(tool_call) = cfg.tool_call {
        model.tool_call = Some(tool_call);
    }
    if let Some(temperature) = cfg.temperature {
        model.temperature = Some(temperature);
    }
    if let Some(top_p) = cfg.top_p {
        model.top_p = Some(top_p);
    }
    if let Some(thinking) = &cfg.thinking {
        model.reasoning = match thinking {
            AiThinkingOverride::Unsupported => None,
            other => ModelThinking::new(
                connection,
                &model.id,
                model.owned_by.clone(),
                other.to_capabilities(connection.protocol),
            ),
        };
    }
    model
}

fn custom_model(
    connection: &AiConnection,
    cfg: &AiModelConfig,
    catalog: Option<&CatalogData>,
) -> AiModel {
    let extra = catalog.and_then(|data| data.find_model(&connection.provider_id, &cfg.id));
    let base = AiModel {
        id: cfg.id.clone(),
        name: extra
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| cfg.id.clone()),
        context_length: extra.and_then(|entry| entry.context),
        output_length: extra.and_then(|entry| entry.output),
        tool_call: extra.and_then(|entry| entry.tool_call),
        temperature: None,
        top_p: None,
        reasoning: extra.and_then(|entry| {
            ModelThinking::new(connection, &cfg.id, None, entry.reasoning.clone())
        }),
        owned_by: None,
        source: AiModelSource::Custom,
    };
    apply_override(connection, base, cfg)
}

/// Applies `connection.models` parameter overrides onto `base` and, when
/// `include_custom` is true, prepends user-added models not present in `base`.
pub(crate) fn apply_configs(
    connection: &AiConnection,
    base: Vec<AiModel>,
    catalog: Option<&CatalogData>,
    include_custom: bool,
) -> Vec<AiModel> {
    if connection.models.is_empty() {
        return base;
    }
    let by_id: HashMap<&str, &AiModelConfig> = connection
        .models
        .iter()
        .map(|cfg| (cfg.id.as_str(), cfg))
        .collect();
    let mut seen = HashSet::with_capacity(base.len());
    let updated: Vec<AiModel> = base
        .into_iter()
        .map(|model| {
            seen.insert(model.id.clone());
            match by_id.get(model.id.as_str()) {
                Some(cfg) => apply_override(connection, model, cfg),
                None => model,
            }
        })
        .collect();
    if !include_custom {
        return updated;
    }
    let mut out = Vec::with_capacity(connection.models.len() + updated.len());
    for cfg in &connection.models {
        if !seen.contains(&cfg.id) {
            out.push(custom_model(connection, cfg, catalog));
        }
    }
    out.extend(updated);
    out
}

/// Rebuilds an active `AiModelRef` from the connection's latest config, cached
/// provider list and catalog facts so edits take effect without re-selecting.
pub(crate) fn resolve_model_ref(
    connection: &AiConnection,
    model_id: &str,
    cached: Option<&[ProviderModel]>,
    catalog: Option<&CatalogData>,
) -> AiModelRef {
    let from_cached = cached.and_then(|listed| {
        let found = listed.iter().find(|entry| entry.id == model_id)?.clone();
        enrich(connection, vec![found], catalog).into_iter().next()
    });
    let base = from_cached.or_else(|| {
        let extra = catalog.and_then(|data| data.find_model(&connection.provider_id, model_id))?;
        Some(AiModel {
            id: model_id.to_owned(),
            name: extra.name.clone(),
            context_length: extra.context,
            output_length: extra.output,
            tool_call: extra.tool_call,
            temperature: None,
            top_p: None,
            reasoning: ModelThinking::new(connection, model_id, None, extra.reasoning.clone()),
            owned_by: None,
            source: AiModelSource::Catalog,
        })
    });
    let resolved = match (
        base,
        connection.models.iter().find(|cfg| cfg.id == model_id),
    ) {
        (Some(model), Some(cfg)) => apply_override(connection, model, cfg),
        (Some(model), None) => model,
        (None, Some(cfg)) => custom_model(connection, cfg, catalog),
        (None, None) => AiModel {
            id: model_id.to_owned(),
            name: model_id.to_owned(),
            context_length: None,
            output_length: None,
            tool_call: None,
            temperature: None,
            top_p: None,
            reasoning: None,
            owned_by: None,
            source: AiModelSource::Custom,
        },
    };
    AiModelRef {
        connection_id: connection.id.clone(),
        model_id: resolved.id,
        name: resolved.name,
        context_length: resolved.context_length,
        output_length: resolved.output_length,
        tool_call: resolved.tool_call,
        temperature: resolved.temperature,
        top_p: resolved.top_p,
        reasoning: resolved.reasoning,
    }
}
