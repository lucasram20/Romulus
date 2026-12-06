//! Thread-safe provider registry routing instance ids to adapters.
//!
//! The registry is the single lookup table the orchestrator and server layers
//! use: ACP adapters, Replay, and every direct driver are registered by
//! `provider_instance_id`, probed concurrently, and hydrated with offline
//! manifest model metadata.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use futures_util::future::join_all;

use crate::adapter::{
    ProviderAdapter, ProviderCapabilities, ProviderDescriptor, ProviderDriverKind,
    ProviderModelInfo,
};
use crate::drivers;
use crate::error::{ProviderError, ProviderResult};
use crate::manifest::{ModelContextLimits, ModelManifest};
use crate::replay::{ReplayProviderAdapter, ReplayScenario};

/// Idle TTL for provider sessions that can resume natively after release (2 minutes).
pub const DEFAULT_RESUMABLE_IDLE_TTL: Duration = Duration::from_secs(120);

/// Idle TTL for provider sessions that cannot resume natively after release (30 minutes).
pub const DEFAULT_NON_RESUMABLE_IDLE_TTL: Duration = Duration::from_secs(30 * 60);

/// Bookkeeping record for one live provider session managed by the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedProviderSession {
    pub session_id: String,
    pub provider_instance_id: String,
    pub resumable: bool,
    pub active_turn_id: Option<String>,
    pub background_work_active: bool,
    pub last_activity: Instant,
}

/// Computes the idle eviction TTL for one session.
pub fn session_idle_ttl(resumable: bool, override_ttl: Option<Duration>) -> Duration {
    override_ttl
        .unwrap_or(if resumable {
            DEFAULT_RESUMABLE_IDLE_TTL
        } else {
            DEFAULT_NON_RESUMABLE_IDLE_TTL
        })
        .max(Duration::from_millis(1))
}

/// Instance id to adapter map stored inside the registry lock.
type AdapterMap = BTreeMap<String, Arc<dyn ProviderAdapter>>;

/// Session id to tracked lease map stored inside the registry lock.
type SessionMap = BTreeMap<String, TrackedProviderSession>;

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

/// Fills catalog token limits into the model rows a driver reported, matching by slug.
///
/// Live values always win: the catalog only fills fields the driver left empty, so a provider
/// that reports its own window is never overridden by a hardcoded number.
pub fn hydrate_model_limits(
    manifest: &ModelManifest,
    kind: ProviderDriverKind,
    models: &mut [ProviderModelInfo],
) {
    let key = manifest_key_for_kind(kind);
    for model in models.iter_mut() {
        if let Some(limits) = manifest.resolve_limits(key, &model.id, None) {
            limits.fill_missing(model);
        }
    }
}

/// Thread-safe registry of live provider adapters plus the offline manifest.
pub struct ProviderRegistry {
    adapters: RwLock<AdapterMap>,
    sessions: RwLock<SessionMap>,
    manifest: Option<ModelManifest>,
}

impl ProviderRegistry {
    /// Creates an empty registry without a manifest.
    pub fn new() -> Self {
        Self {
            adapters: RwLock::new(BTreeMap::new()),
            sessions: RwLock::new(BTreeMap::new()),
            manifest: None,
        }
    }

