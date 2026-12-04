# Privacy, Telemetry, and Local Diagnostics

**Romulus sends zero product usage analytics, zero Axiom relay traces, zero mobile crash reports, and zero remote agent feedback.**

All upstream T3/Ping telemetry transports, hardcoded ingest keys, install/owner ID generators, and `expo-observe` dispatchers have been removed from the codebase and are guarded by an automated CI check (`pnpm run audit:privacy`).

## What is removed / disabled permanently

- **Product usage analytics (`apps/server/src/telemetry/`):** Transport, batching, `ingest.t3.codes`, PostHog keys, and install/owner identity persistence are removed. Setting `T3CODE_TELEMETRY_ENABLED=true` has no effect.
- **Relay connection tracing (`packages/shared/src/relayTracing.ts`, server, web, mobile):** Axiom OTLP export is removed.
- **Mobile crash reporting (`apps/mobile/`):** `expo-observe` has been removed. Local on-device startup crash viewing remains strictly local.
- **Remote agent feedback (`apps/server/src/feedback/`):** Permanently disabled (`agentFeedback: false` capability; `FeedbackService.submit` always returns `FeedbackOffError`).
- **Startup remote model manifest fetch (`apps/server/src/provider/ModelManifest.ts`):** Disabled by default; Romulus serves its bundled `model-manifest.json` offline. To opt in to fetching updates from `lucasram20/Romulus`, set `ROMULUS_REMOTE_MODEL_MANIFEST=true`.

## Local-only diagnostics (never leave your machine)

- **Local trace files (`server.trace.ndjson`):** Rotated local NDJSON spans inspectable offline via `romulus trace summary`.
- **Local process & resource monitor (`native/resource-monitor`):** Stays local to your Diagnostics view and automatically redacts sensitive CLI flags, `KEY=VALUE` secrets, `Authorization: Bearer` tokens, URL credentials, and API keys to `[REDACTED]`.
- **Self-hosted OpenTelemetry export (opt-in):** Off unless you explicitly configure your own OTLP collector URL in Settings → Maintenance → Diagnostics or via `T3CODE_OTLP_*_URL` / `OTEL_EXPORTER_OTLP_*` environment variables.
