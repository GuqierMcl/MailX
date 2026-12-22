//! AI provider connections for the host: settings, keys, custom headers, model
//! lists, per-connection model caches, test calls, the provider catalog and
//! icons. It needs only the settings store, the secret store and a cache
//! directory, so it works without the mail store. Keys, custom header values
//! and the proxy password live in the `SecretStore` and are never returned;
//! provider answers never reach the interface as text.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use url::Url;
use uuid::Uuid;

use crate::{
    AppError, ErrorCode,
    ai::{
        AiCatalog, AiConnection, AiModel, AiModelConfig, AiModelRef, AiModelSource, AiModelTarget,
        AiProtocol, AiProviderIcon, AiSettings, AiTestResult, SamplingFloat, catalog,
        client::{self, Endpoint, ProviderModel},
        icons, models,
        validation::{
            CUSTOM_PROVIDER_ID, MAX_CONFIGURED_MODELS, MAX_CONNECTIONS, MAX_CUSTOM_HEADERS,
            normalize_base_url, normalize_header_name, normalize_header_value, normalize_key,
            normalize_name, valid_model_id, valid_provider_id,
        },
    },
    net::NetRoute,
    secrets::{SecretStore, SecretValue},
    settings::{AiConsent, ServiceRoute, SettingsStore},
};

pub(crate) const PROXY_PASSWORD_SECRET: &str = "mailx/ai/proxy-password";
/// Next to the app's other caches (`image-cache`) in the data directory.
const CACHE_DIRECTORY: &str = "ai-cache";
const ICON_DIRECTORY: &str = "icons";

fn key_secret(connection_id: &str) -> String {
    format!("mailx/ai/{connection_id}/api-key")
}

fn headers_secret(connection_id: &str) -> String {
    format!("mailx/ai/{connection_id}/headers")
}

/// One custom HTTP header submitted when saving a connection.
/// `value: None` keeps the previously saved value for `name`; removing a header
/// is done by omitting it from `SaveAiConnection.headers`.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AiHeaderInput {
    pub name: String,
    #[serde(default)]
    #[ts(type = "string | null")]
    pub value: Option<SecretValue>,
}

/// A connection as the interface sees it: no key or header values, only whether
/// a key is set, the saved header names, and local model-cache metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AiConnectionState {
    #[serde(flatten)]
    #[ts(flatten)]
    pub connection: AiConnection,
    pub has_key: bool,
    /// Number of models in the local `/models` cache (`None` when never fetched or unsupported).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cached_model_count: Option<u32>,
    /// RFC 3339 timestamp of the last `/models` fetch (`None` when never fetched).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub models_fetched_at: Option<String>,
    /// `Some(true)` when the last `/models` fetch returned 404/405.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub models_unsupported: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AiState {
    pub connections: Vec<AiConnectionState>,
    pub default_model: Option<AiModelRef>,
    pub translation_model: Option<AiModelRef>,
    pub route: ServiceRoute,
    pub proxy_password_set: bool,
}

/// Creates (`id` null) or changes a connection. `api_key` null keeps the
/// stored key; an empty string removes it. `headers` omitted/null keeps stored
/// custom headers unchanged. With `verify`, the model listing is tried with
/// these values; an unsupported list (404 or 405) is not fatal.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveAiConnection {
    #[serde(default)]
    pub id: Option<String>,
    pub provider_id: String,
    pub name: String,
    pub protocol: AiProtocol,
    pub base_url: String,
    pub use_proxy: bool,
    #[serde(default)]
    #[ts(type = "string | null")]
    pub api_key: Option<SecretValue>,
    #[serde(default)]
    #[ts(optional)]
    pub headers: Option<Vec<AiHeaderInput>>,
    pub verify: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SavedAiConnection {
    pub state: AiState,
    /// The saved connection, which is new when the request had no `id`.
    pub connection_id: String,
    /// The provider's models when `verify` was set and listing is supported.
    pub models: Option<Vec<AiModel>>,
}

/// Adds or updates a custom model / per-model parameter override on a connection.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveAiModel {
    pub connection_id: String,
    pub model: AiModelConfig,
}

/// Removes a custom model or clears parameter overrides for `model_id` on a connection.
#[derive(Clone, Debug, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoveAiModel {
    pub connection_id: String,
    pub model_id: String,
}

pub struct AiService {
    settings: Arc<SettingsStore>,
    secrets: Arc<dyn SecretStore>,
    cache_directory: PathBuf,
    catalog_url: Url,
    icon_base_url: String,
    rejected_thinking: crate::ai::thinking::Rejections,
    /// The catalog file, read once and replaced when a refresh writes it.
    catalog_cache: Mutex<Option<Arc<catalog::CatalogData>>>,
    /// One refresh at a time.
    refresh: tokio::sync::Mutex<()>,
    /// Icons that failed in this run; never persisted.
    failed_icons: Mutex<HashSet<String>>,
}

fn internal() -> AppError {
    AppError::new(ErrorCode::Internal)
}

fn not_configured() -> AppError {
    AppError::new(ErrorCode::AiNotConfigured)
}

fn catalog_provider<'a>(
    data: Option<&'a catalog::CatalogData>,
    provider_id: &str,
) -> Option<&'a catalog::CatalogProvider> {
    data?
        .provider(provider_id)
        .filter(|_| provider_id != CUSTOM_PROVIDER_ID)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn format_timestamp(seconds: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(seconds, 0).map(|time| time.to_rfc3339())
}

fn parse_headers_blob(secret: Option<SecretValue>) -> BTreeMap<String, String> {
    let Some(secret) = secret else {
        return BTreeMap::new();
    };
    serde_json::from_str::<BTreeMap<String, String>>(secret.expose_secret()).unwrap_or_default()
}

fn ordered_headers(names: &[String], map: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        if let Some(value) = map.get(name).or_else(|| {
            map.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v)
        }) {
            out.push((name.clone(), value.clone()));
        }
    }
    out
}

