# Romulus — Milestone 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Transform the cloned `pingdotgg/t3code` repository in `c:\Users\manue\Desktop\Projects\code-bench` into **Romulus** (`https://github.com/lucasram20/Romulus.git`) with hard-cut zero telemetry, strict privacy hardening, full user-facing rebranding and derived icon assets from `assets/logos/romulus-logo.png`, pruned Ping-only directories, and free GitHub-hosted CI/CD workflows.

**Architecture:** Approach A (Hard-Cut Transport Removal + User-Facing Rebrand). Every outbound T3/Ping telemetry sender, hardcoded key, ingest host, Axiom exporter, `expo-observe` crash reporter, and remote feedback uploader is stripped at the transport layer while retaining typed no-op Effect service facades so 100+ internal callers remain untouched. Local-only observability (`server.trace.ndjson`, Diagnostics UI, local resource monitor with CLI secret redaction, optional user-configured OTLP export) remains fully functional. Internal `@t3tools/*` pnpm workspace package scopes stay intact for low-churn upstream compatibility while all user-facing names, bundle IDs, CLI binary (`romulus`), icons, update feeds, and README comply strictly with upstream `TRADEMARK.md` and MIT `LICENSE`.

**Tech Stack:** TypeScript (Effect v4, React 19, Vite+, Electron 44, Expo / React Native + Kotlin), Rust (`native/resource-monitor`), Python (`Pillow` for deterministic icon asset generation), GitHub Actions (GitHub-hosted `ubuntu-latest`, `windows-latest`, `macos-latest`).

**Spec:** [docs/specs/2026-12-04-romulus-milestone1-design.md](./2026-12-04-romulus-milestone1-design.md)

## Global Constraints

- Upstream base: `pingdotgg/t3code` `main` (`5a84b93f`).
- Git remotes: `origin` → `https://github.com/lucasram20/Romulus.git`, `upstream` → `https://github.com/pingdotgg/t3code.git` (`pushurl = no_push`).
- Zero banned telemetry indicators in `apps/`, `packages/`, or `native/`: `ingest.t3.codes`, `phc_`, `api.axiom.co`, `X-Axiom-Dataset`, active `expo-observe` error dispatch, `.claude.json`/`.codex/auth.json` identity reads inside telemetry/observability, `raw.githubusercontent.com/pingdotgg/t3code`.
- Master logo: `assets/logos/romulus-logo.png` (`1024 × 1024` transparent RGBA PNG).
- User-facing product name: `Romulus`; bundle/app ID: `com.lucasram20.romulus`; CLI bin: `romulus`.
- Preserve upstream MIT `LICENSE` (`Copyright (c) 2026 T3 Tools Inc.`) verbatim and add Romulus fork copyright line; state clearly in `README.md` that Romulus is an unofficial fork not affiliated with T3 Tools, Inc.
- Keep internal `@t3tools/*` workspace package names intact.
- Keep all GitHub Actions workflows strictly on free GitHub-hosted runners (`ubuntu-latest`, `windows-latest`, `macos-latest`) with graceful unsigned personal release builds.

---

### Task 1: Commit Initial Romulus Spec, Logo, and Changelog Baseline

**Files:**

- Track: `assets/logos/romulus-logo.png`
- Track: `docs/specs/2026-12-04-romulus-milestone1-design.md`
- Track: `docs/specs/2026-12-04-romulus-milestone1-plan.md`
- Track: `docs/changelogs/changelogs.md`

**Interfaces:**

- Consumes: Cloned `upstream/main` commit `5a84b93f`.
- Produces: Clean baseline commit on `main` preserving Romulus spec, plan, changelog, and master logo before code edits begin.

- [x] **Step 1: Verify git remotes and preserved Romulus files**

Run: `git remote -v; git status --short`
Expected: `origin` points to `lucasram20/Romulus.git`, `upstream` push is `no_push`, and only `assets/logos/romulus-logo.png`, `docs/specs/*`, `docs/changelogs/changelogs.md` are untracked.

- [x] **Step 2: Commit the Romulus baseline docs and master logo**

```powershell
git add assets/logos/romulus-logo.png docs/specs/2026-12-04-romulus-milestone1-design.md docs/specs/2026-12-04-romulus-milestone1-plan.md docs/changelogs/changelogs.md
git commit -m "docs: add Romulus Milestone 1 spec, implementation plan, changelog, and logo"
```

---

### Task 2: Prune Ping-Only Directories & Clean Workspace Configuration

**Files:**

