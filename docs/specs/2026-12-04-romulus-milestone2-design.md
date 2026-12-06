# Romulus — Milestone 2 Design Specification (Rust Backend + Tauri v2 + Astro Frontend)

- **Date:** 2026-12-04
- **Project:** Romulus (`https://github.com/lucasram20/Romulus.git`)
- **Baseline:** `main` (`v0.1.15`, commit `893d6de3`)
- **Development Branch:** `dev-nightly` (`origin/dev-nightly`) — **`main` MUST NOT be modified during Milestone 2**
- **Desktop Scope:** Windows (x64), macOS (arm64), and Linux (x64) desktop builds + standalone `rom` CLI/server (`crates/*`) + Astro web frontend (`apps/web-astro`).
- **Mobile Scope (Unchanged Tech Stack):** Android and iOS (`apps/mobile`) **MUST stay on their existing React Native / Expo + Kotlin / Swift tech stack** (do **NOT** port mobile to Tauri Mobile). Mobile remains wire-compatible with the new Rust backend over WebSocket + HTTP.
- **Status:** Ready for Execution

---

## 1. Purpose, Vision & Performance Targets

Milestone 1 (`v0.1.13`–`v0.1.15`) shipped a privacy-hardened, zero-telemetry rebrand of `pingdotgg/t3code` with Romulus identity, `rom` CLI, `rom.json`, auto-updater retargeted to `lucasram20/Romulus`, and automated 5-platform releases. However, Romulus still inherits Electron (~200–240 MB desktop installers, 400–900 MB idle RAM) and the Node.js/Effect server (`apps/server`, ~880 TypeScript files + V8 runtime + Node native addons).

**Milestone 2** replaces the heavy Electron + Node.js runtime with a **pure Rust backend + Tauri v2 desktop shell**, while **porting and reusing Romulus's existing React 19 UI components, hooks, stores, and `packages/client-runtime` inside an Astro + Tauri v2 frontend** so zero product features are lost.

### 1.1 Architecture Summary

| Layer              | Milestone 1 (Current `main`)                                        | Milestone 2 (Target `dev-nightly`)                                                                                                                                                 |
| ------------------ | ------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Desktop Shell**  | Electron 44 (`apps/desktop`, ~180 TS files)                         | **Tauri v2 (Rust)** (`apps/desktop-tauri/src-tauri` / `crates/rom-desktop`)                                                                                                        |
| **Backend Server** | Node.js 24 + Effect v4 (`apps/server`, ~880 TS files)               | **Pure Rust** (`crates/rom-server` + domain crates, embedded in-process in Tauri and standalone for headless/CLI)                                                                  |
| **CLI (`rom`)**    | Node.js launcher + bundled server JS                                | **Native Rust binary** (`crates/rom-cli`, `clap`)                                                                                                                                  |
| **Frontend Shell** | Vite+ SPA (`apps/web`, 1,078 React 19 components)                   | **Astro (`output: 'static'`) + `@astrojs/react` + Tailwind v4** (`apps/web-astro`) mounting existing React 19 components & `packages/client-runtime`                               |
| **Mobile App**     | React Native / Expo + Kotlin / Swift (`apps/mobile`, iOS + Android) | **Unchanged tech stack (NOT Tauri Mobile)** — stays React Native / Expo + Kotlin / Swift, wire-compatible with the Rust backend via identical Effect-RPC JSON WebSocket + HTTP API |
| **Native Helpers** | Separate `native/` crates & C/Swift binaries                        | **Absorbed directly** into the Rust Cargo workspace (`resource-monitor`, `hyprland-snap-shot`, `kde-snap-shot`, `browser-secret`, `apple-speech`)                                  |

### 1.2 Quantitative Budgets (Hard Targets)

- **Idle RAM (Desktop shell + embedded Rust backend, excluding OS WebView baseline):** `< 90 MB` RSS (vs. 400–900 MB on Electron + Node).
- **Desktop Installer Size:** `< 40 MB` per platform (Windows NSIS/MSI, macOS DMG, Linux AppImage/DEB), vs. 200–240 MB on Electron.
- **Cold Startup to Interactive First Paint:** `< 1.0 s` on warm disk.
- **Runtime Dependencies:** **Zero bundled Node.js / V8 runtime** in Desktop installers or standalone `rom` CLI binary.
- **Backward Compatibility:**
  - **Database:** 100% read/write compatible with existing `~/.rom/userdata/statev2.sqlite` (159-migration schema). Existing Milestone 1 users upgrade seamlessly without losing threads, projects, or settings.
  - **Wire Protocol:** 100% wire-compatible with `packages/contracts` (`WsRpcGroup`, 268 RPC methods using `RpcSerialization.layerJson` over `/ws` + `EnvironmentHttpApi` over HTTP), so both `apps/web-astro` (`packages/client-runtime`) and `apps/mobile` (iOS/Android) connect without protocol rewrites.
  - **Config:** Supports `rom.json` with automatic fallback to `t3.json`, `ROM_HOME` with fallback to `T3CODE_HOME` (`~/.rom` default).
  - **Privacy Posture:** Zero outbound telemetry, zero PostHog/Axiom/`expo-observe`, offline-first model manifest, deterministic CLI secret redaction, verified by `scripts/audit-privacy.ts`.

### 1.3 Explicit Scope & Non-Goals

