# Romulus — Milestone 1 Design Specification

- **Date:** 2026-12-04
- **Project:** Romulus (`https://github.com/lucasram20/Romulus.git`)
- **Upstream Base:** `https://github.com/pingdotgg/t3code.git` (`main`, MIT License)
- **Status:** Ready for Review

---

## 1. Purpose & Roadmap Context

**Romulus** is an unofficial, privacy-first fork of `pingdotgg/t3code` for personal and open-source use hosted at `https://github.com/lucasram20/Romulus.git` (public initially to use free GitHub-hosted Actions runners, with the option to switch to private later).

Because the project combines two large, independent goals, delivery is decomposed into two sequential milestones:

1. **Milestone 1 (This Spec):** Clone `pingdotgg/t3code` into `code-bench`, eliminate all controversial and outbound T3/Ping telemetry channels under a strict privacy posture, rebrand all user-facing identity and assets to **Romulus** (satisfying `TRADEMARK.md` while preserving MIT `LICENSE` attribution), prune Ping-only marketing/docs/infra apps, and establish free GitHub-hosted CI/CD workflows targeting `lucasram20/Romulus`.
2. **Milestone 2 (Separate Follow-Up Spec):** Replace the Electron desktop shell (`apps/desktop`) with a **Tauri v2 (Rust)** desktop shell while keeping `apps/web` (React/Vite), `apps/server` (Node/Effect sidecar preserving all 11+ agent provider SDKs), `apps/mobile` (React Native / Kotlin), and `native/` (Rust/C/Swift) intact.

All product features (multi-agent coding control plane across Claude Code, Codex, Cursor, OpenCode, Grok Build, Antigravity, Kiro, Pi, Muse Code, fx, ACP agents; local Diagnostics view; local traces; mobile/web/desktop workflows) remain intact in Milestone 1.

---

## 2. Repository Setup & Git Remotes

1. Preserve pre-existing local Romulus files (`assets/logos/romulus-logo.png`, `docs/specs/`, `docs/changelogs/changelogs.md`) before initializing git history in `c:\Users\manue\Desktop\Projects\code-bench`.
2. Fetch the full `main` history of `https://github.com/pingdotgg/t3code.git` into `code-bench` (preserving MIT attribution and enabling clean upstream cherry-picks later) without overwriting `assets/logos/romulus-logo.png`, `docs/specs/`, or `docs/changelogs/changelogs.md`.
3. Configure git remotes:
   - `origin` → `https://github.com/lucasram20/Romulus.git`
   - `upstream` → `https://github.com/pingdotgg/t3code.git` (with `remote.upstream.pushurl = no_push` so accidental pushes to upstream are impossible)

---

## 3. Privacy & Telemetry Architecture (Approach A: Hard-Cut Transport Removal)

All outbound T3/Ping tracking and reporting is stripped at the transport layer so **no ingest URLs, API keys, identity-file generators, or telemetry HTTP senders exist in source or compiled artifacts**, while preserving typed Effect/TypeScript service interfaces so 100+ callers stay intact without unnecessary churn.

### 3.1 Product Usage Analytics (`apps/server/src/telemetry/`)
- **Target:** `AnalyticsService.ts`, `Identify.ts`, and companion tests.
- **Change:**
  - Replace `AnalyticsService` implementation with a pure typed no-op service: `record`, `flush`, and `recordOwners` return `Effect.void` immediately.
  - Delete all HTTP transport code, batching/retry loops, `https://ingest.t3.codes`, hardcoded PostHog key (`phc_XOWci4oZP4VvLiEyrFqkFjP4CZn55mjYYBMREK5Wd6m`), and telemetry env config (`T3CODE_TELEMETRY_KEY`, `T3CODE_TELEMETRY_HOST`, `T3CODE_TELEMETRY_ENABLED` enablement).
  - Replace `Identify.ts` with a no-op stub that never creates, reads, or hashes any install/device/owner identity files on disk.
  - Audit the entire repository to verify **zero** reads of external provider auth files (`~/.claude.json`, `~/.codex/auth.json`, or any other provider credentials) for telemetry or user correlation.

### 3.2 Relay Connection Tracing (`packages/shared/src/relayTracing.ts`, `apps/server/src/cloud/`, `apps/mobile/src/features/observability/`)
- **Target:** `packages/shared/src/relayTracing.ts`, server relay tracing wiring, `apps/mobile/src/features/observability/tracing.ts`, `diagnosticsSetting.ts`, `ConnectionTracesSwitch.tsx`.
- **Change:**
  - Strip Axiom OTLP HTTP exporter, dataset/token config, and outbound span dispatch from `packages/shared/src/relayTracing.ts`. `RelayTracing.layer` returns `Layer.empty`; `RelayClientTracer` stays permanently `Option.none()`.
  - Lock mobile `connectionTracesEnabled()` to `false` and remove/hide the Axiom trace dispatch toggle.

