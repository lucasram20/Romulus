//! Bundled offline model-manifest loader and typed catalog view.
//!
//! The compiled-in JSON is the single source of truth for offline startup.
//! Remote refresh is hard-disabled unless `ROMULUS_REMOTE_MODEL_MANIFEST` is
//! `"true"` or `"1"`, and even then only the allow-listed
//! `lucasram20/Romulus` upstream is accepted — never the legacy
//! `pingdotgg/t3code` manifest.

use std::collections::BTreeMap;
use std::sync::OnceLock;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<ManifestOptionChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_injected_values: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

/// One selectable choice inside a manifest option descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestOptionChoice {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Capability block attached to a profile entry.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestCapabilities {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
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
        find_catalog_model(self.providers.get(provider)?, alias)
    }

    /// Full wire-ready `capabilities` JSON object (including `optionDescriptors`) for one model.
    pub fn model_capabilities_json(&self, provider: &str, slug: &str) -> Option<Value> {
        let catalog = self.providers.get(provider)?;
        let model = find_catalog_model(catalog, slug)?;
        let capabilities = model
            .profile
            .as_ref()
            .and_then(|profile| catalog.profiles.get(profile))
            .and_then(|profile| profile.capabilities.as_ref())?;
        serde_json::to_value(capabilities).ok()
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
            .map(|model| {
                let mut info = ProviderModelInfo {
                    id: model.slug.clone(),
                    label: Some(model.name.clone()),
                    options: self.model_options(provider, &model.slug),
                    supports_images: model.adapter.as_ref().is_some_and(adapter_supports_images),
                    supports_streaming: true,
                    ..ProviderModelInfo::default()
                };
                catalog_model_limits(catalog, model, None).fill_missing(&mut info);
                info
            })
            .collect()
    }

    /// Token limits one catalog records for `slug` (or one of its aliases).
    ///
    /// `selected_context_window` picks an entry of a `contextWindowTokens` option map such as
    /// `{ "200k": 200000, "1m": 1000000 }`. Without a selection, the profile's default
    /// `contextWindow` option applies, then `1m`, then `200k`. A slug carrying a context-window
    /// model suffix (`claude-opus-4-6[1m]`) selects the option that suffix stands for.
    pub fn model_limits(
        &self,
        provider: &str,
        slug: &str,
        selected_context_window: Option<&str>,
    ) -> Option<ModelContextLimits> {
        let catalog = self.providers.get(provider)?;
        let slug = slug.trim();
        let (model, suffix_option) = match find_catalog_model(catalog, slug) {
            Some(model) => (model, None),
            None => {
                let (base, suffix) = split_model_suffix(slug)?;
                let model = find_catalog_model(catalog, base)?;
                let option = model_profile(catalog, model)
                    .and_then(|profile| profile.adapter.as_ref())
                    .and_then(|adapter| context_option_for_suffix(adapter, suffix));
                (model, option)
            }
        };
        let selected = selected_context_window.or(suffix_option.as_deref());
        let limits = catalog_model_limits(catalog, model, selected);
        (!limits.is_empty()).then_some(limits)
    }

    /// Token limits for `slug`, looked up in `provider` first and then in every other catalog.
    ///
    /// The fallback lets drivers that share models (an ACP agent serving Claude models, Grok
    /// Build serving the Grok models Cursor lists) resolve the same catalog limits.
    pub fn resolve_limits(
        &self,
        provider: &str,
        slug: &str,
        selected_context_window: Option<&str>,
    ) -> Option<ModelContextLimits> {
        self.model_limits(provider, slug, selected_context_window)
            .or_else(|| {
                self.providers
                    .keys()
                    .filter(|key| key.as_str() != provider)
                    .find_map(|key| self.model_limits(key, slug, selected_context_window))
            })
    }
}

/// Option id of the context-window selector in profile option descriptors.
pub const CONTEXT_WINDOW_OPTION_ID: &str = "contextWindow";

/// Token limits the offline catalog records for one model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelContextLimits {
    /// Context window size in tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// Largest prompt the model accepts, when it differs from the context window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<u64>,
    /// Largest response the model may produce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    /// True when output tokens count against the context window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_output_budget: Option<bool>,
}