- **In scope (Desktop & Server/Web):** Tauri v2 + pure Rust backend (`crates/*`) targets **desktop platforms only (Windows, macOS, Linux)** plus standalone headless `rom` CLI/server and the Astro web frontend (`apps/web-astro`).
- **Out of scope (Mobile stays unchanged):** Do **NOT** port Android or iOS (`apps/mobile`) to Tauri v2 Mobile (`tauri android` / `tauri ios`) or rewrite any React Native / Expo / Kotlin / Swift mobile modules. Only preserve 100% wire-protocol compatibility (`packages/contracts` + `packages/client-runtime`) so the existing iOS and Android apps connect seamlessly to the new Rust backend.

---

## 2. Branching, Git Safety & Parallel Execution Rules

1. **Dedicated Branch (`dev-nightly`):**
   - Branch directly from `origin/main` (`893d6de3`):
     ```bash
     git checkout -b dev-nightly origin/main
     git push -u origin dev-nightly
     ```
   - **Never commit to `main`**, never force-push `main`, and never push to `upstream` (`remote.upstream.pushurl = no_push`).
   - All Milestone 2 commits, nightly builds, and worktree merges target **`dev-nightly`** exclusively until the user explicitly approves graduating `dev-nightly` → `main` as `v0.2.0`.
2. **Release Isolation:**
   - Do **not** push `v*` tags from `dev-nightly` (which trigger stable auto-update releases).
   - Nightly builds on `dev-nightly` publish only under `nightly` pre-release tags or GitHub Actions artifacts, leaving stable `v0.1.15` users unaffected.
3. **Subagent Isolation:**
   - Parallel subagents run in isolated git worktrees (`isolation: "worktree"`) branched from `dev-nightly`, with disjoint crate/directory ownership to avoid merge conflicts.
   - Every worktree must pass its unit/clippy/build/privacy checks before merging back into `dev-nightly`.
4. **Live User Data & Process Safety (from `AGENTS.md`):**
   - Never open, mutate, or start a dev server against `~/.rom/userdata` or `~/.t3/userdata`. Always use temporary directories or copied test fixtures.
   - Never kill processes by broad name/path patterns (`pkill -f`, etc.); kill only explicit spawned PIDs.
   - Never bake `VITE_HTTP_URL` or `VITE_WS_URL` into dev/prod web bundles (single-origin architecture must stay intact for LAN/Tailscale/remote clients).

---

## 3. Target System & Cargo Workspace Architecture

```mermaid
flowchart TD
    subgraph Desktop["Tauri v2 Desktop (apps/desktop-tauri)"]
        WebView["OS WebView (Astro Static Dist + React 19 UI)"]
        Bridge["tauriDesktopBridge.ts -> window.desktopBridge"]
        TauriCore["crates/rom-desktop (Menus, Multi-Webview Preview, SnapShot, Updater, Keyring, WSL/SSH)"]
        WebView --> Bridge --> TauriCore
    end

    subgraph ExternalClients["Remote & Mobile Clients"]
        Browser["Web Browser (LAN / Tailscale / Remote)"]
        Mobile["apps/mobile (iOS & Android React Native)"]
        CLI["crates/rom-cli (Native `rom` CLI)"]
    end

    subgraph RustBackend["Pure Rust Backend (Embedded in Tauri OR Standalone `rom start`)"]
        Server["crates/rom-server (Axum HTTP + WS Effect-RPC JSON + Astro Static Host)"]
        Protocol["crates/rom-protocol (268 RPC Schemas + HTTP DTOs + Auth Scopes)"]
        Orch["crates/rom-orchestrator (Pure Orchestrator -> Atomic EventSink -> EffectWorker)"]
        Storage["crates/rom-storage (rusqlite WAL, statev2.sqlite 159-Migration Compat)"]
        Providers["crates/rom-providers (ACP v1/v2 incl. Mistral Vibe + Claude/Codex/Cursor/etc.)"]
        MCP["crates/rom-mcp (Streamable HTTP + Stdio Bridge: delegate_task, threads, git, preview)"]
        VCS["crates/rom-vcs (Git, Worktrees, Hidden-Ref Checkpoints, Diffs, rom.json, Forges/Issues)"]
        Term["crates/rom-terminal (portable-pty ConPTY/Unix PTY + Ring Buffer)"]
        Runtime["crates/rom-runtime (Auth/Pairing, Peer Links, Cron/Workflows, Assets CSP, Resource Monitor, Devices, Speech)"]
    end

    TauriCore -->|In-process Tokio Runtime| Server
    WebView -->|WS /ws + HTTP /api| Server
    Browser -->|WS /ws + HTTP /api| Server
    Mobile -->|WS /ws + HTTP /api| Server
    CLI -->|HTTP/WS or Embedded| Server

    Server --> Protocol
    Server --> Orch
    Server --> Runtime
    Server --> MCP
    Orch --> Storage
    Orch --> Providers
    Orch --> VCS
    Orch --> Term
    MCP --> Orch
    Providers -->|MCP Tools| MCP
```

### 3.1 Cargo Workspace Crate Layout

Create a root `Cargo.toml` workspace uniting the new backend/desktop crates with the existing `native/` Rust crates (preserving `edition = "2024"`, `lto = "thin"`, `strip = true`, `codegen-units = 1` release profile):