fn resolve_header_updates(
    existing: &BTreeMap<String, String>,
    input: Vec<AiHeaderInput>,
) -> Result<(Vec<String>, BTreeMap<String, String>), AppError> {
    if input.len() > MAX_CUSTOM_HEADERS {
        return Err(AppError::validation("headers"));
    }
    let mut seen = HashSet::with_capacity(input.len());
    let mut names = Vec::with_capacity(input.len());
    let mut next = BTreeMap::new();
    for entry in input {
        let name =
            normalize_header_name(&entry.name).ok_or_else(|| AppError::validation("headers"))?;
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(AppError::validation("headers"));
        }
        let value = match entry.value {
            Some(secret) => normalize_header_value(secret.expose_secret())
                .ok_or_else(|| AppError::validation("headers"))?,
            None => existing
                .get(&name)
                .or_else(|| {
                    existing
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(&name))
                        .map(|(_, v)| v)
                })
                .cloned()
                .ok_or_else(|| AppError::validation("headers"))?,
        };
        names.push(name.clone());
        next.insert(name, value);
    }
    Ok((names, next))
}

fn effective_override<'a>(
    connection: &'a AiConnection,
    model_id: &str,
) -> Option<&'a AiModelConfig> {
    connection.models.iter().find(|entry| entry.id == model_id)
}

fn sync_model_ref(
    slot: &mut Option<AiModelRef>,
    connection: &AiConnection,
    cached: Option<&[ProviderModel]>,
    catalog: Option<&catalog::CatalogData>,
) {
    let Some(current) = slot.as_ref() else {
        return;
    };
    if current.connection_id != connection.id {
        return;
    }
    *slot = Some(models::resolve_model_ref(
        connection,
        &current.model_id,
        cached,
        catalog,
    ));
}

impl AiService {
    pub fn new(
        settings: Arc<SettingsStore>,
        secrets: Arc<dyn SecretStore>,
        data_directory: &Path,
    ) -> Self {
        Self {
            settings,
            secrets,
            cache_directory: data_directory.join(CACHE_DIRECTORY),
            catalog_url: Url::parse(catalog::CATALOG_URL).expect("constant URL"),
            icon_base_url: icons::ICON_BASE_URL.to_owned(),
            rejected_thinking: Default::default(),
            catalog_cache: Mutex::new(None),
            refresh: tokio::sync::Mutex::new(()),
            failed_icons: Mutex::default(),
        }
    }

    /// Points the catalog and icon downloads at a local server.
    #[cfg(test)]
    pub(crate) fn with_endpoints(mut self, catalog_url: &str, icon_base_url: &str) -> Self {
        self.catalog_url = Url::parse(catalog_url).unwrap();
        self.icon_base_url = icon_base_url.to_owned();
        self
    }

