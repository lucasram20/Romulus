import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import { UsageDashboardView } from "~/components/UsageDashboardView";
import { ContextVialGlass } from "~/components/vial/ContextVialGlass";
import { ContextVialPill, contextVialRingDash } from "~/components/vial/ContextVialPill";
import { ContextVialPopover, isVialPopoverDismissKey } from "~/components/vial/ContextVialPopover";
import {
  RomProviderQuotaTabs,
  resolveActiveQuotaTab,
} from "~/components/vial/RomProviderQuotaTabs";
import { RomUsageBar, romUsageBarShare } from "~/components/vial/RomUsageBar";
import {
  ROM_CONTEXT_WINDOW_CATALOG,
  ROM_CONTEXT_WINDOW_UNREPORTED,
  ROM_QUOTA_UNEXPOSED,
  contextWindowSourceLabel,
  describeComposerVialPill,
  describeProviderQuotaTab,
  describeProviderQuotaTabs,
  describeQuotaExposure,
  describeReset,
  describeVialPopover,
  formatQuotaPercent,
  formatResetCountdown,
  formatResetInstant,
  formatSharePercent,
  formatTickLabel,
  formatTokenExact,
  formatTokenShort,
  formatWindowTokens,
  lookupContextCatalog,
  normalizeRomModelKey,
  quotaRemainingPercent,
  quotaWindowFor,
  replyReserveShare,
  resolveContextWindow,
  resolveProviderUsageCard,
  selectQuotaWindowsForModel,
  tokenSegments,
  vialTicks,
  type RomContextWindowResolution,
  type RomProviderUsageInput,
  type RomQuotaWindowInput,
} from "~/components/vial/romContextVialModel";
import { createRomLocalSettingsStore } from "~/state/romLocalSettings";

class MemoryStorage {
  readonly entries = new Map<string, string>();

  getItem(key: string): string | null {
    return this.entries.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.entries.set(key, value);
  }
}

function expectClose(actual: number | null | undefined, expected: number, precision = 6): void {
  const value = typeof actual === "number" ? actual : Number.NaN;
  expect(Math.abs(value - expected)).toBeLessThan(1 / 10 ** precision);
}

const NOW = "2026-01-01T10:00:00.000Z";

const QUOTA_WINDOWS: ReadonlyArray<RomQuotaWindowInput> = [
  {
    id: "session",
    kind: "session",
    label: "5h",
    usedPercent: 13,
    resetsAt: "2026-01-01T12:15:00.000Z",
  },
  {
    id: "weekly",
    kind: "weekly",
    label: "Weekly",
    usedPercent: 62.5,
    resetsAt: "2026-01-03T09:00:00.000Z",
  },
  { id: "monthly", kind: "monthly", label: "Monthly", usedPercent: 88 },
];

function antigravityContext(): RomContextWindowResolution {
  return resolveContextWindow({
    provider: "antigravity-cli-acp",
    model: "gemini-4-neon",
    usedTokens: 262_144,
    replyReserveTokens: 65_536,
  });
}

function popoverInput() {
  return {
    activeModel: "gemini-4-neon",
    context: antigravityContext(),
    cachedTokens: 180_000,
    freshInputTokens: 60_000,
    outputTokens: 22_144,
    tokensPerSecond: 84.5,
    timeToFirstTokenMs: 640,
    windows: QUOTA_WINDOWS,
    now: NOW,
  };
}

function localProvider(): RomProviderUsageInput {
  return {
    instanceId: "local-vllm",
    provider: "local vllm",
    displayName: "Local vLLM",
    activeModel: "llama-4-70b",
    usedTokens: 32_000,
    health: "degraded",
    windows: [],
    localTotals: {
      tokensProcessed: 987_654,
      cacheHitShare: 0.812,
      tokensPerSecond: 42.4,
    },
  };
}

