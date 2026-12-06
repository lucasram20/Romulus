import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { ServerProviderModel } from "./server.ts";
import { ServerProviderUsageWindow } from "./providerUsageLimits.ts";
import { ThreadTokenUsageSnapshot } from "./providerRuntime.ts";
import {
  OrchestrationV2ProviderTurnJson,
  OrchestrationV2ProviderTurnTokenUsage,
} from "./orchestrationV2.ts";

const decodeProviderTurnJson = Schema.decodeUnknownSync(OrchestrationV2ProviderTurnJson);
const encodeProviderTurnJson = Schema.encodeSync(OrchestrationV2ProviderTurnJson);
const decodeTokenUsage = Schema.decodeUnknownSync(OrchestrationV2ProviderTurnTokenUsage);
const encodeTokenUsage = Schema.encodeSync(OrchestrationV2ProviderTurnTokenUsage);
const decodeThreadUsage = Schema.decodeUnknownSync(ThreadTokenUsageSnapshot);
const decodeModel = Schema.decodeUnknownSync(ServerProviderModel);
const encodeModel = Schema.encodeSync(ServerProviderModel);
const decodeUsageWindow = Schema.decodeUnknownSync(ServerProviderUsageWindow);

const providerTurnWire = {
  id: "provider-turn-1",
  providerThreadId: "provider-thread-1",
  nodeId: "node-1",
  runAttemptId: null,
  nativeTurnRef: null,
  ordinal: 1,
  status: "completed",
  startedAt: "2026-04-20T00:00:00.000Z",
  completedAt: "2026-04-20T00:00:05.000Z",
} as const;

describe("Romulus context Vial contract extensions", () => {
  it("keeps provider turns without timing decoding, and timing round-trips", () => {
    const withoutTiming = decodeProviderTurnJson(providerTurnWire);
    expect(withoutTiming.timing).toBeUndefined();

    const withTiming = decodeProviderTurnJson({
      ...providerTurnWire,
      timing: { firstOutputMs: 412, outputMs: 1_530 },
    });
    expect(withTiming.timing).toEqual({ firstOutputMs: 412, outputMs: 1_530 });
    expect(encodeProviderTurnJson(withTiming)).toEqual({
      ...providerTurnWire,
      timing: { firstOutputMs: 412, outputMs: 1_530 },
    });
    // A server that never heard of timing must not see the key from an older client either.
    expect(encodeProviderTurnJson(withoutTiming)).toEqual(providerTurnWire);
  });

  it("accepts partially reported timing", () => {
    const turn = decodeProviderTurnJson({
      ...providerTurnWire,
      timing: { outputMs: 900 },
    });
    expect(turn.timing).toEqual({ outputMs: 900 });
  });

  it("carries maxOutputTokens on turn and thread usage snapshots when reported", () => {
    const turnUsage = decodeTokenUsage({
      usedTokens: 12_345,
      maxOutputTokens: 65_536,
      updatedAt: "2026-04-20T00:00:05.000Z",
    });
    expect(turnUsage.maxOutputTokens).toBe(65_536);
    expect(encodeTokenUsage(turnUsage).maxOutputTokens).toBe(65_536);

    expect(
      decodeTokenUsage({ usedTokens: 12_345, updatedAt: "x" }).maxOutputTokens,
    ).toBeUndefined();

    const threadUsage = decodeThreadUsage({
      usedTokens: 20_000,
      maxOutputTokens: 128_000,
    });
    expect(threadUsage.maxOutputTokens).toBe(128_000);
    expect(decodeThreadUsage({ usedTokens: 20_000 }).maxOutputTokens).toBeUndefined();
  });

  it("keeps model limits optional on both old and new wire forms", () => {
    const oldModel = {
      slug: "gemini-4-neon",
      name: "Gemini 4 Neon",
      isCustom: false,
      capabilities: null,
    };
    expect(decodeModel(oldModel).limits).toBeUndefined();
    expect(encodeModel(decodeModel(oldModel))).toEqual(oldModel);

    const model = decodeModel({
      slug: "gemini-4-neon",
      name: "Gemini 4 Neon",
      isCustom: false,
      capabilities: null,
      limits: {
        contextWindowTokens: 1_048_576,
        contextWindowOptionTokens: { "1m": 1_048_576, "200k": 204_800 },
        maxInputTokens: 983_040,
        maxOutputTokens: 65_536,
        sharedOutputBudget: true,
      },
    });
    expect(model.limits).toEqual({
      contextWindowTokens: 1_048_576,
      contextWindowOptionTokens: { "1m": 1_048_576, "200k": 204_800 },
      maxInputTokens: 983_040,
      maxOutputTokens: 65_536,
      sharedOutputBudget: true,
    });
    expect(encodeModel(model).limits).toEqual({
      contextWindowTokens: 1_048_576,
      contextWindowOptionTokens: { "1m": 1_048_576, "200k": 204_800 },
      maxInputTokens: 983_040,
      maxOutputTokens: 65_536,
      sharedOutputBudget: true,
    });
  });

  it("decodes monthly quota windows alongside session and weekly ones", () => {
    const window = decodeUsageWindow({
      id: "monthly-spend",
      kind: "monthly",
      label: "Monthly window",
      usedPercent: 42,
    });
    expect(window.kind).toBe("monthly");
    expect(decodeUsageWindow({ ...window, kind: "session" }).kind).toBe("session");
    expect(decodeUsageWindow({ ...window, kind: "weekly" }).kind).toBe("weekly");
  });
});