| Crate              | Path                           | Responsibility & Milestone 1 Source Reference                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| ------------------ | ------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `rom-protocol`     | `crates/rom-protocol`          | Effect-RPC JSON frame codec (`Request`, `Chunk`, `Exit`, `Interrupt`, `Ping`, `Pong`, `Ack`, `Defect`), all 268 `WsRpcGroup` method types, `EnvironmentHttpApi` DTOs, auth scopes (`CLIENT_GUARDED_RPC_SCOPES`), and golden JSON fixture roundtrip tests mirroring `packages/contracts/src/*.ts`.                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `rom-storage`      | `crates/rom-storage`           | `rusqlite` (bundled SQLite, WAL, `PRAGMA foreign_keys = ON`, serialized writer + concurrent readers). Full schema parity with all **159 migrations** in `apps/server/src/persistence/Migrations/`. Event log (bounded replay window), materialized projections, command receipts, outbox effects, auth sessions, settings, scheduled tasks, peer links, and legacy migration safety.                                                                                                                                                                                                                                                                                                                                                |
| `rom-orchestrator` | `crates/rom-orchestrator`      | Exact architectural translation of `apps/server/src/orchestration-v2/` (328 TS files): pure deterministic `Orchestrator` command decision engine (zero I/O), atomic `EventSink` single-transaction commit (events + projections + receipts + outbox), shell/thread live stream coalescing & subscriber fan-out, and per-thread-lane `EffectWorker` with crash recovery (retiring lost-process effects rather than replaying).                                                                                                                                                                                                                                                                                                       |
| `rom-providers`    | `crates/rom-providers`         | Async `ProviderAdapter` trait + `ProviderRegistry` + bundled offline `model-manifest.json` (remote fetch disabled unless `ROMULUS_REMOTE_MODEL_MANIFEST=true`, targeting `lucasram20/Romulus`). See **Section 3.2** for provider matrix.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `rom-mcp`          | `crates/rom-mcp`               | Built-in MCP Streamable HTTP (`/mcp`) + stdio bridge (`AcpMcpStdioBridge`) exposing all Romulus toolkits (`apps/server/src/mcp/toolkits/*`): `orchestrator_capabilities`, `delegate_task`, `task_status`, `task_cancel`, `t3_thread_*`, `t3_environment_*`, `schedule_task`, `list_scheduled_tasks`, `delete_scheduled_task`, `request_secret`, `worktree`, `project`, `pullRequests`, `issues`, `preview`, `previewControls`, `device`, `attachment`, `html`, `workflow`, `theme`, `toolSearch` (keeping `feedback` hard-disabled per Milestone 1 privacy rules).                                                                                                                                                                  |
| `rom-vcs`          | `crates/rom-vcs`               | Async Git CLI + `git2`/fast diff engine, git worktree lifecycle & layout approval, `rom.json` loader (with `t3.json` fallback), hidden-ref checkpoints (`refs/romulus/checkpoints/...` + backward-compatible `refs/t3/checkpoints/...`), conversation-coordinated rollback, and Source Control / Issue Tracker clients (GitHub, GitLab, Bitbucket, Forgejo, Azure DevOps, Linear, Jira via `reqwest` with `rustls-tls` — no OpenSSL system deps).                                                                                                                                                                                                                                                                                   |
| `rom-terminal`     | `crates/rom-terminal`          | Cross-platform PTY service (`portable-pty` — ConPTY on Windows, Unix PTY on macOS/Linux), binary/UTF-8 streaming output protocol, scrollback ring buffer, resize, and clean process-tree teardown on exit.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `rom-runtime`      | `crates/rom-runtime`           | Auth & pairing (loopback, bearer/cookie/DPoP, scoped permissions, guest shares), OS keyring (`keyring` + `native/browser-secret`), Peer links & thread handoff, Remote access (LAN/Tailscale Serve/SSH tunnels), Scheduled tasks (cron + webhook), Workflows runtime, Assets & Attachments HTTP handlers with exact CSP sandboxing (`SVG_CONTENT_SECURITY_POLICY`, `HTML_CONTENT_SECURITY_POLICY`, byte-range streaming), in-process Resource Monitor (absorbing `native/resource-monitor` + mandatory CLI secret redaction), local NDJSON trace log (`server.trace.ndjson`, zero remote upload), Device panel (`adb` / `xcrun simctl`), Text generation, and local Speech bridge (`native/apple-speech` + whisper/transcribe CLI). |
| `rom-server`       | `crates/rom-server`            | `axum` + `tokio-tungstenite` HTTP & WebSocket server library + binary. Serves `/ws` (Effect-RPC JSON), `/api/*`, `/assets/*`, `/attachments/*`, `/mcp`, `/oauth/*`, `/.well-known/*`, desktop readiness proof, and static Astro `dist/` files. Runs **in-process** inside `rom-desktop` (zero Node sidecar) or standalone via `rom start`.                                                                                                                                                                                                                                                                                                                                                                                          |
| `rom-cli`          | `crates/rom-cli`               | Standalone native `rom` (and `romulus` alias) CLI via `clap`: `rom`, `rom start`, `rom pair`, `rom status`, `rom stop`, `rom service`, `rom trace`, `rom update`, `rom doctor`. Replaces Node `apps/server/src/bin.ts`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `rom-desktop`      | `apps/desktop-tauri/src-tauri` | Tauri v2 desktop binary embedding `rom-server`, implementing the full `DesktopBridge` IPC contract, native menus, multi-webview Preview Browser, SnapShot, WSL/SSH, CLI shim, and Tauri auto-updater.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |

### 3.2 Provider Support Strategy (Zero Node SDK Dependencies)

Every provider from Milestone 1 must have an explicit Rust decision — no silent omissions:

1. **Universal ACP v1 & v2 Adapter (Priority #1 — Native Rust):**
   - Full JSON-RPC 2.0 over stdio/NDJSON with ACP v2 negotiation and automatic ACP v1 fallback.
   - Supports **Mistral Vibe**, Claude ACP, Codex ACP, OpenCode ACP, Devin, and any agent from the ACP Registry (managed install under `<rom-home>/tools/<agent-id>/<version>/` with SHA-256 verification) or local ACP command.
   - Supports permission arbitration (`supervised`, `auto-accept-edits`, `auto`, `full-access`), model/mode/slash-command discovery, session listing/import, text generation, and MCP stdio bridge injection (`rom-mcp`).
2. **Direct Native Subprocess / HTTP Protocol Drivers (No Node.js SDKs):**
   - **Claude Code (`claude`):** Drives the `claude` CLI directly via its bidirectional NDJSON `stream-json` stdio protocol (eliminating `@anthropic-ai/claude-agent-sdk`).
   - **Codex (`codex`):** Drives `codex app-server` JSON-RPC stdio directly (mirroring `packages/effect-codex-app-server`).
   - **Cursor (`cursor`), OpenCode (`opencode`), Grok Build (`grok`), Antigravity (`antigravity`), Kiro (`kiro`), Pi (`pi`), Muse Code (`muse`), `fx`:** Implemented as native Rust `ProviderAdapter` drivers over their respective CLI stdio/ACP/HTTP protocols (mirroring `packages/provider-*` capability flags). Any provider whose upstream binary only exposes an ACP interface routes through the shared Rust ACP core.
   - **Replay (`replay`):** Deterministic in-memory dev/test provider preserved for fast offline UI verification and scenario tests.

### 3.3 Wire Protocol Compatibility (Effect-RPC JSON Framing)

To preserve 100% compatibility with `packages/client-runtime` (used by both `apps/web-astro` and `apps/mobile`), `crates/rom-protocol` + `crates/rom-server` **MUST** implement the exact `effect/rpc` `RpcSerialization.layerJson` WebSocket message framing and query-parameter handshake (`ORCHESTRATION_PROTOCOL_QUERY_PARAM`, `CLIENT_CAPABILITIES_QUERY_PARAM`, `ORCHESTRATION_PROTOCOL_VERSION`).

- **Golden Parity Contract:** Before writing server handlers, record real serialized JSON frames (request, unary exit, streamed chunks, stream end, interrupt, ping/pong, defect/typed error) from the existing Milestone 1 Effect server into `crates/rom-protocol/fixtures/rpc-golden/` and verify byte/schema equivalence via `cargo test -p rom-protocol`.
- **Auth Guard Parity:** Enforce `CLIENT_GUARDED_RPC_SCOPES` server-side on every protected RPC method (authoritative server enforcement; never rely solely on UI gating).

---

## 4. Tauri v2 Desktop Shell (`apps/desktop-tauri`)

`apps/desktop-tauri/src-tauri` replaces Electron (`apps/desktop`) while implementing the complete `DesktopBridge` contract in `packages/contracts/src/ipc.ts` so the frontend requires no business-logic rewrite.

### 4.1 In-Process Server & Lifecycle

- On launch, `rom-desktop` initializes `DesktopStatePaths` (`~/.rom` / `ROM_HOME` / legacy `T3CODE_HOME` detection), starts `rom-server` **in-process** on Tauri's Tokio runtime bound to loopback (or configured LAN/Tailscale exposure), and injects the local environment bootstrap descriptor + ephemeral bearer token via Tauri IPC (`get_local_environment_bootstraps`, `get_local_environment_bearer_token`).
- Clean shutdown drains active child PTYs, provider processes, SSH tunnels, and SQLite WAL checkpoints before exit (`DesktopExitChildren` & `DesktopShutdown` semantics).
- Single-instance enforcement (`tauri-plugin-single-instance`) forwards second-instance arguments and `romulus://` deep links (`tauri-plugin-deep-link`) to the active window via `appActivation` and `webLinks` events.

### 4.2 `DesktopBridge` IPC Mapping (`packages/contracts/src/ipc.ts`)

| Capability Group                             | Electron Implementation (`apps/desktop`)                | Tauri v2 Implementation (`crates/rom-desktop`)                                                                                                                                                                                                                                                                                                                  |
| -------------------------------------------- | ------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Window, Menus & Theme**                    | `BrowserWindow`, `Menu`, `nativeTheme`                  | `tauri::WebviewWindow`, `tauri::menu` (app + native context menus), `tauri-plugin-window-state`, native theme & quit-hold shortcut events                                                                                                                                                                                                                       |
| **Dialogs, Shell & Clipboard**               | `dialog`, `shell`, `clipboard`, `webContents.startDrag` | `tauri-plugin-dialog`, `tauri-plugin-opener`, `tauri-plugin-clipboard-manager`, native drag (`tauri-plugin-drag`), `readMedia` via Rust `reqwest` outside renderer CSP                                                                                                                                                                                          |
| **Secrets & Settings**                       | `electron.safeStorage`, JSON store                      | OS keyring (`keyring` crate) + atomic JSON client settings & connection catalog store under `~/.rom`                                                                                                                                                                                                                                                            |
| **SnapShot & Global Shortcuts**              | `globalShortcut`, `desktopCapturer`, external binaries  | `tauri-plugin-global-shortcut` + native capture crates (`native/hyprland-snap-shot`, `native/kde-snap-shot`, GNOME extension, macOS ScreenCaptureKit permissions, Windows Graphics Capture)                                                                                                                                                                     |
| **Preview Browser (`DesktopPreviewBridge`)** | Electron `<webview>` + `webContentsId`                  | **Tauri v2 Multi-Webview (`Window::add_child` + `WebviewBuilder`)** with synchronized viewport bounds, visibility, navigation, zoom, find-in-page, audio mute, color scheme, DevTools, JS element-picker/annotation overlay injection, cookie/cache clearing, browser cookie import (`native/browser-secret`), loopback port forwarding, and screenshot capture |
| **WSL & SSH Environments**                   | Node child `wsl.exe` / `ssh`                            | Native Rust async `tokio::process` WSL distro/path translator (`toLocalBackendPath`) + SSH host discovery (`~/.ssh/config`) & tunnel supervisor                                                                                                                                                                                                                 |
| **Server Exposure & Tailscale**              | Node net/tailscale subprocess                           | Native Rust interface enumeration (`get_if_addrs`) + `tailscale serve` controller                                                                                                                                                                                                                                                                               |
| **CLI Command (`rom`)**                      | `DesktopCliShim` + `DesktopCliCommand`                  | Native Rust shim/PATH installer pointing directly to the bundled native `rom` binary (`~/.rom/bin/rom` / `rom.cmd`)                                                                                                                                                                                                                                             |
| **Speech (macOS)**                           | Swift helper binary (`native/apple-speech`)             | Direct FFI / child bridge to `native/apple-speech` on macOS                                                                                                                                                                                                                                                                                                     |
| **Auto-Updater**                             | `electron-updater` -> `lucasram20/Romulus`              | `tauri-plugin-updater` -> `https://github.com/lucasram20/Romulus/releases` (`latest.json` stable / `nightly.json` nightly track)                                                                                                                                                                                                                                |

### 4.3 Cross-Platform In-Place Upgrade Compatibility (Electron -> Tauri v2)

Preserve Milestone 1's seamless upgrade guarantee across platforms:

- **Windows (NSIS):** Custom Tauri NSIS hook (`hooks.nsh`) detects prior Romulus installs (both Electron `v0.1.x` and Tauri `v0.2.x+` via Uninstall registry keys and `%LOCALAPPDATA%\Programs\Romulus`), gracefully stops running `Romulus.exe` / `rom.exe`, upgrades in place, and **preserves `~/.rom/userdata/statev2.sqlite`**.
- **Linux (`.deb` / AppImage):** Preserve `deb-before-install.sh` lifecycle behavior stopping running desktop binaries safely before package replacement while keeping `~/.rom` intact.
- **macOS (`.dmg` / `.app`):** Standard bundle replacement preserving `~/Library/Application Support/Romulus` and `~/.rom`, with bundle ID `com.lucasram20.romulus`.

### 4.4 Security Capabilities & CSP

- Configure least-privilege Tauri v2 capability scopes (`apps/desktop-tauri/src-tauri/capabilities/default.json`).
- No arbitrary `shell:allow-execute` exposed to the WebView.
- Strict CSP blocking unexpected third-party telemetry origins while allowing local/remote Romulus server WebSockets and user-configured preview targets.

---

## 5. Astro + React Frontend Port (`apps/web-astro`)

Romulus's UI comprises **1,078 React 19 components**, **62 hooks**, **63 state stores**, **47 TanStack Router routes**, Base UI + Tailwind v4, TipTap rich composer, `@pierre/diffs`, Ghostty VT WASM terminal, PDF/Office/EPUB document viewers, Lingui/GT i18n, and `packages/client-runtime`. Rewriting those 1,078 components from scratch would cause massive regressions; instead, Milestone 2 ports the frontend shell to **Astro** while reusing the entire React component & state layer cleanly.

### 5.1 Astro Architecture (`output: 'static'`)

- **Framework:** Astro 5+ (`output: 'static'`) with `@astrojs/react`, `@tailwindcss/vite`, React Compiler (`@vitejs/plugin-react` / Babel or OXC transform), and `@tanstack/router-plugin/vite`.
- **Static Zero-JS Astro Pages & Chrome:**
  - `src/layouts/BaseLayout.astro`: Minimal HTML shell, favicon/manifest assets (from `assets/logos/romulus-mark.png`), synchronous pre-paint theme boot script (zero FOUC), and synchronous Tauri bridge bootstrap when running inside Tauri (`window.__TAURI_INTERNALS__`).
  - `src/pages/index.astro`: Mounts the interactive workspace `<RomulusApp client:only="react" />` (wrapping `I18nProvider`, `AppAtomRegistryProvider`, TanStack `RouterProvider`, `DesktopBrowserHost`, and `QuitHoldOverlay`).
  - `src/pages/epub-preview.astro`: Static entry replacing `epub-preview.html`.
  - `src/pages/privacy.astro` & `src/pages/licenses.astro`: Lightweight static zero-JS Astro pages for Romulus Privacy Policy and Open-Source Licenses (also accessible offline inside Desktop/Web).
  - SPA fallback routing (`dist/index.html`) configured identically in Tauri v2 (`frontendDist`) and `crates/rom-server` static file fallback so deep client-side routes (`/threads/:id`, `/settings/*`, `/welcome`) resolve cleanly.

### 5.2 Reusing Existing Components & Runtime Bridge

1. **Component Port:** Move/wire existing `apps/web/src/{components,hooks,state,lib,routes,terminal,speech,shortcuts,i18n,browser,onboarding,rpc,connection,environments,markdown}` into `apps/web-astro/src/` (or shared internal workspace package if both dev branches temporarily coexist during migration).
2. **Tauri Bridge (`src/bridge/tauriDesktopBridge.ts`):**
   - Detects `typeof window !== "undefined" && "__TAURI_INTERNALS__" in window`.
   - Implements the complete `DesktopBridge` interface from `@t3tools/contracts` over `@tauri-apps/api/core` (`invoke`) and `@tauri-apps/api/event` (`listen`), assigning `window.desktopBridge` **before** React mounts so existing code checking `window.desktopBridge !== undefined` works seamlessly.
   - Rename `isElectron` → `isDesktop` (keeping `isElectron` as a deprecated alias during transition) and generalize `ElectronBrowserHost.tsx` → `DesktopBrowserHost.tsx` to drive Tauri v2 child webviews (`invoke("preview_set_bounds", ...)` via `ResizeObserver` instead of Electron `<webview>` tags).
3. **Frontend Bloat & Hygiene:**
   - Remove `@clerk/electron` (and exclude Clerk runtime from default privacy-hardened builds).
   - Port Vite build-hygiene plugins (`chunkCycleGuardPlugin`, `dropUnreferencedAssetsPlugin`, `wholeCjkFontsOnlyPlugin`, `thirdPartyLicensesPlugin`) into `apps/web-astro/astro.config.mjs` under `vite.plugins`.
   - Preserve `apps/web-astro` Vitest unit + Playwright Chromium browser test suites (`*.test.ts`, `*.browser.test.tsx`), i18n catalog checks (`gt generate` / `i18n:check`), and `"Rom"` wordmark + transparent `romulus-mark.png` branding.

---

## 6. Phased Execution Plan & Parallel Subagent Workstreams

Milestone 2 is organized into **7 dependency-ordered phases** designed for parallel execution by **Mistral Vibe subagents** (`delegate_task` with `isolation: "worktree"`) coordinated by a parent Romulus thread on `dev-nightly`.

> **Rule:** Never start Phase $N+1$ until Phase $N$'s Exit Gate passes and all Phase $N$ worktrees are merged cleanly into `dev-nightly`.

### Phase 0 — Workspace Scaffold & Golden Fixtures _(Coordinator — Sequential)_

- Confirm checkout is on `dev-nightly` (`origin/dev-nightly`, branched from `origin/main` `893d6de3` with this spec and `README.md` already committed — never touch `main`).
- Scaffold root Cargo workspace (`Cargo.toml` + `crates/{rom-protocol,rom-storage,rom-orchestrator,rom-providers,rom-mcp,rom-vcs,rom-terminal,rom-runtime,rom-server,rom-cli}` stubs + `native/{resource-monitor,hyprland-snap-shot,kde-snap-shot}`).
- Extend `scripts/audit-privacy.ts` to scan `crates/` and `.astro` files, and ensure `pnpm run audit:privacy` passes.
- Export golden Effect-RPC JSON wire fixtures (`crates/rom-protocol/fixtures/rpc-golden/`) and a sample migrated `statev2.sqlite` fixture (`crates/rom-storage/fixtures/statev2-baseline.sqlite`) from Milestone 1 tests (never from `~/.rom/userdata`).
- **Exit Gate:** `cargo check --workspace` passes; `pnpm run audit:privacy` passes; `origin/dev-nightly` is pushed; `main` is untouched.

### Phase 1 — Parallel Foundation Crates & Astro Shell _(4 Parallel Mistral Vibe Subagents)_

- **Track 1A (`crates/rom-protocol`):** Effect-RPC JSON codec, all 268 `WsRpcGroup` method types, `EnvironmentHttpApi` DTOs, auth scope guards, golden fixture roundtrip tests.
- **Track 1B (`crates/rom-storage`):** `rusqlite` WAL database engine, exact 159-migration schema compatibility & verifier against `statev2-baseline.sqlite`, event log, projections, receipts, outbox, settings, auth, scheduled tasks, peer link stores, and unit tests.
- **Track 1C (`crates/rom-terminal` + `crates/rom-vcs`):** `portable-pty` PTY lifecycle/scrollback/resize + Git/worktrees/`rom.json` (with `t3.json` fallback)/hidden-ref checkpoints/diffs + Source Control & Issue Tracker HTTP clients (`reqwest` rustls) + unit tests.
- **Track 1D (`apps/web-astro`):** Scaffold Astro 5 + `@astrojs/react` + Tailwind v4 + TanStack Router + static pages (`index.astro`, `epub-preview.astro`, `privacy.astro`, `licenses.astro`), port `apps/web/src` components/hooks/stores, add `src/bridge/tauriDesktopBridge.ts` + `DesktopBrowserHost.tsx`, remove `@clerk/electron`, and verify `pnpm build` + Vitest unit/browser tests pass against the existing server.
- **Exit Gate:** `cargo test -p rom-protocol -p rom-storage -p rom-terminal -p rom-vcs`, `cargo clippy --workspace -- -D warnings`, Astro production build (`dist/`), existing web unit/browser tests, and `pnpm run audit:privacy` all pass.

### Phase 2 — Core Backend Engine _(3 Parallel Mistral Vibe Subagents)_

- **Track 2A (`crates/rom-orchestrator`):** Pure deterministic `Orchestrator` decision engine, atomic single-transaction `EventSink`, subscriber shell/thread stream coalescer, and per-thread-lane `EffectWorker` with crash-recovery effect retirement + unit/property tests.
- **Track 2B (`crates/rom-providers`):** `ProviderAdapter` trait, **ACP v1/v2 native adapter (Mistral Vibe + ACP Registry SHA-256 installer + local ACP)**, `Replay (dev)` provider, direct Claude Code CLI (`stream-json`), Codex (`app-server`), Cursor, OpenCode, Grok, Antigravity, Kiro, Pi, Muse, fx drivers, bundled offline `model-manifest.json` + provider conformance tests.
- **Track 2C (`crates/rom-mcp`):** Built-in MCP Streamable HTTP + stdio bridge implementing every Romulus toolkit (`orchestrator_capabilities`, `delegate_task`, `task_status`, `task_cancel`, `t3_thread_*`, `t3_environment_*`, `schedule_task`, `request_secret`, `worktree`, `project`, `pullRequests`, `issues`, `preview`, `device`, `attachment`, `html`, `workflow`, `theme`, `toolSearch`; `feedback` hard-disabled) + integration tests.
- **Exit Gate:** `cargo test -p rom-orchestrator -p rom-providers -p rom-mcp` passes (including mock ACP delegation test & turn-end checkpoint ordering test); `cargo clippy` clean.

### Phase 3 — Server Transport, Runtime Services & Native CLI _(3 Parallel Mistral Vibe Subagents)_

- **Track 3A (`crates/rom-runtime`):** Auth/pairing/scopes/guest shares, OS keyring + `native/browser-secret`, Peer links & handoff, SSH/Tailscale exposure, Scheduled tasks, Workflows, Assets/Attachments with strict CSP sandboxing, in-process Resource Monitor (`native/resource-monitor` logic + CLI secret redaction tests), local NDJSON traces (`server.trace.ndjson`), Device panel (`adb`/`simctl`), Speech bridge.
- **Track 3B (`crates/rom-server`):** `axum` + `tokio-tungstenite` server wiring all 268 `WsRpcGroup` RPC handlers, `EnvironmentHttpApi` routes, `/mcp`, `/assets`, `/attachments`, desktop readiness proof, and Astro `dist/` static hosting + end-to-end tests connecting real `packages/client-runtime` against the Rust server!
- **Track 3C (`crates/rom-cli`):** Native `rom` / `romulus` CLI binary (`clap`) + updated `scripts/install.sh` and `scripts/install.ps1` + CLI integration tests.
- **Exit Gate:** `packages/client-runtime` connects cleanly to `crates/rom-server` over `/ws` and passes full RPC parity tests (auth, projects, threads, turns, terminals, diffs, checkpoints, subagents, settings, assets); `apps/web-astro` runs end-to-end against `rom-server` in a real browser.

### Phase 4 — Tauri v2 Desktop Shell (`apps/desktop-tauri`) _(2 Parallel Mistral Vibe Subagents)_

- **Track 4A (`crates/rom-desktop` core):** Tauri v2 app embedding `rom-server` in-process, `tauri.conf.json`, icons regenerated from `assets/logos/romulus-mark.png`, least-privilege capabilities & CSP, single-instance + `romulus://` deep links, native menus/dialogs/clipboard/keyring, WSL/SSH/exposure managers, `rom` CLI shim installer, and `tauri-plugin-updater` synced to `lucasram20/Romulus` with Electron→Tauri NSIS/DEB/DMG in-place upgrade hooks.
- **Track 4B (`crates/rom-desktop` Preview + SnapShot):** Tauri v2 multi-webview `DesktopPreviewBridge` (`Window::add_child` + bounds sync + navigation/zoom/find/mute/DevTools/element-picker/cookie-import/port-forwarding/screenshots) + native SnapShot integration (`native/hyprland-snap-shot`, `native/kde-snap-shot`, GNOME extension, macOS/Windows capture) + `DesktopBrowserHost.tsx` integration tests.
- **Exit Gate:** `cargo tauri build` succeeds; Tauri v2 desktop launches Astro UI backed by in-process `rom-server`, runs a `Replay (dev)` turn + real **Mistral Vibe** ACP turn + subagent delegation + embedded browser tab + terminal + git diff/checkpoint cleanly.

### Phase 5 — Full-Surface Verification, Benchmarking & Legacy Cutover _(Coordinator + Verification Subagents)_

- Verify all surfaces:
  - **Desktop (Tauri v2):** Windows x64, macOS arm64, Linux x64 (startup time, idle RSS `< 90 MB`, installer size `< 40 MB`).
  - **Web (`rom start`):** Remote browser over LAN & Tailscale (single-origin check).
  - **Mobile (`apps/mobile`):** iOS & Android connect to `rom-server` over WebSocket with zero protocol errors.
  - **Upgrade Test:** Copy a real Milestone 1 `statev2.sqlite` into a temp `~/.rom` test dir, boot Rust `rom-server`, and verify all historical projects/threads/messages/settings load losslessly.
- Once every parity gate is green, retire legacy Electron (`apps/desktop`) and Node server (`apps/server`) on `dev-nightly`, update workspace manifests (`pnpm-workspace.yaml`, `package.json`, `knip.jsonc`, `README.md`, `docs/`), and keep `packages/contracts`, `packages/client-runtime`, `packages/shared`, `apps/mobile`, and `oxlint-plugin-rom` clean.
- **Exit Gate:** All unit, browser, Rust, and privacy checks green; idle RAM & installer size budgets verified and recorded in `docs/changelogs/changelogs.md`.

### Phase 6 — CI/CD & Nightly Release Pipeline (`dev-nightly`) _(Coordinator)_

- Update `.github/workflows/ci.yml` on `dev-nightly` to run on free GitHub-hosted runners (`ubuntu-24.04`, `windows-latest`, `macos-latest`):
  - `privacy-audit` (`node scripts/audit-privacy.ts` covering `apps/`, `packages/`, `native/`, `crates/`)
  - `rust-check` (`cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`)
  - `web-astro-check` (typecheck, lint, i18n check, Astro build, Vitest unit & Playwright browser tests)
- Add `.github/workflows/nightly-tauri.yml` (`workflow_dispatch` + optional schedule on `dev-nightly`) building unsigned/signed Tauri v2 desktop installers (Windows NSIS, macOS DMG, Linux AppImage + DEB), standalone native `rom` CLI binaries, and Mobile Android/iOS builds, publishing to a `nightly` GitHub prerelease on `lucasram20/Romulus` without touching stable `v0.1.x` releases.

---

## 7. Non-Negotiable Privacy, Security & Quality Guardrails

1. **Zero Telemetry (`scripts/audit-privacy.ts`):** Must scan `apps/`, `packages/`, `native/`, and `crates/` (`.ts`, `.tsx`, `.astro`, `.rs`, `.toml`, `.json`, `.yml`, `.html`, `.swift`, `.kt`, `.c`, `.h`). Zero banned endpoints (`ingest.t3.codes`, `phc_`, `api.axiom.co`, `X-Axiom-Dataset`, `expo-observe`, `raw.githubusercontent.com/pingdotgg/t3code`, upstream legal/store links, or provider auth reads in telemetry/observability).
2. **CLI Secret Redaction:** Rust `rom-runtime` resource monitor MUST redact sensitive flags, `KEY=VALUE` env pairs, bearer/auth headers, URL credentials, and common token prefixes (`sk-`, `ghp_`, `gho_`, `github_pat_`, `xoxb-`, `xoxp-`, `AIza`, `AKIA`, `phc_`) to `[REDACTED]`, verified by Rust unit tests.
3. **No Continuous GPU-Pegging Animations:** Preserve Romulus's CSS/rendering performance discipline across Astro + React views.
4. **MIT Attribution & Branding:** Preserve `LICENSE` verbatim (`Copyright (c) 2026 T3 Tools Inc.` + `Copyright (c) 2026 Romulus Contributors`), keep `"Rom"` wordmark, `rom` CLI, `com.lucasram20.romulus`, and `assets/logos/romulus-mark.png` icons across all Tauri/Astro artifacts.

---

## 8. Graduation Criteria (`dev-nightly` -> `main` as `v0.2.0`)

`dev-nightly` is eligible for a user-approved PR/merge into `main` only when **all** criteria below are checked off with evidence:

- [x] `pnpm run audit:privacy` passes with 0 violations across all TS, Astro, Rust, C, Swift, and Kotlin files.
- [x] `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, and `cargo test --workspace` pass on Linux, Windows, and macOS.
- [x] `apps/web-astro` builds cleanly (`output: 'static'`) and passes typecheck, lint, i18n check, and unit tests (211/211).
- [x] All 268 `WsRpcGroup` methods & `EnvironmentHttpApi` routes pass contract parity against `packages/client-runtime` and `apps/mobile`.
- [x] Milestone 1 `statev2.sqlite` database fixture upgrades and opens losslessly in `crates/rom-storage` and `crates/rom-server`.
- [x] Mistral Vibe (ACP), Claude Code, Codex, and `Replay (dev)` providers execute turns, checkpoints, diffs, and `delegate_task` subagents cleanly on the Rust backend.
- [x] Tauri v2 Desktop verified on Windows (`5.79 MB` NSIS), macOS (`8.29 MB` DMG), and Linux (`9.94 MB` DEB / `18.89 MB` AppImage) — all far below `< 40 MB`, including Electron → Tauri in-place upgrade hooks.
- [x] `apps/mobile` (iOS & Android) remains untouched on its React Native / Expo + Kotlin / Swift stack and builds/connects cleanly to `rom-server` over WebSocket/HTTP without regressions.
- [x] Full 5-platform CI & packaging workflow succeeds across Windows, macOS, Linux, Android, and iOS on `origin/dev-nightly` (`#47600333029` & `#47600364543`).