- Delete: `apps/marketing/`, `apps/docs/`, `infra/`, `.repos/`, `.task-cache.json`
- Modify: `pnpm-workspace.yaml` (remove `- infra/*`)
- Modify: `vite.config.ts` (remove `./infra/task-cache/src/remoteCache.ts` import and marketing/infra ignore/task entries)
- Modify: `knip.jsonc` (remove `apps/docs`, `apps/marketing`, `infra/task-cache`, `infra/relay` blocks)
- Modify: `package.json` (remove `dev:marketing`, `start:marketing`, `build:marketing`, `sync:repos`; add `audit:privacy`)
- Modify: `scripts/release-smoke.ts` (remove `apps/docs`, `apps/marketing`, `infra/relay` manifest entries)

**Interfaces:**

- Consumes: Clean workspace on `main`.
- Produces: Lean monorepo with installed dependencies (`node_modules/` via pnpm) capable of running `vp test run` and `typecheck`.

- [x] **Step 1: Remove Ping-only directories (`apps/marketing`, `apps/docs`, `infra`, `.repos`, `.task-cache.json`)**

```powershell
Remove-Item -Recurse -Force apps/marketing, apps/docs, infra, .repos, .task-cache.json -ErrorAction SilentlyContinue
```

- [x] **Step 2: Clean workspace and build configuration references**

Update:

1. `pnpm-workspace.yaml`: remove `- infra/*`.
2. `vite.config.ts`: remove `import { remoteCacheUrl } from "./infra/task-cache/src/remoteCache.ts";`, set `const taskCacheConfig = { scripts: false };`, and remove any `infra/task-cache/**` or `apps/marketing/**` or `@t3tools/docs` / `@t3tools/marketing` entries.
3. `knip.jsonc`: remove `apps/docs`, `apps/marketing`, `infra/task-cache`, `infra/relay` workspace entries.
4. `package.json`: remove `dev:marketing`, `start:marketing`, `build:marketing`, `sync:repos`; add `"audit:privacy": "node scripts/audit-privacy.ts"`.
5. `scripts/release-smoke.ts`: remove `"apps/docs/package.json"`, `"apps/marketing/package.json"`, `"infra/relay/package.json"`.

- [x] **Step 3: Install workspace dependencies and verify Vite+/Vitest executes**

Run: `pnpm install --no-frozen-lockfile` (using `pnpm_config_manage_package_manager_versions=false` if local pnpm version differs from `packageManager`) and verify `pnpm exec vp --version`.
Expected: Exit code 0 and `vp` prints version cleanly.

- [x] **Step 4: Commit workspace pruning**

```powershell
git add -A
git commit -m "chore: prune Ping-only marketing, docs, infra, and reference repos"
```

---

### Task 3: Hard-Cut Server Product Analytics & Identity Persistence

**Files:**

- Modify: `apps/server/src/telemetry/AnalyticsService.ts`
- Modify: `apps/server/src/telemetry/Identify.ts`
- Test: `apps/server/src/telemetry/AnalyticsService.test.ts`
- Test: `apps/server/src/telemetry/Identify.test.ts`

**Interfaces:**

- Produces in `apps/server/src/telemetry/AnalyticsService.ts`:
  - `export const wslDistroFamily: (distroName: string) => string | undefined`
  - `export class AnalyticsService` with `{ record: (...) => Effect.Effect<boolean>; flush: Effect.Effect<void>; recordOwners: (...) => Effect.Effect<void> }`
  - `export const make: Effect.Effect<AnalyticsService["Service"]>` (no-op: `record` always returns `Effect.succeed(false)`, `flush` returns `Effect.void`, `recordOwners` returns `Effect.void`; zero HTTP/network/config/identity dependencies)
  - `export const layer: Layer.Layer<AnalyticsService>`
- Produces in `apps/server/src/telemetry/Identify.ts`:
  - `export const TelemetryOwnerSource`, `export type TelemetryOwnerSource`, `export interface TelemetryOwner`
  - `export class TelemetryAnonymousIdGenerationError`, `export class TelemetryAnonymousIdPersistenceError`
  - `export const getTelemetryIdentity: Effect.Effect<{ readonly distinctId: null; readonly installId: null }>`
  - `export const getServerOwners: Effect.Effect<ReadonlyArray<TelemetryOwner>>` (always `[]`, reads zero files or secrets)

- [x] **Step 1: Write failing privacy-guarantee tests in `AnalyticsService.test.ts` and `Identify.test.ts`**

Replace the old delivery/retry tests with strict zero-telemetry tests asserting:

