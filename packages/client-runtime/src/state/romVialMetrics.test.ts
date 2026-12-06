import { describe, expect, it } from "vite-plus/test";

import { deriveRomVialMetrics, type RomVialQuotaWindowInput } from "./romVialMetrics.ts";

const quotaWindow = (
  kind: RomVialQuotaWindowInput["kind"],
  usedPercent: number,
  label = `${kind} window`,
): RomVialQuotaWindowInput => ({
  id: kind,
  kind,
  label,
  usedPercent,
  resetsAt: kind === "session" ? "2026-04-20T05:00:00.000Z" : null,
});

describe("deriveRomVialMetrics", () => {
  it("derives turn speed and cache efficiency for the popover", () => {
    const metrics = deriveRomVialMetrics({
      turnTiming: { firstOutputMs: 412, outputMs: 1_530 },
      lastTurnTokens: { outputTokens: 300, cachedInputTokens: 90_000, inputTokens: 10_000 },
      subagentCount: 2,
    });
    expect(metrics.ttftMs).toBe(412);
    expect(metrics.tps).toBeCloseTo(196.1, 5);
    expect(metrics.cacheHitPercent).toBeCloseTo(90, 5);
    expect(metrics.subagentCount).toBe(2);
    expect(metrics.windowsSupported).toBe(false);
    expect(metrics.health).toBe("ok");
  });

  it("estimates tps from the turn duration when the output span was not timed", () => {
    expect(
      deriveRomVialMetrics({
        lastTurnTokens: { outputTokens: 100, durationMs: 2_000 },
      }).tps,
    ).toBe(50);
    expect(deriveRomVialMetrics({ turnTiming: { outputMs: 0 } }).tps).toBeNull();
    expect(
      deriveRomVialMetrics({ lastTurnTokens: { outputTokens: 0, durationMs: 2_000 } }).tps,
    ).toBeNull();
    expect(deriveRomVialMetrics({}).ttftMs).toBeNull();
  });

  it("leaves cache efficiency null until the turn reports both input counts", () => {
    expect(
      deriveRomVialMetrics({ lastTurnTokens: { cachedInputTokens: 90_000, inputTokens: 0 } })
        .cacheHitPercent,
    ).toBe(100);
    expect(
      deriveRomVialMetrics({ lastTurnTokens: { cachedInputTokens: 90_000 } }).cacheHitPercent,
    ).toBeNull();
    expect(
      deriveRomVialMetrics({ lastTurnTokens: { cachedInputTokens: 0, inputTokens: 0 } })
        .cacheHitPercent,
    ).toBeNull();
    expect(deriveRomVialMetrics({}).subagentCount).toBe(0);
  });

  it("maps the provider's 5h, weekly, and monthly quota windows", () => {
    const metrics = deriveRomVialMetrics({
      quotaWindows: [
        quotaWindow("session", 42, "5-hour window"),
        quotaWindow("weekly", 71, "Weekly window"),
        quotaWindow("monthly", 12, "Monthly window"),
        quotaWindow("other", 50),
      ],
    });
    expect(metrics.windowsSupported).toBe(true);
    expect(metrics.windows.fiveHour).toEqual({
      label: "5-hour window",
      usedPercent: 42,
      resetsAt: "2026-04-20T05:00:00.000Z",
    });
    expect(metrics.windows.weekly).toMatchObject({ label: "Weekly window", usedPercent: 71 });
    expect(metrics.windows.monthly).toMatchObject({ label: "Monthly window", usedPercent: 12 });
    expect(metrics.health).toBe("ok");
  });

  it("grades health from the worst window the provider reported", () => {
    expect(deriveRomVialMetrics({ quotaWindows: [quotaWindow("weekly", 100)] }).health).toBe(
      "exhausted",
    );
    expect(deriveRomVialMetrics({ quotaWindows: [quotaWindow("monthly", 80)] }).health).toBe(
      "limited",
    );
    expect(
      deriveRomVialMetrics({
        quotaWindows: [quotaWindow("session", 10), quotaWindow("weekly", 75)],
      }).health,
    ).toBe("limited");
    // A provider that reports no windows yet still supports them stays healthy.
    expect(deriveRomVialMetrics({ quotaWindows: [] }).windowsSupported).toBe(true);
    expect(deriveRomVialMetrics({ quotaWindows: [] }).health).toBe("ok");
  });
});
