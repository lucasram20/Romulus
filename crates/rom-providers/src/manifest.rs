//! Bundled offline model-manifest loader and typed catalog view.
//!
//! The compiled-in JSON is the single source of truth for offline startup.
//! Remote refresh is hard-disabled unless `ROMULUS_REMOTE_MODEL_MANIFEST` is
//! `"true"` or `"1"`, and even then only the allow-listed
//! `lucasram20/Romulus` upstream is accepted — never the legacy
//! `pingdotgg/t3code` manifest.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::adapter::{ModelOptionSpec, ProviderModelInfo};
use crate::error::{ProviderError, ProviderResult};

/// Manifest embedded at compile time, so startup never touches the network.
pub const BUNDLED_MODEL_MANIFEST_JSON: &str = include_str!("../assets/model-manifest.json");

/// Solo allow-listed remote refresh target: the `lucasram20/Romulus` manifest.
pub const REMOTE_MODEL_MANIFEST_URL: &str = "https://raw.githubusercontent.com/lucasram20/Romulus/main/crates/rom-providers/assets/model-manifest.json";

/// Environment variable gating remote manifest refresh (privacy default: off).
pub const REMOTE_MODEL_MANIFEST_ENV: &str = "ROMULUS_REMOTE_MODEL_MANIFEST";

/// Lifecycle status of a model in the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ManifestModelStatus {
    Current,
    Legacy,
}

/// One model entry inside a provider catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestModel {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub short_name: Option<String>,
    #[serde(default)]
    pub sub_provider: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub status: Option<ManifestModelStatus>,
    #[serde(default)]
    pub released_at: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub adapter: Option<Value>,
}

/// One interactive option descriptor attached to a model profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestOptionDescriptor {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub options: Vec<ManifestOptionChoice>,
    #[serde(default)]
    pub current_value: Option<Value>,
    #[serde(default)]
    pub prompt_injected_values: Option<Vec<String>>,
}

/// One selectable choice inside a manifest option descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestOptionChoice {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub is_default: Option<bool>,
    #[serde(default)]
    pub description: Option<String>,
}

/// Capability block attached to a profile entry.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestCapabilities {
    #[serde(default)]
    pub option_descriptors: Vec<ManifestOptionDescriptor>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Per-provider profile entry keyed by profile slug.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestModelProfile {
    #[serde(default)]
    pub capabilities: Option<ManifestCapabilities>,
    #[serde(default)]
    pub adapter: Option<Value>,
}

/// Per-provider catalog: defaults, profiles, and the model list.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCatalog {
    #[serde(default)]
    pub defaults: Option<CatalogDefaults>,
    #[serde(default)]
    pub profiles: BTreeMap<String, ManifestModelProfile>,
    #[serde(default)]
    pub models: Vec<ManifestModel>,
}

/// Default selections advertised by a provider catalog.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDefaults {
    #[serde(default)]
    pub chat: Option<String>,
}

/// One driver/version compatibility policy row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompatibilityPolicy {
    pub driver: String,
    #[serde(default)]
    pub t3_code_range: Option<String>,
    #[serde(default)]
    pub version_pattern: Option<String>,
    #[serde(default)]
    pub recommended_range: Option<String>,
    #[serde(default)]
    pub recommended_version: Option<String>,
    #[serde(default)]
    pub ranges: Vec<CompatibilityRange>,
}

/// Classification of one compatibility range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompatibilityStatus {
    Supported,
    Unsupported,
    Graceful,
    Broken,
    Unknown,
}

/// One compatibility range row inside a policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompatibilityRange {
    pub range: String,
    pub status: CompatibilityStatus,
}

/// Root shape of the bundled offline model manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelManifest {
    pub version: u32,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub compatibility: Vec<CompatibilityPolicy>,
    #[serde(default)]
    pub current_models: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderCatalog>,
}