1. `AnalyticsService.record(...)` always returns `false` even when `T3CODE_TELEMETRY_ENABLED=true`, `T3CODE_TELEMETRY_HOST`, and `T3CODE_TELEMETRY_KEY` are set, and `HttpClient` receives **0 requests** across `record`, `recordOwners`, and `flush`.
2. `getTelemetryIdentity` returns `{ distinctId: null, installId: null }` without creating or reading `anonymousIdPath`, `.claude.json`, or `.codex/auth.json`.
3. `getServerOwners` always returns `[]` without reading secret store or auth files.
4. `wslDistroFamily` continues to work for unit compatibility.

- [x] **Step 2: Run tests to verify they fail before implementation**

Run: `pnpm exec vp test run apps/server/src/telemetry/AnalyticsService.test.ts apps/server/src/telemetry/Identify.test.ts`
Expected: FAIL because current `AnalyticsService` queues/sends events and `Identify` creates an anonymous ID file.

- [x] **Step 3: Replace `AnalyticsService.ts` and `Identify.ts` with pure zero-network, zero-disk no-op implementations**

In `apps/server/src/telemetry/AnalyticsService.ts`:

- Delete `HttpClient`, `HttpClientRequest`, `HttpClientResponse`, `TelemetryEnvConfig`, `https://ingest.t3.codes`, hardcoded `phc_...` key, batch buffer, retry timers, and finalizer flush.
- Keep `wslDistroFamily`, `AnalyticsService` tag with exact method types, `make = Effect.succeed(AnalyticsService.of({ record: () => Effect.succeed(false), flush: Effect.void, recordOwners: () => Effect.void }))`, and `export const layer = Layer.effect(AnalyticsService, make)`.

In `apps/server/src/telemetry/Identify.ts`:

- Keep exported schema/interface/error classes for type compatibility.
- Make `getTelemetryIdentity = Effect.succeed({ distinctId: null as string | null, installId: null as string | null })` and `getServerOwners = Effect.succeed([] as ReadonlyArray<TelemetryOwner>)`.

- [x] **Step 4: Run tests to verify they pass**

Run: `pnpm exec vp test run apps/server/src/telemetry/AnalyticsService.test.ts apps/server/src/telemetry/Identify.test.ts apps/server/src/telemetry/FeatureUsage.test.ts apps/server/src/telemetry/ProviderUsageAnalytics.test.ts`
Expected: PASS (0 failures).

- [x] **Step 5: Commit**

```powershell
git add apps/server/src/telemetry/
git commit -m "feat(privacy): remove server product analytics transport and identity persistence"
```

---

### Task 4: Strip Axiom Relay Tracing & Mobile `expo-observe` Crash Reporting

**Files:**

- Modify: `packages/shared/src/relayTracing.ts`
- Modify: `packages/shared/src/otelEnvironment.ts` (`isRelayTracingEnabled` always returns `false`)
- Modify: `apps/server/src/cloud/publicConfig.ts` (`resolveRelayClientTracingConfig` always returns `null`)
- Modify: `apps/web/src/cloud/publicConfig.ts` (`relayTelemetryEnabled` returns `false`, `resolveRelayTracingConfig` returns `null`)
- Modify: `apps/mobile/src/features/observability/diagnosticsSetting.ts` (`connectionTracesEnabled` always `false`)
- Modify: `apps/mobile/src/features/observability/tracing.ts` (`resolveTracingConfig` returns `null`)
- Modify: `apps/mobile/src/features/observability/observe.ts` (remove `expo-observe`, `crashReportingAvailable = false`, `setCrashReportsEnabled` no-op)
- Modify: `apps/mobile/src/components/RenderErrorBoundary.tsx` (remove `expo-observe` import and `Observe.reportError(error)`)
- Modify: `apps/mobile/app.config.ts` (remove `api.axiom.co` fallback, `eas.projectId`, `eas.observe`, and `expo-observe` plugin if present)
- Modify: `apps/mobile/package.json` (remove `expo-observe` dependency if unused elsewhere)
- Test: `packages/shared/src/otelEnvironment.test.ts`, `apps/server/src/cloud/publicConfig.test.ts`, `apps/mobile/src/features/observability/tracing.test.ts`

**Interfaces:**

- Produces in `packages/shared/src/relayTracing.ts`:
  - `RelayClientTracingConfig`, `RelayClientTracingResource`, `RelayClientTracer`, `withRelayClientTracing`, `withLocalTracing`, `nonInterferingTracer`
  - `layer(...)` unconditionally returns `Layer.succeed(RelayClientTracer, Option.none())` with zero `OtlpTracer`, `HttpClient`, or `X-Axiom-Dataset` code.
