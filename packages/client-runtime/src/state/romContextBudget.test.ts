import { describe, expect, it } from "vite-plus/test";

import {
  computeVialFillBreakdown,
  formatVialTickLabel,
  parseContextWindowOptionValue,
  resolveContextBudget,
  ROM_CONTEXT_AUTOCOMPACT_FRACTION,
  ROM_VIAL_WARNING_FILL_PERCENT,
  vialTicks,
  type RomContextBudget,
} from "./romContextBudget.ts";

const budget = (
  overrides: Partial<RomContextBudget>,
): Pick<
  RomContextBudget,
  "windowTokens" | "maxOutputTokens" | "sharedOutputBudget" | "autoCompactTokens"
> => ({
  windowTokens: 1_000_000,
  maxOutputTokens: 128_000,
  sharedOutputBudget: false,
  autoCompactTokens: 850_000,
  ...overrides,
});

describe("resolveContextBudget", () => {
  it("prefers a live session report that covers the used tokens", () => {
    const resolved = resolveContextBudget({
      driver: "codex",
      model: "gpt-6-astra",
      liveUsage: { usedTokens: 120_000, maxTokens: 272_000, autoCompactThreshold: 260_000 },
    });
    expect(resolved).toMatchObject({
      windowTokens: 272_000,
      source: "live",
      autoCompactTokens: 260_000,
      mismatchWarning: null,
    });
    expect(resolved.sourceLabel.length).toBeGreaterThan(0);
  });

  it("protects an explicit 1m selection from a buggy 200K stale live default", () => {
    const resolved = resolveContextBudget({
      driver: "claudeAgent",
      model: "claude-opus-5-5",
      selectedContextWindowTokens: 1_000_000,
      liveUsage: { usedTokens: 120_000, maxTokens: 200_000 },
    });
    expect(resolved).toMatchObject({
      windowTokens: 1_000_000,
      source: "selection",
      mismatchWarning: expect.any(String),
    });
    expect(resolved.mismatchWarning).toContain("200000");

    // Without an explicit selection, the same live report is trusted as the real window.
    expect(
      resolveContextBudget({
        driver: "claudeAgent",
        model: "claude-opus-5-5",
        liveUsage: { usedTokens: 120_000, maxTokens: 200_000 },
      }),
    ).toMatchObject({ windowTokens: 200_000, source: "live" });
  });

  it("falls past an inconsistent live report and says so", () => {
    const resolved = resolveContextBudget({
      driver: "codex",
      model: "gpt-6-astra",
      liveUsage: { usedTokens: 250_000, maxTokens: 200_000 },
    });
    expect(resolved).toMatchObject({
      windowTokens: 272_000,
      source: "catalog",
      mismatchWarning: expect.any(String),
    });
  });

  it("reads the selected context-window option from selection options and option token maps", () => {
    expect(
      resolveContextBudget({
        driver: "claudeAgent",
        model: "claude-opus-5-5",
        options: [{ id: "contextWindow", value: "1m" }],
      }),
    ).toMatchObject({ windowTokens: 1_000_000, source: "selection" });

    expect(
      resolveContextBudget({
        driver: "antigravity",
        model: "gemini-4-neon",
        contextWindowOptionTokens: { "200k": 204_800, "1m": 1_048_576 },
        options: [{ id: "context-window", value: "1m" }],
      }),
    ).toMatchObject({ windowTokens: 1_048_576, source: "selection" });

    // Without a server-reported option map, the choice value parses on its own.
    expect(
      resolveContextBudget({
        driver: "claudeAgent",
        model: "claude-opus-5-5",
        options: [{ id: "contextWindow", value: "1m" }],
      }),
    ).toMatchObject({ windowTokens: 1_000_000, source: "selection" });

    expect(parseContextWindowOptionValue("1m")).toBe(1_000_000);
    expect(parseContextWindowOptionValue("200k")).toBe(200_000);
    expect(parseContextWindowOptionValue("1048576")).toBe(1_048_576);
    expect(parseContextWindowOptionValue("1.5m")).toBe(1_500_000);
    expect(parseContextWindowOptionValue(272_000)).toBe(272_000);
    expect(parseContextWindowOptionValue(true)).toBeNull();
    expect(parseContextWindowOptionValue("auto")).toBeNull();
  });

  it("uses server-reported model limits before the offline catalog", () => {
    expect(
      resolveContextBudget({
        driver: "codex",
        model: "gpt-6.1-sol",
        serverModelLimits: {
          contextWindowTokens: 500_000,
          maxOutputTokens: 128_000,
          maxInputTokens: 400_000,
          sharedOutputBudget: false,
        },
      }),
    ).toMatchObject({
      windowTokens: 500_000,
      source: "server",
      maxOutputTokens: 128_000,
      maxInputTokens: 400_000,
    });
  });

  it("falls back to the offline catalog for every known model and harness", () => {
    // All 8 Antigravity CLI ACP models run at 1M with a shared 65,536 output budget.
    for (const model of [
      "gemini-4-neon",
      "gemini-4-carbon",
      "gemini-4-hydrogen",
      "orchestrator-neon",
      "orchestrator-carbon",
      "orchestrator-argon",
    ]) {
      expect(resolveContextBudget({ driver: "antigravity", model })).toMatchObject({
        windowTokens: 1_048_576,
        maxOutputTokens: 65_536,
        sharedOutputBudget: true,
        source: "catalog",
      });
    }
    for (const model of ["claude-opus-5-5", "claude-sonnet-5-5"]) {
      expect(resolveContextBudget({ driver: "antigravity", model })).toMatchObject({
        windowTokens: 1_000_000,
        maxOutputTokens: 128_000,
        source: "catalog",
      });
    }

    expect(resolveContextBudget({ driver: "codex", model: "gpt-6-astra" })).toMatchObject({
      windowTokens: 272_000,
      source: "catalog",
    });
    expect(resolveContextBudget({ driver: "codex", model: "gpt-6.1-sol" })).toMatchObject({
      windowTokens: 500_000,
      source: "catalog",
    });
    // Claude 1M, Cursor, and Grok Build by harness default, before turn 1.
    expect(
      resolveContextBudget({ driver: "claudeAgent", model: "claude-haiku-5-5" }),
    ).toMatchObject({ windowTokens: 1_000_000, source: "catalog" });
    expect(resolveContextBudget({ driver: "cursor", model: "auto" })).toMatchObject({
      windowTokens: 200_000,
      source: "catalog",
    });
    expect(resolveContextBudget({ driver: "grok", model: "grok-4.7" })).toMatchObject({
      windowTokens: 256_000,
      source: "catalog",
    });

    const autoCompact = resolveContextBudget({ driver: "codex", model: "gpt-6-astra" });
    expect(autoCompact.autoCompactTokens).toBe(
      Math.round(272_000 * ROM_CONTEXT_AUTOCOMPACT_FRACTION),
    );
  });

  it("honors a per-instance override for custom ACP and local models", () => {
    expect(
      resolveContextBudget({
        driver: "acpRegistry",
        model: "llama3:70b",
        contextWindowOverrideTokens: 131_072,
      }),
    ).toMatchObject({ windowTokens: 131_072, source: "override" });
  });

  it("returns an unknown window that renders a dashed empty vial", () => {
    expect(resolveContextBudget({ driver: "acpRegistry", model: "mystery-model" })).toMatchObject({
      windowTokens: null,
      source: "unknown",
      autoCompactTokens: null,
      mismatchWarning: null,
    });
    expect(
      resolveContextBudget({ driver: "acpRegistry", model: "mystery-model" }).sourceLabel,
    ).toContain("Unknown");
  });
});

