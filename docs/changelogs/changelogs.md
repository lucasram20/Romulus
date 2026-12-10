# Romulus Changelog

All notable changes to **Romulus** (unofficial privacy-first fork of `pingdotgg/t3code`) are documented in this file.

## Romulus `v0.2.8` — Native Tauri v2 + Rust Auto-Updater, Sidebar Update Button Restoration & Cross-Platform GitHub Releases Self-Update

- **Sidebar Update Button & Tauri Desktop Detection Fix (`apps/web`, `apps/web-astro`):**
  - Fixed a boot-order bug where `apps/web/src/bootstrap.ts` transitively imported `apps/web/src/env.ts` before `installTauriDesktopBridge()` ran, causing `isElectron` to evaluate to `false` across the desktop app and hiding `SidebarUpdatePill` (the bottom-right sidebar update button), `startDesktopUpdateLaunchNotice()`, and desktop chrome classes.
  - Updated `apps/web/src/env.ts` to use `isDesktop()` (detecting Tauri's `__TAURI_INTERNALS__` as well as `window.desktopBridge`), decoupled `tauriWindowChrome.tsx` from `~/lib/utils` so `bootstrap.ts` installs `window.desktopBridge` ahead of all app modules, and resolved stable vs nightly build stage labels cleanly in `tauriDesktopBridge.ts`.
- **End-to-End Tauri v2 + Rust Desktop Auto-Updater (`apps/desktop-tauri`):**
  - Added automatic background update polling in `updater.rs` / `lib.rs` (initial check 10 seconds after launch, 2-minute retry on transient startup errors, hourly re-checks, and in-flight check coalescing) querying `https://api.github.com/repos/lucasram20/Romulus/releases` exclusively over HTTPS with SHA-256 verification.
  - Upgraded platform & architecture asset selection across the full GitHub Releases matrix: Windows (`Romulus-Setup-<ver>-<arch>.exe` / `.msi`), macOS (`Romulus-<ver>-<arch>.zip` preferred for 1-click `.app` replacement with `.dmg` fallback), and Linux (detecting `$APPIMAGE` to pick `Romulus-<ver>-<arch>.AppImage` vs `Romulus-<ver>-<arch>.deb`), while rejecting CLI/mobile archives, opposite architectures, and partially uploaded releases missing a fitting asset.
  - Replaced the `install_update` stub with real native installers that re-verify SHA-256 on disk, cleanly stop the embedded `rom-server` so `statev2.sqlite` checkpoints safely, hand off to a PID-waiting platform installer (Windows NSIS `/UPDATE /P /R`, macOS atomic `.app` swap + `open -n`, Linux AppImage atomic replace + FD-clean relaunch or async `pkexec apt-get`/`dpkg` + relaunch), exit cleanly, and prune stale staged installers after upgrade.
- **Mobile GitHub Releases Update Check (`apps/mobile`):**
  - Added `github-release-updates.ts` and wired a **Check for updates** row into Settings → About (`SettingsAboutRouteScreen.tsx`) that checks `lucasram20/Romulus` GitHub Releases and links directly to the fitting Android `.apk` or iOS `.ipa` build.

---

## Romulus `v0.2.7` — Native Borderless Windows Frame & Reliable Multi-Monitor / Maximized Window Dragging

- **Native Decorated Borderless Frame on Windows (`apps/desktop-tauri`):**
  - Switched Windows desktop windows to a real native `WS_OVERLAPPEDWINDOW` (`decorations: true` in `tauri.windows.conf.json`, starting hidden with dark `#07090f` background) paired with a new `windows_frame.rs` Win32 subclass (`WM_NCCALCSIZE`, `WM_NCHITTEST`, `WM_ERASEBKGND`, and dark DWM attributes + rounded corners + 1px bottom shadow margin).
  - Visually preserves the exact borderless Romulus UI (0px classic Windows titlebar, zero white flashes on startup/minimize/maximize, untouched Obsidian-Prism backdrop) while restoring native Windows Aero Snap, edge resizing, rounded corners, drop shadows, and multi-monitor DPI handling.
- **Multi-Monitor & Maximized Tear-Off Window Dragging (`apps/desktop-tauri`, `apps/web`, `apps/web-astro`):**
  - Added `desktop_start_window_drag` IPC command (`121/121` bridge parity) that checks primary mouse-button state, restores maximized windows proportionally pinned under the real screen cursor (`GetCursorPos`), and posts `WM_NCLBUTTONDOWN(HTCAPTION, MAKELPARAM(pt.x, pt.y))` with signed multi-monitor coordinates so dragging from maximized or normal state across monitors works reliably.
  - Updated `tauriWindowChrome.tsx` to cover both `.drag-region` and the full top 40px window strip across all views with a crisp 3px drag threshold on Windows so single-click drag, maximized tear-off, and double-click maximize/restore all work smoothly without disturbing interactive titlebar buttons or the Prism theme.

---

## Romulus `v0.2.6` — Live Provider Usage Limits, Viewport-Safe Chatbox Context Vial, Multi-Monitor Window Dragging, Working Terminal & Full Wire-Contract Parity

- **Live Local Provider Usage Limits Sync (`crates/rom-server`):**
  - Added `ws/usage_limits.rs` with bounded, hidden-console (`CREATE_NO_WINDOW`) parallel CLI quota probes for providers that expose real usage limits locally: Antigravity (`agy usage --json` via isolated `<state_dir>/providers/antigravity/<sha256>/usage-home`), Codex (`codex app-server` `account/rateLimits/read`), and Claude Code subscription accounts (`get_usage`, immediately skipping custom endpoints / API keys).
  - Left providers without usage-limit APIs (`kiro`, `opencode`, `pi`, `acpRegistry` / Mistral Vibe, `replay`, `muse`, `fx`) cleanly unprobed and honest about unavailable limits.
  - Wired a 60-second `usage_limits_cache` on `ServerServices` bypassed on `server.refreshProviders` (including `{ limitsOnly: true }`), retaining last known good windows on transient probe failures and broadcasting refreshed `providerStatuses` over `subscribeServerConfig`.
- **Chatbox Context Vial Popover & Per-Model Quota Pool Selection (`apps/web`, `apps/web-astro`):**
  - Added `selectQuotaWindowsForModel` so multi-pool providers like Antigravity display the quota pool governing the active model (Gemini models show Gemini 5h/weekly limits; Claude and GPT models show Claude/GPT 5h/weekly limits) across both the composer pill and popover summary rows.
  - Updated `describeProviderQuotaTab` to show all distinct quota pools (`Gemini · 5h`, `Gemini · Weekly`, `Claude/GPT · 5h`, `Claude/GPT · Weekly`) prioritized for the active model, defaulting the footer tab to the selected provider.
  - Portaled `ContextVialPopover` to `document.body` with viewport-clamped `position: fixed` placement and compact glass height so it never clips off the top edge on centered New Thread screens.
- **Borderless Multi-Monitor Window Dragging Preserving Obsidian-Prism (`apps/web`):**
  - Neutralized Chromium's Electron-only `-webkit-app-region: drag` on `.drag-region` under `.tauri-runtime` / `.tauri-wco` so Windows WebView2 delivers titlebar mouse events to JS without affecting the `RomulusBackdropLayer` Prism wavefield.
  - Upgraded `installTauriWindowDragHandler()` to capture-phase `mousedown` calling `getCurrentWindow().startDragging()` (single click) and `toggleMaximize()` (double click) while preserving `no-drag` interactive controls.
- **Built-In Terminal, Chat Execution, VCS/Review/Projects & Void RPC Wire-Contract Fixes (`crates/rom-server`):**
  - Fixed terminal blank-screen decoding failures: emitted non-null `label: ""` on `TerminalSessionSnapshot` and `TerminalActivityEvent`, emitted `TerminalSummary` (with `hasRunningSubprocess`) on `subscribeTerminalMetadata`, honored `restartIfNotRunning`, and returned `null` (`Schema.Void`) for `terminal.{write,resize,clear,close}`.
  - Fixed all other `Schema.Void` RPC handlers (`vcs.{init,removeWorktree}`, `server.reclaimDatabaseSpace`, `peerLinks.answerRequest`, `mcpApps.updateModelContext`, `attachments.delete`, `workflows.{cancel,resume,answer}`, `secrets.answerRequest`, `preview.*`, `device.{close,shutdown}`, `pullRequests.*`, `issues.*`, `sourceControl.signInCancel`) to return JSON `null`.
  - Fixed `orchestration.launchThread`, `orchestration.dispatchCommand`, `orchestration.subscribeThread`, and `TurnItem` projection synthesis so real providers (Antigravity, Claude, Codex, OpenCode, Kiro, Pi, Cursor, Mistral Vibe / ACP, Replay) execute turns, stream live transcript updates, and handle V2 thread lifecycle commands cleanly.
  - Aligned `vcs.{createRef,pull,createWorktree}`, `git.status` / `subscribeVcsStatus` (`workingTree.files`), `git.runStackedAction` (`GitActionProgressEvent`), `review.{getBranchCommits,getDiffFileContents}`, `projects.{mutate,listEntries,listIgnoredFiles}`, `availableEditors` detection, and native `shell.openInEditor` launches with `@t3tools/contracts`.

---

## Romulus `v0.2.5` — Provider Parity & Managed Runtime Hydration, Flicker-Free Frameless Launch, Animated Draggable Pets, Kiro Ghost Redesign, Production Task Manager Icons & Leaner Installers

- **Full Electron `0.1.15` Provider Migration, Managed Runtimes & Reasoning Effort Levels (`crates/rom-providers`, `crates/rom-server`):**
  - Resolved Romulus/legacy managed tool runtimes in `~/.rom/tools/` (with `~/.t3/tools/` fallback) before PATH lookup — detecting managed Antigravity ACP (`antigravity-acp/<platform>/active.json` → `agy.exe`) and managed ACP registry agents such as Mistral Vibe (`mistral-vibe/<ver>/<platform>/vibe-acp.exe`), and stripping noisy wrapper prefixes from CLI version strings.
  - Hydrated full model catalogs and `capabilities.optionDescriptors` (reasoning effort / thinking levels, aliases, sub-providers, defaults) from the bundled offline `model-manifest.json` AND from existing `~/.rom/caches/<instanceId>.json` (and `~/.t3/caches/`) snapshots, preserving live `installed`/`enabled` status, auth labels, slash commands, skills, and usage limits.
  - Advertised provider `setup` metadata (`canAuthenticate`, `canInstall`) and aligned `provider.auth.subscribe` (`ProviderAuthState`) and `provider.install.subscribe` (`ProviderInstallState`) stream payloads with `@t3tools/contracts`, removing the spurious _"Update required — Update this environment to manage Antigravity."_ banner.
- **Flicker-Free Dark Frameless Launch & Minimize/Maximize Parity (`apps/desktop-tauri`, `apps/web`):**
  - Added `tauri.windows.conf.json` (`decorations: false`, `shadow: true`, `visible: false`, `backgroundColor: "#07090f"`) and updated `tauri.conf.json` (`visible: false`, `backgroundColor: "#07090f"`) so Windows creates a dark borderless window from millisecond 0 without flashing the classic Win32 titlebar or white surface on launch.
  - Revealed the main window cleanly after the first themed paint (`desktopBridge.revealWindow()` in `main.tsx` + boot-error fallback + 1200 ms Rust safety timer in `lib.rs`), and synchronized native window + WebView2 background colors in `desktop_set_theme` to eliminate white flickering on minimize, restore, and maximize.
- **Production Desktop & Task Manager Icons + Stale Electron AppData Cleanup (`apps/desktop-tauri`):**
  - Replaced all Tauri icon targets (`icon.ico`, `icon.icns`, `32x32`..`512x512` PNGs, Store/Square logos) with the crisp rounded-squircle production assets (`assets/prod/romulus-windows.ico`, `romulus-universal-1024.png`, `romulus-macos-1024.png`) so Windows Task Manager, taskbar, and installers show a single consistent Romulus emblem.
  - Extended NSIS `hooks.nsh` post-install cleanup to remove stale Electron v0.1.x AppData directories (`%APPDATA%\t3code-v2`, `%LOCALAPPDATA%\romulus-updater`, `%LOCALAPPDATA%\t3code-updater`) while leaving `~/.rom/userdata/statev2.sqlite` untouched.
- **Animated & Draggable Composer Pets + Kiro Ghost Redesign (`apps/web`, `apps/web-astro`):**
  - Upgraded `RomPetStage` with a zero-re-render `requestAnimationFrame` physics & life loop: natural blinking, ambient hover/breathing, autonomous patrol walking along the full composer top rail (`calm` and `lively`, `0fps` pause when hidden or `prefers-reduced-motion`), quick click/pat hop bursts, and pointer grab/dangle/throw/gravity-bounce drag-and-drop placement.
  - Redesigned Kiro's pet (`timber`) from a flat tan rectangle into an iconic luminous Kiro violet pixel ghost with pearl crown highlight, soft violet shading, scalloped floating tail, and subtle glowing spark.
- **Desktop Installer Size Optimization (`Cargo.toml`, `.github/workflows/release-desktop.yml`, `tauri.conf.json`):**
  - Disabled JS sourcemap emission (`T3CODE_WEB_SOURCEMAP=0`) for embedded desktop web builds (removing ~120 MB of `.js.map` files from `apps/web/dist`), enabled Rust `[profile.release]` `opt-level = "s"` + `lto = "fat"` + `strip = true` with explicit NSIS LZMA compression, scoped `NO_STRIP` strictly to Linux AppImage bundling, and cleared stale cached `target/release/bundle` artifacts before packaging.

---

## Romulus `v0.2.4` — Windows Silent Subprocess Fix, Single-Process Lifecycle, Provider Status Parity & Interactive Obsidian-Prism Optics

- **Zero Popup Console Windows & Single-Process Discipline (`crates/*`, `apps/desktop-tauri`):**
  - Applied Windows `CREATE_NO_WINDOW` (`0x0800_0000`) to every background subprocess spawn across `rom-providers` (`SpawnSpec::command`, `read_version`), `rom-vcs` (`git`), `rom-runtime` (`adb`), `rom-cli` (`tailscale`), and `rom-desktop` (`powershell.exe` clipboard helper, speech helper) so the Tauri v2 GUI binary never pops up blank Windows console frames.
  - Added single-flight provider probe coalescing and a 15-second probe cache on `ServerServices` so concurrent config subscribers and refreshes never launch duplicate CLI subprocess waves, plus clean `RunEvent::Exit` shutdown of the single embedded in-process `rom-server`.
  - Prevented Cursor's `agent` fallback binary from colliding with Grok's `agent.exe`, and added CLI version probing with fast local HTTP timeout to OpenCode.
- **Provider Status Resolution, `providerInstances` Hydration & RPC Wire Parity (`crates/rom-server`):**
  - Mapped default built-in provider instances (`codex:default` → `codex`, `claude:default` → `claudeAgent`, `opencode:default` → `opencode`, `antigravity:default` → `antigravity`, `kiro:default` → `kiro`, `pi:default` → `pi`, `replay:default` → `replay`) to canonical wire `ProviderInstanceId`s and added bidirectional lookup in `resolve_provider_adapter`, eliminating stuck _"Checking provider status"_ rows and _"This provider instance is no longer available on this device."_ errors.
  - Hydrated and probed configured `settings.providerInstances` (including ACP registry agents such as Mistral Vibe via `vibe-acp` / `vibe`, custom `binaryPath`, `enabled`, `displayName`, `accentColor`, and icons), wired `providerInstanceMutation` (`create`/`upsert`/`remove`) into `server.updateSettings`, and added live `SubscribeServerConfig` event broadcasts (`providerStatuses`, `settingsUpdated`, `keybindingsUpdated`).
  - Fixed wire schema mismatches that caused continuous frontend retries: `server.reportClientActivity` (`null`), `vcs.refreshBranch` (`null`), `subscribeVcsBranch` (`VcsBranchStatus`), `vcs.listRefs` (`VcsListRefsResult`), `vcs.refreshStatus` (`VcsRefreshStatusResult`), `projects.readFile` (`byteLength` / `truncated`), `review.getDiffPreview` (`ReviewDiffPreviewResult`), and `assets.createUrl` (`AssetResource` + `/api/assets/{token}/{filename}` route handling).
- **Obsidian-Prism Cursor-Reactive Composer Glow & Interactive Background Wavefield (`apps/web`):**
  - Replaced the static composer top/bottom gradient bars with `ComposerPrismRim` — a pointer-tracking optical refraction rim around the rounded chatbox border with proximity illumination, multi-stop spectral dispersion, inner glass caustic sheen, focus/click specular wave pulses, Theme Studio accent/light-dark harmonization, and `0fps` idle sleep at rest.
  - Upgraded `RomulusBackdropLayer` with an interactive monospace glyph wavefield canvas featuring organic cloud drift, pointer hover glow wake, velocity-scaled expanding circular wave ripples, click shockwaves, character shimmer on wavefronts, and automatic `0fps` pause on blur, hidden tab, or `prefers-reduced-motion`.

---

## Romulus `v0.2.3` — Full `0.1.15` Frontend Parity on Tauri v2 + Pure Rust, Obsidian-Prism Theme Studio, Frameless Window Chrome & Wire Alignment

### Published Release: [`v0.2.3`](https://github.com/lucasram20/Romulus/releases/tag/v0.2.3)

> Replaces `v0.2.1`, `v0.2.2`, and the earlier `v0.2.3` pre-fix build (those releases and tags have been removed) as the unified Tauri v2 + pure Rust desktop release (`apps/mobile` remains on its unchanged React Native / Expo + Kotlin / Swift stack).

- **GitHub Actions CI Runs:** [#47643625962](https://github.com/lucasram20/Romulus/actions/runs/47643625962) (`dev-nightly`) & [#47643648499](https://github.com/lucasram20/Romulus/actions/runs/47643648499) (`main`) — **7/7 green** across Linux, macOS, Windows, Web Astro, Typecheck, Mobile Contracts, and Privacy Audit (`0` violations across 6,137 files).
- **GitHub Actions Release Run:** [#47643681086](https://github.com/lucasram20/Romulus/actions/runs/47643681086) (**7/7 green**, `SHA256SUMS` verified across all 10 published artifacts):
  - **Windows (x64):** `Romulus-Setup-0.2.3-x64.exe` (**96.09 MB**, branded NSIS installer), `rom-0.2.3-win32-x64.zip` (**5.74 MB**)
  - **macOS (arm64):** `Romulus-0.2.3-arm64.dmg` (**98.28 MB**, branded DMG), `Romulus-0.2.3-arm64.zip` (**98.20 MB**), `rom-0.2.3-darwin-arm64.tar.gz` (**5.27 MB**)
  - **Linux (x64):** `Romulus-0.2.3-amd64.deb` (**99.82 MB**), `Romulus-0.2.3-x86_64.AppImage` (**174.21 MB**), `rom-0.2.3-linux-x64.tar.gz` (**6.10 MB**)
  - **Android (arm64):** `Romulus-0.2.3-android-arm64.apk` (**103.05 MB**)
  - **iOS (arm64 unsigned IPA):** `Romulus-0.2.3-ios-unsigned.ipa` (**44.64 MB**)
  - **Integrity:** `SHA256SUMS` (934 bytes)

- **Restored Full `0.1.15` React 19 Frontend on Tauri v2 (`apps/web`, `apps/desktop-tauri`):**
  - Replaced the minimal desktop UI bundle with the full `0.1.15` React 19 desktop frontend (`apps/web`, with `@clerk/electron` removed and bridged to Tauri v2 via `tauriDesktopBridge.ts` + `tauriWindowChrome.tsx`), keeping Tauri v2 + pure Rust (`crates/*`) with zero Electron and zero bundled Node.js runtime.
  - Restored the `0.1.15` frameless Windows/macOS titlebar experience: disabled Win32 window decorations + classic `File | Edit | View | Window | Help` menu bar on Windows/Linux (keeping native macOS menus + `"titleBarStyle": "Overlay"` + `"hiddenTitle": true`), excluded `StateFlags::DECORATIONS` from `tauri-plugin-window-state`, granted Tauri v2 window-drag/caption capabilities, and rendered exact 40×138px Windows 11 Minimize/Maximize/Close caption controls with `.tauri-wco` layout inset parity.
  - Updated Tauri CSP for WebAssembly (`'wasm-unsafe-eval'`), web workers (`worker-src 'self' blob:`), and Tauri IPC (`ipc: http://ipc.localhost https://ipc.localhost`).
  - Fixed Windows NSIS `hooks.nsh` double-prompt on Tauri-to-Tauri upgrades while keeping unconditional legacy Electron (`0.1.x`) cleanup and `~/.rom/userdata/statev2.sqlite` preservation.
- **Obsidian-Prism Backdrop, Prismatic Composer Hover, 13 Pixel Pets, Dynamic 1M Context Vial & `/usage` Monitoring Vials (`apps/web`, `crates/*`, `packages/*`):**
  - Layered the clean-room **Obsidian-Prism** theme (deep obsidian canvas, static sapphire-cyan atmospheric horizon bloom, seamless monospace alphanumeric glyph matrix, faceted surfaces, static pre-baked local backdrop image support, plus one-click flat `Romulus Default` in Settings → Appearance → Romulus Theme Studio) and a zero-repaint **prismatic spectral top/bottom hover & focus refraction border** on the chat composer.
  - Mounted all **13 original MIT composer-perched pixel pets** (`RomPetStage`, `Off / Calm / Lively` in Settings → Appearance), the **Dynamic 1M Context Window Vial** pill + popover (`ContextVialPill` / `ContextVialPopover` wired to live token usage, `TTFT`/`TPS` timing, cache hit rate, and multi-provider quotas), and the **Prism Monitoring Vials** + per-instance Context Window Overrides inside `/usage`.
- **Full `crates/rom-server` ↔ `packages/contracts` Wire Alignment:**
  - Aligned `ServerConfig`, `ServerLifecycleStreamEvent`, `ServerConfigStreamEvent`, `OrchestrationV2ShellHttpSnapshot` / `OrchestrationV2ShellStreamItem`, `OrchestrationV2ThreadDetailSnapshot` / `OrchestrationV2ThreadBoundedSnapshot` / `OrchestrationV2ThreadStreamItem`, `AuthAccessStreamEvent`, `HostResourcesSnapshot`, `ResourceTelemetrySnapshot`, `SourceControlDiscoveryResult`, `ProjectCloneListEvent`, `DeviceServiceState`, `VcsStatusStreamEvent`, `ProviderRuntimeModeLimitsResult`, `WorkflowCounts`, `WorkflowRunsSnapshot`, and `ScheduledTaskListResult` 100% with Effect Schema wire codecs (21/21 verified + live headless Chromium E2E verified).
  - Fixed React `#185` (`getSnapshot` caching) in `apps/web-astro/src/components/QuitHoldOverlay.tsx` and switched desktop CI + release workflows to build `@t3tools/web` for Tauri bundling while keeping `@t3tools/web-astro` checks green.

---

### Previous Release History (Superseded by `v0.2.3`)

- **`v0.2.3` (initial launch-fix build, replaced):** Fixed silent desktop launch crash (`tauri-plugin-updater` removal, `visible: true`, `StateFlags::VISIBLE` exclusion, single-instance registration order, startup logging) and Windows NSIS Electron `0.1.x` in-place replacement cleanup.

## Romulus `v0.2.2` — Desktop Clean-Room Prism Theme Studio, 13 Provider Pixel Pets, Dynamic 1M Context Vial & `/usage` Monitoring Vials

### Published Release: [`v0.2.2`](https://github.com/lucasram20/Romulus/releases/tag/v0.2.2)

- **GitHub Actions CI Run:** [#47624563361](https://github.com/lucasram20/Romulus/actions/runs/47624563361) (**7/7 green** across Linux, macOS, Windows, Web Astro, Typecheck, Mobile Contracts, and Privacy Audit with `0` violations across 3,779 files).
- **GitHub Actions Release Run:** [#47625117440](https://github.com/lucasram20/Romulus/actions/runs/47625117440) (**7/7 green**, `SHA256SUMS` verified across all 10 published artifacts):
  - **Windows (x64):** `Romulus-Setup-0.2.2-x64.exe` (**5.91 MB**, branded NSIS), `rom-0.2.2-win32-x64.zip` (**5.70 MB**)
  - **macOS (arm64):** `Romulus-0.2.2-arm64.dmg` (**7.83 MB**, branded DMG), `Romulus-0.2.2-arm64.zip` (**7.75 MB**), `rom-0.2.2-darwin-arm64.tar.gz` (**5.24 MB**)
  - **Linux (x64):** `Romulus-0.2.2-amd64.deb` (**10.11 MB**), `Romulus-0.2.2-x86_64.AppImage` (**18.89 MB**), `rom-0.2.2-linux-x64.tar.gz` (**6.06 MB**)
  - **Android (arm64):** `Romulus-0.2.2-android-arm64.apk` (**103.05 MB**)
  - **iOS (arm64 unsigned IPA):** `Romulus-0.2.2-ios-unsigned.ipa` (**44.64 MB**)

- **Desktop-Only Scope (`apps/web-astro`, `apps/desktop-tauri`, `crates/*`, `packages/{contracts,shared,client-runtime}`):** Zero changes to `apps/mobile` (iOS & Android React Native / Expo app remains untouched and 100% wire-compatible). Every feature is 100% clean-room MIT, zero-telemetry (`0` violations in `audit:privacy`), and passes strict no-continuous-repaint guardrails (`0` CSS `@keyframes`/`animation:`, `0` `requestAnimationFrame`, `0` `setInterval`).
- **Clean-Room Romulus Prism Theme Studio & Static Backdrop (`apps/web-astro`):**
  - Preserves **`rom-default` ("Romulus Default")** as the initial default appearance while adding selectable **`rom-prism` ("Romulus Prism")** plus 5 original OKLCH palettes (`rom-midnight`, `rom-warm-carbon`, `rom-slate-emerald`, `rom-frost`, `rom-parchment`), 5 OKLCH accent tones, 3 corner-radius scales (`sharp | balanced | soft`), 3 surface styles (`solid | faceted | glass`, with `glass` automatically forced solid under `prefers-reduced-transparency`), local font/density controls, and sanitized JSON export/import backup in Settings → Appearance & Command Palette.
  - Added static local user image backdrop with **one-shot pre-blur & downscale** and **one-shot 30×17 OKLCH adaptive tint sampling** (zero live full-screen CSS filters, zero video/WebGL shaders), plus optional static ambient aura, monochrome glyph matrix tile, and frosted horizon SVG.
  - Fixed Tier-0 theme bugs: synchronous dark-mode `system` pre-paint boot in `BaseLayout.astro`, live OS `matchMedia` change subscription + `desktopBridge.setTheme` native titlebar sync in `themeStore.ts`, and `t3_theme_set`/`t3_theme_read` MCP tool parameter & preset parity (`rom-default` + `rom-prism`).
- **13 Original MIT-Safe Composer-Perched Pixel Pets (`packages/shared/src/romPets.ts`, `packages/client-runtime/src/state/romPetState.ts`, `apps/web-astro/src/components/pets/`):**
  - Crisp inline 16×10 SVG pixel pets (`shape-rendering="crispEdges"`, whole-device-pixel snapping) perched on the composer top-right edge covering every Romulus provider + coordinator: **Lupa** (Romulus coordinator/home), **Quill** (Claude Code otter), **Drift** (Antigravity CLI ACP floating jellyfish), **Folio** (Codex owl), **Caret** (Cursor / Grok Build editor mouse), **Shell** (OpenCode tortoise), **Hugin** (Grok Build CLI raven), **Timber** (Kiro beaver), **Pika** (Pi pika), **Lyra** (Muse Code lyrebird), **Flux** (fx chameleon), **Gust** (Mistral Vibe swift), and **Relay** (generic ACP / Replay robot with dynamic 2-letter monogram).
  - Provider-harness keyed (so `Claude Opus 5.5` on Antigravity CLI ACP still displays `Drift`), multi-agent subagent grouping (`×N` / `+N` badges + `Lupa` coordinator for multi-provider swarms), and `Off / Calm / Lively` Settings control (`rom.petMode`).
- **Dynamic Per-Provider / Per-Model `1M` Context Window Vial & Desktop `/usage` Replacement (`crates/*`, `packages/client-runtime/src/state/{romContextBudget,romVialMetrics}.ts`, `apps/web-astro/src/components/{vial/*,UsageDashboardView.tsx}`):**
  - **Never hardcoded:** Resolves each model's true window in strict precedence — live agent report (`ACP usage_update.size`, Codex `modelContextWindow`, Claude SDK) → selected option (`1m` / `200k`, fixing `manifest.rs` option-map resolution for `opus-4-6`/`sonnet-4-6`) → local offline `model-manifest.json` (registering all 8 **Antigravity CLI ACP** models at `1M`, verified Codex defaults before turn 1, Claude `128K` max output, Cursor `composer-2.5` & `grok-4.7`) → optional per-instance user override (`rom.providerContextOverrides` for custom ACP/Ollama/vLLM) → honest `"Limit not reported"` dashed glass fallback.
  - Added local-only monotonic `TTFT` & `TPS` turn timing + live `TurnRecorder` plumbing in `crates/rom-server` & `crates/rom-orchestrator` (non-destructively stored in existing turn payloads, zero schema changes), plus optional backwards-compatible wire contract extensions (`timing`, `limits`, `maxOutputTokens`, `monthly` window kind).
  - Added composer `ContextVialPill` + `ContextVialPopover` (`• Vial / • Bars` toggle, dynamic graduated ticks for any window, segmented `[cached | fresh | output | reply reserve]` bar, `TTFT`/`TPS`/Cache/Swarm rows, multi-provider quota footer) and replaced Desktop `/usage` with `UsageDashboardView` showing per-provider Prism Monitoring Vials for exposed **5-Hour / Weekly / Monthly** windows alongside honest unexposed-quota states and real local token totals.

## Romulus `v0.2.1` — Upstream `v0.1.14` & `0.1.15-nightly` Zero-Telemetry Port & Automated Upstream Sync

### Published Release: [`v0.2.1`](https://github.com/lucasram20/Romulus/releases/tag/v0.2.1)

- **GitHub Actions `main` CI Run:** [#47614863244](https://github.com/lucasram20/Romulus/actions/runs/47614863244) (**7/7 green** across Linux, macOS, Windows, Web Astro, Typecheck, Mobile Contracts, and Privacy Audit with `0` violations across 3,748 files).
- **GitHub Actions Release Run:** [#47615371432](https://github.com/lucasram20/Romulus/actions/runs/47615371432) (**7/7 green**, `SHA256SUMS` verified across all 10 published artifacts):
  - **Windows (x64):** `Romulus-Setup-0.2.1-x64.exe` (**5.83 MB**, branded NSIS), `rom-0.2.1-win32-x64.zip` (**5.64 MB**)
  - **macOS (arm64):** `Romulus-0.2.1-arm64.dmg` (**7.74 MB**, branded DMG), `Romulus-0.2.1-arm64.zip` (**7.66 MB**), `rom-0.2.1-darwin-arm64.tar.gz` (**5.18 MB**)
  - **Linux (x64):** `Romulus-0.2.1-amd64.deb` (**10.01 MB**), `Romulus-0.2.1-x86_64.AppImage` (**84.37 MB**), `rom-0.2.1-linux-x64.tar.gz` (**6.00 MB**)
  - **Android (arm64):** `Romulus-0.2.1-android-arm64.apk` (**103.05 MB**)
  - **iOS (arm64 unsigned IPA):** `Romulus-0.2.1-ios-unsigned.ipa` (**44.65 MB**)

- **Automated Upstream Sync Check (`pingdotgg/t3code`):**
  - Added [`scripts/upstream-check.ts`](../../scripts/upstream-check.ts) (`pnpm run upstream:check`), [`docs/upstream-sync.json`](../upstream-sync.json) baseline ledger, and daily GitHub Actions workflow [`.github/workflows/upstream-sync-check.yml`](../../.github/workflows/upstream-sync-check.yml) to automatically detect new `pingdotgg/t3code` commits/releases, exclude telemetry / `apps/mobile-nitro` / Ping-only commits, and maintain a single rolling `upstream-sync` issue.
  - Updated [`AGENTS.md`](../../AGENTS.md) to enforce Romulus's `rom` naming convention across all files, crates, CLI commands, and user-facing copy (never `t3`) alongside the zero-telemetry upstream porting policy.
- **Branded Cross-Platform Installers & Standalone Security Policy:**
  - Bundled Romulus pixel-face artwork into Windows NSIS (`sidebar.bmp`, `header.bmp`, `icon.ico`), macOS DMG (`dmg-background.png`), and Linux DEB (`replaces`/`conflicts` for legacy Electron packages + AppStream metainfo), with interactive legacy Electron installation detection and cleanup on Windows/Linux/macOS.
  - Replaced upstream T3 security email references with standalone GitHub Security Advisory reporting (`https://github.com/lucasram20/Romulus/security/advisories/new`) in `SECURITY.md` and `.github/SECURITY.md`.
- **Pure Rust Backend & Tauri v2 Desktop (`crates/*`, `apps/desktop-tauri`) — Translated Upstream Improvements:**
  - **Providers (`crates/rom-providers`):** Upgraded Cursor text-generation default & offline `model-manifest.json` from retired Composer 2 to **Composer 2.5** (`composer-2.5`); added 2-minute idle resumable session TTL eviction; added Antigravity extra workspace folder file reading; unblocked Claude sends on repo-list changes during background work; avoided Codex Windows home reprobe storms and surfaced granular managed-requirements rejections; cleaned up OpenCode runs after failed status checks.
  - **Orchestrator, Server & MCP (`crates/rom-orchestrator`, `crates/rom-server`, `crates/rom-mcp`):** Added bounded incremental shell change-log delta windows to avoid full Home reloads on busy hosts; ignored stopped subagents during checkpoint restore checks; enabled workspace-contained symlink matching in glob searches; improved non-UTF-8 content search highlight/whole-word accuracy; deduplicated shared usage quota sources across environments; strictly scoped `link_issue` to the thread's project; preserved custom PR review URLs and renamed-file `old_path` in review comments; clarified device-access settings guidance.
  - **VCS, Terminal, Runtime, CLI & Desktop (`crates/rom-vcs`, `crates/rom-terminal`, `crates/rom-runtime`, `crates/rom-cli`, `apps/desktop-tauri`):** Added bounded Git fetch object maintenance/hygiene, safe thread worktree moves (refusing non-Git folders and supporting Git submodules), and PR URL extraction after shell here-strings; capped UTF-8 terminal replay snapshots and coalesced busy terminal trace events; enforced peer-link disable policy on existing links; improved scheduler missing-project reporting, fresh-session deferral, and interrupted fixed-time recovery; bounded workflow run listings, cached unchanged progress, retried failed reload starts, and isolated cancellation timeouts; resolved booted Android emulators by AVD name; omitted raw process arguments from exported diagnostics; cleared stale CLI service version state on uninstall; improved SSH stuck-shutdown replacement & readiness retries; and extended `romulus://new` (with `t3code://new` compatibility fallback) deep links for Bitbucket and generic Git hosts.
- **Astro + React Web Frontend (`apps/web-astro`):**
  - Added **`Cmd/Ctrl+Enter`** send-and-advance-to-next-thread shortcut, running subagents badge on working threads, local recent thread search history (`rom.recentThreadSearches`), `"Add to draft"` button from diff/file previews, server-capability-aware goal controls, persistent expanded PR/issue thread details, shared-worktree-safe thread deletion, full environment-link refusal errors, MCP variable URL validation & per-project import deduplication, locale-aware decimal/percentage/duration formatting, and hideable unused navigation entries.
- **Mobile (`apps/mobile`, Unchanged React Native / Expo + Kotlin / Swift) & Shared Packages (`packages/*`):**
  - Ported 41 non-telemetry upstream improvements (`packages/{contracts,shared,client-runtime,provider-core,source-control-github,ssh}` and `apps/mobile`) including idle-host thread-list stability, warm-resume network state deduplication, iPad last-chat reopening, iOS generated-video saving (`Movies/Romulus` / `Pictures/Romulus`), PR diff revision isolation across reconnects, `romulus://new` multi-host deep links, merged multi-environment new-device connect notices, locale-aware Usage/Voice formatting, Composer 2.5 default, and zero-telemetry verification (`0` violations in `audit:privacy`).

## Milestone 2 — Pure Rust Backend, Tauri v2 Desktop & Astro + React Frontend (`v0.2.0`)

### Published Release: [`v0.2.0`](https://github.com/lucasram20/Romulus/releases/tag/v0.2.0) — Tauri v2 + Pure Rust Rewrite & Astro + React Frontend

- **GitHub Actions `main` CI Run:** [#47603626901](https://github.com/lucasram20/Romulus/actions/runs/47603626901) (**7/7 green** across Linux, macOS, Windows, Web Astro, Typecheck, Mobile Contracts, and Privacy Audit with `0` violations across 3,728 files).
- **GitHub Actions Release Run:** [#47603647463](https://github.com/lucasram20/Romulus/actions/runs/47603647463) (**7/7 green**, `SHA256SUMS` verified across all 10 published artifacts):
  - **Windows (x64 — Tauri v2 NSIS + Native CLI):** `Romulus-Setup-0.2.0-x64.exe` (**5.79 MB**, down from `209.31 MB` — **-97.2%**), `rom-0.2.0-win32-x64.zip` (**5.57 MB**, zero Node.js)
  - **macOS (Apple Silicon — Tauri v2 DMG/ZIP + Native CLI):** `Romulus-0.2.0-arm64.dmg` (**8.28 MB**, down from `222.63 MB` — **-96.3%**), `Romulus-0.2.0-arm64.zip` (**7.60 MB**, down from `215.73 MB` — **-96.5%**), `rom-0.2.0-darwin-arm64.tar.gz` (**5.14 MB**)
  - **Linux (x64 — Tauri v2 DEB/AppImage + Native CLI):** `Romulus-0.2.0-amd64.deb` (**9.94 MB**, down from `200.14 MB` — **-95.0%**), `Romulus-0.2.0-x86_64.AppImage` (**84.32 MB**, down from `238.45 MB` — **-64.6%**), `rom-0.2.0-linux-x64.tar.gz` (**5.94 MB**)
  - **Android (arm64 — Unchanged React Native / Expo):** `Romulus-0.2.0-android-arm64.apk` (**102.98 MB**)
  - **iOS (arm64 — Unchanged React Native / Expo Unsigned IPA):** `Romulus-0.2.0-ios-unsigned.ipa` (**44.62 MB**)
  - **Integrity:** `SHA256SUMS` (verified across all 10 artifacts)

### Architecture & Full-Stack Rewrite (Desktop, CLI & Web)

- **Pure Rust Backend Workspace (`crates/*`, Rust edition 2024, zero bundled Node.js runtime):**
  - `crates/rom-protocol`: Effect-RPC JSON wire framing (`RpcSerialization.layerJson`), all **268 `WsRpcGroup` methods** (34 streaming + 234 unary), **60 `EnvironmentHttpApi` routes**, `CLIENT_GUARDED_RPC_SCOPES`, and golden wire roundtrip fixtures.
  - `crates/rom-storage`: `rusqlite` WAL database engine with 100% read/write compatibility against Milestone 1 `statev2.sqlite` (all 127 baseline migrations verified losslessly through `RomServer::start` upgrade & reboot tests).
  - `crates/rom-orchestrator`: Pure deterministic command decider, atomic single-transaction `EventSink`, coalescing `LiveStreamHub`, and per-thread `EffectWorker` with crash recovery.
  - `crates/rom-providers`: `ProviderAdapter` trait, native ACP v1/v2 adapter (Mistral Vibe + ACP Registry SHA-256 installer + Cloudflare 520–524/5xx HTML stripping & retry handling), direct drivers (Claude Code, Codex, Cursor, OpenCode, Grok, Antigravity, Kiro, Pi, Muse, fx), `Replay (dev)` provider, and offline-first `crates/rom-providers/assets/model-manifest.json`.
  - `crates/rom-mcp`: Built-in MCP Streamable HTTP (`/mcp`) and stdio bridge exposing all **103 tools across 17 toolkits** (`delegate_task`, threads, worktrees, preview, device, secrets, scheduled tasks, workflows; `feedback` hard-disabled).
  - `crates/rom-vcs` & `crates/rom-terminal`: Async Git, worktrees, `rom.json` (`t3.json` fallback), hidden-ref checkpoints, diffs, forge/issue HTTP clients (`reqwest` rustls), and cross-platform PTY (`portable-pty`) with scrollback ring buffers.
  - `crates/rom-runtime`: Scoped sessions, pairing links, DPoP ES256, stateless MCP OAuth 2.1 + PKCE with revocation, guest shares, OS keyring + file-backed secrets, peer links & relay, LAN/Tailscale/SSH exposure, CSP-sandboxed assets & signed attachment uploads, in-process `sysinfo` Resource Monitor with CLI secret redaction, strictly local `server.trace.ndjson`, scheduler, workflows, device bridge, and speech store.
  - `crates/rom-server` & `crates/rom-cli`: Embedded/standalone `axum` HTTP + WebSocket server wiring 60/60 HTTP endpoints, 268/268 WS RPC methods, single-origin Astro `dist/` static hosting, native `rom` / `romulus` CLI (`clap`), and zero-Node `scripts/install.{sh,ps1}`.
- **Tauri v2 Desktop Shell (`apps/desktop-tauri`, `rom-desktop`):**
  - Embeds `rom-server` in-process across Windows, macOS, and Linux with least-privilege Tauri v2 capabilities, single-instance + `romulus://` deep links, native menus/dialogs/keyring/CLI shim, WSL/SSH/Tailscale exposure managers, `tauri-plugin-updater` strictly synced to `lucasram20/Romulus` with Electron → Tauri in-place NSIS (`hooks.nsh`) & DEB (`deb-before-install.sh`) upgrade hooks, multi-webview `DesktopPreviewBridge`, native SnapShot (`hyprland-snap-shot`, `kde-snap-shot`, GNOME extension, macOS/Windows), and speech commands — **120 / 120** IPC commands verified in exact 1:1 parity with `apps/web-astro/src/bridge/tauriDesktopBridge.ts`.
- **Astro + React Frontend (`apps/web-astro`, Bun):**
  - Static Astro shell (`output: "static"`) with `@astrojs/react`, Tailwind v4, TanStack Router, 6-locale i18n, Effect-RPC WS client, zero `@clerk/electron`, zero continuous repaint animations, single-origin runtime resolution (zero `VITE_HTTP_URL` / `VITE_WS_URL`), and **211 / 211** Bun tests + static build in `< 1 s`.
- **Mobile Preserved Unchanged (`apps/mobile`):**
  - Android & iOS mobile apps stay on their proven **React Native / Expo + Kotlin / Swift** stack, 100% wire-compatible with `crates/rom-server` via `packages/contracts` and `packages/client-runtime`, with `.well-known` universal/app-link files migrated cleanly into `apps/web-astro/public/.well-known/`.
- **Security Hardening & Legacy Cutover:**
  - Completed full Phase 3E security & privacy audit fixing all **18 / 18** findings (`C-1`–`C-4`, `H-1`–`H-5`, `M-1`–`M-4`, `L-1`–`L-5`) with automated HTTP/WS/MCP/runtime regression tests and `0` telemetry violations in `node scripts/audit-privacy.ts`.
  - Retired legacy Electron (`apps/desktop`), Node/Effect server (`apps/server`), legacy Vite SPA (`apps/web`), and Electron/Node packaging scripts (archived intact on `legacy/v0.1-electron-main`).

## Romulus Release Builds - v0.1.15 (04/12/26)

### Published Release: [`v0.1.15`](https://github.com/lucasram20/Romulus/releases/tag/v0.1.15) — `rom` CLI Command, `Rom` Wordmark, `rom.json` & Full Codebase `t3` → `rom` Cleanup

- **GitHub Actions Release Run:** [#47341105366](https://github.com/lucasram20/Romulus/actions/runs/47341105366) (7/7 jobs passed, gated by `Privacy Audit Gate` with 0 telemetry violations).
- **Published Artifacts (`SHA256SUMS` + update feeds verified):**
  - **Windows (x64):** `Romulus-Setup-0.1.15-x64.exe` (209.31 MB) + `.blockmap` + `latest.yml`
  - **macOS (Apple Silicon):** `Romulus-0.1.15-arm64.dmg` (222.63 MB), `Romulus-0.1.15-arm64.zip` (215.73 MB) + `.blockmap` + `latest-mac.yml`
  - **Linux (x64):** `Romulus-x86_64.AppImage` (238.45 MB), `Romulus-0.1.15-amd64.deb` (200.14 MB) + `latest-linux.yml`
  - **Android (arm64):** `Romulus-0.1.15-android-arm64.apk` (102.98 MB)
  - **iOS (arm64 Unsigned Sideload IPA):** `Romulus-0.1.15-ios-unsigned.ipa` (44.62 MB)

- **Sidebar & App Header Wordmark (`Code` → `Rom`)**: Updated the brand wordmark beside the Romulus pixel-face logo from `Code` to `Rom` across the web sidebar (`apps/web/src/components/sidebar/SidebarChrome.tsx`), standalone pages (`apps/web/src/components/ui/standalone-page.tsx`), and mobile compact header (`apps/mobile/src/components/CompactBrandTitle.tsx`).
- **CLI Command & Home Directory (`t3` → `rom`, `~/.rom` default)**:
  - Switched the installed CLI command from `t3` to `rom` (`rom` / `rom.cmd`) across `Settings / About` (`CliCommandSettingsRow.tsx`), onboarding (`WelcomePage.tsx`, `InstallRomCommands.tsx`), desktop CLI shim (`DesktopCliShim.ts`, `DesktopCliCommand.ts`), server CLI (`binCli.ts`, `cli/install.ts`, `cli/invocation.ts`, `apps/server/package.json`), npm launcher (`scripts/build-npm-launcher.ts`, `scripts/npm-launcher/rom.mjs`), and standalone install scripts (`scripts/install.sh`, `scripts/install.ps1`).
  - Defaulted the Romulus data directory to `~/.rom`, reading `ROM_HOME` first with automatic fallback to `T3CODE_HOME` and preserving legacy T3 Code shim/profile recognition.
- **Project Configuration (`t3.json` → `rom.json` with automatic fallback)**:
  - Renamed the repository root config to `rom.json`, switched primary project config loading (`packages/contracts/src/romProjectFile.ts`, `packages/shared/src/projectSettings.ts`, web & mobile settings UI) to `rom.json`, and added seamless fallback to legacy `t3.json` in `RomProjectFileLoader.ts` and `GitVcsDriverCore.ts`.
- **Repository Folder & Source File Renames (`t3` → `rom`)**:
  - Renamed root/workspace folders and docs: `oxlint-plugin-t3code` → `oxlint-plugin-rom` (`@t3tools/oxlint-plugin-rom`), `t3.json` → `rom.json`, `skills/t3-workflows` → `skills/rom-workflows`, `.agents/skills/test-t3-{app,mobile}` → `.agents/skills/test-rom-{app,mobile}`, `packaging/aur/t3code-{,nightly-}bin` → `packaging/aur/romulus-{,nightly-}bin`, `docs/user/t3-json.md` → `docs/user/rom-json.md`, `docs/user/t3-connect-troubleshooting.md` → `docs/user/rom-connect-troubleshooting.md`, and `docs/internals/06_t3-connect.md` → `docs/internals/06_rom-connect.md`.
  - Renamed 42 `T3*`/`t3*` source files across `packages/{contracts,shared,client-runtime}`, `apps/{server,web,mobile}`, and `scripts/` to `Rom*`/`rom*` and updated all imports, exports, and scenario harnesses. (Internal native iOS/Android modules under `apps/mobile/modules/t3-*` and vendored fork tarballs retain their native C++/JNI/Nitrogen module identifiers for build stability, while all user-visible strings inside them were updated to `Romulus`.)
- **Remaining `"T3 Code"` → `"Romulus"` Copy Cleanup**: Updated user-facing copy across Android/iOS native clipboard/media/permission strings, GNOME/Hyprland/KDE/libsecret native helpers, server CLI/auth/errors/triage playbook (`.github/triage/PLAYBOOK.md` & `triagePrompt.ts`), docs, skills, and regenerated i18n catalogs across desktop, web, and mobile.

## Romulus Release Builds - v0.1.14 (04/12/26)

### Published Release: [`v0.1.14`](https://github.com/lucasram20/Romulus/releases/tag/v0.1.14) — Settings / About Privacy, New Romulus Logo, Auto-Updater Sync & Installer Upgrades

- **GitHub Actions Release Run:** [#47325773510](https://github.com/lucasram20/Romulus/actions/runs/47325773510) (7/7 jobs passed, gated by `Privacy Audit Gate` with 0 telemetry violations).
- **Published Artifacts (`SHA256SUMS` + update feeds verified):**
  - **Windows (x64):** `Romulus-Setup-0.1.14-x64.exe` (209.30 MB) + `.blockmap` + `latest.yml`
  - **macOS (Apple Silicon):** `Romulus-0.1.14-arm64.dmg` (222.62 MB), `Romulus-0.1.14-arm64.zip` (215.71 MB) + `.blockmap` + `latest-mac.yml`
  - **Linux (x64):** `Romulus-x86_64.AppImage` (238.45 MB), `Romulus-0.1.14-amd64.deb` (200.14 MB) + `latest-linux.yml`
  - **Android (arm64):** `Romulus-0.1.14-android-arm64.apk` (102.99 MB)
  - **iOS (arm64 Unsigned Sideload IPA):** `Romulus-0.1.14-ios-unsigned.ipa` (44.62 MB)
- **Repository & Social Preview Branding:** Updated GitHub repository description, homepage, topics, theme-aware README logo (`romulus-mark.png` / `romulus-logo.png`), and added custom `1280×640` social preview banner (`assets/logos/romulus-social-preview.png`).

- **New Romulus geometric pixel-face logo & transparent icon set** (`assets/logos/romulus-logo.png`, `assets/logos/romulus-mark.png`, `scripts/generate-romulus-icons.py`):
  - Extracted the white geometric pixel-face silhouette from the user-provided `Romulus.jpg` onto a crisp transparent background (`assets/logos/romulus-mark.png`) and crafted the transparent dark obsidian superellipse app badge (`assets/logos/romulus-logo.png`).
  - Regenerated all Desktop (Windows `.ico`, macOS `.icns`, Linux PNGs), Web favicons/PWA icons, and Mobile (iOS, Android adaptive/monochrome/notification/splash) icon variants (`prod`, `nightly`, `dev`) and replaced the inline SVG/vector marks in `apps/web/src/components/T3Wordmark.tsx`, `apps/mobile/src/components/T3Wordmark.tsx`, `apps/mobile/assets/widget/T3Mark.svg`, `apps/mobile/modules/t3-agent-notifications/android/src/main/res/drawable/agent_activity_mark.xml`, and `apps/desktop/resources/dmg/dmg-background-{latest,nightly}.svg`.
- **Synced all auto-updates and CLI/installer endpoints strictly to `lucasram20/Romulus`**:
  - Defaulted desktop packaging publish config (`scripts/build-desktop-artifact.ts`) and Vite release metadata (`apps/web/vite.config.ts`) to `lucasram20/Romulus` even outside GitHub Actions.
  - Added a runtime safeguard in `apps/desktop/src/updates/DesktopUpdates.ts` that redirects any `pingdotgg/t3code` GitHub feed in `app-update.yml` to `lucasram20/Romulus`.
  - Excluded `builder-debug.yml` from uploaded desktop release artifacts in `.github/workflows/release-desktop.yml`.
  - Updated CLI install scripts (`scripts/install.sh`, `scripts/install.ps1`), npm launcher (`scripts/npm-launcher/t3.mjs`), SSH runner (`packages/ssh/src/tunnel.ts`), server preflight/CLI install commands (`apps/server/src/cli/install.ts`, `apps/server/src/cloud/servicePreflight.ts`), Web install copy (`apps/web/src/components/InstallT3Commands.tsx`), troubleshooting URL (`packages/contracts/src/environmentHttp.ts`), and triage repo URL (`apps/server/src/triage/TriageService.ts`) to `lucasram20/Romulus`, and banned `t3.codes/install.{sh,ps1}` in `scripts/audit-privacy.ts`.
- **Cross-platform existing-installation detection & in-place upgrade behavior**:
  - **Windows NSIS (`apps/desktop/resources/installer.nsh`)**: added `!macro customInit` to detect existing Romulus installations via registry (`InstallLocation` / `DisplayVersion`) or existing install paths, preserve the existing directory (unless `/D=` is passed), and prompt interactive users to update in place while keeping silent (`/S`) and `electron-updater` (`--updated`) upgrades fully unattended.
  - **Linux `.deb` (`apps/desktop/resources/linux/deb-before-install.sh`, `scripts/build-desktop-artifact.ts`)**: wired a `--before-install` (`preinst`) hook that detects existing installed versions and preserves `~/.t3/userdata` without terminating in-app `DebUpdater` processes.
  - **macOS DMG (`apps/desktop/resources/dmg/dmg-background-{latest,nightly}.svg`)**: updated installer copy to clarify dragging Romulus into Applications to install or replace an older version in place.
  - **CLI installers (`scripts/install.sh`, `scripts/install.ps1`)**: added existing Romulus CLI version detection to report in-place upgrades (`Updated Romulus <old> to <new>`).
- **Replaced upstream T3 Code Legal & Privacy links in `Settings / About` and Onboarding** (`apps/web/src/components/settings/SettingsPanels.tsx`, `apps/web/src/legalLinks.ts`, `apps/web/src/components/settings/settingsSearch.ts`, `apps/web/src/components/onboarding/WelcomePage.tsx`, `apps/mobile/src/features/settings/SettingsAboutRouteScreen.tsx`):
  - Replaced the `Legal` section's `T3 Code` Privacy Policy (`https://t3.codes/privacy-policy`) with **Privacy & open source**, clearly stating that Romulus is a privacy-hardened open-source fork with product telemetry, analytics, and crash reporting stripped out and linking to `https://github.com/lucasram20/Romulus#why-telemetry-was-stripped`.
  - Updated **Open source licenses** copy to reference Romulus and its MIT open-source license while keeping the offline third-party notices viewer intact.
  - Updated `Settings / About` **Mobile app** QR codes/links (`apps/web/src/components/settings/MobileAppSettingsRow.tsx`) from T3 Code's App Store / Google Play listings to Romulus GitHub Releases.
  - Removed the mobile `SettingsLegal` WebView (`https://t3.codes/legal`) from `apps/mobile` (`Stack.tsx`, `SettingsAboutRouteScreen.tsx`, and removed `SettingsLegalRouteScreen.tsx`, `SettingsLegalDocumentRouteScreen.tsx`, `legal-document-url.ts`).
- **Completed user-facing `"T3 Code"` → `"Romulus"` copy cleanup across Web, Desktop, Mobile, and shared client packages**:
  - Updated remaining user-visible strings, dialogs, menus, error/recovery screens, boot error links (`apps/web/src/lib/bootError.ts`), desktop startup recovery (`apps/desktop/src/app/DesktopStartupRecovery.ts`), GitHub star prompt (`apps/web/src/components/GitHubStarPrompt.tsx`), default desktop release repository (`apps/web/src/components/desktopUpdate.logic.ts`), GNOME extension metadata, and new-project README template (`apps/server/src/project/ManagedProjectFolders.ts`), while preserving internal `~/.t3/userdata`, `t3` CLI shim marker, and legacy profile migration compatibility.
  - Added `"Romulus"` to the proper-noun allowlist in `oxlint-plugin-t3code/rules/no-untranslated-copy.ts` and regenerated i18n catalogs across `apps/web`, `apps/mobile`, and `apps/desktop` (`i18n:check` passing with 0 leftover `"T3 Code"` entries in translation catalogs).
- **Hardened `scripts/audit-privacy.ts`**: added `no-upstream-legal-or-store-links` rule banning upstream `t3.codes` legal/privacy/download URLs and T3 Code App Store / Google Play links from re-entering `apps/`, `packages/`, or `native/`.

## Romulus Release Builds - (04/12/26)

### Published Release: [`v0.1.13`](https://github.com/lucasram20/Romulus/releases/tag/v0.1.13)

- **GitHub Actions Release Run:** [#47307536238](https://github.com/lucasram20/Romulus/actions/runs/47307536238) (7/7 jobs passed, zero Node.js 20 deprecation warnings, gated by `Privacy Audit Gate` with 0 telemetry violations).
- **Windows (x64 — NSIS Installer):** `Romulus-Setup-0.1.13-x64.exe` (209.84 MB) + `.blockmap` + `latest.yml` — built natively on `windows-latest` with Romulus product branding and `romulus-windows.ico` wired to the app, installer, uninstaller, header, and Start Menu shortcut.
- **macOS (Apple Silicon — DMG & ZIP):** `Romulus-0.1.13-arm64.dmg` (225.98 MB), `Romulus-0.1.13-arm64.zip` (218.14 MB) + `.blockmap` + `latest-mac.yml` — built on `macos-latest` with Romulus `.icns` volume/app icon, Romulus twin-scroll silhouette DMG installer backgrounds (`apps/desktop/resources/dmg/dmg-background-{latest,nightly}.svg`), and rebranded macOS usage descriptions.
- **Linux (x64 — AppImage & Debian):** `Romulus-x86_64.AppImage` (239.51 MB), `Romulus-0.1.13-amd64.deb` (201.74 MB) + `latest-linux.yml` — built on `ubuntu-24.04` (GLIBC 2.39 compatibility ceiling) with `executableName: "romulus"`, `/usr/share/doc/romulus/copyright`, and `com.lucasram20.romulus.metainfo.xml`.
- **Mobile — Android (arm64 Release APK):** `Romulus-0.1.13-android-arm64.apk` (104.97 MB) — built on `ubuntu-latest` with Gradle release signing, Romulus adaptive/notification icons, and Romulus status bar vector mark.
- **Mobile — iOS (arm64 Unsigned Sideload IPA):** `Romulus-0.1.13-ios-unsigned.ipa` (46.52 MB) — built on `macos-latest` with Xcode Release device target, Romulus app/widget icons, and upstream Expo OTA update checks (`u.expo.dev`) disabled by default (enforced by `no-upstream-expo-ota` in `scripts/audit-privacy.ts`).
- **Verification:** `SHA256SUMS` published alongside all release assets.

### CI/CD Hardening, Branding Fixes & Security Hygiene

- **Upgraded all GitHub Actions to Node.js 24 native versions**: migrated `.github/workflows/{ci,release,release-desktop,mobile-android-apk}.yml` to `actions/checkout@v7`, `actions/setup-node@v7`, `actions/setup-java@v6`, `actions/upload-artifact@v7`, `actions/download-artifact@v8`, and `softprops/action-gh-release@v3`, and replaced deprecated `android-actions/setup-android@v3` with the preinstalled runner `$ANDROID_HOME`.
- **Fixed cross-platform release blockers**: repaired remaining Romulus icon imports (`apps/web/src/components/T3AppIcon.tsx`, `apps/mobile/src/components/brandAssets.ts`), fixed cached `vp` PATH conversion on Windows Git Bash via `cygpath -w` (`.github/actions/setup-ci-deps/action.yml`), pinned Linux packaging to `ubuntu-24.04` for GLIBC 2.39 compatibility, and raised `WINDOWS_PACKAGED_PAYLOAD_FILE_LIMIT` to `140` to accommodate native Windows `resources/server-compile-cache/` V8 bytecode cache files.
- **Resolved GitHub Secret Scanning alerts (0 open alerts)**: dynamically assembled synthetic unit-test token fixtures in `apps/server/src/milestones/MilestoneEvents.test.ts`, `scripts/lib/dev-share.test.ts`, and `packages/tailscale/src/tailscale.test.ts` and resolved both historical alerts (`used_in_tests`).

### Documentation & Legal Attribution

- **Updated `README.md`**: Added centered Romulus logo (`assets/logos/romulus-logo.png`), detailed rationale explaining why T3 Code's telemetry was stripped for privacy, verified desktop/mobile release artifact table, and explicit **Open-Source License & Legal Compliance** section explaining our adherence to T3 Code's MIT License (`LICENSE`) while removing T3 Tools trademarks.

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