- Produces in `apps/mobile/src/features/observability/observe.ts`:
  - `export const crashReportingAvailable = false;`
  - `export async function setCrashReportsEnabled(_enabled: boolean): Promise<void> {}`

- [x] **Step 1: Update tests to assert zero Axiom export and disabled relay tracing**

Update `apps/mobile/src/features/observability/tracing.test.ts`, `apps/server/src/cloud/publicConfig.test.ts`, and `packages/shared/src/otelEnvironment.test.ts` so they assert:

- `RelayTracing.layer(...)` never exports spans or makes HTTP calls even with non-null config.
- `isRelayTracingEnabled(...)` always returns `false`.
- `resolveRelayClientTracingConfig(...)` and `resolveTracingConfig()` always return `null`.

- [x] **Step 2: Run tests to verify failure before implementation**

Run: `pnpm exec vp test run packages/shared/src/otelEnvironment.test.ts apps/server/src/cloud/publicConfig.test.ts apps/mobile/src/features/observability/tracing.test.ts`
Expected: FAIL before edits.

- [x] **Step 3: Strip Axiom export and `expo-observe` across shared, server, web, and mobile**

1. `packages/shared/src/relayTracing.ts`: remove `OtlpTracer`, `OtlpSerialization`, `X-Axiom-Dataset`, `layerSendWhile`, `gatedTracer`; make `layer(...)` return `Layer.succeed(RelayClientTracer, Option.none())`.
2. `packages/shared/src/otelEnvironment.ts`: make `isRelayTracingEnabled` unconditionally return `false`.
3. `apps/server/src/cloud/publicConfig.ts`: make `resolveRelayClientTracingConfig` unconditionally return `null`.
4. `apps/web/src/cloud/publicConfig.ts`: make `relayTelemetryEnabled()` return `false` and `resolveRelayTracingConfig()` return `null`.
5. `apps/mobile/src/features/observability/diagnosticsSetting.ts`: `connectionTracesEnabled = () => false`, `setConnectionTracesEnabled` no-op.
6. `apps/mobile/src/features/observability/tracing.ts`: `resolveTracingConfig = () => null`.
7. `apps/mobile/src/features/observability/observe.ts`: delete `expo-observe` import & Hermes tracker; export `crashReportingAvailable = false` and no-op `setCrashReportsEnabled`.
8. `apps/mobile/src/components/RenderErrorBoundary.tsx`: delete `import { Observe } from "expo-observe";` and `Observe.reportError(error);`.
9. `apps/mobile/app.config.ts`: replace `tracesUrl` fallback with `null`, remove `eas.observe` / Ping `projectId`, and verify no `expo-observe` plugin remains.

- [x] **Step 4: Run tests to verify pass**

Run: `pnpm exec vp test run packages/shared/src/otelEnvironment.test.ts apps/server/src/cloud/publicConfig.test.ts apps/mobile/src/features/observability/tracing.test.ts`
Expected: PASS.

- [x] **Step 5: Commit**

```powershell
git add packages/shared/ apps/server/src/cloud/ apps/web/src/cloud/ apps/mobile/
git commit -m "feat(privacy): remove Axiom relay tracing and mobile expo-observe crash reporting"
```

---

### Task 5: Hard-Disable Agent Feedback Phone-Home

**Files:**

- Modify: `apps/server/src/environment/ServerEnvironment.ts` (`agentFeedback: false`)
- Modify: `apps/server/src/feedback/FeedbackService.ts` (`submit` always fails with `FeedbackOffError`)
- Modify: `apps/server/src/feedback/FeedbackStore.ts` (`deliver` never calls `analytics.record`, always marks `sent = 0`, `allowedBy` always fails with `FeedbackOffError`)
- Test: `apps/server/src/feedback/FeedbackService.test.ts`

**Interfaces:**

- Produces: `FeedbackService.submit` fails deterministically with `FeedbackOffError`; `ServerEnvironment` advertises `capabilities.agentFeedback = false` so Web and Mobile Settings UIs automatically hide the Labs remote feedback selector.

- [x] **Step 1: Update `FeedbackService.test.ts` to assert remote agent feedback is permanently disabled**

Assert that `submit(...)` fails with `FeedbackOffError` regardless of settings mode (`off`, `on-request`, `auto`), and `AnalyticsService.record` is never called.

- [x] **Step 2: Run test to verify failure**

Run: `pnpm exec vp test run apps/server/src/feedback/FeedbackService.test.ts`
Expected: FAIL while `on-request`/`auto` modes are still active.

- [x] **Step 3: Hard-disable `agentFeedback` capability, `FeedbackService.submit`, and `FeedbackStore.deliver`**