describe("vialTicks", () => {
  it("labels quarter ticks for every window cleanly", () => {
    const labels = (windowTokens: number) =>
      vialTicks(windowTokens).ticks.map((tick) => tick.label);
    expect(labels(1_000_000)).toEqual(["250K", "500K", "750K"]);
    expect(labels(1_048_576)).toEqual(["256K", "512K", "768K"]);
    expect(labels(512_000)).toEqual(["128K", "256K", "384K"]);
    expect(labels(272_000)).toEqual(["68K", "136K", "204K"]);
    expect(labels(200_000)).toEqual(["50K", "100K", "150K"]);
    expect(labels(128_000)).toEqual(["32K", "64K", "96K"]);
    expect(labels(2_000_000)).toEqual(["500K", "1M", "1.5M"]);
    expect(labels(828_400)).toEqual(["200K", "400K", "600K"]);
  });

  it("switches to binary units only for power-of-two windows", () => {
    expect(vialTicks(1_048_576).binaryUnits).toBe(true);
    expect(vialTicks(2_097_152).binaryUnits).toBe(true);
    expect(vialTicks(1_000_000).binaryUnits).toBe(false);
    expect(vialTicks(1_048_576).ticks[0]).toMatchObject({ tokens: 262_144, label: "256K" });
    expect(vialTicks(828_400).ticks[0]).toMatchObject({ tokens: 200_000 });
    expect(formatVialTickLabel(1_500_000, false)).toBe("1.5M");
    expect(formatVialTickLabel(1_048_576, true)).toBe("1M");
    expect(vialTicks(0).ticks).toEqual([]);
  });
});

