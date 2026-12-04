# Product analytics (Removed in Romulus)

Outbound product analytics, install/owner identity persistence, Axiom relay tracing, mobile `expo-observe` crash reporting, and remote `agent.feedback` delivery have been permanently stripped from Romulus.

## Guardrails

- `apps/server/src/telemetry/AnalyticsService.ts` is a pure no-op facade (`record` always returns `false`; `flush` and `recordOwners` return `Effect.void`) with zero HTTP transport or ingest credentials.
- `apps/server/src/telemetry/Identify.ts` never creates, reads, or hashes files on disk (`getTelemetryIdentity` returns `{ distinctId: null, installId: null }`, `getServerOwners` returns `[]`).
- `packages/shared/src/relayTracing.ts` returns a no-op `Layer.succeed(RelayClientTracer, Option.none())` with zero Axiom export logic.
- `scripts/audit-privacy.ts` (`pnpm run audit:privacy`) runs in CI to block reintroduction of banned ingest hosts, keys, exporters, or auth-file reads inside telemetry/observability modules.