impl ModelManifest {
    /// Parses a manifest from raw JSON text and validates catalog references.
    pub fn parse_str(json: &str) -> ProviderResult<Self> {
        let manifest: Self = serde_json::from_str(json)
            .map_err(|error| ProviderError::Manifest(format!("invalid model manifest: {error}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Parses the bundled offline manifest embedded at compile time.
    pub fn bundled() -> ProviderResult<Self> {
        Self::parse_str(BUNDLED_MODEL_MANIFEST_JSON)
    }

    /// Rejects duplicate slugs inside a catalog, profile references that do not
    /// resolve, and `defaults.chat` slugs that are not declared.
    pub fn validate(&self) -> ProviderResult<()> {
        for (provider_key, catalog) in &self.providers {
            let mut slugs = std::collections::BTreeSet::new();
            for model in &catalog.models {
                if model.slug.trim().is_empty() {
                    return Err(ProviderError::Manifest(format!(
                        "provider {provider_key} declares a model with an empty slug"
                    )));
                }
                if !slugs.insert(model.slug.as_str()) {
                    return Err(ProviderError::Manifest(format!(
                        "duplicate model slug {provider_key}::{}",
                        model.slug
                    )));
                }
                if let Some(profile) = &model.profile
                    && !catalog.profiles.contains_key(profile)
                {
                    return Err(ProviderError::Manifest(format!(
                        "model {} references unknown profile {profile}",
                        model.slug
                    )));
                }
            }
            if let Some(chat) = catalog
                .defaults
                .as_ref()
                .and_then(|defaults| defaults.chat.as_deref())
                && !catalog.models.iter().any(|model| model.slug == chat)
            {
                return Err(ProviderError::Manifest(format!(
                    "defaults.chat references unknown model {chat} in {provider_key}"
                )));
            }
        }
        Ok(())
    }

    /// Every provider catalog key in stable order.
    pub fn provider_keys(&self) -> Vec<&str> {
        self.providers.keys().map(String::as_str).collect()
    }

    /// Model entries for one provider catalog key.
    pub fn models_for_provider(&self, provider: &str) -> &[ManifestModel] {
        self.providers
            .get(provider)
            .map_or(&[], |catalog| catalog.models.as_slice())
    }

    /// Slugs flagged as `current` for one provider catalog key.
    pub fn current_models_for_provider(&self, provider: &str) -> &[String] {
        self.current_models
            .get(provider)
            .map_or(&[], |slugs| slugs.as_slice())
    }

    /// Default chat model slug for one provider catalog key.
    pub fn default_chat_model(&self, provider: &str) -> Option<&str> {
        self.providers
            .get(provider)
            .and_then(|catalog| catalog.defaults.as_ref())
            .and_then(|defaults| defaults.chat.as_deref())
    }

    /// Resolves a model slug or one of its aliases (`"opus"`, `"opus-5.5"`).
    pub fn resolve_model_alias<'a>(
        &'a self,
        provider: &str,
        alias: &str,
    ) -> Option<&'a ManifestModel> {
        let catalog = self.providers.get(provider)?;
        catalog
            .models
            .iter()
            .find(|model| model.slug == alias)
            .or_else(|| {
                catalog
                    .models
                    .iter()
                    .find(|model| model.aliases.iter().any(|candidate| candidate == alias))
            })
    }

    /// Interactive option specs declared by a model's profile.
    pub fn model_options(&self, provider: &str, slug: &str) -> Vec<ModelOptionSpec> {
        let Some(catalog) = self.providers.get(provider) else {
            return Vec::new();
        };
        let Some(model) = catalog.models.iter().find(|model| model.slug == slug) else {
            return Vec::new();
        };
        let Some(capabilities) = model
            .profile
            .as_ref()
            .and_then(|profile| catalog.profiles.get(profile))
            .and_then(|profile| profile.capabilities.as_ref())
        else {
            return Vec::new();
        };
        capabilities
            .option_descriptors
            .iter()
            .filter_map(option_spec_from_descriptor)
            .collect()
    }

    /// Hydrates `ProviderModelInfo` rows for one provider catalog key.
    pub fn provider_models(&self, provider: &str) -> Vec<ProviderModelInfo> {
        let Some(catalog) = self.providers.get(provider) else {
            return Vec::new();
        };
        catalog
            .models
            .iter()
            .map(|model| ProviderModelInfo {
                id: model.slug.clone(),
                label: Some(model.name.clone()),
                options: self.model_options(provider, &model.slug),
                supports_images: model.adapter.as_ref().is_some_and(adapter_supports_images),
                supports_streaming: true,
                context_window: model
                    .profile
                    .as_ref()
                    .and_then(|profile| catalog.profiles.get(profile))
                    .and_then(|profile| profile.adapter.as_ref())
                    .and_then(fixed_context_window_tokens),
            })
            .collect()
    }
}

/// Builds the interactive option spec for one descriptor, if it is enumerable.
fn option_spec_from_descriptor(descriptor: &ManifestOptionDescriptor) -> Option<ModelOptionSpec> {
    if descriptor.options.is_empty() {
        // Boolean toggles carry no enumerated choices, so expose both states.
        return (descriptor.kind.as_deref() == Some("boolean")).then(|| ModelOptionSpec {
            id: descriptor.id.clone(),
            values: vec!["true".to_string(), "false".to_string()],
            default: Some("false".to_string()),
        });
    }
    let values = descriptor
        .options
        .iter()
        .map(|choice| choice.id.clone())
        .collect::<Vec<String>>();
    let default = descriptor
        .options
        .iter()
        .find(|choice| choice.is_default == Some(true))
        .map(|choice| choice.id.clone())
        .or_else(|| values.first().cloned());
    Some(ModelOptionSpec {
        id: descriptor.id.clone(),
        values,
        default,
    })
}

fn adapter_supports_images(adapter: &Value) -> bool {
    adapter.get("supportsImages").and_then(Value::as_bool) == Some(true)
}

fn fixed_context_window_tokens(adapter: &Value) -> Option<u64> {
    adapter.as_object()?.values().find_map(|driver| {
        driver
            .get("fixedContextWindowTokens")
            .and_then(Value::as_u64)
    })
}

/// Truth table for the remote refresh gate: only `"true"`/`"1"` enable it.
pub fn remote_refresh_enabled(env_value: Option<&str>) -> bool {
    env_value.is_some_and(|value| {
        let normalized = value.trim().to_ascii_lowercase();
        normalized == "true" || normalized == "1"
    })
}

/// Returns the allow-listed upstream URL, or a manifest error when refresh is off.
pub fn ensure_remote_refresh_allowed(env_value: Option<&str>) -> ProviderResult<&'static str> {
    if remote_refresh_enabled(env_value) {
        Ok(REMOTE_MODEL_MANIFEST_URL)
    } else {
        Err(ProviderError::Manifest(format!(
            "remote model-manifest refresh is disabled; set {REMOTE_MODEL_MANIFEST_ENV}=true to opt in"
        )))
    }
}

/// Rejects any manifest origin other than the `lucasram20/Romulus` upstream.
pub fn validate_manifest_url(url: &str) -> ProviderResult<()> {
    if url == REMOTE_MODEL_MANIFEST_URL {
        return Ok(());
    }
    Err(ProviderError::Manifest(format!(
        "manifest URL {url} is not the allow-listed lucasram20/Romulus upstream"
    )))
}

/// Fetches and validates the remote manifest when the gate allows it.
pub async fn fetch_remote_manifest(env_value: Option<&str>) -> ProviderResult<ModelManifest> {
    let url = ensure_remote_refresh_allowed(env_value)?;
    validate_manifest_url(url)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let response = client.get(url).send().await?;
    if !response.status().is_success() {
        return Err(ProviderError::Manifest(format!(
            "remote manifest fetch returned HTTP {}",
            response.status()
        )));
    }
    ModelManifest::parse_str(&response.text().await?)
}

/// Loads the bundled manifest, opportunistically refreshing it when opted in.
///
/// A failed refresh never breaks startup: the bundled copy is returned instead.
pub async fn load_manifest() -> ProviderResult<ModelManifest> {
    let gate = std::env::var(REMOTE_MODEL_MANIFEST_ENV).ok();
    if !remote_refresh_enabled(gate.as_deref()) {
        return ModelManifest::bundled();
    }
    match fetch_remote_manifest(gate.as_deref()).await {
        Ok(manifest) => Ok(manifest),
        Err(error) => {
            tracing::warn!(
                target: "rom_providers::manifest",
                "remote model manifest refresh failed, using the bundled copy: {error}"
            );
            ModelManifest::bundled()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_manifest_uses_composer_2_5_for_cursor() {
        let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
        assert_eq!(manifest.default_chat_model("cursor"), Some("composer-2.5"));
        assert_eq!(
            manifest.current_models_for_provider("cursor"),
            &["composer-2.5".to_string()]
        );
        let resolved = manifest
            .resolve_model_alias("cursor", "composer")
            .expect("composer alias resolves");
        assert_eq!(resolved.slug, "composer-2.5");
        let retired = manifest
            .resolve_model_alias("cursor", "composer-2")
            .expect("retired composer-2 alias resolves to composer-2.5");
        assert_eq!(retired.slug, "composer-2.5");
    }
}