impl ModelContextLimits {
    /// True when the catalog recorded no limit at all.
    pub fn is_empty(&self) -> bool {
        self.context_window.is_none()
            && self.max_input_tokens.is_none()
            && self.max_output_tokens.is_none()
            && self.shared_output_budget.is_none()
    }

    /// Keeps every field already set and fills the rest from `fallback`.
    fn or(self, fallback: Self) -> Self {
        Self {
            context_window: self.context_window.or(fallback.context_window),
            max_input_tokens: self.max_input_tokens.or(fallback.max_input_tokens),
            max_output_tokens: self.max_output_tokens.or(fallback.max_output_tokens),
            shared_output_budget: self.shared_output_budget.or(fallback.shared_output_budget),
        }
    }

    /// Copies the limits into a model row without overwriting values a live driver reported.
    pub fn fill_missing(&self, model: &mut ProviderModelInfo) {
        model.context_window = model.context_window.or(self.context_window);
        model.max_input_tokens = model.max_input_tokens.or(self.max_input_tokens);
        model.max_output_tokens = model.max_output_tokens.or(self.max_output_tokens);
        model.shared_output_budget = model.shared_output_budget.or(self.shared_output_budget);
    }
}

/// The bundled manifest, parsed once per process.
pub fn bundled_manifest() -> Option<&'static ModelManifest> {
    static BUNDLED: OnceLock<Option<ModelManifest>> = OnceLock::new();
    BUNDLED
        .get_or_init(|| ModelManifest::bundled().ok())
        .as_ref()
}

/// Resolves catalog token limits for one model from the bundled offline manifest.
///
/// `driver_key` is the manifest catalog key (`claudeAgent`, `codex`, `antigravity`, ...); other
/// catalogs are searched when it does not list the slug.
pub fn resolve_model_limits(
    driver_key: &str,
    slug: &str,
    selected_context_window_option: Option<&str>,
) -> Option<ModelContextLimits> {
    bundled_manifest()?.resolve_limits(driver_key, slug, selected_context_window_option)
}

/// Finds a catalog model by slug, then by alias.
fn find_catalog_model<'a>(catalog: &'a ProviderCatalog, slug: &str) -> Option<&'a ManifestModel> {
    catalog
        .models
        .iter()
        .find(|model| model.slug == slug)
        .or_else(|| {
            catalog
                .models
                .iter()
                .find(|model| model.aliases.iter().any(|candidate| candidate == slug))
        })
}

fn model_profile<'a>(
    catalog: &'a ProviderCatalog,
    model: &ManifestModel,
) -> Option<&'a ManifestModelProfile> {
    model
        .profile
        .as_ref()
        .and_then(|profile| catalog.profiles.get(profile))
}

/// Merges model-level adapter limits over the limits its profile declares.
fn catalog_model_limits(
    catalog: &ProviderCatalog,
    model: &ManifestModel,
    selected_context_window: Option<&str>,
) -> ModelContextLimits {
    let profile = model_profile(catalog, model);
    let default_option = profile.and_then(default_context_window_option);
    let own = adapter_limits(
        model.adapter.as_ref(),
        selected_context_window,
        default_option,
    );
    let inherited = adapter_limits(
        profile.and_then(|profile| profile.adapter.as_ref()),
        selected_context_window,
        default_option,
    );
    own.or(inherited)
}

/// The option a profile marks `isDefault` in its `contextWindow` selector.
fn default_context_window_option(profile: &ManifestModelProfile) -> Option<&str> {
    profile
        .capabilities
        .as_ref()?
        .option_descriptors
        .iter()
        .find(|descriptor| descriptor.id == CONTEXT_WINDOW_OPTION_ID)?
        .options
        .iter()
        .find(|choice| choice.is_default == Some(true))
        .map(|choice| choice.id.as_str())
}

