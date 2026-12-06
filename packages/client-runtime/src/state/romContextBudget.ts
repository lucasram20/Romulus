import { mFallback, msg } from "gt-i18n";
import type { M } from "gt-i18n";

export type RomContextBudgetSource =
  | "live"
  | "selection"
  | "server"
  | "catalog"
  | "override"
  | "unknown";

export interface RomContextBudget {
  readonly windowTokens: number | null;
  readonly maxInputTokens: number | null;
  readonly maxOutputTokens: number | null;
  readonly sharedOutputBudget: boolean;
  readonly autoCompactTokens: number | null;
  readonly source: RomContextBudgetSource;
  readonly sourceLabel: string;
  readonly mismatchWarning: string | null;
}

export interface RomContextBudgetLiveUsage {
  readonly usedTokens: number;
  readonly maxTokens?: number | null | undefined;
  readonly autoCompactThreshold?: number | null | undefined;
}

/** Mirrors the `limits` field the server reports on `ServerProviderModel`. */
export interface RomContextModelLimits {
  readonly contextWindowTokens?: number | null | undefined;
  readonly contextWindowOptionTokens?: Readonly<Record<string, number>> | null | undefined;
  readonly maxInputTokens?: number | null | undefined;
  readonly maxOutputTokens?: number | null | undefined;
  readonly sharedOutputBudget?: boolean | undefined;
}

export interface RomContextBudgetInput {
  readonly driver?: string | null | undefined;
  readonly model?: string | null | undefined;
  /** Token sizes the selection's context-window option offers, keyed by option id. */
  readonly contextWindowOptionTokens?: Readonly<Record<string, number>> | null | undefined;
  /** The selected context-window option's token size, already resolved by the caller. */
  readonly selectedContextWindowTokens?: number | null | undefined;
  /** The raw model selection options, for reading a `contextWindow` option by id. */
  readonly options?:
    | ReadonlyArray<{ readonly id: string; readonly value: string | boolean }>
    | null
    | undefined;
  readonly liveUsage?: RomContextBudgetLiveUsage | null | undefined;
  readonly serverModelLimits?: RomContextModelLimits | null | undefined;
  /** Per-instance user override, for custom ACP, Ollama, and vLLM setups. */
  readonly contextWindowOverrideTokens?: number | null | undefined;
}

/**
 * The buggy 200K default some providers keep reporting after a bigger window was selected.
 * A selection larger than this wins over a live report that still shows it.
 */
export const ROM_CONTEXT_STALE_DEFAULT_WINDOW_TOKENS = 200_000;

/** Where providers that auto-compact tend to trigger it, as a fraction of the window. */
export const ROM_CONTEXT_AUTOCOMPACT_FRACTION = 0.85;

/** Fill at or past this percentage warns before the auto-compact zone begins. */
export const ROM_VIAL_WARNING_FILL_PERCENT = 75;

interface RomCatalogWindow {
  readonly contextWindowTokens: number;
  readonly maxOutputTokens: number | null;
  readonly sharedOutputBudget: boolean;
  readonly maxInputTokens: number | null;
}

const antigravityMibWindow = (): RomCatalogWindow => ({
  contextWindowTokens: 1_048_576,
  maxOutputTokens: 65_536,
  sharedOutputBudget: true,
  maxInputTokens: 983_040,
});

const claudeMillionWindow = (): RomCatalogWindow => ({
  contextWindowTokens: 1_000_000,
  maxOutputTokens: 128_000,
  sharedOutputBudget: false,
  maxInputTokens: 1_000_000,
});

const plainWindow = (windowTokens: number): RomCatalogWindow => ({
  contextWindowTokens: windowTokens,
  maxOutputTokens: null,
  sharedOutputBudget: false,
  maxInputTokens: windowTokens,
});

/**
 * Offline fallback windows for models whose live report has not arrived yet (before turn 1)
 * or whose harness misreports. Every Antigravity CLI ACP model runs at 1M; Codex defaults
 * come from gpt-6-astra and gpt-6.1-sol; Claude runs 1M; Cursor and Grok Build compose
 * within 200K and 256K.
 */