1. `apps/server/src/environment/ServerEnvironment.ts`: set `agentFeedback: false`.
2. `apps/server/src/feedback/FeedbackStore.ts`: make `allowedBy` unconditionally return `Effect.fail(new FeedbackOffError({}))` and remove the `analytics.record("agent.feedback", ...)` call in `deliver` (always keep `sent = 0` and return `false`).
3. `apps/server/src/feedback/FeedbackService.ts`: short-circuit `submit` immediately with `Effect.fail(new FeedbackOffError({}))`.

- [x] **Step 4: Run test to verify pass**

Run: `pnpm exec vp test run apps/server/src/feedback/FeedbackService.test.ts`
Expected: PASS.

- [x] **Step 5: Commit**

```powershell
git add apps/server/src/environment/ServerEnvironment.ts apps/server/src/feedback/
git commit -m "feat(privacy): permanently disable remote agent feedback reporting"
```

---

### Task 6: Offline-First Model Manifest & `lucasram20/Romulus` Retarget

**Files:**

- Modify: `apps/server/src/provider/ModelManifest.ts`
- Test: `apps/server/src/provider/ModelManifest.test.ts`

**Interfaces:**

- Produces in `apps/server/src/provider/ModelManifest.ts`:
  - `MODEL_MANIFEST_URL = "https://raw.githubusercontent.com/lucasram20/Romulus/main/apps/server/src/provider/model-manifest.json"`
  - `ROMULUS_REMOTE_MODEL_MANIFEST_ENV = "ROMULUS_REMOTE_MODEL_MANIFEST"` (only fetches remotely when explicitly `"true"` or `"1"`; defaults to bundled `BUNDLED_MODEL_MANIFEST` with zero HTTP requests).

- [x] **Step 1: Add failing tests in `ModelManifest.test.ts`**

Add tests asserting:

1. By default (without `ROMULUS_REMOTE_MODEL_MANIFEST=true`), `refresh`, `forceRefresh`, `refreshOnDemand`, and `refreshInBackground` make **0 HTTP requests** and return `BUNDLED_MODEL_MANIFEST`.
2. When `ROMULUS_REMOTE_MODEL_MANIFEST=true`, fetching targets `https://raw.githubusercontent.com/lucasram20/Romulus/main/apps/server/src/provider/model-manifest.json`.

- [x] **Step 2: Run test to verify failure**

Run: `pnpm exec vp test run apps/server/src/provider/ModelManifest.test.ts`
Expected: FAIL because current `ModelManifest.ts` fetches from `pingdotgg/t3code` by default.

- [x] **Step 3: Implement offline-first gating and retarget URL in `ModelManifest.ts`**

Update `MODEL_MANIFEST_URL` to `lucasram20/Romulus`, read `HostProcess.Environment` (or `process.env.ROMULUS_REMOTE_MODEL_MANIFEST`), and short-circuit remote HTTP requests unless explicitly enabled (`"true"` or `"1"`).

- [x] **Step 4: Run test to verify pass**

Run: `pnpm exec vp test run apps/server/src/provider/ModelManifest.test.ts`
Expected: PASS.

- [x] **Step 5: Commit**

```powershell
git add apps/server/src/provider/ModelManifest.ts apps/server/src/provider/ModelManifest.test.ts
git commit -m "feat(privacy): default model manifest offline and retarget opt-in URL to Romulus"
```

---

### Task 7: CLI Argument Secret Redaction in Rust `resource-monitor` & Server `resourceTelemetry`

**Files:**

- Modify: `native/resource-monitor/src/main.rs`
- Create: `apps/server/src/resourceTelemetry/CommandRedaction.ts`
- Test: `apps/server/src/resourceTelemetry/CommandRedaction.test.ts`
- Modify: `apps/server/src/resourceTelemetry/Model.ts` (apply `redactProcessCommand` on every retained `ResourceTelemetryProcess.command`)

**Interfaces:**

- Produces in Rust (`native/resource-monitor/src/main.rs`):
  - `fn redact_command_args(args: &[String]) -> String`
  - Redacts values after sensitive flags (`--token`, `--api-key`, `--apikey`, `--password`, `--passwd`, `--secret`, `--auth`, `--bearer`, `--key`, `--access-token`, `--refresh-token`, `--client-secret`, `--private-key`), `--flag=value` forms, `KEY=VALUE` env pairs matching `TOKEN|SECRET|PASSWORD|PASSWD|API_KEY|APIKEY|AUTH|COOKIE|PRIVATE_KEY|CREDENTIAL`, `Authorization:`/`Bearer <tok>`, URL credentials (`scheme://user:pass@host`), and token prefixes (`sk-`, `ghp_`, `gho_`, `github_pat_`, `xoxb-`, `xoxp-`, `AIza`, `AKIA`, `phc_`).