describe("context window catalog", () => {
  test("covers the whole Antigravity CLI ACP roster with 1M windows", () => {
    const roster = [
      "gemini-4-neon",
      "gemini-4-carbon",
      "gemini-4-hydrogen",
      "orchestrator-neon",
      "orchestrator-carbon",
      "orchestrator-argon",
    ];
    for (const model of roster) {
      const resolved = resolveContextWindow({ provider: "antigravity-cli-acp", model });
      expect(resolved.windowTokens).toBe(1_048_576);
      expect(resolved.outputTokens).toBe(65_536);
      expect(resolved.source).toBe("catalog");
      expect(resolved.sourceLabel).toBe("Catalog");
    }
    for (const model of ["claude-opus-5-5", "claude-sonnet-5-5"]) {
      const resolved = resolveContextWindow({ provider: "Antigravity CLI ACP", model });
      expect(resolved.windowTokens).toBe(1_000_000);
      expect(resolved.outputTokens).toBe(128_000);
    }
    const antigravity = ROM_CONTEXT_WINDOW_CATALOG.antigravity;
    expect(Object.keys(antigravity?.models ?? {})).toHaveLength(8);
  });

  test("resolves Codex models from the offline catalog before turn one", () => {
    expect(resolveContextWindow({ provider: "codex", model: "gpt-6-astra" }).windowTokens).toBe(
      272_000,
    );
    expect(resolveContextWindow({ provider: "codex", model: "gpt-6.1-sol" }).windowTokens).toBe(
      500_000,
    );
    const fallback = resolveContextWindow({ provider: "codex", model: "unlisted-model" });
    expect(fallback.windowTokens).toBe(272_000);
    expect(fallback.sourceLabel).toBe("Catalog");
    expect(lookupContextCatalog("codex", "gpt-6.1-sol")?.provider.label).toBe("Codex");
  });

  test("resolves Cursor and Grok Build models without inventing a default", () => {
    expect(resolveContextWindow({ provider: "cursor", model: "composer-2.5" }).windowTokens).toBe(
      200_000,
    );
    expect(resolveContextWindow({ provider: "cursor", model: "grok-4.7" }).windowTokens).toBe(
      256_000,
    );
    const unknown = resolveContextWindow({ provider: "cursor", model: "unlisted" });
    expect(unknown.windowTokens).toBeNull();
    expect(unknown.source).toBe("unknown");
    expect(unknown.ticks).toEqual([]);
  });

  test("normalizes vendor prefixes and dotted model ids", () => {
    expect(normalizeRomModelKey("gpt-6.1-sol")).toBe("gpt-6-1-sol");
    expect(lookupContextCatalog("codex", "openai/gpt-6.1-sol")?.entry.windowTokens).toBe(500_000);
    expect(lookupContextCatalog("nobody", "anything")).toBeNull();
  });
});

describe("resolveContextWindow precedence", () => {
  test("prefers a live reported limit that fits the used tokens", () => {
    const resolved = resolveContextWindow({
      provider: "claude-code",
      model: "any",
      reportedMaxTokens: 400_000,
      usedTokens: 100_000,
    });
    expect(resolved.windowTokens).toBe(400_000);
    expect(resolved.source).toBe("live");
    expect(resolved.sourceLabel).toBe("Live");
    expectClose(resolved.usedShare, 0.25);
  });

  test("protects an explicit 1m selection from a stale 200K bridge default", () => {
    const stale = resolveContextWindow({
      provider: "claude-code",
      model: "any",
      reportedMaxTokens: 200_000,
      usedTokens: 1_000,
      contextWindowOption: "1m",
    });
    expect(stale.reportedStale).toBe(true);
    expect(stale.windowTokens).toBe(1_000_000);
    expect(stale.source).toBe("selection");

    const fresh = resolveContextWindow({
      provider: "claude-code",
      model: "any",
      reportedMaxTokens: 1_000_000,
      contextWindowOption: "1m",
    });
    expect(fresh.reportedStale).toBe(false);
    expect(fresh.source).toBe("live");
  });

  test("ignores reported limits that cannot hold the used tokens", () => {
    const resolved = resolveContextWindow({
      provider: "claude-code",
      model: "any",
      reportedMaxTokens: 50_000,
      usedTokens: 90_000,
    });
    expect(resolved.windowTokens).toBe(1_000_000);
    expect(resolved.source).toBe("catalog");
  });

  test("honors the selected 200k option when nothing is reported", () => {
    const resolved = resolveContextWindow({
      provider: "custom-acp",
      model: "whatever",
      contextWindowOption: "200k",
    });
    expect(resolved.windowTokens).toBe(200_000);
    expect(resolved.source).toBe("selection");
    expect(vialTicks(resolved.windowTokens).map((tick) => tick.label)).toEqual([
      "50K",
      "100K",
      "150K",
    ]);
  });

  test("uses a per-instance override for custom ACP and local models only", () => {
    const resolved = resolveContextWindow({
      provider: "local vllm",
      model: "llama-4-70b",
      instanceId: "local-1",
      overrides: { "local-1": 32_768 },
    });
    expect(resolved.windowTokens).toBe(32_768);
    expect(resolved.source).toBe("override");
    expect(resolved.sourceLabel).toBe("Override");
    expect(resolved.outputTokens).toBeNull();

    const catalogued = resolveContextWindow({
      provider: "codex",
      model: "unlisted",
      instanceId: "codex",
      overrides: { codex: 12_345 },
    });
    expect(catalogued.source).toBe("catalog");
    expect(catalogued.windowTokens).toBe(272_000);
  });

  test("admits an unknown window instead of guessing", () => {
    const resolved = resolveContextWindow({ provider: "totally-custom", model: "mystery" });
    expect(resolved.windowTokens).toBeNull();
    expect(resolved.sourceLabel).toBe("Unreported");
    expect(resolved.ticks).toEqual([]);
    expect(resolved.replyReserveShare).toBe(0);
    expect(formatWindowTokens(resolved.windowTokens)).toBe(ROM_CONTEXT_WINDOW_UNREPORTED);
  });

  test("derives the reply reserve from the catalog output window", () => {
    const resolved = antigravityContext();
    expect(resolved.outputTokens).toBe(65_536);
    expect(resolved.replyReserveTokens).toBe(65_536);
    expectClose(resolved.replyReserveShare, 0.0625);
    expect(replyReserveShare(2_000_000, 1_000_000)).toBe(0.5);
    expect(replyReserveShare(4_000, null)).toBe(0);
  });
});