const ROM_CONTEXT_MODEL_CATALOG: Readonly<Record<string, RomCatalogWindow>> = {
  "gemini-4-neon": antigravityMibWindow(),
  "gemini-4-carbon": antigravityMibWindow(),
  "gemini-4-hydrogen": antigravityMibWindow(),
  "orchestrator-neon": antigravityMibWindow(),
  "orchestrator-carbon": antigravityMibWindow(),
  "orchestrator-argon": antigravityMibWindow(),
  "claude-opus-5-5": claudeMillionWindow(),
  "claude-sonnet-5-5": claudeMillionWindow(),
  "gpt-6-astra": plainWindow(272_000),
  "gpt-6.1-sol": plainWindow(500_000),
  "composer-2.5": plainWindow(200_000),
  "grok-4.7": plainWindow(256_000),
};

const ROM_CONTEXT_DRIVER_CATALOG: Readonly<Record<string, RomCatalogWindow>> = {
  claude: claudeMillionWindow(),
  claudeagent: claudeMillionWindow(),
  antigravity: antigravityMibWindow(),
  codex: plainWindow(272_000),
  cursor: plainWindow(200_000),
  grok: plainWindow(256_000),
};

function catalogWindowFor(driver: string | null | undefined, model: string | null | undefined) {
  const byModel =
    model === null || model === undefined
      ? undefined
      : ROM_CONTEXT_MODEL_CATALOG[model.toLowerCase()];
  if (byModel !== undefined) return byModel;
  const normalizedDriver = driver?.trim().toLowerCase();
  return normalizedDriver === undefined || normalizedDriver.length === 0
    ? undefined
    : ROM_CONTEXT_DRIVER_CATALOG[normalizedDriver];
}

const CONTEXT_WINDOW_OPTION_PATTERN = /context[_-]?window/iu;

function parseContextWindowSuffix(value: string): number | null {
  const match = /^(\d+(?:\.\d+)?)\s*(k|m|g)?$/iu.exec(value);
  if (match === null) return null;
  const size = Number.parseFloat(match[1]!);
  if (!Number.isFinite(size) || size <= 0) return null;
  const multiplier =
    match[2] === undefined
      ? 1
      : match[2]!.toLowerCase() === "k"
        ? 1_000
        : match[2]!.toLowerCase() === "m"
          ? 1_000_000
          : 1_000_000_000;
  return Math.round(size * multiplier);
}

/** Reads a context-window option value such as `"1m"`, `"200k"`, `"1048576"`, or `1048576`. */
export function parseContextWindowOptionValue(value: string | number | boolean): number | null {
  if (typeof value === "number")
    return Number.isFinite(value) && value > 0 ? Math.round(value) : null;
  if (typeof value === "boolean") return null;
  return parseContextWindowSuffix(value.trim());
}

function selectedWindowTokens(input: RomContextBudgetInput): number | null {
  const direct = input.selectedContextWindowTokens;
  if (direct !== null && direct !== undefined && direct > 0) return direct;
  for (const option of input.options ?? []) {
    if (!CONTEXT_WINDOW_OPTION_PATTERN.test(option.id) || typeof option.value !== "string") {
      continue;
    }
    // A select option's value names the chosen size id, whose token count the server reports.
    const byChoice = input.contextWindowOptionTokens?.[option.value];
    if (byChoice !== undefined && byChoice > 0) return byChoice;
    const parsed = parseContextWindowOptionValue(option.value);
    if (parsed !== null) return parsed;
  }
  return null;
}

const budgetLabel = {
  live: () => msg`Live session report`,
  selection: () => msg`Selected context window`,
  server: () => msg`Server model limits`,
  catalog: () => msg`Offline model catalog`,
  override: () => msg`Instance override`,
  unknown: () => msg`Unknown context window`,
} as const;

/**
 * Resolves the context budget by cascade: a live session report while it covers the used
 * tokens, then the selected context-window option (protected against stale 200K live
 * defaults), server-reported model limits, the offline catalog, a per-instance override,
 * and finally an unknown window that renders a dashed, empty vial.
 */
