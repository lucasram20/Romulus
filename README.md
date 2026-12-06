<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/logos/romulus-mark.png" />
    <source media="(prefers-color-scheme: light)" srcset="./assets/logos/romulus-logo.png" />
    <img src="./assets/logos/romulus-logo.png" width="128" height="128" alt="Romulus logo" />
  </picture>
</p>

<h1 align="center">Romulus</h1>

<p align="center">
  <strong>A zero-telemetry, privacy-first open-source coding agent platform — rewritten with Tauri v2 &amp; Rust for Desktop (Windows, macOS, Linux) with an Astro + React frontend, while keeping Android &amp; iOS Mobile on React Native / Expo.</strong>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-v0.2.1-7c3aed?style=for-the-badge&logo=git&logoColor=white" alt="Version: v0.2.1" />
  <img src="https://img.shields.io/badge/Rust-000000?style=for-the-badge&logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/Tauri_v2-24C8D8?style=for-the-badge&logo=tauri&logoColor=white" alt="Tauri v2" />
  <img src="https://img.shields.io/badge/Astro-BC52EE?style=for-the-badge&logo=astro&logoColor=white" alt="Astro" />
  <img src="https://img.shields.io/badge/React-20232A?style=for-the-badge&logo=react&logoColor=61DAFB" alt="React" />
  <img src="https://img.shields.io/badge/TypeScript-3178C6?style=for-the-badge&logo=typescript&logoColor=white" alt="TypeScript" />
  <img src="https://img.shields.io/badge/Tailwind_CSS-06B6D4?style=for-the-badge&logo=tailwindcss&logoColor=white" alt="Tailwind CSS" />
  <img src="https://img.shields.io/badge/SQLite-003B57?style=for-the-badge&logo=sqlite&logoColor=white" alt="SQLite" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/React_Native-20232A?style=for-the-badge&logo=react&logoColor=61DAFB" alt="React Native" />
  <img src="https://img.shields.io/badge/Expo-000020?style=for-the-badge&logo=expo&logoColor=white" alt="Expo" />
  <img src="https://img.shields.io/badge/Kotlin-7F52FF?style=for-the-badge&logo=kotlin&logoColor=white" alt="Kotlin" />
  <img src="https://img.shields.io/badge/Swift-F05138?style=for-the-badge&logo=swift&logoColor=white" alt="Swift" />
</p>

<p align="center">
  <a href="https://github.com/lucasram20/Romulus/releases"><strong>Releases</strong></a> ·
  <a href="#tech-stack">Tech Stack</a> ·
  <a href="#why-telemetry-was-stripped">Privacy &amp; Why Telemetry Was Stripped</a> ·
  <a href="#release-builds">Desktop &amp; Mobile Builds</a> ·
  <a href="./docs/specs/2026-12-04-romulus-milestone2-design.md">Milestone 2 Spec</a> ·
  <a href="#open-source-license--legal-compliance">MIT License</a> ·
  <a href="./docs/changelogs/changelogs.md">Changelog</a>
</p>