describe("vial ticks and formatting", () => {
  test("graduates ticks per window size", () => {
    expect(vialTicks(1_000_000).map((tick) => tick.label)).toEqual(["250K", "500K", "750K"]);
    expect(vialTicks(1_048_576).map((tick) => tick.label)).toEqual(["256K", "512K", "768K"]);
    expect(vialTicks(512_000).map((tick) => tick.label)).toEqual(["128K", "256K", "384K"]);
    expect(vialTicks(272_000).map((tick) => tick.label)).toEqual(["68K", "136K", "204K"]);
    expect(vialTicks(200_000).map((tick) => tick.label)).toEqual(["50K", "100K", "150K"]);
    expect(vialTicks(128_000).map((tick) => tick.label)).toEqual(["32K", "64K", "96K"]);
    expect(vialTicks(300_000).map((tick) => tick.label)).toEqual(["75K", "150K", "225K"]);
    expect(vialTicks(null)).toEqual([]);
    expectClose(vialTicks(1_048_576)[0]?.share, 0.25);
    expect(formatTickLabel(1_048_576, 262_144)).toBe("256K");
    expect(formatTickLabel(200_000, 50_000)).toBe("50K");
  });

  test("formats token counts honestly", () => {
    expect(formatTokenShort(1_000_000)).toBe("1M");
    expect(formatTokenShort(1_048_576)).toBe("1.05M");
    expect(formatTokenShort(250_000)).toBe("250K");
    expect(formatTokenShort(512)).toBe("512");
    expect(formatTokenExact(1_234_567)).toBe("1,234,567");
    expect(formatTokenExact(-5)).toBe("0");
    expect(formatWindowTokens(1_048_576)).toBe("1M");
    expect(formatWindowTokens(272_000)).toBe("272K");
    expect(formatWindowTokens(null)).toBe("Limit not reported");
    expect(formatQuotaPercent(87.4)).toBe("87%");
    expect(formatQuotaPercent(-20)).toBe("0%");
    expect(formatSharePercent(0.956)).toBe("95.6%");
    expect(formatSharePercent(null)).toBe("Not reported");
    expect(contextWindowSourceLabel("override")).toBe("Override");
  });

  test("quota helpers read only provider-reported windows", () => {
    expect(quotaWindowFor(QUOTA_WINDOWS, "session")?.id).toBe("session");
    expect(quotaWindowFor(QUOTA_WINDOWS, "other")).toBeNull();
    expect(quotaRemainingPercent({ id: "a", kind: "session", label: "5h", usedPercent: 13 })).toBe(
      87,
    );
    expect(describeQuotaExposure([])).toEqual({
      supported: false,
      message: ROM_QUOTA_UNEXPOSED,
    });
    expect(describeQuotaExposure(QUOTA_WINDOWS)).toEqual({ supported: true, message: null });
    expect(formatResetCountdown("2026-01-01T12:15:00.000Z", NOW)).toBe("2h 15m");
    expect(formatResetCountdown("2026-01-03T09:00:00.000Z", NOW)).toBe("1d 23h");
    expect(formatResetCountdown("2026-01-01T09:59:00.000Z", NOW)).toBe("now");
    expect(formatResetCountdown("nonsense", NOW)).toBeNull();
    expect(formatResetInstant("2026-01-01T12:15:00.000Z")).toBe("resets 2026-01-01 12:15 UTC");
    expect(describeReset(null, NOW)).toBeNull();
  });

  test("splits cached, fresh, output, and reply reserve against the window", () => {
    const segments = tokenSegments({
      cachedTokens: 180_000,
      freshInputTokens: 60_000,
      outputTokens: 22_144,
      replyReserveTokens: 65_536,
      windowTokens: 1_048_576,
    });
    expect(segments.map((segment) => segment.key)).toEqual([
      "cached",
      "fresh",
      "output",
      "replyReserve",
    ]);
    expect(segments.map((segment) => segment.label)).toEqual([
      "cached",
      "fresh",
      "output",
      "reply reserve",
    ]);
    expect(segments[0]?.tokens).toBe(180_000);
    expectClose(segments[3]?.share, 0.0625);

    const unknown = tokenSegments({
      cachedTokens: 0,
      freshInputTokens: 0,
      outputTokens: 0,
      replyReserveTokens: 0,
      windowTokens: null,
    });
    expect(unknown.every((segment) => segment.share === 0)).toBe(true);
  });
});

