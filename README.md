<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/logos/romulus-mark.png" />
    <source media="(prefers-color-scheme: light)" srcset="./assets/logos/romulus-logo.png" />
    <img src="./assets/logos/romulus-logo.png" width="128" height="128" alt="Romulus logo" />
  </picture>
</p>

<h1 align="center">Romulus</h1>

<p align="center">
  <strong>A zero-telemetry, privacy-first open-source rebrand of T3 Code for driving coding agents across Desktop, Web, CLI, and Mobile.</strong>
</p>

<p align="center">
  <a href="https://github.com/lucasram20/Romulus/releases"><strong>Releases</strong></a> ·
  <a href="#why-telemetry-was-stripped">Privacy &amp; Why Telemetry Was Stripped</a> ·
  <a href="#release-builds">Desktop &amp; Mobile Builds</a> ·
  <a href="#open-source-license--legal-compliance">MIT License</a> ·
  <a href="./docs/changelogs/changelogs.md">Changelog</a>
</p>

> **Unofficial Fork Notice:** Romulus is an independent, unofficial fork of the MIT-licensed source code of [`pingdotgg/t3code`](https://github.com/pingdotgg/t3code). It is **not affiliated with, endorsed by, or maintained by T3 Tools, Inc.** All T3 brand marks, logos, wordmarks, and application icons have been removed and replaced with original Romulus branding. Upstream MIT copyright and permission notices are preserved verbatim in [LICENSE](./LICENSE).

---

## Overview

**Romulus** is T3 Code rebranded with an original visual identity and **strict zero-telemetry guarantees**, while keeping **every core coding-agent feature intact**:

- Multi-agent control plane supporting **Claude Code, Codex, Cursor, OpenCode, Grok Build, Antigravity, Kiro, Pi, Muse Code, fx, and ACP agents**
- Multi-surface clients across **Windows, macOS, Linux Desktop**, **Web**, **CLI (`rom` / `romulus`)**, and **Android & iOS Mobile**
- Full thread orchestration, checkpoints, diff review, integrated terminal, git worktrees, local/LAN/Tailscale remote environments, and local diagnostics

---

## Why Telemetry Was Stripped

Developer tooling runs directly alongside private repositories, local credentials, and proprietary engineering workflows. Upstream T3 Code triggered widespread privacy concerns because of outbound tracking and telemetry mechanisms shipped in the codebase:

1. **Default-On Outbound Analytics & Identity Tracking:** Upstream transmitted product usage events to `https://ingest.t3.codes` using a hardcoded PostHog project key (`phc_...`) and persisted on-disk install/owner tracking identifiers — including historical code paths that hashed external provider auth files (`~/.claude.json` and `~/.codex/auth.json`) to link users across coding tools.
2. **Third-Party Cloud Trace & Crash Exporters:** Upstream embedded Axiom OTLP relay tracing (`api.axiom.co`), mobile crash telemetry (`expo-observe`), remote agent feedback uploads, startup fetches from upstream GitHub raw manifests, and upstream Expo OTA update checks (`u.expo.dev`).
3. **Unredacted Process Inspection:** Local host process monitoring previously captured raw command lines that could expose bearer tokens, API keys, or secret environment flags in diagnostics.

### What Romulus Removes & Hardens

Romulus permanently strips all outbound phone-home telemetry while preserving all product features and 100% local diagnostics:

- **Zero Product Usage Analytics:** Removed all HTTP delivery, event batching, retries, `ingest.t3.codes`, hardcoded PostHog keys, and install/owner identity persistence from `apps/server/src/telemetry/` (replaced with typed no-op facades).
- **Zero Axiom Relay Tracing:** Stripped all Axiom OTLP export endpoints, dataset headers, and mobile connection trace senders across `packages/shared/src/relayTracing.ts`, server, web, and mobile.
- **Zero Mobile Crash Reporting & Upstream OTA:** Removed `expo-observe` from `apps/mobile` and disabled upstream Expo OTA update checks (`u.expo.dev`) by default.
- **Zero Remote Agent Feedback Uploads:** Hard-disabled at the capability, service, and store layers (`agentFeedback: false`).
- **Offline-First Model Manifest:** Serves the bundled `model-manifest.json` with zero startup network calls unless you explicitly opt in via `ROMULUS_REMOTE_MODEL_MANIFEST=true`.
- **Redacted Local Process Diagnostics:** Local CPU/RAM/process inspection (`native/resource-monitor` in Rust + `apps/server/src/resourceTelemetry/`) stays strictly on your machine and redacts sensitive flags, `KEY=VALUE` secrets, bearer headers, URL credentials, and API keys to `[REDACTED]`.
- **Automated CI Privacy Guardrail (`pnpm run audit:privacy`):** Runs on every push, pull request, and release build to fail CI immediately if any banned telemetry host, PostHog key, Axiom exporter, `expo-observe` call, upstream Expo OTA URL, or auth-file telemetry read is ever reintroduced.

See [docs/user/telemetry.md](./docs/user/telemetry.md) and [docs/internals/08_product-analytics.md](./docs/internals/08_product-analytics.md) for full technical details.

### Local Observability (Kept 100% Local)

Local-only developer diagnostics remain completely intact:

- Local rotated NDJSON trace files (`server.trace.ndjson`, inspectable offline via `rom trace`)
- Local Diagnostics view (live server logs, local spans, redacted local CPU/memory/process monitor)
- Optional self-hosted OpenTelemetry OTLP export (off unless you explicitly configure your own collector URL)

---

## Release Builds

Every tagged release (`v*`) or manual release dispatch runs on free GitHub-hosted Actions runners (`windows-latest`, `macos-latest`, `ubuntu-24.04`, `ubuntu-latest`) gated by `pnpm run audit:privacy` and publishes verified artifacts to [GitHub Releases](https://github.com/lucasram20/Romulus/releases):

| Platform                  | Target / Format           | Artifact                                                     |
| ------------------------- | ------------------------- | ------------------------------------------------------------ |
| **Windows (x64)**         | NSIS Installer            | `Romulus-Setup-<version>-x64.exe`                            |
| **macOS (Apple Silicon)** | Disk Image & Archive      | `Romulus-<version>-arm64.dmg`, `Romulus-<version>-arm64.zip` |
| **Linux (x64)**           | AppImage & Debian Package | `Romulus-x86_64.AppImage`, `Romulus-<version>-amd64.deb`     |
| **Android (arm64)**       | Signed Release APK        | `Romulus-<version>-android-arm64.apk`                        |
| **iOS (arm64)**           | Unsigned Sideload IPA     | `Romulus-<version>-ios-unsigned.ipa`                         |
| **Verification**          | SHA-256 Checksums         | `SHA256SUMS`                                                 |

> **Note on unsigned desktop & iOS builds:** Community GitHub Actions builds are published without paid Apple Developer / Windows Authenticode certificates. On macOS, right-click → Open (or remove quarantine); on Windows, approve SmartScreen if prompted; on iOS, sideload the unsigned `.ipa` using AltStore, SideStore, TrollStore, or Sideloadly.

---

## Development

```sh
pnpm install
pnpm run audit:privacy
pnpm run dev
```

### Verification & Tests

```sh
pnpm run audit:privacy
pnpm run test:resource-monitor
pnpm exec vp test run <test-files>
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
3. **Full Transparency:** All changes, design specs ([docs/specs/2026-12-04-romulus-milestone1-design.md](./docs/specs/2026-12-04-romulus-milestone1-design.md)), and release build histories ([docs/changelogs/changelogs.md](./docs/changelogs/changelogs.md)) are maintained openly in this repository.