### 3.3 Mobile Crash Reporting (`apps/mobile/src/features/observability/observe.ts`)
- **Target:** `apps/mobile/src/features/observability/observe.ts`, mobile diagnostics UI, and `expo-observe` initialization.
- **Change:**
  - Remove `expo-observe` global JS error / Hermes unhandled-rejection reporting and relay dispatch.
  - Set `crashReportingAvailable = false` and make `setCrashReportsEnabled` a no-op.
  - Keep local on-device crash logs (`crash-log-model.ts`) strictly local if still used for local debugging, with zero remote upload.

### 3.4 Agent Feedback Phone-Home (`apps/server/src/feedback/`, `apps/web/`, `apps/server/src/mcp/toolkits/feedback/`)
- **Target:** `FeedbackService.ts`, Labs settings UI for Agent Feedback, and `t3 feedback` / `romulus feedback` outbound dispatch.
- **Change:**
  - Hard-disable remote dispatch of `agent.feedback` reports in `FeedbackService.ts` (never calls `AnalyticsService` or transmits data off-machine; returns explicit disabled error/message if invoked remotely).
  - Remove/hide the remote Agent Feedback mode controls from Settings → Labs so users are never misled into thinking remote reports are being sent.

### 3.5 Remote Model Manifest Fetch (`apps/server/src/provider/ModelManifest.ts`)
- **Target:** `apps/server/src/provider/ModelManifest.ts` and `ModelManifest.test.ts`.
- **Change:**
  - Retarget `MODEL_MANIFEST_URL` from `https://raw.githubusercontent.com/pingdotgg/t3code/main/...` to `https://raw.githubusercontent.com/lucasram20/Romulus/main/apps/server/src/provider/model-manifest.json`.
  - Make remote manifest fetching **disabled by default**: always serve the bundled `model-manifest.json` offline unless explicitly enabled via `ROMULUS_REMOTE_MODEL_MANIFEST=true`.

### 3.6 Local Resource Monitor CLI Argument Redaction (`native/resource-monitor/`, `apps/server/src/resourceTelemetry/`)
- **Target:** `native/resource-monitor/src/main.rs` (Rust) and `apps/server/src/resourceTelemetry/` (TypeScript defense-in-depth).
- **Change:**
  - Keep local CPU/RAM/process Diagnostics fully working.
  - Add a deterministic command-line redactor before retaining or returning process command lines: redact values for sensitive flags (`--token`, `--api-key`, `--apikey`, `--password`, `--passwd`, `--secret`, `--auth`, `--bearer`, `--key`, `-p` when paired with auth contexts), `KEY=VALUE` env assignments matching `TOKEN|SECRET|PASSWORD|PASSWD|API_KEY|AUTH|COOKIE|PRIVATE_KEY`, `Authorization:` / `Bearer ...` headers, URL credentials (`https://user:pass@host`), and common secret token prefixes (`sk-`, `ghp_`, `gho_`, `github_pat_`, `xoxb-`, `xoxp-`, `AIza`, `AKIA`, `phc_`).
  - Redacted values are replaced with `[REDACTED]`.

### 3.7 Preserved Local-Only Observability & User-Controlled Features
The following stay **100% functional** because they remain strictly local unless the user explicitly points them at their own self-hosted infrastructure:
- Local NDJSON server traces (`server.trace.ndjson`) and `romulus trace` CLI inspection.
- Local Diagnostics UI (live server logs, local trace spans, local CPU/memory/power resource telemetry between desktop and server).
- Optional user-configured OpenTelemetry OTLP export (off unless the user manually enters their own OTLP collector URL).

---

## 4. Romulus Rebranding & `TRADEMARK.md` Compliance

Because `lucasram20/Romulus` will be public initially, Milestone 1 strictly complies with upstream `TRADEMARK.md` while retaining the upstream MIT `LICENSE`.