describe("composer pill model", () => {
  test("reads as quota left, cache hit rate, and context share", () => {
    const model = describeComposerVialPill({
      windowTokens: 200_000,
      usedTokens: 70_000,
      quotaWindow: { id: "s", kind: "session", label: "5h", usedPercent: 13 },
      cacheHitShare: 0.956,
    });
    expect(model.quotaText).toBe("5h 87% left");
    expect(model.cacheText).toBe("Cache 95.6%");
    expect(model.contextPercent).toBe(35);
    expect(model.ringPercent).toBe(35);
    expect(model.contextText).toBe("35%");
    expect(model.title).toBe("Context: 35% of 200K used");
  });

  test("falls back to raw tokens when the limit is unreported", () => {
    const model = describeComposerVialPill({ windowTokens: null, usedTokens: 12_345 });
    expect(model.quotaText).toBeNull();
    expect(model.cacheText).toBeNull();
    expect(model.contextPercent).toBeNull();
    expect(model.contextText).toBe("12,345 tok");
    expect(model.title).toContain(ROM_CONTEXT_WINDOW_UNREPORTED);
    expect(contextVialRingDash(null)).toBe("0 100");
    expect(contextVialRingDash(35)).toBe("35 100");
    expect(contextVialRingDash(180)).toBe("100 100");
  });
});

describe("popover model", () => {
  test("lists model, quota windows, throughput, and cache rows", () => {
    const model = describeVialPopover(popoverInput());
    expect(model.usedText).toBe("25% used");
    expect(model.freeText).toBe("75% free");
    expect(model.windowLabel).toBe("1M");
    expect(model.rows.map((row) => row.key)).toEqual([
      "model",
      "session",
      "weekly",
      "monthly",
      "throughput",
      "cache",
    ]);
    expect(model.rows[0]?.value).toBe("gemini-4-neon");
    expect(model.rows[1]?.value).toBe("13% used · resets 2h 15m");
    expect(model.rows[2]?.value).toBe("63% used · resets 1d 23h");
    expect(model.rows[3]?.value).toBe("88% used");
    expect(model.rows[4]?.value).toBe("84.5 tok/s · TTFT 640 ms");
    expect(model.rows[5]?.value).toBe("75% hit");
    expect(model.throughputText).toBe("84.5 tok/s");
    expect(model.timeToFirstTokenText).toBe("640 ms");
  });

  test("omits the monthly row and says Not exposed without windows", () => {
    const model = describeVialPopover({
      activeModel: "gpt-6-astra",
      context: resolveContextWindow({ provider: "codex", model: "gpt-6-astra" }),
      cachedTokens: 0,
      freshInputTokens: 0,
      outputTokens: 0,
      windows: [],
      now: NOW,
    });
    expect(model.rows.map((row) => row.key)).toEqual([
      "model",
      "session",
      "weekly",
      "throughput",
      "cache",
    ]);
    expect(model.rows[1]?.value).toBe("Not exposed");
    expect(model.rows[3]?.value).toBe("Not reported");
    expect(model.rows[4]?.value).toBe("Not reported");
    expect(model.contextPercent).toBe(0);
  });
});

