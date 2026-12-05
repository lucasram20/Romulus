//! Thread-safe provider registry routing instance ids to adapters.
//!
//! The registry is the single lookup table the orchestrator and server layers
//! use: ACP adapters, Replay, and every direct driver are registered by
//! `provider_instance_id`, probed concurrently, and hydrated with offline
//! manifest model metadata.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use futures_util::future::join_all;

use crate::adapter::{
    ProviderAdapter, ProviderCapabilities, ProviderDescriptor, ProviderDriverKind,
    ProviderModelInfo,
};
use crate::drivers;
use crate::error::{ProviderError, ProviderResult};
use crate::manifest::ModelManifest;
use crate::replay::{ReplayProviderAdapter, ReplayScenario};

/// Instance id to adapter map stored inside the registry lock.
type AdapterMap = BTreeMap<String, Arc<dyn ProviderAdapter>>;

/// Read guard over the adapter map.
type AdapterReadGuard<'a> = RwLockReadGuard<'a, AdapterMap>;

/// Write guard over the adapter map.
type AdapterWriteGuard<'a> = RwLockWriteGuard<'a, AdapterMap>;

/// Manifest catalog key backing one driver kind.
///
/// `claudeAgent` is the historical catalog name for the Claude driver, and ACP
/// adapters share the generic `acp` catalog.
pub fn manifest_key_for_kind(kind: ProviderDriverKind) -> &'static str {
    match kind {
        ProviderDriverKind::Claude => "claudeAgent",
        ProviderDriverKind::AcpRegistry | ProviderDriverKind::AcpLocal => "acp",
        other => other.as_str(),
    }
}

/// Thread-safe registry of live provider adapters plus the offline manifest.
pub struct ProviderRegistry {
    adapters: RwLock<AdapterMap>,
    manifest: Option<ModelManifest>,
}

impl ProviderRegistry {
    /// Creates an empty registry without a manifest.
    pub fn new() -> Self {
        Self {
            adapters: RwLock::new(BTreeMap::new()),
            manifest: None,
        }
    }

    /// Creates an empty registry hydrated from an offline model manifest.
    pub fn with_manifest(manifest: ModelManifest) -> Self {
        Self {
            adapters: RwLock::new(BTreeMap::new()),
            manifest: Some(manifest),
        }
    }

    /// Creates the default registry: bundled manifest, Replay, and every direct driver.
    pub fn new_default() -> ProviderResult<Self> {
        let registry = Self::with_manifest(ModelManifest::bundled()?);
        registry.register_replay("replay:default")?;
        registry.register_default_direct_drivers()?;
        Ok(registry)
    }

    /// Manifest backing model hydration, when one was supplied.
    pub fn manifest(&self) -> Option<&ModelManifest> {
        self.manifest.as_ref()
    }

    /// Read guard over the adapter map, recovering from a poisoned lock.
    fn adapters_read(&self) -> AdapterReadGuard<'_> {
        match self.adapters.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Write guard over the adapter map, recovering from a poisoned lock.
    fn adapters_write(&self) -> AdapterWriteGuard<'_> {
        match self.adapters.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Registers an adapter, replacing any adapter with the same instance id.
    pub fn register(&self, adapter: Arc<dyn ProviderAdapter>) -> ProviderResult<()> {
        let provider_instance_id = adapter.provider_instance_id().to_string();
        if provider_instance_id.trim().is_empty() {
            return Err(ProviderError::InvalidRequest(
                "provider instance id must not be empty".to_string(),
            ));
        }
        self.adapters_write().insert(provider_instance_id, adapter);
        Ok(())
    }

    /// Registers every adapter from an iterator.
    pub fn register_all(
        &self,
        adapters: impl IntoIterator<Item = Arc<dyn ProviderAdapter>>,
    ) -> ProviderResult<()> {
        for adapter in adapters {
            self.register(adapter)?;
        }
        Ok(())
    }

    /// Registers an offline Replay adapter under `provider_instance_id`.
    pub fn register_replay(&self, provider_instance_id: impl Into<String>) -> ProviderResult<()> {
        self.register(Arc::new(ReplayProviderAdapter::new(provider_instance_id)))
    }

    /// Registers a Replay adapter with one extra named scenario.
    pub fn register_replay_with(
        &self,
        provider_instance_id: impl Into<String>,
        scenario_name: impl Into<String>,
        scenario: ReplayScenario,
    ) -> ProviderResult<()> {
        let adapter =
            ReplayProviderAdapter::new(provider_instance_id).with_scenario(scenario_name, scenario);
        self.register(Arc::new(adapter))
    }