describe("computeVialFillBreakdown", () => {
  it("splits the fill into cached, fresh, and output segments that stack to the draw", () => {
    const breakdown = computeVialFillBreakdown(400_000, 300_000, 40_000, budget({}));
    expect(breakdown.percent).toBe(40);
    expect(breakdown.drawPercent).toBe(40);
    expect(breakdown.segments.map((segment) => segment.kind)).toEqual([
      "cached",
      "fresh",
      "output",
    ]);
    expect(breakdown.segments.map((segment) => segment.tokens)).toEqual([300_000, 60_000, 40_000]);
    const fractionSum = breakdown.segments.reduce((total, segment) => total + segment.fraction, 0);
    expect(fractionSum).toBeCloseTo(0.4, 6);
    expect(breakdown.freeTokens).toBe(600_000);
    expect(breakdown.usableInputTokens).toBe(600_000);
    expect(breakdown.replyReserve).toBe(0);
    expect(breakdown.severity).toBe("normal");
  });

  it("reserves room for replies only when the output budget is shared", () => {
    const shared = computeVialFillBreakdown(
      500_000,
      100_000,
      10_000,
      budget({ windowTokens: 1_048_576, maxOutputTokens: 65_536, sharedOutputBudget: true }),
    );
    expect(shared.replyReserve).toBeCloseTo(0.0625, 6);
    expect(shared.freeTokens).toBe(548_576);
    expect(shared.usableInputTokens).toBe(483_040);
  });

  it("grades severity against the warning line and the auto-compact threshold", () => {
    const warning = computeVialFillBreakdown(800_000, 0, 0, budget({ autoCompactTokens: 850_000 }));
    expect(warning.percent).toBe(80);
    expect(warning.severity).toBe("warning");

    const over = computeVialFillBreakdown(900_000, 0, 0, budget({}));
    expect(over.severity).toBe("over");

    const unclamped = computeVialFillBreakdown(1_200_000, 0, 0, budget({}));
    expect(unclamped.percent).toBe(120);
    expect(unclamped.drawPercent).toBe(100);
    expect(unclamped.severity).toBe("over");

    expect(
      computeVialFillBreakdown(
        700_000,
        0,
        0,
        budget({
          autoCompactTokens: Math.round((ROM_VIAL_WARNING_FILL_PERCENT / 100) * 1_000_000 - 1),
        }),
      ).severity,
    ).toBe("normal");
  });

  it("keeps a null window as a dashed empty vial over raw token counts", () => {
    const breakdown = computeVialFillBreakdown(
      120_000,
      80_000,
      5_000,
      budget({ windowTokens: null }),
    );
    expect(breakdown.percent).toBeNull();
    expect(breakdown.drawPercent).toBe(0);
    expect(breakdown.segments.map((segment) => segment.tokens)).toEqual([80_000, 35_000, 5_000]);
    expect(breakdown.segments.every((segment) => segment.fraction === 0)).toBe(true);
    expect(breakdown.freeTokens).toBeNull();
    expect(breakdown.usableInputTokens).toBeNull();
    expect(breakdown.severity).toBe("normal");
  });
});