    /// Creates an empty registry hydrated from an offline model manifest.
    pub fn with_manifest(manifest: ModelManifest) -> Self {
        Self {
            adapters: RwLock::new(BTreeMap::new()),
            sessions: RwLock::new(BTreeMap::new()),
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

    fn sessions_read(&self) -> RwLockReadGuard<'_, SessionMap> {
        match self.sessions.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn sessions_write(&self) -> RwLockWriteGuard<'_, SessionMap> {
        match self.sessions.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Registers a live provider session for idle TTL tracking.
    pub fn track_session(
        &self,
        session_id: impl Into<String>,
        provider_instance_id: impl Into<String>,
        resumable: bool,
    ) {
        self.track_session_at(session_id, provider_instance_id, resumable, Instant::now());
    }

    /// Registers a live provider session at an explicit timestamp (useful for deterministic tests).
    pub fn track_session_at(
        &self,
        session_id: impl Into<String>,
        provider_instance_id: impl Into<String>,
        resumable: bool,
        now: Instant,
    ) {
        let session_id = session_id.into();
        self.sessions_write().insert(
            session_id.clone(),
            TrackedProviderSession {
                session_id,
                provider_instance_id: provider_instance_id.into(),
                resumable,
                active_turn_id: None,
                background_work_active: false,
                last_activity: now,
            },
        );
    }

    /// Marks a turn active on a tracked session so idle eviction will not release it.
    pub fn mark_session_turn_started(
        &self,
        session_id: &str,
        turn_id: impl Into<String>,
        now: Instant,
    ) {
        if let Some(entry) = self.sessions_write().get_mut(session_id) {
            entry.active_turn_id = Some(turn_id.into());
            entry.last_activity = now;
        }
    }

    /// Marks the active turn finished and refreshes the idle countdown.
    pub fn mark_session_turn_finished(&self, session_id: &str, now: Instant) {
        if let Some(entry) = self.sessions_write().get_mut(session_id) {
            entry.active_turn_id = None;
            entry.last_activity = now;
        }
    }

    /// Updates whether background work pins a tracked session against idle release.
    pub fn set_session_background_work(&self, session_id: &str, active: bool, now: Instant) {
        if let Some(entry) = self.sessions_write().get_mut(session_id) {
            entry.background_work_active = active;
            entry.last_activity = now;
        }
    }

    /// Removes a session from idle tracking.
    pub fn untrack_session(&self, session_id: &str) -> Option<TrackedProviderSession> {
        self.sessions_write().remove(session_id)
    }

    /// Returns a snapshot of one tracked session, if present.
    pub fn tracked_session(&self, session_id: &str) -> Option<TrackedProviderSession> {
        self.sessions_read().get(session_id).cloned()
    }

    /// Lists `(session_id, provider_instance_id)` pairs eligible for idle eviction at `now`.
    pub fn expired_idle_sessions(
        &self,
        now: Instant,
        override_ttl: Option<Duration>,
    ) -> Vec<(String, String)> {
        self.sessions_read()
            .values()
            .filter(|entry| {
                entry.active_turn_id.is_none()
                    && !entry.background_work_active
                    && now.saturating_duration_since(entry.last_activity)
                        >= session_idle_ttl(entry.resumable, override_ttl)
            })
            .map(|entry| (entry.session_id.clone(), entry.provider_instance_id.clone()))
            .collect()
    }

    /// Releases every idle session past its TTL without disrupting active turns or background work.
    pub async fn evict_idle_sessions(
        &self,
        now: Instant,
        override_ttl: Option<Duration>,
    ) -> Vec<String> {
        let expired = self.expired_idle_sessions(now, override_ttl);
        let mut evicted = Vec::new();
        for (session_id, provider_instance_id) in expired {
            let still_idle = {
                let mut guard = self.sessions_write();
                match guard.get(&session_id) {
                    Some(entry)
                        if entry.active_turn_id.is_none()
                            && !entry.background_work_active
                            && now.saturating_duration_since(entry.last_activity)
                                >= session_idle_ttl(entry.resumable, override_ttl) =>
                    {
                        guard.remove(&session_id);
                        true
                    }
                    _ => false,
                }
            };
            if !still_idle {
                continue;
            }
            if let Some(adapter) = self.get(&provider_instance_id)
                && let Err(error) = adapter.close_session(&session_id).await
                && !matches!(error, ProviderError::SessionNotFound(_))
            {
                tracing::warn!(
                    target: "rom_providers::registry",
                    "failed to close idle session {session_id} on {provider_instance_id}: {error}"
                );
            }
            evicted.push(session_id);
        }
        evicted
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
        let mut descriptor = adapter.probe().await?;
        self.hydrate_descriptor(&mut descriptor);
        Ok(descriptor)
    }

    /// Catalog token limits for one model of one driver kind, when the manifest records any.
    pub fn model_limits_for(
        &self,
        kind: ProviderDriverKind,
        model: &str,
    ) -> Option<ModelContextLimits> {
        self.manifest
            .as_ref()?
            .resolve_limits(manifest_key_for_kind(kind), model, None)
    }

    fn hydrate_descriptor(&self, descriptor: &mut ProviderDescriptor) {
        if let Some(manifest) = self.manifest.as_ref() {
            hydrate_model_limits(manifest, descriptor.driver_kind, &mut descriptor.models);
        }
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
                Ok(mut descriptor) => {
                    self.hydrate_descriptor(&mut descriptor);
                    descriptors.push(descriptor);
                }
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

    /// Probes every adapter, hydrating full manifest models where a driver only reports a stub.
    pub async fn probe_all_with_models(&self) -> Vec<ProviderDescriptor> {
        let mut descriptors = self.probe_all().await;
        for descriptor in &mut descriptors {
            let manifest_models = self.manifest_models_for(descriptor.driver_kind);
            if manifest_models.is_empty() {
                continue;
            }
            if descriptor.models.is_empty() {
                descriptor.models = manifest_models;
            } else if descriptor.models.len() <= 1 {
                let mut merged = manifest_models;
                for live in descriptor.models.drain(..) {
                    if !merged.iter().any(|model| model.id == live.id) {
                        merged.push(live);
                    }
                }
                descriptor.models = merged;
            }
        }
        descriptors
    }

    /// Returns the loaded offline model manifest, if available.
    pub fn manifest(&self) -> Option<&ModelManifest> {
        self.manifest.as_ref()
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tokio::sync::mpsc;

    use super::*;
    use crate::adapter::{RuntimeMode, SessionStartRequest};

    #[tokio::test]
    async fn evicts_idle_resumable_sessions_after_two_minutes_without_dropping_active_turns() {
        let registry = ProviderRegistry::new();
        registry
            .register_replay("replay:idle-test")
            .expect("register replay");
        let adapter = registry.get("replay:idle-test").expect("adapter");
        let (tx, _rx) = mpsc::channel(16);
        for session_id in ["resumable-idle", "resumable-active", "non-resumable-idle"] {
            adapter
                .start_session(
                    SessionStartRequest {
                        session_id: session_id.to_string(),
                        thread_id: format!("thread-{session_id}"),
                        cwd: PathBuf::from("/workspace"),
                        model: None,
                        runtime_mode: RuntimeMode::AutoAcceptEdits,
                        options: BTreeMap::new(),
                        env: BTreeMap::new(),
                        mcp_servers: Vec::new(),
                        resume_provider_session_id: None,
                    },
                    tx.clone(),
                )
                .await
                .expect("start session");
        }

        let start = Instant::now();
        registry.track_session_at("resumable-idle", "replay:idle-test", true, start);
        registry.track_session_at("resumable-active", "replay:idle-test", true, start);
        registry.mark_session_turn_started("resumable-active", "turn-1", start);
        registry.track_session_at("non-resumable-idle", "replay:idle-test", false, start);

        // Before 120 seconds, nothing is evicted.
        assert!(
            registry
                .evict_idle_sessions(start + Duration::from_secs(119), None)
                .await
                .is_empty()
        );

        // At 120 seconds, only the idle resumable session is evicted.
        let evicted = registry
            .evict_idle_sessions(start + DEFAULT_RESUMABLE_IDLE_TTL, None)
            .await;
        assert_eq!(evicted, vec!["resumable-idle".to_string()]);
        assert!(registry.tracked_session("resumable-idle").is_none());
        assert!(registry.tracked_session("resumable-active").is_some());
        assert!(registry.tracked_session("non-resumable-idle").is_some());

        // Non-resumable sessions stay alive until the 30-minute TTL expires.
        let later = registry
            .evict_idle_sessions(start + DEFAULT_NON_RESUMABLE_IDLE_TTL, None)
            .await;
        assert_eq!(later, vec!["non-resumable-idle".to_string()]);
        assert!(registry.tracked_session("resumable-active").is_some());
    }

    #[test]
    fn hydrates_live_driver_models_with_catalog_limits_by_slug() {
        let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
        let mut models = vec![
            ProviderModelInfo {
                id: "claude-sonnet-4-6".to_string(),
                ..ProviderModelInfo::default()
            },
            ProviderModelInfo {
                id: "claude-opus-4-6[1m]".to_string(),
                ..ProviderModelInfo::default()
            },
            ProviderModelInfo {
                id: "claude-opus-5-5".to_string(),
                context_window: Some(555),
                ..ProviderModelInfo::default()
            },
            ProviderModelInfo {
                id: "not-in-the-catalog".to_string(),
                ..ProviderModelInfo::default()
            },
        ];
        hydrate_model_limits(&manifest, ProviderDriverKind::Claude, &mut models);
        assert_eq!(models[0].context_window, Some(200_000));
        assert_eq!(models[1].context_window, Some(1_000_000));
        assert_eq!(models[2].context_window, Some(555), "a live window wins");
        assert_eq!(models[2].max_output_tokens, Some(128_000));
        assert_eq!(models[3].context_window, None);
        assert_eq!(models[3].max_output_tokens, None);

        // Grok Build resolves the Grok models the Cursor catalog lists.
        let mut grok = vec![ProviderModelInfo {
            id: "grok-4.7".to_string(),
            ..ProviderModelInfo::default()
        }];
        hydrate_model_limits(&manifest, ProviderDriverKind::Grok, &mut grok);
        assert_eq!(grok[0].context_window, Some(256_000));

        let registry = ProviderRegistry::with_manifest(manifest);
        let limits = registry
            .model_limits_for(ProviderDriverKind::Antigravity, "gemini-4-neon")
            .expect("antigravity limits");
        assert_eq!(limits.context_window, Some(1_048_576));
        assert_eq!(limits.shared_output_budget, Some(true));
        assert!(
            ProviderRegistry::new()
                .model_limits_for(ProviderDriverKind::Claude, "claude-opus-5-5")
                .is_none()
        );
    }
}