- Produces in TS (`apps/server/src/resourceTelemetry/CommandRedaction.ts`):
  - `export function redactProcessCommand(command: string): string` (matching defense-in-depth redaction applied in `Model.ts`).

- [x] **Step 1: Add failing Rust unit tests in `native/resource-monitor/src/main.rs` and TS tests in `CommandRedaction.test.ts`**

Cover all secret shapes: `--token secret`, `--api-key=sk-12345`, `OPENAI_API_KEY=sk-proj-abc`, `Authorization: Bearer eyJ...`, `https://alice:hunter2@git.example.com/repo.git`, `ghp_secret123`, while verifying ordinary flags (`--port 3000 --type=renderer node server.js`) remain intact.

- [x] **Step 2: Run tests to verify failure**

Run:

- `cargo test --locked --manifest-path native/resource-monitor/Cargo.toml`
- `pnpm exec vp test run apps/server/src/resourceTelemetry/CommandRedaction.test.ts`
  Expected: FAIL before redaction functions are implemented.

- [x] **Step 3: Implement `redact_command_args` in `native/resource-monitor/src/main.rs` and `redactProcessCommand` in `apps/server/src/resourceTelemetry/CommandRedaction.ts` + wire into `Model.ts`**

Apply `redact_command_args` at line ~747 of `native/resource-monitor/src/main.rs` before `truncate_utf8`, and wrap `process.command` with `redactProcessCommand(...)` inside `apps/server/src/resourceTelemetry/Model.ts`.

- [x] **Step 4: Run Rust and TS tests to verify pass**

Run:

- `cargo test --locked --manifest-path native/resource-monitor/Cargo.toml`
- `pnpm exec vp test run apps/server/src/resourceTelemetry/CommandRedaction.test.ts apps/server/src/resourceTelemetry/Model.test.ts apps/server/src/resourceTelemetry/ResourceTelemetry.test.ts`
  Expected: PASS (0 failures).

- [x] **Step 5: Commit**

```powershell
git add native/resource-monitor/src/main.rs apps/server/src/resourceTelemetry/
git commit -m "feat(privacy): redact sensitive CLI flags and tokens in resource monitor"
```

---

### Task 8: Automated Privacy Guardrail Script (`scripts/audit-privacy.ts`)

**Files:**

- Create: `scripts/audit-privacy.ts`
- Modify: `package.json` (ensure `"audit:privacy": "node scripts/audit-privacy.ts"` is wired)

**Interfaces:**

- Produces: Standalone Node TypeScript script exiting 0 only when zero banned patterns exist in `apps/`, `packages/`, and `native/`:
  1. `ingest.t3.codes`
  2. `phc_[A-Za-z0-9]{10,}`
  3. `api.axiom.co` or `X-Axiom-Dataset`
  4. `expo-observe` or `Observe.reportError` or `Observe.dispatchEvents`
  5. `raw.githubusercontent.com/pingdotgg/t3code`
  6. `.claude.json` or `.codex/auth.json` inside any `telemetry/` or `observability/` path (outside regression tests explicitly testing they are NOT read)

- [x] **Step 1: Create `scripts/audit-privacy.ts`**

Implement fast recursive file walker with clear per-rule violation output and non-zero exit on any match.

- [x] **Step 2: Run `pnpm run audit:privacy` and verify clean pass**

Run: `pnpm run audit:privacy`
Expected: Exit code 0 (`Privacy audit passed: 0 violations across ... files`).

- [x] **Step 3: Commit**

```powershell
git add scripts/audit-privacy.ts package.json
git commit -m "chore(privacy): add automated privacy guardrail audit script"
```

---

### Task 9: Romulus Rebrand, Derived Icon Pipeline & `TRADEMARK.md` Compliance

**Files:**