### 4.1 User-Facing Names, IDs & CLI
- **Display / Product Name:** `Romulus` (replaces `T3 Code` across web `apps/web/src/branding.ts`, desktop `apps/desktop/package.json` `productName`, Electron window titles/menus, mobile `app.config` / display name, and web `<title>` / `manifest.webmanifest`).
- **Application / Bundle IDs:** `com.lucasram20.romulus` (desktop `electron-builder` `appId`, Linux desktop entry / icons, macOS/Windows installer metadata, mobile iOS bundle ID & Android application ID).
- **CLI Binary & Server Package:** `romulus` bin entry in `apps/server/package.json` (can keep `romulus` as primary binary; user-facing help text & banners reference `romulus` / `Romulus`).
- **Internal Workspace Scopes:** Keep `@t3tools/*` internal pnpm workspace package names untouched (per Approach A) to avoid ~5,000+ file import churn and simplify future upstream merges.

### 4.2 Official Romulus Logo & Derived Icon Assets
- **Master Asset:** [assets/logos/romulus-logo.png](file:///C:/Users/manue/Desktop/Projects/code-bench/assets/logos/romulus-logo.png) (`1024 × 1024` RGBA transparent PNG — dark warm espresso-charcoal body, bright white twin-scroll head, pure white eyes).
- **Asset Generation Pipeline:** Write a deterministic script (`scripts/generate-romulus-icons.py`) that removes all upstream T3 logo/icon files (`assets/prod/t3-*`, `assets/dev/t3-*`, `T3Wordmark` SVG usages) and regenerates every required platform icon directly from `assets/logos/romulus-logo.png`, committing the generated icons to the repository:
  - Desktop icons: `.ico` (multi-size Windows), `.icns` / PNG set (macOS/Linux), tray/dev/prod icons in `assets/`.
  - Web icons: `apps/web/public/` favicons (`favicon.ico`, `16x16`, `32x32`, `192x192`, `512x512`, `apple-touch-icon.png`) and web wordmark/brand component (`RomulusWordmark` / `<img>` mark).
  - Mobile icons: `apps/mobile/assets/` adaptive Android foreground/splash/notification icons and iOS app icons.

### 4.3 Links, Auto-Updater & License Attribution
- Retarget desktop `electron-updater` GitHub release provider (`owner: "lucasram20"`, `repo: "Romulus"`), CLI self-update repository URLs, and in-app download/issue/docs links from `pingdotgg/t3code` / `t3.codes` to `https://github.com/lucasram20/Romulus`.
- Preserve `LICENSE` verbatim (`MIT License — Copyright (c) 2026 T3 Tools Inc.`) with an additional line `Copyright (c) 2026 Romulus Contributors` for fork modifications.
- Replace `README.md` with a clear Romulus README featuring [assets/logos/romulus-logo.png](file:///C:/Users/manue/Desktop/Projects/code-bench/assets/logos/romulus-logo.png), a prominent disclaimer that Romulus is an unofficial, independent, privacy-first fork not affiliated with or endorsed by T3 Tools, Inc., and clear build/dev/privacy documentation.
- Remove upstream `TRADEMARK.md` (which governs T3 Tools' marks) once all T3 trademarks/logos are removed, and state zero-T3-brand-asset compliance in `README.md`.

---

## 5. Repo Pruning & GitHub-Hosted CI/CD

### 5.1 Pruned Ping-Only Directories
Remove Ping-specific websites/infrastructure and update `pnpm-workspace.yaml` and root scripts/configs accordingly:
- `apps/marketing/` (`t3.codes` Astro site)
- `apps/docs/` (hosted docs site; keep local `docs/` markdown updated for Romulus)
- `infra/` (Cloudflare relay & Ping remote task cache)
- `.repos/` (vendored reference repos — verify zero build/test/tsconfig/script references before removal)

Retained core stack: `apps/desktop`, `apps/web`, `apps/server`, `apps/mobile` (including Kotlin/C/Swift), `packages/*`, `native/` (Rust/C/Swift), `scripts/`, `oxlint-plugin-t3code/`, `evals/`.

### 5.2 GitHub Actions Workflows (Free GitHub-Hosted Runners)
- Remove all Ping-internal and Blacksmith-runner workflows (`deploy-relay.yml`, `relay-preview*.yml`, `web-preview.yml`, `publish-aur.yml`, `desktop-macos-preview*.yml`, `mobile-eas-*.yml`, `mobile-fingerprint-*.yml`, `mobile-showcase-screenshots.yml`, `issue-labels.yml`, `issue-vouch.yml`, `pr-vouch.yml`, `pr-limits.yml`, `pr-size.yml`, `stale-needs-more-info.yml`, `agent-context-budget.yml`, `thread-transfer-report.yml`).
- Replace with clean workflows using **GitHub-hosted runners only** (`ubuntu-latest`, `windows-latest`, `macos-latest`) and zero Blacksmith or Ping remote-cache dependencies:
  1. `.github/workflows/ci.yml` (on `push` to `main` and `pull_request`):
     - `privacy-audit`: runs `scripts/audit-privacy.ts` to guarantee zero banned telemetry endpoints/keys/senders.
     - `typecheck-and-lint`: installs workspace dependencies with pnpm cache and runs typecheck + lint.
     - `test-packages`, `test-server`, `test-web`: runs Vitest suites on `ubuntu-latest`.
     - `test-rust`: runs `cargo test` for `native/resource-monitor` on `ubuntu-latest` (and `windows-latest` / `macos-latest` on release or push to `main`).
  2. `.github/workflows/release.yml` + `.github/workflows/release-desktop.yml` (on `v*` tag push or `workflow_dispatch`):
     - Builds shared JS bundle (`apps/server`, `apps/web`, `apps/desktop` main) once on `ubuntu-latest`.
     - Packages Desktop installers & standalone `romulus` CLI archives across `windows-latest` (x64), `macos-latest` (arm64), and `ubuntu-latest` (x64).
     - Gracefully builds unsigned artifacts when Apple/Windows signing secrets are unset so personal releases work out of the box without paid signing certificates.
     - Publishes artifacts to GitHub Releases on `lucasram20/Romulus`.
  3. `.github/workflows/mobile-android-apk.yml` (`workflow_dispatch`):
     - Builds Android APK on `ubuntu-latest` using Java/Android SDK and uploads as workflow artifact / release asset.

---

## 6. Automated Privacy Guardrails & Verification Plan

### 6.1 Automated Privacy Audit (`scripts/audit-privacy.ts`)
A dedicated TypeScript check wired into `package.json` (`pnpm run audit:privacy`) and `.github/workflows/ci.yml` that scans `apps/`, `packages/`, and `native/` (excluding `audit-privacy.ts` itself and changelog/spec docs) and fails if any of the following reappear:
- `ingest.t3.codes`
- `phc_` (PostHog ingest keys)
- Hardcoded Axiom ingest tokens or `api.axiom.co` endpoints
- `expo-observe` active error-dispatch calls (`Observe.reportError`, `Observe.dispatchEvents`, `dispatchingEnabled: true`)
- Reads of `.claude.json` or `.codex/auth.json` inside `telemetry/` or `observability/`
- `raw.githubusercontent.com/pingdotgg/t3code`

### 6.2 Unit & Integration Verification
- **Analytics & Identity tests (`apps/server/src/telemetry/*.test.ts`)**: assert `AnalyticsService.record`, `flush`, and `recordOwners` perform zero HTTP calls and create zero files on disk.
- **Relay Tracing tests (`packages/shared/src/relayTracing*.test.ts`, `apps/mobile/src/features/observability/tracing.test.ts`)**: assert zero outbound spans/HTTP requests.
- **Feedback tests (`apps/server/src/feedback/FeedbackService.test.ts`)**: assert remote submission is permanently disabled.
- **Model Manifest tests (`apps/server/src/provider/ModelManifest.test.ts`)**: assert default startup makes zero HTTP calls and serves bundled manifest; opt-in env var targets `lucasram20/Romulus`.
- **Resource Monitor redaction tests (Rust `cargo test` + TS `resourceTelemetry` tests)**: assert sensitive CLI flags, `KEY=VALUE` env pairs, bearer tokens, and URL credentials are replaced with `[REDACTED]` while preserving process name and non-secret args.
- **End-to-end Milestone 1 verification before completion:**
  - `pnpm run audit:privacy` passes with exit code 0.
  - Typecheck passes across retained workspace packages.
  - Affected unit test suites (server telemetry/feedback/manifest/resourceTelemetry, shared observability/relayTracing, web branding, desktop branding/updates, mobile observability) pass.
  - `cargo test` passes for `native/resource-monitor` (if Rust toolchain is installed locally; verified in CI regardless).
  - `docs/changelogs/changelogs.md` updated with all Milestone 1 changes.

---

## 7. Explicit Non-Goals for Milestone 1 (Deferred to Milestone 2)
- Replacing Electron (`apps/desktop`) with Tauri v2 (Rust) — tracked as **Milestone 2** with its own spec and implementation plan once Milestone 1 is verified and pushed to `lucasram20/Romulus`.
- Rewriting `apps/server` into Rust or `apps/web` into Astro.
- Renaming internal `@t3tools/*` workspace package scopes.
