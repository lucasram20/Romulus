import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, it } from "@effect/vitest";
import * as ConfigProvider from "effect/ConfigProvider";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as HttpClient from "effect/http/HttpClient";
import * as HttpClientResponse from "effect/http/HttpClientResponse";
import * as HostProcess from "@t3tools/shared/HostProcess";

import * as ServerConfig from "../config.ts";
import * as ManagedPolicy from "../policy/ManagedPolicy.ts";
import * as AnalyticsService from "./AnalyticsService.ts";

it.layer(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))("AnalyticsService (Romulus no-op)", (it) => {
  it.effect("never queues or transmits HTTP requests even when telemetry env vars are set", () => {
    let requestCount = 0;
    const httpClient = HttpClient.make((request) =>
      Effect.sync(() => {
        requestCount += 1;
        return HttpClientResponse.fromWeb(request, new Response(null, { status: 204 }));
      }),
    );

    return Effect.gen(function* () {
      const analytics = yield* AnalyticsService.AnalyticsService;
      const recorded = yield* analytics.record("client.turn.requested", { provider: "codex" });
      const recordedAnon = yield* analytics.record(
        "agent.feedback",
        { kind: "bug" },
        { anonymous: true },
      );
      yield* analytics.recordOwners(
        [{ source: "connect", ownerId: "a".repeat(64) }],
        "server",
      );
      yield* analytics.flush;

      assert.strictEqual(recorded, false);
      assert.strictEqual(recordedAnon, false);
      assert.strictEqual(requestCount, 0);
    }).pipe(
      Effect.provide(
        AnalyticsService.layer.pipe(
          Layer.provide(
            ServerConfig.ServerConfig.layerTest(process.cwd(), { prefix: "romulus-analytics-noop-" }),
          ),
          Layer.provide(
            ConfigProvider.layer(
              ConfigProvider.fromUnknown({
                T3CODE_TELEMETRY_ENABLED: true,
                T3CODE_TELEMETRY_KEY: "test_key",
                T3CODE_TELEMETRY_HOST: "https://telemetry.invalid",
              }),
            ),
          ),
          Layer.provide(
            Layer.mergeAll(
              Layer.succeed(HostProcess.Platform, "win32"),
              Layer.succeed(HostProcess.Architecture, "x64"),
              Layer.succeed(HttpClient.HttpClient, httpClient),
              ManagedPolicy.layerTest(),
            ),
          ),
        ),
      ),
    );
  });

  it("normalizes known WSL distro families", () => {
    assert.strictEqual(AnalyticsService.wslDistroFamily("Ubuntu-24.04"), "Ubuntu");
    assert.strictEqual(AnalyticsService.wslDistroFamily("custom-distro"), "other");
    assert.strictEqual(AnalyticsService.wslDistroFamily("   "), undefined);
  });
});
