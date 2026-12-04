# Romulus Changelog

All notable changes to **Romulus** (unofficial privacy-first fork of `pingdotgg/t3code`) are documented in this file.

## Romulus Release Builds - (04/12/26)

### Cross-Platform Release Pipelines & Artifacts

- **Windows (`Setup.exe`)**: Configured `scripts/build-desktop-artifact.ts` NSIS packaging and `.github/workflows/release-desktop.yml` on `windows-latest` to produce `Romulus-Setup-<version>-x64.exe` (plus `latest.yml` and `.blockmap`).
- **macOS (`.dmg` & `.zip`)**: Configured `macos-latest` builds producing `Romulus-<version>-arm64.dmg` and `.zip`, with updated Romulus twin-scroll silhouette DMG installer backgrounds (`apps/desktop/resources/dmg/dmg-background-{latest,nightly}.svg`) and rebranded macOS usage descriptions.
- **Linux (`.AppImage` & `.deb`)**: Configured `ubuntu-latest` builds with required packaging dependencies (`libsecret-1-dev`, `pkg-config`, `imagemagick`, `rpm`) producing `Romulus-x64.AppImage` and `.deb` with `/usr/share/doc/romulus/copyright` and `com.lucasram20.romulus.metainfo.xml`.
- **Mobile — Android (`.apk`) & iOS (`.ipa`)**: Added `build-mobile-android` (`ubuntu-latest`, Gradle release APK signed for direct installation as `Romulus-<version>-android-arm64.apk`) and `build-mobile-ios` (`macos-latest`, Xcode unsigned device build packaged as `Romulus-<version>-ios-unsigned.ipa`) to `.github/workflows/release.yml`, replaced leftover T3 widget/status-bar vector marks, disabled upstream Expo OTA update checks (`u.expo.dev`), and added an automated `no-upstream-expo-ota` rule to `scripts/audit-privacy.ts`.
- **Release Publishing & Verification**: Wired `publish` job in `.github/workflows/release.yml` to verify `audit:privacy`, generate `SHA256SUMS`, and publish desktop + mobile artifacts to `https://github.com/lucasram20/Romulus/releases`.

### Documentation & Legal Attribution

- **Updated `README.md`**: Added centered Romulus logo (`assets/logos/romulus-logo.png`), detailed rationale explaining why T3 Code's telemetry was stripped for privacy, full desktop/mobile release artifact table, and explicit **Open-Source License & Legal Compliance** section explaining our adherence to T3 Code's MIT License (`LICENSE`) while removing T3 Tools trademarks.

## [Unreleased] — Milestone 1: Zero Telemetry, Romulus Rebrand & GitHub-Hosted CI/CD

### Privacy & Telemetry Removal

- **Removed server product analytics transport & identity persistence** (`apps/server/src/telemetry/AnalyticsService.ts`, `Identify.ts`): stripped all HTTP batch delivery, retries, `https://ingest.t3.codes`, hardcoded PostHog key (`phc_...`), and on-disk install/owner ID generation while preserving typed no-op service contracts.
- **Removed Axiom relay connection tracing** (`packages/shared/src/relayTracing.ts`, `packages/shared/src/otelEnvironment.ts`, `apps/server/src/cloud/publicConfig.ts`, `apps/web/src/cloud/publicConfig.ts`, `apps/mobile/src/features/observability/`): stripped all Axiom OTLP export endpoints, headers, and mobile connection trace switches.
- **Removed mobile `expo-observe` crash reporting** (`apps/mobile/src/features/observability/observe.ts`, `apps/mobile/src/components/RenderErrorBoundary.tsx`, `apps/mobile/app.config.ts`, `apps/mobile/package.json`, `packages/contracts/src/relay.ts`): deleted `expo-observe` dependency and error dispatchers while keeping local on-device startup crash viewing intact.
- **Permanently disabled remote agent feedback phone-home** (`apps/server/src/environment/ServerEnvironment.ts`, `apps/server/src/feedback/FeedbackService.ts`, `FeedbackStore.ts`): set `capabilities.agentFeedback = false` and made remote submission deterministically fail with `FeedbackOffError`.
- **Made model manifest offline-first** (`apps/server/src/provider/ModelManifest.ts`): serves bundled `model-manifest.json` offline by default with zero startup fetches; opt-in via `ROMULUS_REMOTE_MODEL_MANIFEST=true` targets `lucasram20/Romulus`.
- **Added CLI argument secret redaction** (`native/resource-monitor/src/main.rs` in Rust + `apps/server/src/resourceTelemetry/CommandRedaction.ts` & `Model.ts` in TypeScript): redacts sensitive flags, `KEY=VALUE` env secrets, `Authorization: Bearer` headers, URL credentials, and API token prefixes to `[REDACTED]` while preserving local Diagnostics.
- **Added automated privacy guardrail script** (`scripts/audit-privacy.ts`, `pnpm run audit:privacy`): scans `apps/`, `packages/`, and `native/` in CI and fails if banned telemetry hosts, keys, exporters, or auth-file telemetry reads reappear.

### Branding, Icons & Attribution

- **Finalized Romulus transparent brand logo** (`assets/logos/romulus-logo.png`, `1024 × 1024` RGBA PNG — dark warm espresso-charcoal Roman column spirit with bright white twin-scroll head and pure white eyes).
- **Added deterministic icon pipeline** (`scripts/generate-romulus-icons.py`): removed all upstream T3 brand icons and regenerated all desktop, web (`apps/web/public/`), and mobile (`apps/mobile/assets/`) icon assets directly from `assets/logos/romulus-logo.png`.
- **Replaced T3 wordmarks** (`apps/web/src/components/T3Wordmark.tsx`, `apps/mobile/src/components/T3Wordmark.tsx`) with a minimalist geometric Romulus twin-scroll silhouette.
- **Rebranded user-facing surfaces & release targets to Romulus**: updated display names (`Romulus`), app/bundle IDs (`com.lucasram20.romulus`), CLI binary (`romulus`), desktop installer artifacts (`Romulus-${version}-${arch}.${ext}`), Linux metainfo (`com.lucasram20.romulus.metainfo.xml`), update/release URLs (`https://github.com/lucasram20/Romulus`), `README.md` (with clear unofficial MIT fork notice), `docs/user/telemetry.md`, `docs/internals/08_product-analytics.md`, preserved upstream MIT `LICENSE`, and removed `TRADEMARK.md`.

### Repository Pruning & GitHub-Hosted CI/CD

- **Pruned Ping-only surface area**: removed `apps/marketing/`, `apps/docs/`, `infra/`, `.repos/`, `.task-cache.json`, and unused `alchemy` patches (`pnpm-workspace.yaml`, `vite.config.ts`, `knip.jsonc`, `package.json`, `scripts/release-smoke.ts`).
- **Configured free GitHub-hosted Actions workflows** (`.github/workflows/ci.yml`, `release.yml`, `release-desktop.yml`, `mobile-android-apk.yml`, `.github/actions/setup-ci-deps/action.yml`): replaced 29 Blacksmith/Ping-internal workflows with clean `ubuntu-latest`, `windows-latest`, and `macos-latest` CI, privacy audit gate, cross-platform Desktop/CLI releases, and manual Android APK builds targeting `lucasram20/Romulus`.

### Planning & Specifications

- Milestone 1 design specification: [docs/specs/2026-12-04-romulus-milestone1-design.md](../specs/2026-12-04-romulus-milestone1-design.md)
- Milestone 1 implementation plan: [docs/specs/2026-12-04-romulus-milestone1-plan.md](../specs/2026-12-04-romulus-milestone1-plan.md)