> **Milestone 2 (`v0.2.0`):** Romulus Desktop and Backend run on **Tauri v2 + pure Rust** (Windows, macOS, and Linux) with a static **Astro + React** frontend and zero bundled Electron or Node.js runtime, while **Android and iOS Mobile (`apps/mobile`) stay on React Native / Expo + Kotlin / Swift** and remain 100% wire-compatible. The previous Electron/Node `v0.1.x` codebase is archived on the [`legacy/v0.1-electron-main`](https://github.com/lucasram20/Romulus/tree/legacy/v0.1-electron-main) branch.

> **Unofficial Fork Notice:** Romulus is an independent, unofficial fork of the MIT-licensed source code of [`pingdotgg/t3code`](https://github.com/pingdotgg/t3code). It is **not affiliated with, endorsed by, or maintained by T3 Tools, Inc.** All T3 brand marks, logos, wordmarks, and application icons have been removed and replaced with original Romulus branding. Upstream MIT copyright and permission notices are preserved verbatim in [LICENSE](./LICENSE).

---

## Overview

**Romulus** is T3 Code rewritten with **Tauri v2** with **Rust** at its backend, an original visual identity, and **strict zero-telemetry guarantees**, while keeping **every core coding-agent feature intact**:

- **Desktop & Backend (Windows, macOS, Linux):** Lightweight **Tauri v2** desktop shell with an in-process **Rust** backend (`crates/*`), native `rom` CLI, SQLite (`statev2.sqlite`) compatibility, and an **Astro + React** web frontend reusing Romulus's full UI component library
- **Mobile (Android & iOS — Unchanged Stack):** Native **React Native / Expo** app with **Kotlin** & **Swift** modules stays on its existing tech stack and connects seamlessly over the same WebSocket/HTTP protocol
- Multi-agent control plane supporting **Claude Code, Codex, Cursor, OpenCode, Grok Build, Antigravity, Kiro, Pi, Muse Code, fx, and ACP agents (including Mistral Vibe)**
- Full thread orchestration, subagent delegation, checkpoints, diff review, integrated terminal, git worktrees, local/LAN/Tailscale remote environments, and local diagnostics

---

## Tech Stack

| Surface                                   | Stack                                                                                                                                                                                                                                                                                                                                                                                                                                   | Notes                                                                                                |
| ----------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| **Desktop Shell (Windows, macOS, Linux)** | ![Tauri v2](https://img.shields.io/badge/Tauri_v2-24C8D8?style=flat-square&logo=tauri&logoColor=white) ![Rust](https://img.shields.io/badge/Rust-000000?style=flat-square&logo=rust&logoColor=white)                                                                                                                                                                                                                                    | Native OS webviews, low memory footprint, no bundled Electron/Node runtime                           |
| **Backend & `rom` CLI**                   | ![Rust](https://img.shields.io/badge/Rust-000000?style=flat-square&logo=rust&logoColor=white) ![SQLite](https://img.shields.io/badge/SQLite-003B57?style=flat-square&logo=sqlite&logoColor=white)                                                                                                                                                                                                                                       | Pure Rust orchestrator, providers/ACP, MCP server, PTY, Git/checkpoints, `statev2.sqlite` compatible |
| **Web & Desktop UI**                      | ![Astro](https://img.shields.io/badge/Astro-BC52EE?style=flat-square&logo=astro&logoColor=white) ![React](https://img.shields.io/badge/React-20232A?style=flat-square&logo=react&logoColor=61DAFB) ![TypeScript](https://img.shields.io/badge/TypeScript-3178C6?style=flat-square&logo=typescript&logoColor=white) ![Tailwind CSS](https://img.shields.io/badge/Tailwind_CSS-06B6D4?style=flat-square&logo=tailwindcss&logoColor=white) | Static Astro shell mounting Romulus's existing React 19 components & `packages/client-runtime`       |
| **Mobile (Android & iOS)**                | ![React Native](https://img.shields.io/badge/React_Native-20232A?style=flat-square&logo=react&logoColor=61DAFB) ![Expo](https://img.shields.io/badge/Expo-000020?style=flat-square&logo=expo&logoColor=white) ![Kotlin](https://img.shields.io/badge/Kotlin-7F52FF?style=flat-square&logo=kotlin&logoColor=white) ![Swift](https://img.shields.io/badge/Swift-F05138?style=flat-square&logo=swift&logoColor=white)                      | Unchanged mobile tech stack — wire-compatible with the Rust backend                                  |

---

## Why Telemetry Was Stripped

Developer tooling runs directly alongside private repositories, local credentials, and proprietary engineering workflows. Upstream T3 Code triggered widespread privacy concerns because of outbound tracking and telemetry mechanisms shipped in the codebase:

1. **Default-On Outbound Analytics & Identity Tracking:** Upstream transmitted product usage events to `https://ingest.t3.codes` using a hardcoded PostHog project key (`phc_...`) and persisted on-disk install/owner tracking identifiers — including historical code paths that hashed external provider auth files (`~/.claude.json` and `~/.codex/auth.json`) to link users across coding tools.
2. **Third-Party Cloud Trace & Crash Exporters:** Upstream embedded Axiom OTLP relay tracing (`api.axiom.co`), mobile crash telemetry (`expo-observe`), remote agent feedback uploads, startup fetches from upstream GitHub raw manifests, and upstream Expo OTA update checks (`u.expo.dev`).
3. **Unredacted Process Inspection:** Local host process monitoring previously captured raw command lines that could expose bearer tokens, API keys, or secret environment flags in diagnostics.

### What Romulus Removes & Hardens

Romulus permanently strips all outbound phone-home telemetry while preserving all product features and 100% local diagnostics:

- **Zero Product Usage Analytics:** Zero HTTP delivery, event batching, retries, `ingest.t3.codes`, hardcoded PostHog keys, or install/owner identity persistence across `crates/*`, `apps/*`, `packages/*`, and `native/*`.
- **Zero Axiom Relay Tracing:** Stripped all Axiom OTLP export endpoints, dataset headers, and mobile connection trace senders across `packages/shared/src/relayTracing.ts`, Rust backend, Astro web, and mobile.
- **Zero Mobile Crash Reporting & Upstream OTA:** Removed `expo-observe` from `apps/mobile` and disabled upstream Expo OTA update checks (`u.expo.dev`) by default.
- **Zero Remote Agent Feedback Uploads:** Hard-disabled at the capability, RPC, MCP toolkit, and storage layers (`agentFeedback: false`).
- **Offline-First Model Manifest:** Serves the bundled `crates/rom-providers/assets/model-manifest.json` with zero startup network calls unless you explicitly opt in via `ROMULUS_REMOTE_MODEL_MANIFEST=true`.
- **Redacted Local Process Diagnostics:** In-process Rust host/process inspection (`crates/rom-runtime/src/monitor` + `native/resource-monitor`) stays strictly on your machine and redacts sensitive flags, `KEY=VALUE` secrets, `Authorization: Bearer/DPoP` headers, URL credentials, and API keys to `[REDACTED]`.
- **Automated CI Privacy Guardrail (`pnpm run audit:privacy`):** Scans `apps/`, `packages/`, `native/`, and `crates/` (`.rs`, `.toml`, `.astro`, `.ts`, `.tsx`, `.swift`, `.kt`, `.c`, `.h`) on every push, PR, and release build to fail CI immediately if any banned telemetry host, PostHog key, Axiom exporter, `expo-observe` call, upstream Expo OTA URL, or auth-file telemetry read is ever reintroduced.

See [docs/user/telemetry.md](./docs/user/telemetry.md) and [docs/internals/08_product-analytics.md](./docs/internals/08_product-analytics.md) for full technical details.

### Local Observability (Kept 100% Local)

Local-only developer diagnostics remain completely intact:

- Local rotated NDJSON trace files (`server.trace.ndjson`, inspectable offline via `rom trace`)
- Local Diagnostics view (live server logs, local spans, redacted local CPU/memory/process monitor)
- Optional self-hosted OpenTelemetry OTLP export (off unless you explicitly configure your own collector URL)

---

## Release Builds

Every tagged release (`v*`) or manual release dispatch runs on free GitHub-hosted Actions runners (`windows-latest`, `macos-latest`, `ubuntu-24.04`, `ubuntu-latest`) gated by `pnpm run audit:privacy` and publishes verified artifacts to [GitHub Releases](https://github.com/lucasram20/Romulus/releases):

| Platform                  | Target / Format                    | Artifact                                                                                             |
| ------------------------- | ---------------------------------- | ---------------------------------------------------------------------------------------------------- |
| **Windows (x64)**         | Tauri v2 NSIS + Native CLI         | `Romulus-Setup-<version>-x64.exe`, `rom-<version>-win32-x64.zip`                                     |
| **macOS (Apple Silicon)** | Tauri v2 DMG/ZIP + Native CLI      | `Romulus-<version>-arm64.dmg`, `Romulus-<version>-arm64.zip`, `rom-<version>-darwin-arm64.tar.gz`    |
| **Linux (x64)**           | Tauri v2 AppImage/DEB + Native CLI | `Romulus-<version>-x86_64.AppImage`, `Romulus-<version>-amd64.deb`, `rom-<version>-linux-x64.tar.gz` |
| **Android (arm64)**       | React Native Release APK           | `Romulus-<version>-android-arm64.apk`                                                                |
| **iOS (arm64)**           | React Native Unsigned IPA          | `Romulus-<version>-ios-unsigned.ipa`                                                                 |
| **Verification**          | SHA-256 Checksums                  | `SHA256SUMS`                                                                                         |

> **Note on unsigned desktop & iOS builds:** Community GitHub Actions builds are published without paid Apple Developer / Windows Authenticode certificates. On macOS, right-click → Open (or remove quarantine); on Windows, approve SmartScreen if prompted; on iOS, sideload the unsigned `.ipa` using AltStore, SideStore, TrollStore, or Sideloadly.

---

## Development

```sh
# Zero-telemetry guardrail
node scripts/audit-privacy.ts

# Astro + React frontend (Bun)
bun --cwd apps/web-astro install
bun --cwd apps/web-astro test
bun --cwd apps/web-astro run build

# Tauri v2 Desktop app (embedded Rust backend + Astro UI)
bun --cwd apps/desktop-tauri install
bun --cwd apps/desktop-tauri run dev

# Standalone native Rust server / CLI
cargo run -p rom-cli -- start
```

### Verification & Tests

```sh
node scripts/audit-privacy.ts
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bun --cwd apps/web-astro test
bun --cwd apps/web-astro run typecheck
pnpm exec vp test run packages/contracts/src/rpc.test.ts apps/mobile/app.config.test.ts
```

### Regenerating Icons

All desktop, web, and mobile icons are generated deterministically from [assets/logos/romulus-mark.png](./assets/logos/romulus-mark.png) and [assets/logos/romulus-logo.png](./assets/logos/romulus-logo.png):

```sh
python scripts/generate-romulus-icons.py
```

---

## Open-Source License & Legal Compliance

Romulus is licensed under the **MIT License** — the exact same open-source license used by upstream T3 Code (`pingdotgg/t3code`).

To comply strictly with upstream T3 Code's open-source license and trademark boundaries:

1. **MIT Source-Code License Compliance:** Full upstream copyright (`Copyright (c) 2026 T3 Tools Inc.`) and MIT permission/disclaimer notices are preserved verbatim in [LICENSE](./LICENSE), alongside `Copyright (c) 2026 Romulus Contributors` for our modifications.
2. **Trademark Separation:** Upstream T3 Code's MIT license grants rights to the **source code only**, not to T3 Tools' trademarks, logos, or brand identity. Accordingly, Romulus removes all T3 wordmarks, logos, icons, and `TRADEMARK.md`, ships original Romulus artwork ([assets/logos/romulus-logo.png](./assets/logos/romulus-logo.png)) and distinct app identifiers (`com.lucasram20.romulus`), and clearly identifies itself as an independent, unofficial fork.
3. **Full Transparency:** All changes, design specs ([Milestone 1](./docs/specs/2026-12-04-romulus-milestone1-design.md), [Milestone 2](./docs/specs/2026-12-04-romulus-milestone2-design.md)), and release build histories ([docs/changelogs/changelogs.md](./docs/changelogs/changelogs.md)) are maintained openly in this repository.