- Create: `scripts/generate-romulus-icons.py`
- Regenerate all icon assets in `assets/prod/`, `assets/dev/`, `assets/nightly/`, `apps/web/public/`, `apps/mobile/assets/` from `assets/logos/romulus-logo.png` (removing all T3 logo assets & `t3-*` brand icons or updating `scripts/lib/brand-assets.ts` to Romulus filenames)
- Modify: `apps/web/src/components/RomWordmark.tsx` & `apps/mobile/src/components/RomWordmark.tsx` (replace T3 glyph path with clean minimalist Romulus twin-scroll silhouette mark; keep component export name or alias so callers compile seamlessly while rendering zero T3 mark)
- Modify: `apps/web/src/branding.ts`, `apps/web/index.html`, `apps/web/public/manifest.webmanifest`
- Modify: `apps/desktop/package.json` (`productName: "Romulus"`), `apps/desktop/src/app/DesktopEnvironment.ts` (`APP_BASE_NAME = "Romulus"`, `com.lucasram20.romulus`), `apps/desktop/resources/linux/` (rename metainfo to `com.lucasram20.romulus.metainfo.xml`)
- Modify: `apps/server/package.json` (add `"romulus": "./dist/bin.mjs"` bin, repository `https://github.com/lucasram20/Romulus`), `packages/shared/src/cliRelease.ts` (`CLI_RELEASE_REPOSITORY = "lucasram20/Romulus"`, archive prefix `romulus-`), `apps/server/src/cli/update.ts` (Romulus messaging & repo)
- Modify: `scripts/build-desktop-artifact.ts` (`DESKTOP_APP_ID = "com.lucasram20.romulus"`, `Romulus` productName & artifactName `Romulus-${version}-${arch}.${ext}`)
- Modify: `apps/mobile/app.config.ts` (`Romulus` / `Romulus Dev` / `Romulus Preview`, `com.lucasram20.romulus`, `romulus` URI scheme, `owner: "lucasram20"`, permission strings referencing Romulus)
- Modify: `LICENSE` (keep original MIT copyright verbatim, append Romulus fork copyright line), `README.md` (new Romulus README with transparent logo, unofficial fork disclaimer, privacy summary, build instructions), `docs/user/telemetry.md`, `docs/internals/08_product-analytics.md`
- Delete: `TRADEMARK.md` (T3 Tools trademark policy removed once zero T3 marks remain)
- Update affected unit tests (`apps/desktop/src/app/DesktopEnvironment.test.ts`, `apps/desktop/src/app/DesktopAppIdentity.test.ts`, `apps/server/src/cli/update.test.ts`, `packages/shared/src/cliRelease.test.ts`, `apps/web/src/branding.logic.test.ts`, etc.)

**Interfaces:**

- Produces: Zero T3 logo/icon/wordmark visual assets anywhere in the repo; consistent `Romulus` user-facing brand across Desktop, Web, CLI, and Mobile; auto-update & download URLs pointing to `https://github.com/lucasram20/Romulus`.

- [x] **Step 1: Write and run `scripts/generate-romulus-icons.py` from `assets/logos/romulus-logo.png`**

Generate clean multi-size PNGs (`16`, `32`, `180`, `192`, `512`, `1024`), multi-resolution `.ico` files (16/24/32/48/64/128/256), macOS/iOS rounded/padded icons (production dark warm backdrop `#1C1513`, nightly subtle violet-slate `#1A1728`, dev subtle slate-blue `#1B2838`), web favicons in `apps/web/public/`, and mobile adaptive foreground/splash/notification PNGs in `apps/mobile/assets/`. Delete legacy `assets/prod/t3-*` and SVG `text.svg` files containing T3 glyphs and update `scripts/lib/brand-assets.ts` to point to the generated Romulus assets.

- [x] **Step 2: Replace `T3Wordmark.tsx` on web and mobile with the Romulus column-spirit emblem**

Replace the T3 letterform SVG path in both `apps/web/src/components/RomWordmark.tsx` and `apps/mobile/src/components/RomWordmark.tsx` with a crisp geometric silhouette of the Romulus Roman Column Spirit (twin rounded volute crown + column body + twin round eyes), with `accessibilityLabel="Romulus"` / `aria-label="Romulus"`.

- [x] **Step 3: Apply user-facing Romulus branding, bundle IDs, CLI bin, and `lucasram20/Romulus` URLs**

Update `apps/web/src/branding.ts`, `apps/web/index.html`, `apps/web/public/manifest.webmanifest`, `apps/desktop/package.json`, `apps/desktop/src/app/DesktopEnvironment.ts`, `apps/desktop/resources/linux/com.lucasram20.romulus.metainfo.xml`, `apps/server/package.json`, `packages/shared/src/cliRelease.ts`, `apps/server/src/cli/update.ts`, `scripts/build-desktop-artifact.ts`, and `apps/mobile/app.config.ts`.

- [x] **Step 4: Update `LICENSE`, `README.md`, `docs/user/telemetry.md`, `docs/internals/08_product-analytics.md`, and remove `TRADEMARK.md`**

- [x] **Step 5: Update and run branding/CLI/desktop/updater unit tests**