/// Reads the limit fields of every `adapter.<tool>` block, first declaration winning.
fn adapter_limits(
    adapter: Option<&Value>,
    selected_context_window: Option<&str>,
    default_option: Option<&str>,
) -> ModelContextLimits {
    let Some(tools) = adapter.and_then(Value::as_object) else {
        return ModelContextLimits::default();
    };
    let field = |key: &str| tools.values().find_map(|tool| tool.get(key)?.as_u64());
    ModelContextLimits {
        context_window: tools
            .values()
            .find_map(|tool| tool.get("fixedContextWindowTokens")?.as_u64())
            .or_else(|| {
                tools.values().find_map(|tool| {
                    let options = tool.get("contextWindowTokens")?.as_object()?;
                    [
                        selected_context_window,
                        default_option,
                        Some("1m"),
                        Some("200k"),
                    ]
                    .into_iter()
                    .flatten()
                    .find_map(|option| options.get(option)?.as_u64())
                })
            }),
        max_input_tokens: field("maxInputTokens"),
        max_output_tokens: field("maxOutputTokens"),
        shared_output_budget: tools
            .values()
            .find_map(|tool| tool.get("sharedOutputBudget")?.as_bool()),
    }
}

/// Splits `claude-opus-4-6[1m]` into `claude-opus-4-6` and `[1m]`.
fn split_model_suffix(slug: &str) -> Option<(&str, &str)> {
    if !slug.ends_with(']') {
        return None;
    }
    let open = slug.rfind('[')?;
    if open == 0 {
        return None;
    }
    Some(slug.split_at(open))
}