describe("provider quota tabs model", () => {
  test("builds one bar per exposed window with warning tone below 20 percent left", () => {
    const tab = describeProviderQuotaTab({
      instanceId: "antigravity",
      provider: "Antigravity CLI ACP",
      displayName: "Antigravity",
      activeModel: "gemini-4-neon",
      health: "ok",
      windows: QUOTA_WINDOWS,
      subagentCount: 4,
      now: NOW,
    });
    expect(tab.petId).toBe("drift");
    expect(tab.healthLabel).toBe("Healthy");
    expect(tab.swarmChip).toBe("Swarm/Sub · 4");
    expect(tab.bars.map((bar) => bar.key)).toEqual(["session", "weekly", "monthly"]);
    expect(tab.bars.map((bar) => bar.remainingPercent)).toEqual([87, 37.5, 12]);
    expect(tab.bars.map((bar) => bar.warning)).toEqual([false, false, true]);
    expect(tab.bars[0]?.resetText).toBe("resets 2h 15m");
    expect(tab.bars[0]?.label).toBe("5h");
    expect(tab.exposureMessage).toBeNull();
  });

  test("reports unsupported providers and skips the swarm chip", () => {
    const tabs = describeProviderQuotaTabs([
      {
        instanceId: "local",
        provider: "local acp",
        displayName: "Local ACP",
        activeModel: "custom",
        windows: [],
      },
    ]);
    expect(tabs).toHaveLength(1);
    expect(tabs[0]?.petId).toBe("relay");
    expect(tabs[0]?.swarmChip).toBeNull();
    expect(tabs[0]?.bars).toEqual([]);
    expect(tabs[0]?.exposureMessage).toBe(ROM_QUOTA_UNEXPOSED);
    expect(tabs[0]?.healthLabel).toBe("Unknown");
  });
});

describe("ContextVialGlass", () => {
  test("draws the full glass with graduated ticks and a translated liquid group", () => {
    const markup = renderToStaticMarkup(
      <ContextVialGlass
        windowTokens={1_000_000}
        usedTokens={350_000}
        replyReserveTokens={128_000}
        label="Context vial"
      />,
    );
    expect(markup).toContain('viewBox="0 0 64 240"');
    expect(markup).toContain('role="img"');
    expect(markup).toContain('aria-label="Context vial"');
    expect(markup).toContain(
      "transition-transform duration-[360ms] ease-out motion-reduce:transition-none",
    );
    expect(markup).toContain("translateY(");
    expect(markup).toContain('data-rom-vial-tick="250000"');
    expect(markup).toContain('data-rom-vial-tick="500000"');
    expect(markup).toContain('data-rom-vial-tick="750000"');
    expect(markup).toContain(">250K</text>");
    expect(markup).not.toContain('stroke-dasharray="4 5"');
    expect(markup).not.toContain("data-rom-vial-empty");
    expect(markup).toContain('data-rom-vial-tone="context"');
  });

  test("shows a dashed empty glass that admits the limit is not reported", () => {
    const markup = renderToStaticMarkup(
      <ContextVialGlass windowTokens={null} usedTokens={9_000} />,
    );
    expect(markup).toContain('stroke-dasharray="4 5"');
    expect(markup).toContain("data-rom-vial-empty");
    expect(markup).toContain(">Limit</text>");
    expect(markup).toContain(">not reported</text>");
    expect(markup).not.toContain("data-rom-vial-tick");
    expect(markup).not.toContain("transition-transform");
    expect(markup).toContain("Limit not reported");
  });

  test("switches to the compact monitoring vial for quota windows", () => {
    const markup = renderToStaticMarkup(
      <ContextVialGlass variant="compact" remainingPercent={87} label="Antigravity 5-Hour quota" />,
    );
    expect(markup).toContain('viewBox="0 0 40 170"');
    expect(markup).toContain('data-rom-vial="compact"');
    expect(markup).toContain('data-rom-vial-tone="quota"');
    expect(markup).toContain(">87%</text>");
    expect(markup).toContain('aria-label="Antigravity 5-Hour quota"');
  });

  test("warns with the critical tone under twenty percent left", () => {
    const markup = renderToStaticMarkup(
      <ContextVialGlass variant="compact" remainingPercent={12} />,
    );
    expect(markup).toContain('data-rom-vial-tone="critical"');
  });
});

describe("ContextVialPill", () => {
  test("renders each segment and a pathLength ring for the context share", () => {
    const markup = renderToStaticMarkup(
      <ContextVialPill
        windowTokens={200_000}
        usedTokens={70_000}
        quotaWindow={{ id: "s", kind: "session", label: "5h", usedPercent: 13 }}
        cacheHitShare={0.956}
      />,
    );
    expect(markup).toContain('aria-haspopup="dialog"');
    expect(markup).toContain('aria-expanded="false"');
    expect(markup).toContain("5h 87% left");
    expect(markup).toContain("Cache 95.6%");
    expect(markup).toContain('data-rom-vial-ring="35"');
    expect(markup).toContain('pathLength="100"');
    expect(markup).toContain('stroke-dasharray="35 100"');
    expect(markup).toContain("motion-reduce:transition-none");
    expect(markup).toContain('data-rom-vial-pill-segment="context"');
  });

  test("reports raw tokens when the window is unknown", () => {
    const markup = renderToStaticMarkup(
      <ContextVialPill windowTokens={null} usedTokens={12_345} expanded />,
    );
    expect(markup).toContain("12,345 tok");
    expect(markup).toContain('aria-expanded="true"');
    expect(markup).toContain("Limit not reported");
    expect(markup).not.toContain('data-rom-vial-pill-segment="cache"');
  });
});