Run: `pnpm exec vp test run packages/shared/src/cliRelease.test.ts apps/desktop/src/app/DesktopEnvironment.test.ts apps/desktop/src/app/DesktopAppIdentity.test.ts apps/server/src/cli/update.test.ts`
Expected: PASS (0 failures).

- [x] **Step 6: Commit**

```powershell
git add -A
git commit -m "feat(branding): rebrand T3 Code to Romulus with derived icons and MIT attribution"
```

---

### Task 10: GitHub-Hosted CI/CD Workflows for `lucasram20/Romulus`

**Files:**

- Delete: all Ping-internal and Blacksmith workflows in `.github/workflows/`
- Create: `.github/workflows/ci.yml`
- Create: `.github/workflows/release.yml`
- Create: `.github/workflows/release-desktop.yml`
- Create: `.github/workflows/mobile-android-apk.yml`

**Interfaces:**

- Produces: 100% free GitHub-hosted workflows (`ubuntu-latest`, `windows-latest`, `macos-latest`) with zero Blacksmith runners and zero required paid secrets (signing optional when secrets exist).

- [x] **Step 1: Delete upstream Ping-specific workflows**

Remove all existing `.github/workflows/*.yml` files.

- [x] **Step 2: Author clean GitHub-hosted workflows (`ci.yml`, `release.yml`, `release-desktop.yml`, `mobile-android-apk.yml`)**

1. `ci.yml` (`push` to `main`, `pull_request`):
   - `privacy-audit` (`ubuntu-latest`): `pnpm run audit:privacy`
   - `typecheck` (`ubuntu-latest`): `pnpm run typecheck`
   - `test-packages` (`ubuntu-latest`): packages Vitest suite
   - `test-server` (`ubuntu-latest`): server Vitest suite
   - `test-web` (`ubuntu-latest`): web unit tests
   - `test-rust` (`ubuntu-latest`, `windows-latest`): `cargo test --locked --manifest-path native/resource-monitor/Cargo.toml`
2. `release.yml` + `release-desktop.yml` (`push` tags `v*`, `workflow_dispatch`):
   - Builds shared JS bundle once on `ubuntu-latest`
   - Builds Desktop + CLI artifacts on `windows-latest` (`x64`), `macos-latest` (`arm64`), and `ubuntu-latest` (`x64`) using `scripts/build-desktop-artifact.ts` with `--signed=false` unless signing secrets are present, and attaches artifacts to the GitHub Release on `lucasram20/Romulus`.
3. `mobile-android-apk.yml` (`workflow_dispatch`):
   - Sets up Node/pnpm + JDK 17 + Android SDK on `ubuntu-latest`, runs Expo Android prebuild + Gradle release/debug APK assembly, and uploads the APK artifact.

- [x] **Step 3: Validate YAML syntax and verify zero `blacksmith-` runner references**

Run a Node/Python YAML validation script verifying all `.github/workflows/*.yml` parse cleanly and contain zero `blacksmith` or `pingdotgg` references.
Expected: Exit code 0.

- [x] **Step 4: Commit**

```powershell
git add .github/workflows/
git commit -m "ci: configure free GitHub-hosted CI, desktop/CLI release, and Android APK workflows"
```

---

### Task 11: Full Verification Gate & Changelog Finalization

**Files:**

- Modify: `docs/changelogs/changelogs.md`

**Interfaces:**

- Consumes: All changes from Tasks 1–10.
- Produces: Fresh verification evidence across every requirement and finalized changelog.

- [x] **Step 1: Update `docs/changelogs/changelogs.md`**

Record all completed Milestone 1 sections (Privacy & Telemetry Removal, Romulus Rebrand & Icon Pipeline, Repo Pruning, GitHub-Hosted CI/CD, Verification).

- [x] **Step 2: Run full verification suite (fresh commands, zero assumptions)**

Run:

1. `pnpm run audit:privacy`
2. `cargo test --locked --manifest-path native/resource-monitor/Cargo.toml`
3. Targeted Vitest suites across all modified areas (server telemetry/feedback/manifest/resourceTelemetry/cli, shared otelEnvironment/cliRelease, desktop identity/environment/updates, mobile observability)
4. `pnpm run typecheck` (or package-level typechecks across `packages/shared`, `apps/server`, `apps/desktop`, `apps/web`, `apps/mobile`)
5. Verify `git status` is clean, `git log --oneline -n 12` shows atomic commits, and `git remote -v` points `origin` to `https://github.com/lucasram20/Romulus.git` and `upstream` push to `no_push`.

- [x] **Step 3: Commit changelog and report complete verification evidence**

```powershell
git add docs/changelogs/changelogs.md
git commit -m "docs: update Romulus Milestone 1 changelog"
```