export function resolveContextBudget(
  input: RomContextBudgetInput,
  resolve: M = mFallback,
): RomContextBudget {
  const liveWindow = input.liveUsage?.maxTokens ?? null;
  const usedTokens = input.liveUsage?.usedTokens ?? 0;
  const liveValid = liveWindow !== null && liveWindow >= usedTokens && liveWindow > 0;
  const selection = selectedWindowTokens(input);
  const catalog = catalogWindowFor(input.driver, input.model);
  const server = input.serverModelLimits ?? null;
  const override = input.contextWindowOverrideTokens ?? null;

  // Output and input limits come from whichever source knows them, whatever sized the window.
  const outputLimits = {
    maxOutputTokens: server?.maxOutputTokens ?? catalog?.maxOutputTokens ?? null,
    maxInputTokens: server?.maxInputTokens ?? catalog?.maxInputTokens ?? null,
    sharedOutputBudget: server?.sharedOutputBudget ?? catalog?.sharedOutputBudget ?? false,
  };

  const autoCompactTokens =
    input.liveUsage?.autoCompactThreshold ??
    (liveValid ? Math.round(liveWindow! * ROM_CONTEXT_AUTOCOMPACT_FRACTION) : null);

  const finish = (
    windowTokens: number | null,
    source: RomContextBudgetSource,
    mismatchWarning: string | null = null,
  ): RomContextBudget => ({
    windowTokens,
    ...outputLimits,
    autoCompactTokens:
      windowTokens === null
        ? null
        : (autoCompactTokens ?? Math.round(windowTokens * ROM_CONTEXT_AUTOCOMPACT_FRACTION)),
    source,
    sourceLabel: resolve(budgetLabel[source]()),
    mismatchWarning,
  });

  // A valid live report wins, unless the selection explicitly outgrows a stale 200K default.
  const invalidLiveWarning =
    liveWindow !== null && liveWindow < usedTokens
      ? resolve(
          msg`The session reported ${{ reported: liveWindow }} tokens, less than the ${{ used: usedTokens }} in use, so another source sizes the vial.`,
        )
      : null;
  if (liveValid) {
    const staleDefaultBlocksSelection =
      selection !== null &&
      liveWindow === ROM_CONTEXT_STALE_DEFAULT_WINDOW_TOKENS &&
      selection > liveWindow;
    if (!staleDefaultBlocksSelection) {
      return finish(liveWindow, "live");
    }
    return finish(
      selection,
      "selection",
      resolve(
        msg`Ignored a stale session report of ${{ reported: liveWindow }} tokens; the selected ${{ selected: selection }}-token window applies.`,
      ),
    );
  }

  if (selection !== null) {
    return finish(selection, "selection", invalidLiveWarning);
  }

  const serverWindow = server?.contextWindowTokens ?? null;
  if (serverWindow !== null && serverWindow > 0) {
    return finish(serverWindow, "server", invalidLiveWarning);
  }

  if (catalog !== undefined) {
    return finish(catalog.contextWindowTokens, "catalog", invalidLiveWarning);
  }

  if (override !== null && override > 0) {
    return finish(override, "override", invalidLiveWarning);
  }

  return finish(null, "unknown");
}

export interface RomVialTick {
  readonly tokens: number;
  readonly label: string;
}

export interface RomVialTicks {
  readonly binaryUnits: boolean;
  readonly ticks: readonly RomVialTick[];
}

/** Power-of-two-multiple windows label their ticks in binary units, like 1 MiB contexts. */
export function romVialUsesBinaryUnits(windowTokens: number): boolean {
  return Number.isFinite(windowTokens) && windowTokens > 0 && windowTokens % 1_048_576 === 0;
}

/** Formats a tick as `250K`, `68K`, `1M`, or `1.5M`, in decimal or binary units. */
export function formatVialTickLabel(tokens: number, binaryUnits: boolean): string {
  const unit = binaryUnits ? 1024 : 1000;
  if (!Number.isFinite(tokens) || tokens < unit) return `${Math.max(0, Math.round(tokens))}`;
  const mega = unit * unit;
  if (tokens >= mega) {
    const megas = tokens / mega;
    return Number.isInteger(megas) ? `${megas}M` : `${Math.round(megas * 10) / 10}M`;
  }
  return `${tokens / unit}K`;
}

// A tick that does not land on a whole display unit floors to one significant digit, so odd
// windows like 828,400 get landmark ticks (200K / 400K / 600K) instead of 207K / 414K / 621K.
function snapTickTokens(tokens: number, unit: number): number {
  if (tokens % unit === 0) return tokens;
  const digits = Math.floor(Math.log10(tokens));
  const power = 10 ** digits;
  return Math.floor(tokens / power) * power;
}