describe("ContextVialPopover", () => {
  test("stays closed until asked and dismisses on Escape", () => {
    const markup = renderToStaticMarkup(
      <ContextVialPopover open={false} onClose={() => undefined} input={popoverInput()} />,
    );
    expect(markup).toBe("");
    expect(isVialPopoverDismissKey("Escape")).toBe(true);
    expect(isVialPopoverDismissKey("Enter")).toBe(false);
  });

  test("renders a dialog with the vial, segments, rows, and provider tabs", () => {
    const tabs = describeProviderQuotaTabs([
      {
        instanceId: "antigravity",
        provider: "Antigravity CLI ACP",
        displayName: "Antigravity",
        activeModel: "gemini-4-neon",
        health: "ok",
        windows: QUOTA_WINDOWS,
        subagentCount: 2,
        now: NOW,
      },
      {
        instanceId: "local",
        provider: "local acp",
        displayName: "Local ACP",
        activeModel: "custom",
        windows: [],
      },
    ]);
    const markup = renderToStaticMarkup(
      <ContextVialPopover
        open
        onClose={() => undefined}
        input={popoverInput()}
        providerTabs={tabs}
      />,
    );
    expect(markup).toContain('role="dialog"');
    expect(markup).toContain('aria-label="Context vial"');
    expect(markup).toContain('aria-modal="false"');
    expect(markup).toContain("w-[400px]");
    expect(markup).toContain("min-h-[330px]");
    expect(markup).toContain("data-rom-vial-segments");
    expect(markup).toContain("25% used");
    expect(markup).toContain("75% free");
    expect(markup).toContain("Active Model");
    expect(markup).toContain("5h Quota");
    expect(markup).toContain("Weekly Quota");
    expect(markup).toContain("Monthly Quota");
    expect(markup).toContain("Throughput");
    expect(markup).toContain("Cache");
    expect(markup).toContain("TTFT 640 ms · 84.5 tok/s");
    expect(markup).toContain("84.5 tok/s");
    expect(markup).not.toContain("tok/s tok/s");
    expect(markup).toContain("reply reserve");
    expect(markup).toContain("87% left");
    expect(markup).toContain("Swarm/Sub · 2");
    expect(markup).toContain('data-rom-quota-tab="antigravity"');
    expect(markup).toContain('data-rom-quota-tab="local"');
    expect(markup).toContain('aria-pressed="true"');
    expect(markup).toContain("Close vial");
    expect(markup).toContain("1M · Catalog");
  });

  test("follows the stored rom.vialVisual preference", () => {
    const storage = new MemoryStorage();
    const store = createRomLocalSettingsStore(storage);
    store.getState().setVialVisual("bars");
    expect(storage.getItem("rom.vialVisual")).toBe("bars");

    const stored = renderToStaticMarkup(
      <ContextVialPopover
        open
        onClose={() => undefined}
        input={popoverInput()}
        vialVisualStore={store}
      />,
    );
    expect(stored).toContain('data-rom-vial-visual="bars"');
    expect(stored).toContain('data-rom-vial-visual-option="bars"');
    expect(stored).not.toContain('data-rom-vial="full"');

    const override = renderToStaticMarkup(
      <ContextVialPopover
        open
        onClose={() => undefined}
        input={popoverInput()}
        vialVisualStore={store}
        vialVisual="vial"
      />,
    );
    expect(override).toContain('data-rom-vial-visual="vial"');
    expect(override).toContain('data-rom-vial="full"');
  });

  test("renders the multi-provider footer only when there are providers", () => {
    const markup = renderToStaticMarkup(
      <ContextVialPopover open onClose={() => undefined} input={popoverInput()} />,
    );
    expect(markup).not.toContain("data-rom-quota-tabs");
  });
});