/// The context-window option whose `modelSuffixes.contextWindow` entry equals `suffix`.
fn context_option_for_suffix(adapter: &Value, suffix: &str) -> Option<String> {
    adapter.as_object()?.values().find_map(|tool| {
        tool.get("modelSuffixes")?
            .get(CONTEXT_WINDOW_OPTION_ID)?
            .as_object()?
            .iter()
            .find(|(_, value)| value.as_str() == Some(suffix))
            .map(|(option, _)| option.clone())
    })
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

    fn window(
        manifest: &ModelManifest,
        provider: &str,
        slug: &str,
        option: Option<&str>,
    ) -> Option<u64> {
        manifest
            .model_limits(provider, slug, option)
            .and_then(|limits| limits.context_window)
    }

    #[test]
    fn antigravity_cli_acp_models_resolve_full_1m_windows() {
        let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
        for slug in [
            "gemini-4-neon",
            "gemini-4-carbon",
            "gemini-4-hydrogen",
            "orchestrator-neon",
            "orchestrator-carbon",
            "orchestrator-argon",
        ] {
            let limits = manifest
                .model_limits("antigravity", slug, None)
                .expect("antigravity model limits");
            assert_eq!(limits.context_window, Some(1_048_576), "{slug}");
            assert_eq!(limits.max_output_tokens, Some(65_536), "{slug}");
            assert_eq!(limits.shared_output_budget, Some(true), "{slug}");
        }
        for slug in ["claude-opus-5-5", "claude-sonnet-5-5"] {
            let limits = manifest
                .model_limits("antigravity", slug, None)
                .expect("antigravity claude limits");
            assert_eq!(limits.context_window, Some(1_000_000), "{slug}");
            assert_eq!(limits.max_output_tokens, Some(128_000), "{slug}");
            assert_eq!(limits.shared_output_budget, None, "{slug}");
        }

        let models = manifest.provider_models("antigravity");
        let full_windows = models
            .iter()
            .filter(|model| {
                model
                    .context_window
                    .is_some_and(|tokens| tokens >= 1_000_000)
            })
            .count();
        assert_eq!(full_windows, 8);
        // The consumer GUI app's 512K cap never leaks into the CLI ACP catalog.
        assert!(
            models
                .iter()
                .all(|model| model.context_window != Some(524_288))
        );
        for slug in manifest.current_models_for_provider("antigravity") {
            assert!(
                manifest.resolve_model_alias("antigravity", slug).is_some(),
                "{slug}"
            );
        }
    }

    #[test]
    fn claude_option_map_models_resolve_selected_and_default_windows() {
        let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
        // `opus-4-6` marks 1m as its default option, `sonnet-4-6` marks 200k.
        assert_eq!(
            window(&manifest, "claudeAgent", "claude-opus-4-6", None),
            Some(1_000_000)
        );
        assert_eq!(
            window(&manifest, "claudeAgent", "claude-sonnet-4-6", None),
            Some(200_000)
        );
        assert_eq!(
            window(&manifest, "claudeAgent", "claude-sonnet-4-6", Some("1m")),
            Some(1_000_000)
        );
        assert_eq!(
            window(&manifest, "claudeAgent", "claude-opus-4-6", Some("200k")),
            Some(200_000)
        );
        // An unknown selection falls back to the default option.
        assert_eq!(
            window(&manifest, "claudeAgent", "claude-sonnet-4-6", Some("2m")),
            Some(200_000)
        );
        // The `[1m]` model suffix and aliases select through the same option map.
        assert_eq!(
            window(&manifest, "claudeAgent", "claude-sonnet-4-6[1m]", None),
            Some(1_000_000)
        );
        assert_eq!(
            window(&manifest, "claudeAgent", "sonnet-4.6", None),
            Some(200_000)
        );
        assert_eq!(window(&manifest, "claudeAgent", "[1m]", None), None);

        let models = manifest.provider_models("claudeAgent");
        let hydrated = |id: &str| {
            models
                .iter()
                .find(|model| model.id == id)
                .and_then(|model| model.context_window)
        };
        assert_eq!(hydrated("claude-opus-4-6"), Some(1_000_000));
        assert_eq!(hydrated("claude-sonnet-4-6"), Some(200_000));

        for slug in [
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "claude-opus-5",
            "claude-sonnet-5",
        ] {
            let limits = manifest
                .model_limits("claudeAgent", slug, None)
                .expect("claude limits");
            assert_eq!(limits.context_window, Some(1_000_000), "{slug}");
            assert_eq!(limits.max_output_tokens, Some(128_000), "{slug}");
        }
    }

    #[test]
    fn codex_catalog_defaults_cover_every_current_model() {
        let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
        assert_eq!(
            manifest.model_limits("codex", "gpt-6-astra", None),
            Some(ModelContextLimits {
                context_window: Some(272_000),
                max_input_tokens: Some(922_000),
                max_output_tokens: Some(128_000),
                shared_output_budget: None,
            })
        );
        assert_eq!(
            window(&manifest, "codex", "gpt-6.1-sol", None),
            Some(500_000)
        );
        assert_eq!(
            window(&manifest, "codex", "gpt-6-luna", None),
            Some(272_000)
        );
        for slug in manifest.current_models_for_provider("codex") {
            assert!(
                manifest.resolve_model_alias("codex", slug).is_some(),
                "{slug}"
            );
        }
        // Models without catalog limits stay honest: no window is invented.
        assert_eq!(
            manifest.model_limits("codex", "gpt-daybreak-blue-latest", None),
            None
        );
    }

    #[test]
    fn cursor_and_grok_models_resolve_catalog_windows() {
        let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
        assert_eq!(
            window(&manifest, "cursor", "composer-2.5", None),
            Some(200_000)
        );
        assert_eq!(window(&manifest, "cursor", "composer", None), Some(200_000));
        assert_eq!(
            window(&manifest, "cursor", "composer-1.5", None),
            Some(200_000)
        );
        for slug in ["grok-4.7", "grok-4.6", "grok-4.5"] {
            assert_eq!(
                window(&manifest, "cursor", slug, None),
                Some(256_000),
                "{slug}"
            );
        }
        // Grok Build has no catalog of its own and falls back to the Cursor entries.
        assert_eq!(
            manifest
                .resolve_limits("grok", "grok-4.7", None)
                .and_then(|limits| limits.context_window),
            Some(256_000)
        );
        assert_eq!(
            resolve_model_limits("grok", "grok-4.5", None).and_then(|limits| limits.context_window),
            Some(256_000)
        );
        assert!(
            manifest
                .resolve_limits("cursor", "not-a-model", None)
                .is_none()
        );
    }

    #[test]
    fn catalog_limits_never_overwrite_live_values() {
        let limits = ModelContextLimits {
            context_window: Some(1_000_000),
            max_input_tokens: None,
            max_output_tokens: Some(128_000),
            shared_output_budget: Some(false),
        };
        let mut live = ProviderModelInfo {
            id: "live".to_string(),
            context_window: Some(400_000),
            ..ProviderModelInfo::default()
        };
        limits.fill_missing(&mut live);
        assert_eq!(live.context_window, Some(400_000));
        assert_eq!(live.max_output_tokens, Some(128_000));
        assert_eq!(live.shared_output_budget, Some(false));
        assert!(ModelContextLimits::default().is_empty());
        assert!(!limits.is_empty());
    }
}