    /// Registers one default-configured adapter per direct driver kind.
    pub fn register_default_direct_drivers(&self) -> ProviderResult<Vec<String>> {
        let mut registered = Vec::new();
        for adapter in drivers::build_default_direct_drivers() {
            registered.push(adapter.provider_instance_id().to_string());
            self.register(adapter)?;
        }
        Ok(registered)
    }

    /// Removes an adapter, returning it when it was present.
    pub fn unregister(&self, provider_instance_id: &str) -> Option<Arc<dyn ProviderAdapter>> {
        self.adapters_write().remove(provider_instance_id)
    }

    /// Looks up one adapter by instance id.
    pub fn get(&self, provider_instance_id: &str) -> Option<Arc<dyn ProviderAdapter>> {
        self.adapters_read().get(provider_instance_id).cloned()
    }

    /// Every adapter, ordered by instance id.
    pub fn list(&self) -> Vec<Arc<dyn ProviderAdapter>> {
        self.adapters_read().values().map(Arc::clone).collect()
    }

    /// Every registered instance id, ordered.
    pub fn ids(&self) -> Vec<String> {
        self.adapters_read().keys().cloned().collect()
    }

    /// Driver kind of every registered adapter, ordered by instance id.
    pub fn kinds(&self) -> Vec<ProviderDriverKind> {
        self.adapters_read()
            .values()
            .map(|adapter| adapter.driver_kind())
            .collect()
    }

    /// Number of registered adapters.
    pub fn len(&self) -> usize {
        self.adapters_read().len()
    }

    /// True when no adapter is registered.
    pub fn is_empty(&self) -> bool {
        self.adapters_read().is_empty()
    }

    /// Probes one registered adapter.
    pub async fn probe(&self, provider_instance_id: &str) -> ProviderResult<ProviderDescriptor> {
        let adapter = self
            .get(provider_instance_id)
            .ok_or_else(|| ProviderError::NotFound(provider_instance_id.to_string()))?;
        adapter.probe().await
    }

    /// Probes every adapter concurrently, ordered by instance id.
    ///
    /// A failed probe still yields a descriptor with `available: false` and the
    /// failure reason in `constraints`, so the UI can list every provider.
    pub async fn probe_all(&self) -> Vec<ProviderDescriptor> {
        let probes = self.list().into_iter().map(|adapter| async move {
            let provider_instance_id = adapter.provider_instance_id().to_string();
            let driver_kind = adapter.driver_kind();
            (provider_instance_id, driver_kind, adapter.probe().await)
        });
        let mut descriptors: Vec<ProviderDescriptor> = Vec::new();
        for (provider_instance_id, driver_kind, outcome) in join_all(probes).await {
            match outcome {
                Ok(descriptor) => descriptors.push(descriptor),
                Err(error) => {
                    tracing::warn!(
                        target: "rom_providers::registry",
                        "provider {provider_instance_id} probe failed: {error}"
                    );
                    descriptors.push(ProviderDescriptor {
                        display_name: provider_instance_id.clone(),
                        provider_instance_id,
                        driver_kind,
                        available: false,
                        executable_path: None,
                        version: None,
                        capabilities: ProviderCapabilities::default(),
                        runtime_modes: Vec::new(),
                        models: self.manifest_models_for(driver_kind),
                        constraints: vec![error.to_string()],
                    });
                }
            }
        }
        descriptors
            .sort_by(|left, right| left.provider_instance_id.cmp(&right.provider_instance_id));
        descriptors
    }

    /// Probes every adapter, hydrating manifest models where a driver reports none.
    pub async fn probe_all_with_models(&self) -> Vec<ProviderDescriptor> {
        let mut descriptors = self.probe_all().await;
        for descriptor in &mut descriptors {
            if descriptor.models.is_empty() {
                descriptor.models = self.manifest_models_for(descriptor.driver_kind);
            }
        }
        descriptors
    }

    /// Manifest model metadata for one driver kind.
    pub fn manifest_models_for(&self, kind: ProviderDriverKind) -> Vec<ProviderModelInfo> {
        let Some(manifest) = self.manifest.as_ref() else {
            return Vec::new();
        };
        manifest.provider_models(manifest_key_for_kind(kind))
    }
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ProviderRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderRegistry")
            .field("providers", &self.ids())
            .field(
                "manifest_version",
                &self.manifest.as_ref().map(|m| m.version),
            )
            .finish()
    }
}
