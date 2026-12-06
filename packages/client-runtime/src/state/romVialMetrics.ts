import { ROM_VIAL_WARNING_FILL_PERCENT } from "./romContextBudget.ts";

export type RomVialQuotaWindowKind = "session" | "weekly" | "monthly" | "other";

export interface RomVialQuotaWindow {
  readonly label: string;
  readonly usedPercent: number;
  readonly resetsAt: string | null;
}

export interface RomVialTurnTiming {
  readonly firstOutputMs?: number | null | undefined;
  readonly outputMs?: number | null | undefined;
}

export interface RomVialTurnTokens {
  readonly outputTokens?: number | null | undefined;
  /** Full turn duration, used to estimate tps when the output span was not timed. */
  readonly durationMs?: number | null | undefined;
  /** Cache reads for the turn. */
  readonly cachedInputTokens?: number | null | undefined;
  /** Uncached input tokens for the turn. */
  readonly inputTokens?: number | null | undefined;
}

export interface RomVialQuotaWindowInput {
  readonly id: string;
  readonly kind: RomVialQuotaWindowKind;
  readonly label: string;
  readonly usedPercent: number;
  readonly resetsAt?: string | null | undefined;
}

export interface RomVialMetricsInput {
  readonly turnTiming?: RomVialTurnTiming | null | undefined;
  readonly lastTurnTokens?: RomVialTurnTokens | null | undefined;
  readonly subagentCount?: number | null | undefined;
  /** The provider's reported quota windows; null means the provider does not report any. */
  readonly quotaWindows?: ReadonlyArray<RomVialQuotaWindowInput> | null | undefined;
}

export interface RomVialMetricsWindows {
  /** The rolling session window, Claude's five-hour one for Claude accounts. */
  readonly fiveHour: RomVialQuotaWindow | null;
  readonly weekly: RomVialQuotaWindow | null;
  readonly monthly: RomVialQuotaWindow | null;
}

export type RomVialHealth = "ok" | "limited" | "exhausted";

export interface RomVialMetrics {
  /** Time to first output of the latest turn. */
  readonly ttftMs: number | null;
  /** Output tokens per second of the latest turn's output span. */
  readonly tps: number | null;
  /** Cache reads as a share of all input, when the turn reported both counts. */
  readonly cacheHitPercent: number | null;
  readonly subagentCount: number;
  readonly windows: RomVialMetricsWindows;
  readonly windowsSupported: boolean;
  readonly health: RomVialHealth;
}

/** A quota window at or past this percentage counts as limited headroom. */
export const ROM_VIAL_QUOTA_WARNING_PERCENT = ROM_VIAL_WARNING_FILL_PERCENT;

/** A quota window at or past this percentage is exhausted. */
export const ROM_VIAL_QUOTA_EXHAUSTED_PERCENT = 100;

function quotaWindow(window: RomVialQuotaWindowInput): RomVialQuotaWindow {
  return {
    label: window.label,
    usedPercent: window.usedPercent,
    resetsAt: window.resetsAt ?? null,
  };
}

/**
 * Derives the numbers behind the Context Vial popover and the desktop /usage Vial dashboard:
 * turn speed, cache efficiency, subagent load, and the provider's 5h / weekly / monthly
 * quota windows with an overall health grade.
 */
export function deriveRomVialMetrics(input: RomVialMetricsInput): RomVialMetrics {
  const timing = input.turnTiming ?? null;
  const tokens = input.lastTurnTokens ?? null;
  const ttftMs = timing?.firstOutputMs ?? null;

  const outputTokens = tokens?.outputTokens ?? null;
  const outputSpanMs = timing?.outputMs ?? tokens?.durationMs ?? null;
  const tps =
    outputTokens !== null && outputTokens > 0 && outputSpanMs !== null && outputSpanMs > 0
      ? Math.round((outputTokens / (outputSpanMs / 1_000)) * 10) / 10
      : null;

  const cachedInputTokens = tokens?.cachedInputTokens ?? null;
  const inputTokens = tokens?.inputTokens ?? null;
  const cacheHitTotal =
    cachedInputTokens !== null && inputTokens !== null ? cachedInputTokens + inputTokens : null;
  const cacheHitPercent =
    cacheHitTotal !== null && cacheHitTotal > 0
      ? Math.round(((cachedInputTokens ?? 0) / cacheHitTotal) * 1_000) / 10
      : null;

  const windows = input.quotaWindows ?? null;
  const fiveHour = windows?.find((window) => window.kind === "session") ?? null;
  const weekly = windows?.find((window) => window.kind === "weekly") ?? null;
  const monthly = windows?.find((window) => window.kind === "monthly") ?? null;

  const reported = windows ?? [];
  const worstUsed = reported.reduce((worst, window) => Math.max(worst, window.usedPercent), 0);
  const health: RomVialHealth =
    worstUsed >= ROM_VIAL_QUOTA_EXHAUSTED_PERCENT
      ? "exhausted"
      : worstUsed >= ROM_VIAL_QUOTA_WARNING_PERCENT
        ? "limited"
        : "ok";

  return {
    ttftMs,
    tps,
    cacheHitPercent,
    subagentCount: input.subagentCount ?? 0,
    windows: {
      fiveHour: fiveHour === null ? null : quotaWindow(fiveHour),
      weekly: weekly === null ? null : quotaWindow(weekly),
      monthly: monthly === null ? null : quotaWindow(monthly),
    },
    windowsSupported: windows !== null,
    health,
  };
}