describe("RomUsageBar", () => {
  test("fills from the remaining share by default and from used in used mode", () => {
    expectClose(romUsageBarShare(13), 0.87);
    expectClose(romUsageBarShare(13, "remaining", 87), 0.87);
    expectClose(romUsageBarShare(13, "used"), 0.13);
    expect(romUsageBarShare(Number.NaN, "used")).toBe(0);

    const markup = renderToStaticMarkup(
      <RomUsageBar label="5h" usedPercent={13} remainingPercent={87} resetText="resets 2h 15m" />,
    );
    expect(markup).toContain('data-rom-usage-bar="5h"');
    expect(markup).toContain('role="progressbar"');
    expect(markup).toContain('aria-valuenow="87"');
    expect(markup).toContain("87% left");
    expect(markup).toContain("width:87.0%");
    expect(markup).toContain("resets 2h 15m");
  });

  test("uses the warning fill when a window is nearly spent", () => {
    const markup = renderToStaticMarkup(
      <RomUsageBar label="Monthly" usedPercent={88} remainingPercent={12} warning mode="used" />,
    );
    expect(markup).toContain("bg-rose-500");
    expect(markup).toContain("88% used");
  });
});

describe("RomProviderQuotaTabs", () => {
  test("resolves the requested tab and falls back to the first", () => {
    const tabs = describeProviderQuotaTabs([
      {
        instanceId: "a",
        provider: "Claude Code",
        displayName: "Claude",
        activeModel: "opus",
      },
      { instanceId: "b", provider: "Codex", displayName: "Codex", activeModel: "astra" },
    ]);
    expect(resolveActiveQuotaTab(tabs, "b")?.instanceId).toBe("b");
    expect(resolveActiveQuotaTab(tabs, "missing")?.instanceId).toBe("a");
    expect(resolveActiveQuotaTab([], "a")).toBeNull();

    const markup = renderToStaticMarkup(<RomProviderQuotaTabs tabs={tabs} activeInstanceId="b" />);
    expect(markup).toContain('role="tablist"');
    expect(markup).toContain('aria-selected="true" data-rom-quota-tab="b"');
    expect(markup).toContain('data-rom-quota-panel="b"');
    expect(markup).toContain(ROM_QUOTA_UNEXPOSED);
    expect(renderToStaticMarkup(<RomProviderQuotaTabs tabs={[]} />)).toBe("");
  });
});

describe("resolveProviderUsageCard", () => {
  test("keeps real local totals and refuses to invent quota", () => {
    const card = resolveProviderUsageCard(localProvider());
    expect(card.petId).toBe("relay");
    expect(card.healthLabel).toBe("Degraded");
    expect(card.monitoringVials).toEqual([]);
    expect(card.quotaExposure.supported).toBe(false);
    expect(card.localRows.map((row) => row.value)).toEqual(["987,654", "81.2%", "42.4 tok/s"]);
    expect(card.context.windowTokens).toBeNull();
  });

  test("builds monitoring vials only for exposed windows", () => {
    const card = resolveProviderUsageCard({
      instanceId: "antigravity",
      provider: "Antigravity CLI ACP",
      displayName: "Antigravity",
      activeModel: "gemini-4-neon",
      usedTokens: 262_144,
      health: "ok",
      windows: QUOTA_WINDOWS,
      subagentCount: 3,
      now: NOW,
    });
    expect(card.monitoringVials.map((vial) => vial.key)).toEqual(["session", "weekly", "monthly"]);
    expect(card.monitoringVials.map((vial) => vial.label)).toEqual(["5-Hour", "Weekly", "Monthly"]);
    expect(card.monitoringVials[2]?.warning).toBe(true);
    expect(card.monitoringVials[0]?.resetText).toBe("resets 2h 15m");
    expect(card.swarmChip).toBe("Swarm/Sub · 3");
    expect(card.quotaExposure.supported).toBe(true);
  });

  test("applies stored overrides to custom instances", () => {
    const card = resolveProviderUsageCard(localProvider(), { "local-vllm": 65_536 });
    expect(card.context.windowTokens).toBe(65_536);
    expect(card.context.source).toBe("override");
  });
});

