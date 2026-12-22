//! AI provider connections: settings, the provider catalog, model lists, the
//! protocol clients and provider icons. Nothing here reads mail. The app
//! service in `app::ai` ties it to settings, secrets and the network.

pub(crate) mod catalog;
pub(crate) mod client;
pub(crate) mod icons;
pub(crate) mod models;
pub(crate) mod reasoning;
pub mod settings;
pub mod target;
pub mod thinking;
pub use thinking::{AiThinkingOverride, ModelThinking, ThinkingCapabilities, ThinkingLevel};
pub(crate) mod validation;

pub use catalog::{AiCatalog, AiCatalogProvider};
pub use icons::AiProviderIcon;
pub use models::{AiModel, AiModelSource, AiTestResult};
pub use settings::{
    AiConnection, AiModelConfig, AiModelRef, AiProtocol, AiSettings, SamplingFloat,
};
pub use target::AiModelTarget;