/** Tick marks at the window's quarters: 1M gives 250K/500K/750K, 1,048,576 gives 256K/512K/768K. */
export function vialTicks(windowTokens: number): RomVialTicks {
  if (!Number.isFinite(windowTokens) || windowTokens <= 0) {
    return { binaryUnits: false, ticks: [] };
  }
  const binaryUnits = romVialUsesBinaryUnits(windowTokens);
  const unit = binaryUnits ? 1024 : 1000;
  const ticks: RomVialTick[] = [];
  for (const quarter of [1, 2, 3]) {
    const tokens = snapTickTokens(Math.round((windowTokens * quarter) / 4), unit);
    ticks.push({ tokens, label: formatVialTickLabel(tokens, binaryUnits) });
  }
  return { binaryUnits, ticks };
}

export type RomVialSeverity = "normal" | "warning" | "over";

export interface RomVialFillSegment {
  readonly kind: "cached" | "fresh" | "output";
  readonly tokens: number;
  /** Share of the drawn fill this segment occupies, so the three segments stack to the fill. */
  readonly fraction: number;
}

export interface RomVialFillBreakdown {
  /** Real fill percentage of the window, unclamped so over-budget reads above 100. */
  readonly percent: number | null;
  /** The percentage the vial can draw, clamped to [0, 100]. */
  readonly drawPercent: number;
  readonly segments: readonly [RomVialFillSegment, RomVialFillSegment, RomVialFillSegment];
  /** Fraction of the window held back for the reply when the output budget is shared. */
  readonly replyReserve: number;
  readonly freeTokens: number | null;
  readonly usableInputTokens: number | null;
  readonly severity: RomVialSeverity;
}

/**
 * Splits the vial fill into cached, fresh, and output segments and grades the severity:
 * normal below the warning line, warning as the window fills, over once the auto-compact
 * threshold passes. A null window leaves a dashed, empty vial over raw token counts.
 */
export function computeVialFillBreakdown(
  used: number,
  cached: number,
  output: number,
  budget: Pick<
    RomContextBudget,
    "windowTokens" | "maxOutputTokens" | "sharedOutputBudget" | "autoCompactTokens"
  >,
): RomVialFillBreakdown {
  const windowTokens = budget.windowTokens;
  const rawTokens = {
    cached: Math.max(0, cached),
    output: Math.max(0, output),
    fresh: Math.max(0, used - Math.max(0, cached) - Math.max(0, output)),
  };
  if (windowTokens === null || windowTokens <= 0) {
    return {
      percent: null,
      drawPercent: 0,
      segments: [
        { kind: "cached", tokens: rawTokens.cached, fraction: 0 },
        { kind: "fresh", tokens: rawTokens.fresh, fraction: 0 },
        { kind: "output", tokens: rawTokens.output, fraction: 0 },
      ],
      replyReserve: 0,
      freeTokens: null,
      usableInputTokens: null,
      severity: "normal",
    };
  }

  const percent = (used / windowTokens) * 100;
  const drawPercent = Math.min(100, Math.max(0, percent));
  const drawn = drawPercent / 100;
  const total = rawTokens.cached + rawTokens.fresh + rawTokens.output;
  const share = total > 0 ? drawn / total : 0;
  const segments: [RomVialFillSegment, RomVialFillSegment, RomVialFillSegment] = [
    { kind: "cached", tokens: rawTokens.cached, fraction: rawTokens.cached * share },
    { kind: "fresh", tokens: rawTokens.fresh, fraction: rawTokens.fresh * share },
    { kind: "output", tokens: rawTokens.output, fraction: rawTokens.output * share },
  ];

  const reserveTokens =
    budget.sharedOutputBudget && budget.maxOutputTokens !== null ? budget.maxOutputTokens : 0;
  const replyReserve = Math.min(1, reserveTokens / windowTokens);
  const freeTokens = Math.max(0, windowTokens - used);
  const usableInputTokens = Math.max(0, windowTokens - reserveTokens - used);

  const overThreshold = budget.autoCompactTokens ?? windowTokens;
  const severity: RomVialSeverity =
    used >= overThreshold
      ? "over"
      : percent >= ROM_VIAL_WARNING_FILL_PERCENT
        ? "warning"
        : "normal";

  return {
    percent,
    drawPercent,
    segments,
    replyReserve,
    freeTokens,
    usableInputTokens,
    severity,
  };
}