describe("UsageDashboardView", () => {
  test("renders a Prism monitoring card per provider", () => {
    const store = createRomLocalSettingsStore(new MemoryStorage());
    const markup = renderToStaticMarkup(
      <UsageDashboardView
        overridesStore={store}
        providers={[
          {
            instanceId: "antigravity",
            provider: "Antigravity CLI ACP",
            displayName: "Antigravity",
            activeModel: "gemini-4-neon",
            usedTokens: 262_144,
            health: "ok",
            accentColor: "oklch(0.7 0.1 300)",
            windows: QUOTA_WINDOWS,
            now: NOW,
          },
          localProvider(),
        ]}
      />,
    );
    expect(markup).toContain("data-rom-usage-dashboard");
    expect(markup).toContain('data-rom-usage-card="antigravity"');
    expect(markup).toContain('data-rom-usage-card="local-vllm"');
    expect(markup).toContain('data-rom-provider-health="ok"');
    expect(markup).toContain('data-rom-provider-health="degraded"');
    expect(markup).toContain('data-rom-context-source="catalog"');
    expect(markup).toContain('data-rom-context-window="1048576"');
    expect(markup).toContain("1M");
    expect(markup).toContain("Catalog");
    expect(markup).toContain('data-rom-pet="drift"');
    expect(markup).toContain('data-rom-monitoring-vial="session"');
    expect(markup).toContain('data-rom-monitoring-vial="weekly"');
    expect(markup).toContain('data-rom-monitoring-vial="monthly"');
    expect(markup).toContain('data-rom-monitoring-warning="true"');
    expect(markup).toContain("5-Hour");
    expect(markup).toContain("resets 2h 15m");
    expect(markup).toContain('viewBox="0 0 40 170"');
  });

  test("explains unexposed limits beside real local totals", () => {
    const store = createRomLocalSettingsStore(new MemoryStorage());
    const markup = renderToStaticMarkup(
      <UsageDashboardView overridesStore={store} providers={[localProvider()]} />,
    );
    expect(markup).toContain("data-rom-quota-unexposed");
    expect(markup).toContain(ROM_QUOTA_UNEXPOSED);
    expect(markup).toContain('data-rom-local-totals="local-vllm"');
    expect(markup).toContain("987,654");
    expect(markup).toContain("81.2%");
    expect(markup).toContain("42.4 tok/s");
    expect(markup).toContain('data-rom-context-source="unknown"');
    expect(markup).toContain("Limit not reported");
    expect(markup).not.toContain('data-rom-monitoring-vial="session"');
  });

  test("persists the per-instance context window override editor", () => {
    const storage = new MemoryStorage();
    const store = createRomLocalSettingsStore(storage);
    store.getState().setContextWindowOverride("local-vllm", 65_536);
    const markup = renderToStaticMarkup(
      <UsageDashboardView overridesStore={store} providers={[localProvider()]} />,
    );
    expect(markup).toContain('data-rom-context-override="local-vllm"');
    expect(markup).toContain("Context Window Override (Custom ACP / Local)");
    expect(markup).toContain("<details");
    expect(markup).toContain('value="65536"');
    expect(markup).toContain("Saving 65,536 tokens for this instance.");
    expect(markup).toContain('data-rom-context-source="override"');
    expect(markup).toContain('data-rom-context-window="65536"');
  });

  test("says so when no provider is configured", () => {
    const store = createRomLocalSettingsStore(new MemoryStorage());
    const markup = renderToStaticMarkup(
      <UsageDashboardView overridesStore={store} providers={[]} />,
    );
    expect(markup).toContain("data-rom-usage-empty");
    expect(markup).toContain("No providers configured.");
  });

  test("selects the active model's quota pool and displays all multi-pool bars", () => {
    const antigravityPools: ReadonlyArray<RomQuotaWindowInput> = [
      { id: "3p-5h", kind: "session", label: "Claude and GPT models · 5-hour", usedPercent: 0 },
      { id: "gemini-5h", kind: "session", label: "Gemini Models · 5-hour", usedPercent: 11 },
      { id: "3p-weekly", kind: "weekly", label: "Claude and GPT models · Weekly", usedPercent: 50 },
      { id: "gemini-weekly", kind: "weekly", label: "Gemini Models · Weekly", usedPercent: 13 },
    ];
    const geminiWindows = selectQuotaWindowsForModel(antigravityPools, "gemini-4-neon");
    expect(quotaWindowFor(geminiWindows, "session")?.id).toBe("gemini-5h");
    expect(quotaWindowFor(geminiWindows, "weekly")?.id).toBe("gemini-weekly");

    const claudeWindows = selectQuotaWindowsForModel(antigravityPools, "claude-opus-5-5");
    expect(quotaWindowFor(claudeWindows, "session")?.id).toBe("3p-5h");
    expect(quotaWindowFor(claudeWindows, "weekly")?.id).toBe("3p-weekly");

    const tab = describeProviderQuotaTab({
      instanceId: "antigravity",
      provider: "antigravity",
      displayName: "Antigravity",
      activeModel: "gemini-4-neon",
      health: "ok",
      windows: antigravityPools,
      now: NOW,
    });
    expect(tab.bars.map((bar) => bar.key)).toEqual([
      "gemini-5h",
      "3p-5h",
      "gemini-weekly",
      "3p-weekly",
    ]);
    expect(tab.bars.map((bar) => bar.label)).toEqual([
      "Gemini · 5h",
      "Claude/GPT · 5h",
      "Gemini · Weekly",
      "Claude/GPT · Weekly",
    ]);
  });
});