    async fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || work(&this))
            .await
            .map_err(|_| internal())?
    }

    // ------------------------------------------------------------- state

    fn ai_settings(&self) -> Result<AiSettings, AppError> {
        Ok(self.settings.get()?.settings.ai)
    }

    fn stored_headers_map(
        &self,
        connection_id: &str,
    ) -> Result<BTreeMap<String, String>, AppError> {
        Ok(parse_headers_blob(
            self.secrets.get(&headers_secret(connection_id))?,
        ))
    }

    fn state_now(&self) -> Result<AiState, AppError> {
        let ai = self.ai_settings()?;
        let connections = ai
            .connections
            .into_iter()
            .map(|connection| {
                let has_key = self.secrets.get(&key_secret(&connection.id))?.is_some();
                let cached = models::read_model_cache(&self.cache_directory, &connection.id);
                let (cached_model_count, models_fetched_at, models_unsupported) = match cached {
                    Some(entry) => {
                        let fetched_at = format_timestamp(entry.fetched_at);
                        match entry.models {
                            Some(list) => (
                                Some(u32::try_from(list.len()).unwrap_or(u32::MAX)),
                                fetched_at,
                                None,
                            ),
                            None => (None, fetched_at, Some(true)),
                        }
                    }
                    None => (None, None, None),
                };
                Ok(AiConnectionState {
                    connection,
                    has_key,
                    cached_model_count,
                    models_fetched_at,
                    models_unsupported,
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        Ok(AiState {
            connections,
            default_model: ai.default_model,
            translation_model: ai.translation_model,
            route: ai.route,
            proxy_password_set: self.secrets.get(PROXY_PASSWORD_SECRET)?.is_some(),
        })
    }

    pub async fn state(self: &Arc<Self>) -> Result<AiState, AppError> {
        self.blocking(|this| this.state_now()).await
    }

    /// The route for a request: follows `ai_route` (`Inherit` resolves through
    /// `AppSettings.network.route`, `Direct` connects directly, `Proxy` uses the
    /// AI proxy when `use_proxy` is enabled). A proxy password that cannot be
    /// read fails the request; it never goes out unsigned.
    async fn route(
        self: &Arc<Self>,
        ai_route: &ServiceRoute,
        use_proxy: bool,
        target_base_url: Option<&str>,
    ) -> Result<NetRoute, AppError> {
        match ai_route {
            ServiceRoute::Direct => Ok(NetRoute::default()),
            ServiceRoute::Proxy { .. } => {
                if !use_proxy {
                    return Ok(NetRoute::default());
                }
                let password = if ai_route.needs_password() {
                    let secrets = self.secrets.clone();
                    self.blocking(move |_| Ok(secrets.get(PROXY_PASSWORD_SECRET)?))
                        .await?
                } else {
                    None
                };
                Ok(ai_route.net_route_with_default(
                    password,
                    &crate::settings::DefaultNetworkRoute::Direct,
                    None,
                ))
            }
            ServiceRoute::Inherit => {
                let default_route = self
                    .blocking(|this| Ok(this.settings.get()?.settings.network.route))
                    .await?;
                match &default_route {
                    crate::settings::DefaultNetworkRoute::Direct => Ok(NetRoute::default()),
                    crate::settings::DefaultNetworkRoute::System => Ok(NetRoute::system(false)),
                    crate::settings::DefaultNetworkRoute::Custom { .. } => {
                        if !use_proxy
                            && target_base_url.is_some_and(|raw| {
                                url::Url::parse(raw)
                                    .ok()
                                    .and_then(|u| {
                                        u.host_str().map(crate::net::system_proxy::is_loopback_host)
                                    })
                                    .unwrap_or(false)
                            })
                        {
                            return Ok(NetRoute::default());
                        }
                        let password = if default_route.needs_password() {
                            let secrets = self.secrets.clone();
                            self.blocking(move |_| {
                                Ok(secrets.get(crate::settings::NETWORK_PROXY_PASSWORD_SECRET)?)
                            })
                            .await?
                        } else {
                            None
                        };
                        Ok(default_route.net_route(password, false))
                    }
                }
            }
        }
    }

    // ------------------------------------------------------ connections

    fn parse_id(id: &str) -> Result<String, AppError> {
        Uuid::parse_str(id)
            .map(|id| id.to_string())
            .map_err(|_| AppError::validation("id"))
    }

    pub async fn save_connection(
        self: &Arc<Self>,
        request: SaveAiConnection,
    ) -> Result<SavedAiConnection, AppError> {
        let provider_id = if valid_provider_id(&request.provider_id) {
            request.provider_id.clone()
        } else {
            return Err(AppError::validation("providerId"));
        };
        let name = normalize_name(&request.name).ok_or_else(|| AppError::validation("name"))?;
        let base_url =
            normalize_base_url(&request.base_url).ok_or_else(|| AppError::validation("baseUrl"))?;
        let new_key = request
            .api_key
            .as_ref()
            .map(|key| {
                normalize_key(key.expose_secret()).ok_or_else(|| AppError::validation("apiKey"))
            })
            .transpose()?;
        let existing_id = request.id.as_deref().map(Self::parse_id).transpose()?;

        let ai = self.blocking(|this| this.ai_settings()).await?;
        let existing_connection = match &existing_id {
            Some(id) => Some(
                ai.connections
                    .iter()
                    .find(|c| &c.id == id)
                    .cloned()
                    .ok_or_else(not_configured)?,
            ),
            None => {
                if ai.connections.len() >= MAX_CONNECTIONS {
                    return Err(AppError::validation("connections"));
                }
                None
            }
        };
        let existing_headers_map = match &existing_id {
            Some(id) => {
                let id = id.clone();
                self.blocking(move |this| this.stored_headers_map(&id))
                    .await?
            }
            None => BTreeMap::new(),
        };
        let (header_names, updated_headers_map) = match request.headers {
            Some(entries) => {
                let (names, map) = resolve_header_updates(&existing_headers_map, entries)?;
                (names, Some(map))
            }
            None => (
                existing_connection
                    .as_ref()
                    .map(|c| c.header_names.clone())
                    .unwrap_or_default(),
                None,
            ),
        };
        let effective_headers = ordered_headers(
            &header_names,
            updated_headers_map
                .as_ref()
                .unwrap_or(&existing_headers_map),
        );
        let id = existing_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let connection = AiConnection {
            id: id.clone(),
            provider_id,
            name,
            protocol: request.protocol,
            base_url,
            use_proxy: request.use_proxy,
            header_names,
            models: existing_connection
                .as_ref()
                .map(|c| c.models.clone())
                .unwrap_or_default(),
        };

        // Check the provider first, with the values that would be saved.
        let verified_raw = if request.verify {
            let key = match (&new_key, &existing_id) {
                (Some(key), _) => key.clone(),
                (None, Some(id)) => self.stored_key(id).await?.unwrap_or_default(),
                (None, None) => String::new(),
            };
            Some(
                self.fetch_raw_models_for(&connection, &key, &effective_headers, &ai.route)
                    .await?,
            )
        } else {
            None
        };

        let is_new = existing_id.is_none();
        if let Some(key) = new_key {
            let name = key_secret(&id);
            let secrets = self.secrets.clone();
            self.blocking(move |_| {
                if key.is_empty() {
                    secrets.delete(&name)?;
                } else {
                    secrets.set(&name, &SecretValue::new(key))?;
                }
                Ok(())
            })
            .await?;
        }
        if let Some(headers_map) = updated_headers_map {
            let name = headers_secret(&id);
            let secrets = self.secrets.clone();
            let blob = if headers_map.is_empty() {
                None
            } else {
                Some(
                    serde_json::to_string(&headers_map)
                        .map_err(|_| internal())
                        .map(SecretValue::new)?,
                )
            };
            self.blocking(move |_| {
                match blob {
                    Some(secret) => secrets.set(&name, &secret)?,
                    None => secrets.delete(&name)?,
                }
                Ok(())
            })
            .await?;
        }
        let saved = connection.clone();
        let verified_for_cache = verified_raw.clone();
        let stored = self
            .blocking(move |this| {
                if let Some(raw_models) = &verified_for_cache {
                    let _ = models::write_model_cache(
                        &this.cache_directory,
                        &saved.id,
                        &models::CachedModelList::new(now(), raw_models.clone()),
                    );
                }
                let cached = verified_for_cache
                    .as_ref()
                    .and_then(|raw| raw.as_deref())
                    .map(|slice| slice.to_vec())
                    .or_else(|| {
                        models::read_model_cache(&this.cache_directory, &saved.id)
                            .and_then(|entry| entry.models)
                    });
                let catalog_data = this.catalog_data();
                this.settings.update_ai_and_assistant(|ai, assistant| {
                    match ai.connections.iter_mut().find(|c| c.id == saved.id) {
                        Some(slot) => *slot = saved.clone(),
                        None => {
                            if ai.connections.len() >= MAX_CONNECTIONS {
                                return Err(AppError::validation("connections"));
                            }
                            ai.connections.push(saved.clone());
                        }
                    }
                    sync_model_ref(
                        &mut ai.default_model,
                        &saved,
                        cached.as_deref(),
                        catalog_data.as_deref(),
                    );
                    sync_model_ref(
                        &mut ai.translation_model,
                        &saved,
                        cached.as_deref(),
                        catalog_data.as_deref(),
                    );
                    sync_model_ref(
                        &mut assistant.model,
                        &saved,
                        cached.as_deref(),
                        catalog_data.as_deref(),
                    );
                    sync_model_ref(
                        &mut assistant.summary_model,
                        &saved,
                        cached.as_deref(),
                        catalog_data.as_deref(),
                    );
                    Ok(())
                })
            })
            .await;
        if let Err(error) = stored {
            if is_new {
                // Nothing refers to the new secrets or cache; do not leave them behind.
                let (secrets, key_name, hdr_name, conn_id) = (
                    self.secrets.clone(),
                    key_secret(&id),
                    headers_secret(&id),
                    id.clone(),
                );
                let _ = self
                    .blocking(move |this| {
                        let _ = secrets.delete(&key_name);
                        let _ = secrets.delete(&hdr_name);
                        models::remove_model_cache(&this.cache_directory, &conn_id);
                        Ok(())
                    })
                    .await;
            }
            return Err(error);
        }
        let models = match verified_raw {
            Some(Some(raw)) => {
                let conn = connection.clone();
                let enriched = self
                    .blocking(move |this| {
                        let data = this.catalog_data();
                        let base = models::enrich(&conn, raw, data.as_deref());
                        Ok(models::apply_configs(
                            &conn,
                            base,
                            data.as_deref(),
                            !conn.models.is_empty(),
                        ))
                    })
                    .await?;
                Some(enriched)
            }
            _ => None,
        };
        Ok(SavedAiConnection {
            state: self.state().await?,
            connection_id: id,
            models,
        })
    }

    pub async fn remove_connection(self: &Arc<Self>, id: &str) -> Result<AiState, AppError> {
        let id = Self::parse_id(id)?;
        self.blocking(move |this| {
            // The secrets first: if the settings write then fails, the connection
            // is still there and removing it again finishes the job.
            this.secrets.delete(&key_secret(&id))?;
            this.secrets.delete(&headers_secret(&id))?;
            models::remove_model_cache(&this.cache_directory, &id);
            this.settings.update_ai_and_assistant(|ai, assistant| {
                ai.connections.retain(|connection| connection.id != id);
                if ai
                    .default_model
                    .as_ref()
                    .is_some_and(|model| model.connection_id == id)
                {
                    ai.default_model = None;
                }
                if ai
                    .translation_model
                    .as_ref()
                    .is_some_and(|model| model.connection_id == id)
                {
                    ai.translation_model = None;
                }
                if assistant
                    .model
                    .as_ref()
                    .is_some_and(|model| model.connection_id == id)
                {
                    assistant.model = None;
                }
                if assistant
                    .summary_model
                    .as_ref()
                    .is_some_and(|model| model.connection_id == id)
                {
                    assistant.summary_model = None;
                }
                Ok(())
            })?;
            this.state_now()
        })
        .await
    }

    /// Upserts a custom model or per-model parameter override on a connection
    /// and synchronizes any active model references pointing to it.
    pub async fn save_model(self: &Arc<Self>, request: SaveAiModel) -> Result<AiState, AppError> {
        let connection_id = Self::parse_id(&request.connection_id).map_err(|_| not_configured())?;
        let model = request
            .model
            .normalized()
            .ok_or_else(|| AppError::validation("model"))?;
        self.blocking(move |this| {
            let cached = models::read_model_cache(&this.cache_directory, &connection_id)
                .and_then(|entry| entry.models);
            let catalog_data = this.catalog_data();
            this.settings.update_ai_and_assistant(|ai, assistant| {
                let connection = ai
                    .connections
                    .iter_mut()
                    .find(|c| c.id == connection_id)
                    .ok_or_else(not_configured)?;
                if let Some(slot) = connection.models.iter_mut().find(|m| m.id == model.id) {
                    *slot = model.clone();
                } else {
                    if connection.models.len() >= MAX_CONFIGURED_MODELS {
                        return Err(AppError::validation("models"));
                    }
                    connection.models.push(model.clone());
                }
                let updated = connection.clone();
                sync_model_ref(
                    &mut ai.default_model,
                    &updated,
                    cached.as_deref(),
                    catalog_data.as_deref(),
                );
                sync_model_ref(
                    &mut ai.translation_model,
                    &updated,
                    cached.as_deref(),
                    catalog_data.as_deref(),
                );
                sync_model_ref(
                    &mut assistant.model,
                    &updated,
                    cached.as_deref(),
                    catalog_data.as_deref(),
                );
                sync_model_ref(
                    &mut assistant.summary_model,
                    &updated,
                    cached.as_deref(),
                    catalog_data.as_deref(),
                );
                Ok(())
            })?;
            this.state_now()
        })
        .await
    }

    /// Removes a custom model or clears overrides for `model_id` on a connection
    /// and re-synchronizes any active model references.
    pub async fn remove_model(
        self: &Arc<Self>,
        connection_id: &str,
        model_id: &str,
    ) -> Result<AiState, AppError> {
        let connection_id = Self::parse_id(connection_id).map_err(|_| not_configured())?;
        if !valid_model_id(model_id) {
            return Err(AppError::validation("modelId"));
        }
        let model_id = model_id.to_owned();
        self.blocking(move |this| {
            let cached = models::read_model_cache(&this.cache_directory, &connection_id)
                .and_then(|entry| entry.models);
            let catalog_data = this.catalog_data();
            this.settings.update_ai_and_assistant(|ai, assistant| {
                let connection = ai
                    .connections
                    .iter_mut()
                    .find(|c| c.id == connection_id)
                    .ok_or_else(not_configured)?;
                connection.models.retain(|m| m.id != model_id);
                let updated = connection.clone();
                sync_model_ref(
                    &mut ai.default_model,
                    &updated,
                    cached.as_deref(),
                    catalog_data.as_deref(),
                );
                sync_model_ref(
                    &mut ai.translation_model,
                    &updated,
                    cached.as_deref(),
                    catalog_data.as_deref(),
                );
                sync_model_ref(
                    &mut assistant.model,
                    &updated,
                    cached.as_deref(),
                    catalog_data.as_deref(),
                );
                sync_model_ref(
                    &mut assistant.summary_model,
                    &updated,
                    cached.as_deref(),
                    catalog_data.as_deref(),
                );
                Ok(())
            })?;
            this.state_now()
        })
        .await
    }

    pub async fn set_default_model(
        self: &Arc<Self>,
        model: Option<AiModelRef>,
    ) -> Result<AiState, AppError> {
        let model = model
            .map(|model| {
                model
                    .normalized()
                    .ok_or_else(|| AppError::validation("model"))
            })
            .transpose()?;
        self.blocking(move |this| {
            this.settings.update_ai(|ai| {
                if let Some(model) = &model
                    && !ai.connections.iter().any(|c| c.id == model.connection_id)
                {
                    return Err(not_configured());
                }
                ai.default_model = model;
                Ok(())
            })?;
            this.state_now()
        })
        .await
    }

    /// `None` makes translation follow the default model.
    pub async fn set_translation_model(
        self: &Arc<Self>,
        model: Option<AiModelRef>,
    ) -> Result<AiState, AppError> {
        let model = model
            .map(|model| {
                model
                    .normalized()
                    .ok_or_else(|| AppError::validation("model"))
            })
            .transpose()?;
        self.blocking(move |this| {
            this.settings.update_ai(|ai| {
                if let Some(model) = &model
                    && !ai.connections.iter().any(|c| c.id == model.connection_id)
                {
                    return Err(not_configured());
                }
                ai.translation_model = model;
                Ok(())
            })?;
            this.state_now()
        })
        .await
    }

    pub async fn set_route(self: &Arc<Self>, route: ServiceRoute) -> Result<AiState, AppError> {
        route.validate("route")?;
        self.blocking(move |this| {
            this.settings.update_ai(|ai| {
                ai.route = route;
                Ok(())
            })?;
            this.state_now()
        })
        .await
    }

    pub async fn set_proxy_password(
        self: &Arc<Self>,
        password: SecretValue,
    ) -> Result<AiState, AppError> {
        if !super::translation::valid_proxy_password(&password) {
            return Err(AppError::validation("route.password"));
        }
        self.blocking(move |this| {
            this.secrets.set(PROXY_PASSWORD_SECRET, &password)?;
            this.state_now()
        })
        .await
    }

    pub async fn remove_proxy_password(self: &Arc<Self>) -> Result<AiState, AppError> {
        self.blocking(|this| {
            this.secrets.delete(PROXY_PASSWORD_SECRET)?;
            this.state_now()
        })
        .await
    }

    // ----------------------------------------------------------- requests

    async fn stored_key(self: &Arc<Self>, connection_id: &str) -> Result<Option<String>, AppError> {
        let name = key_secret(connection_id);
        Ok(self
            .blocking(move |this| Ok(this.secrets.get(&name)?))
            .await?
            .map(|key| key.expose_secret().to_owned()))
    }

    /// The saved connection, its key, custom headers and the AI proxy settings.
    async fn load(
        self: &Arc<Self>,
        connection_id: &str,
    ) -> Result<(AiConnection, String, Vec<(String, String)>, ServiceRoute), AppError> {
        let id = Self::parse_id(connection_id).map_err(|_| not_configured())?;
        self.blocking(move |this| {
            let ai = this.ai_settings()?;
            let connection = ai
                .connections
                .into_iter()
                .find(|connection| connection.id == id)
                .ok_or_else(not_configured)?;
            let key = this
                .secrets
                .get(&key_secret(&id))?
                .map(|key| key.expose_secret().to_owned())
                .unwrap_or_default();
            let headers = ordered_headers(&connection.header_names, &this.stored_headers_map(&id)?);
            Ok((connection, key, headers, ai.route))
        })
        .await
    }

    fn catalog_data(&self) -> Option<Arc<catalog::CatalogData>> {
        let mut slot = self
            .catalog_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = catalog::read_cache(&self.cache_directory).map(Arc::new);
        }
        slot.clone()
    }

    async fn fetch_raw_models_for(
        self: &Arc<Self>,
        target: &AiConnection,
        key: &str,
        extra_headers: &[(String, String)],
        ai_route: &ServiceRoute,
    ) -> Result<Option<Vec<ProviderModel>>, AppError> {
        let route = self
            .route(ai_route, target.use_proxy, Some(&target.base_url))
            .await?;
        let endpoint = Endpoint {
            thinking: None,
            protocol: target.protocol,
            base_url: &target.base_url,
            key: Some(key),
            extra_headers,
            temperature: None,
            top_p: None,
            route: &route,
        };
        client::list_models(&endpoint).await.map_err(AppError::new)
    }

    pub async fn list_models(
        self: &Arc<Self>,
        connection_id: &str,
        source: AiModelSource,
    ) -> Result<Option<Vec<AiModel>>, AppError> {
        match source {
            AiModelSource::Provider => {
                let (connection, key, headers, route) = self.load(connection_id).await?;
                let listed = self
                    .fetch_raw_models_for(&connection, &key, &headers, &route)
                    .await?;
                self.blocking(move |this| {
                    let _ = models::write_model_cache(
                        &this.cache_directory,
                        &connection.id,
                        &models::CachedModelList::new(now(), listed.clone()),
                    );
                    let data = this.catalog_data();
                    let _ = this.settings.update_ai_and_assistant(|ai, assistant| {
                        sync_model_ref(
                            &mut ai.default_model,
                            &connection,
                            listed.as_deref(),
                            data.as_deref(),
                        );
                        sync_model_ref(
                            &mut ai.translation_model,
                            &connection,
                            listed.as_deref(),
                            data.as_deref(),
                        );
                        sync_model_ref(
                            &mut assistant.model,
                            &connection,
                            listed.as_deref(),
                            data.as_deref(),
                        );
                        sync_model_ref(
                            &mut assistant.summary_model,
                            &connection,
                            listed.as_deref(),
                            data.as_deref(),
                        );
                        Ok(())
                    });
                    match listed {
                        Some(raw) => {
                            let base = models::enrich(&connection, raw, data.as_deref());
                            Ok(Some(models::apply_configs(
                                &connection,
                                base,
                                data.as_deref(),
                                !connection.models.is_empty(),
                            )))
                        }
                        None => {
                            if connection.models.is_empty() {
                                Ok(None)
                            } else {
                                Ok(Some(models::apply_configs(
                                    &connection,
                                    Vec::new(),
                                    data.as_deref(),
                                    true,
                                )))
                            }
                        }
                    }
                })
                .await
            }
            AiModelSource::Catalog => {
                // Browsing presets does not contact the connection or open the secret store.
                let id = Self::parse_id(connection_id).map_err(|_| not_configured())?;
                self.blocking(move |this| {
                    let ai = this.ai_settings()?;
                    let connection = ai
                        .connections
                        .iter()
                        .find(|connection| connection.id == id)
                        .ok_or_else(not_configured)?;
                    let data = this.catalog_data();
                    let base = models::from_catalog(
                        connection,
                        catalog_provider(data.as_deref(), &connection.provider_id),
                    );
                    Ok(Some(models::apply_configs(
                        connection,
                        base,
                        data.as_deref(),
                        false,
                    )))
                })
                .await
            }
            AiModelSource::Local => {
                // Instant zero-network read: custom models + cached `/models`,
                // falling back to catalog presets when never fetched or unsupported.
                let id = Self::parse_id(connection_id).map_err(|_| not_configured())?;
                self.blocking(move |this| {
                    let ai = this.ai_settings()?;
                    let connection = ai
                        .connections
                        .iter()
                        .find(|connection| connection.id == id)
                        .ok_or_else(not_configured)?;
                    let data = this.catalog_data();
                    let cached = models::read_model_cache(&this.cache_directory, &connection.id);
                    let base = match cached.and_then(|entry| entry.models) {
                        Some(listed) => models::enrich(connection, listed, data.as_deref()),
                        None => models::from_catalog(
                            connection,
                            catalog_provider(data.as_deref(), &connection.provider_id),
                        ),
                    };
                    Ok(Some(models::apply_configs(
                        connection,
                        base,
                        data.as_deref(),
                        true,
                    )))
                })
                .await
            }
            AiModelSource::Custom => {
                let id = Self::parse_id(connection_id).map_err(|_| not_configured())?;
                self.blocking(move |this| {
                    let ai = this.ai_settings()?;
                    let connection = ai
                        .connections
                        .iter()
                        .find(|connection| connection.id == id)
                        .ok_or_else(not_configured)?;
                    let data = this.catalog_data();
                    Ok(Some(models::apply_configs(
                        connection,
                        Vec::new(),
                        data.as_deref(),
                        true,
                    )))
                })
                .await
            }
        }
    }

    /// A fixed English prompt to one model; no mail text.
    pub async fn test(
        self: &Arc<Self>,
        connection_id: &str,
        model_id: &str,
    ) -> Result<AiTestResult, AppError> {
        if !valid_model_id(model_id) {
            return Err(AppError::validation("modelId"));
        }
        let (connection, key, headers, ai_route) = self.load(connection_id).await?;
        let route = self
            .route(&ai_route, connection.use_proxy, Some(&connection.base_url))
            .await?;
        let cfg = effective_override(&connection, model_id);
        let endpoint = Endpoint {
            thinking: None,
            protocol: connection.protocol,
            base_url: &connection.base_url,
            key: Some(&key),
            extra_headers: &headers,
            temperature: cfg.and_then(|c| c.temperature).map(SamplingFloat::get),
            top_p: cfg.and_then(|c| c.top_p).map(SamplingFloat::get),
            route: &route,
        };
        let latency_ms = client::test(&endpoint, model_id)
            .await
            .map_err(AppError::new)?;
        Ok(AiTestResult { latency_ms })
    }

    /// One non-streaming completion on a saved connection: an optional system
    /// prompt, one user message, the reply text. What later features (mail
    /// translation) build on.
    pub async fn complete(
        self: &Arc<Self>,
        connection_id: &str,
        model_id: &str,
        system: Option<&str>,
        user: &str,
        max_output: Option<u32>,
    ) -> Result<String, AppError> {
        if !valid_model_id(model_id) {
            return Err(AppError::validation("modelId"));
        }
        let (connection, key, headers, ai_route) = self.load(connection_id).await?;
        let route = self
            .route(&ai_route, connection.use_proxy, Some(&connection.base_url))
            .await?;
        let endpoint = Endpoint {
            thinking: None,
            protocol: connection.protocol,
            base_url: &connection.base_url,
            key: Some(&key),
            extra_headers: &headers,
            temperature: None,
            top_p: None,
            route: &route,
        };
        client::complete(
            &endpoint,
            model_id,
            system,
            user,
            max_output,
            client::CHAT_TIMEOUT,
        )
        .await
        .map_err(AppError::new)
    }

    // -------------------------------------------------------- translation

    /// The model that translates: the translation model, else the default
    /// model, with its connection. `None` when neither is usable.
    fn translation_choice(ai: &AiSettings) -> Option<(&AiModelRef, &AiConnection)> {
        let model = ai
            .translation_model
            .as_ref()
            .or(ai.default_model.as_ref())?;
        let connection = ai
            .connections
            .iter()
            .find(|c| c.id == model.connection_id)?;
        Some((model, connection))
    }

    /// Which connection translation would use, from the settings alone: no
    /// key is read and nothing goes out. `None` when no model is usable.
    pub async fn translation_binding(self: &Arc<Self>) -> Result<Option<AiConsent>, AppError> {
        self.blocking(|this| {
            let ai = this.ai_settings()?;
            Ok(
                Self::translation_choice(&ai).map(|(_, connection)| AiConsent {
                    connection_id: connection.id.clone(),
                    base_url: connection.base_url.clone(),
                }),
            )
        })
        .await
    }

    /// Everything a translation call needs. `AiNotConfigured` when no model
    /// is usable.
    pub async fn translation_target(self: &Arc<Self>) -> Result<AiModelTarget, AppError> {
        let (connection, model, key, headers, ai_route, thinking) = self
            .blocking(|this| {
                let settings = this.settings.get()?.settings;
                let ai = &settings.ai;
                let (model, connection) =
                    Self::translation_choice(ai).ok_or_else(not_configured)?;
                let key = this
                    .secrets
                    .get(&key_secret(&connection.id))?
                    .map(|key| key.expose_secret().to_owned())
                    .unwrap_or_default();
                let headers = ordered_headers(
                    &connection.header_names,
                    &this.stored_headers_map(&connection.id)?,
                )
                .into_iter()
                .map(|(k, v)| (k, SecretValue::new(v)))
                .collect();
                let thinking = crate::ai::thinking::RequestedThinking::resolve(
                    connection,
                    model,
                    settings.translation.reasoning.as_ref(),
                    crate::ai::ThinkingLevel::None,
                    this.rejected_thinking.clone(),
                );
                Ok((
                    connection.clone(),
                    model.clone(),
                    key,
                    headers,
                    ai.route.clone(),
                    thinking,
                ))
            })
            .await?;
        let route = self
            .route(&ai_route, connection.use_proxy, Some(&connection.base_url))
            .await?;
        let cfg = effective_override(&connection, &model.model_id);
        let output_length = cfg.and_then(|c| c.output_length).or(model.output_length);
        let temperature = cfg.and_then(|c| c.temperature).map(SamplingFloat::get);
        let top_p = cfg.and_then(|c| c.top_p).map(SamplingFloat::get);
        Ok(AiModelTarget::new(
            AiConsent {
                connection_id: connection.id,
                base_url: connection.base_url,
            },
            connection.provider_id,
            connection.protocol,
            model.model_id,
            output_length,
            key,
            route,
        )
        .with_headers(headers)
        .with_thinking(thinking)
        .with_sampling(temperature, top_p))
    }

    // ---------------------------------------------------------- assistant

    /// The model the assistant chat uses: its own model, else the default model,
    /// with the connection. A model whose connection is gone counts as unset.
    fn assistant_choice<'a>(
        ai: &'a AiSettings,
        own: Option<&'a AiModelRef>,
    ) -> Option<(&'a AiModelRef, &'a AiConnection)> {
        [own, ai.default_model.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|model| {
                ai.connections
                    .iter()
                    .find(|c| c.id == model.connection_id)
                    .map(|connection| (model, connection))
            })
    }

    /// The model summaries, Now one-liner, action-item extraction and compose
    /// assist use: `summary_model`, else `assistant.model`, else `default_model`.
    fn summary_choice<'a>(
        ai: &'a AiSettings,
        summary_own: Option<&'a AiModelRef>,
        chat_own: Option<&'a AiModelRef>,
    ) -> Option<(&'a AiModelRef, &'a AiConnection)> {
        [summary_own, chat_own, ai.default_model.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|model| {
                ai.connections
                    .iter()
                    .find(|c| c.id == model.connection_id)
                    .map(|connection| (model, connection))
            })
    }

    /// Which connection the assistant chat would use, from the settings alone:
    /// no key is read and nothing goes out. `None` when no model is usable.
    pub async fn assistant_binding(self: &Arc<Self>) -> Result<Option<AiConsent>, AppError> {
        self.blocking(|this| {
            let ai = this.ai_settings()?;
            let own = this.settings.get()?.settings.assistant.model;
            Ok(
                Self::assistant_choice(&ai, own.as_ref()).map(|(_, connection)| AiConsent {
                    connection_id: connection.id.clone(),
                    base_url: connection.base_url.clone(),
                }),
            )
        })
        .await
    }

    /// Which connection summary/writing tasks would use, from the settings alone.
    pub async fn summary_binding(self: &Arc<Self>) -> Result<Option<AiConsent>, AppError> {
        self.blocking(|this| {
            let settings = this.settings.get()?.settings;
            Ok(Self::summary_choice(
                &settings.ai,
                settings.assistant.summary_model.as_ref(),
                settings.assistant.model.as_ref(),
            )
            .map(|(_, connection)| AiConsent {
                connection_id: connection.id.clone(),
                base_url: connection.base_url.clone(),
            }))
        })
        .await
    }

    /// The assistant's connection binding and its display name, from the
    /// settings alone; `None` when no model is usable.
    pub async fn assistant_service(
        self: &Arc<Self>,
    ) -> Result<Option<(AiConsent, String)>, AppError> {
        self.blocking(|this| {
            let ai = this.ai_settings()?;
            let own = this.settings.get()?.settings.assistant.model;
            Ok(
                Self::assistant_choice(&ai, own.as_ref()).map(|(_, connection)| {
                    (
                        AiConsent {
                            connection_id: connection.id.clone(),
                            base_url: connection.base_url.clone(),
                        },
                        connection.name.clone(),
                    )
                }),
            )
        })
        .await
    }

    /// The summary/writing connection binding and its display name.
    pub async fn summary_service(
        self: &Arc<Self>,
    ) -> Result<Option<(AiConsent, String)>, AppError> {
        self.blocking(|this| {
            let settings = this.settings.get()?.settings;
            Ok(Self::summary_choice(
                &settings.ai,
                settings.assistant.summary_model.as_ref(),
                settings.assistant.model.as_ref(),
            )
            .map(|(_, connection)| {
                (
                    AiConsent {
                        connection_id: connection.id.clone(),
                        base_url: connection.base_url.clone(),
                    },
                    connection.name.clone(),
                )
            }))
        })
        .await
    }

    /// Everything an assistant chat call needs. `AiNotConfigured` when no model
    /// is usable.
    pub async fn assistant_target(self: &Arc<Self>) -> Result<AiModelTarget, AppError> {
        let (connection, model, key, headers, ai_route, thinking) = self
            .blocking(|this| {
                let settings = this.settings.get()?.settings;
                let ai = &settings.ai;
                let own = &settings.assistant.model;
                let (model, connection) =
                    Self::assistant_choice(ai, own.as_ref()).ok_or_else(not_configured)?;
                let key = this
                    .secrets
                    .get(&key_secret(&connection.id))?
                    .map(|key| key.expose_secret().to_owned())
                    .unwrap_or_default();
                let headers = ordered_headers(
                    &connection.header_names,
                    &this.stored_headers_map(&connection.id)?,
                )
                .into_iter()
                .map(|(k, v)| (k, SecretValue::new(v)))
                .collect();
                let thinking = crate::ai::thinking::RequestedThinking::resolve(
                    connection,
                    model,
                    settings.assistant.reasoning.as_ref(),
                    crate::ai::ThinkingLevel::Default,
                    this.rejected_thinking.clone(),
                );
                Ok((
                    connection.clone(),
                    model.clone(),
                    key,
                    headers,
                    ai.route.clone(),
                    thinking,
                ))
            })
            .await?;
        let route = self
            .route(&ai_route, connection.use_proxy, Some(&connection.base_url))
            .await?;
        let cfg = effective_override(&connection, &model.model_id);
        let output_length = cfg.and_then(|c| c.output_length).or(model.output_length);
        let context_length = cfg.and_then(|c| c.context_length).or(model.context_length);
        let tool_call = cfg.and_then(|c| c.tool_call).or(model.tool_call);
        let temperature = cfg.and_then(|c| c.temperature).map(SamplingFloat::get);
        let top_p = cfg.and_then(|c| c.top_p).map(SamplingFloat::get);
        Ok(AiModelTarget::new(
            AiConsent {
                connection_id: connection.id,
                base_url: connection.base_url,
            },
            connection.provider_id,
            connection.protocol,
            model.model_id,
            output_length,
            key,
            route,
        )
        .with_headers(headers)
        .with_thinking(thinking)
        .with_context_length(context_length)
        .with_tool_call(tool_call)
        .with_sampling(temperature, top_p))
    }

    /// Everything a summary, action-item or compose-assist call needs.
    /// Defaults thinking to `None` (off) when the model supports turning it off.
    pub async fn summary_target(self: &Arc<Self>) -> Result<AiModelTarget, AppError> {
        let (connection, model, key, headers, ai_route, thinking) = self
            .blocking(|this| {
                let settings = this.settings.get()?.settings;
                let ai = &settings.ai;
                let (model, connection) = Self::summary_choice(
                    ai,
                    settings.assistant.summary_model.as_ref(),
                    settings.assistant.model.as_ref(),
                )
                .ok_or_else(not_configured)?;
                let key = this
                    .secrets
                    .get(&key_secret(&connection.id))?
                    .map(|key| key.expose_secret().to_owned())
                    .unwrap_or_default();
                let headers = ordered_headers(
                    &connection.header_names,
                    &this.stored_headers_map(&connection.id)?,
                )
                .into_iter()
                .map(|(k, v)| (k, SecretValue::new(v)))
                .collect();
                let thinking = crate::ai::thinking::RequestedThinking::resolve(
                    connection,
                    model,
                    settings.assistant.summary_reasoning.as_ref(),
                    crate::ai::ThinkingLevel::None,
                    this.rejected_thinking.clone(),
                );
                Ok((
                    connection.clone(),
                    model.clone(),
                    key,
                    headers,
                    ai.route.clone(),
                    thinking,
                ))
            })
            .await?;
        let route = self
            .route(&ai_route, connection.use_proxy, Some(&connection.base_url))
            .await?;
        let cfg = effective_override(&connection, &model.model_id);
        let output_length = cfg.and_then(|c| c.output_length).or(model.output_length);
        let context_length = cfg.and_then(|c| c.context_length).or(model.context_length);
        let tool_call = cfg.and_then(|c| c.tool_call).or(model.tool_call);
        let temperature = cfg.and_then(|c| c.temperature).map(SamplingFloat::get);
        let top_p = cfg.and_then(|c| c.top_p).map(SamplingFloat::get);
        Ok(AiModelTarget::new(
            AiConsent {
                connection_id: connection.id,
                base_url: connection.base_url,
            },
            connection.provider_id,
            connection.protocol,
            model.model_id,
            output_length,
            key,
            route,
        )
        .with_headers(headers)
        .with_thinking(thinking)
        .with_context_length(context_length)
        .with_tool_call(tool_call)
        .with_sampling(temperature, top_p))
    }

    // ------------------------------------------------------------ catalog

    fn catalog_view(
        data: Option<&catalog::CatalogData>,
        refresh_error: Option<ErrorCode>,
    ) -> AiCatalog {
        AiCatalog {
            providers: catalog::providers(data),
            updated_at: data.and_then(|data| format_timestamp(data.fetched_at)),
            stale: data.is_none_or(|data| data.stale(now())),
            refresh_error,
        }
    }

    /// The cached catalog (built-ins only without one). With `refresh`, asks
    /// models.dev first; a failed refresh keeps the old cache and says so in
    /// `refresh_error` instead of failing.
    pub async fn catalog(self: &Arc<Self>, refresh: bool) -> Result<AiCatalog, AppError> {
        let cached = self.blocking(|this| Ok(this.catalog_data())).await?;
        if !refresh {
            return Ok(Self::catalog_view(cached.as_deref(), None));
        }
        let _one_at_a_time = self.refresh.lock().await;
        // Another refresh may have finished while this one waited.
        let cached = self.blocking(|this| Ok(this.catalog_data())).await?;
        match self.refresh_catalog(cached.clone()).await {
            Ok(data) => Ok(Self::catalog_view(Some(&data), None)),
            Err(error) => Ok(Self::catalog_view(cached.as_deref(), Some(error.code))),
        }
    }

    async fn refresh_catalog(
        self: &Arc<Self>,
        cached: Option<Arc<catalog::CatalogData>>,
    ) -> Result<Arc<catalog::CatalogData>, AppError> {
        let ai_route = self.blocking(|this| this.ai_settings()).await?.route;
        let route = self.route(&ai_route, true, None).await?;
        let etag = cached.as_ref().and_then(|data| data.etag.clone());
        let fetched = catalog::fetch(&route, &self.catalog_url, etag.as_deref())
            .await
            .map_err(AppError::new)?;
        let data = match (fetched, cached) {
            (catalog::Fetched::Fresh { etag, providers }, _) => {
                catalog::CatalogData::new(etag, now(), providers)
            }
            (catalog::Fetched::NotModified, Some(old)) => {
                catalog::CatalogData::new(old.etag.clone(), now(), old.providers.clone())
            }
            (catalog::Fetched::NotModified, None) => {
                return Err(AppError::new(ErrorCode::AiInvalidResponse));
            }
        };
        let data = Arc::new(data);
        let stored = data.clone();
        self.blocking(move |this| {
            // A cache that cannot be written still serves this run.
            let _ = catalog::write_cache(&this.cache_directory, &stored);
            *this
                .catalog_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(stored);
            Ok(())
        })
        .await?;
        Ok(data)
    }

    // -------------------------------------------------------------- icons

    /// The provider's icon, or `None` when there is none. A failure is
    /// remembered until the app closes, so a missing icon is asked for once.
    pub async fn provider_icon(
        self: &Arc<Self>,
        provider_id: &str,
    ) -> Result<Option<AiProviderIcon>, AppError> {
        if !valid_provider_id(provider_id) {
            return Err(AppError::validation("providerId"));
        }
        let id = provider_id.to_owned();
        let cached = self
            .blocking(move |this| {
                if this
                    .failed_icons
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(&id)
                {
                    return Ok(Some(None));
                }
                let directory = this.cache_directory.join(ICON_DIRECTORY);
                Ok(icons::read_cached(&directory, &id)
                    .map(|svg| Some(AiProviderIcon::from_svg(&svg))))
            })
            .await?;
        if let Some(found) = cached {
            return Ok(found);
        }
        let ai_route = self.blocking(|this| this.ai_settings()).await?.route;
        let route = self.route(&ai_route, true, None).await?;
        match icons::fetch(&route, &self.icon_base_url, provider_id).await {
            Ok(svg) => {
                let (id, stored) = (provider_id.to_owned(), svg.clone());
                self.blocking(move |this| {
                    icons::write_cached(&this.cache_directory.join(ICON_DIRECTORY), &id, &stored);
                    Ok(())
                })
                .await?;
                Ok(Some(AiProviderIcon::from_svg(&svg)))
            }
            Err(_) => {
                self.failed_icons
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(provider_id.to_owned());
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests;
