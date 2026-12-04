<p align="center">
  <img src="./assets/logos/romulus-logo.png" width="96" height="96" alt="Romulus logo" />
</p>

<h1 align="center">Romulus</h1>

<p align="center">An unofficial, privacy-first, zero-telemetry open-source control plane for coding agents.</p>

<p align="center">
  <a href="https://github.com/lucasram20/Romulus/releases"><strong>Releases</strong></a> ·
  <a href="./docs/specs/2026-12-04-romulus-milestone1-design.md">Design Spec</a> ·
  <a href="./docs/changelogs/changelogs.md">Changelog</a> ·
  <a href="./docs/user/telemetry.md">Privacy & Telemetry</a>
</p>

> **Unofficial Fork Notice:** Romulus is an independent, unofficial fork of the MIT-licensed source code of [`pingdotgg/t3code`](https://github.com/pingdotgg/t3code). It is **not affiliated with, endorsed by, or maintained by T3 Tools, Inc.** All T3 brand marks, logos, wordmarks, and application icons have been removed and replaced with original Romulus branding. The upstream MIT license copyright notice is preserved in [LICENSE](./LICENSE).

---

## Why Romulus?

Romulus keeps the full multi-agent coding control plane (Claude Code, Codex, Cursor, OpenCode, Grok Build, Antigravity, Kiro, Pi, Muse Code, fx, and ACP agents across Desktop, Web, CLI, and Mobile) while **permanently removing outbound telemetry and tracking**:

- **Zero Product Usage Analytics:** All HTTP transport, batching, retries, `ingest.t3.codes`, hardcoded PostHog keys, and install/owner identity file creation have been removed from `apps/server/src/telemetry/`.
- **Zero Axiom Relay Tracing:** Outbound Axiom trace export has been stripped from `packages/shared/src/relayTracing.ts`, server, web, and mobile.
- **Zero Mobile Crash Reporting (`expo-observe`):** Removed from `apps/mobile` and its error boundary.
- **Zero Remote Agent Feedback Uploads:** Permanently disabled at the capability, service, and store layers.
- **Offline-First Model Manifest:** Uses the bundled `model-manifest.json` by default with zero startup network fetches unless explicitly enabled via `ROMULUS_REMOTE_MODEL_MANIFEST=true`.
- **Redacted Local Process Diagnostics:** Local CPU/RAM/process monitoring (`native/resource-monitor` in Rust + `apps/server/src/resourceTelemetry/`) stays strictly local and automatically redacts sensitive CLI flags, environment secrets, bearer tokens, URL credentials, and API keys (`[REDACTED]`).
- **Automated Privacy Guardrail:** `pnpm run audit:privacy` runs in CI on every push and pull request to fail the build if any banned telemetry host, key, exporter, or auth-file telemetry read is ever reintroduced.

## Local Observability (Kept 100% Local)

Local-only developer diagnostics remain intact:
- Local rotated NDJSON trace files (`server.trace.ndjson`, inspected offline via `romulus trace`)
- Local Diagnostics view (live server logs, local spans, redacted local CPU/memory/process monitor)
- Optional user-configured OpenTelemetry OTLP export (off unless you explicitly configure your own self-hosted OTLP collector URL)

## Development

```sh
pnpm install
pnpm run audit:privacy
pnpm run dev
```

### Testing

```sh
pnpm run audit:privacy
pnpm run test:resource-monitor
pnpm exec vp test run <test-files>
```

### Regenerating Icons

All desktop, web, and mobile icon assets are generated deterministically from `assets/logos/romulus-logo.png`:

```sh
python scripts/generate-romulus-icons.py
```

## License

MIT License — see [LICENSE](./LICENSE). Upstream source code copyright (c) 2026 T3 Tools Inc.; Romulus modifications copyright (c) 2026 Romulus Contributors.
