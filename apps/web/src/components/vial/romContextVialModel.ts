/* oxlint-disable t3code/no-untranslated-copy -- pure Romulus vial and quota model labels shared with web-astro tests */
import { resolveRomPetId, type RomPetId } from "~/components/pets/romPetCatalog";
import type { RomProviderContextOverrides } from "~/state/romLocalSettings";

/**
 * Context-window and quota maths, all pure. No window size is baked into the
 * components: they ask this module, which prefers a live reported limit, then
 * the user's explicit selection, then the offline catalog, then a per-instance
 * override, and finally admits it does not know.
 */

export type RomContextWindowOption = "1m" | "200k";
export type RomContextWindowSource = "live" | "selection" | "catalog" | "override" | "unknown";

export const ROM_CONTEXT_WINDOW_SELECTIONS: Readonly<Record<RomContextWindowOption, number>> =
  Object.freeze({
    "1m": 1_000_000,
    "200k": 200_000,
  });

export const ROM_CONTEXT_WINDOW_UNREPORTED = "Limit not reported";
export const ROM_QUOTA_UNEXPOSED = "Usage limits not exposed by this provider";
export const ROM_QUOTA_WARNING_PERCENT = 20;
export const ROM_REPLY_RESERVE_MAX_SHARE = 0.5;

export interface RomQuotaWindowInput {
  readonly id: string;
  readonly kind: "session" | "weekly" | "monthly" | "other";
  readonly label: string;
  readonly modelIds?: ReadonlyArray<string>;
  readonly usedPercent: number;
  readonly resetsAt?: string | null;
}

export type RomProviderHealth = "ok" | "degraded" | "offline" | "unknown";

export interface RomContextCatalogModel {
  readonly windowTokens: number;
  readonly outputTokens: number | null;
}

export interface RomContextCatalogProvider {
  readonly providerId: string;
  readonly label: string;
  readonly keys: ReadonlyArray<string>;
  readonly defaultModel: RomContextCatalogModel | null;
  readonly models: Readonly<Record<string, RomContextCatalogModel>>;
}

const ANTIGRAVITY_SHARED: RomContextCatalogModel = Object.freeze({
  windowTokens: 1_048_576,
  outputTokens: 65_536,
});

const ANTIGRAVITY_CLAUDE: RomContextCatalogModel = Object.freeze({
  windowTokens: 1_000_000,
  outputTokens: 128_000,
});

/**
 * Offline defaults shipped with the app so a vial still draws before the first
 * turn reports anything. `gpt-6.1-sol` is keyed in normalized form; the lookup
 * normalizes the model label the same way.
 */
export const ROM_CONTEXT_WINDOW_CATALOG: Readonly<Record<string, RomContextCatalogProvider>> =
  Object.freeze({
    antigravity: {
      providerId: "antigravity",
      label: "Antigravity CLI ACP",
      keys: ["antigravity", "antigravity-cli", "antigravity-cli-acp", "antigravity-acp"],
      defaultModel: ANTIGRAVITY_SHARED,
      models: {
        "gemini-4-neon": ANTIGRAVITY_SHARED,
        "gemini-4-carbon": ANTIGRAVITY_SHARED,
        "gemini-4-hydrogen": ANTIGRAVITY_SHARED,
        "orchestrator-neon": ANTIGRAVITY_SHARED,
        "orchestrator-carbon": ANTIGRAVITY_SHARED,
        "orchestrator-argon": ANTIGRAVITY_SHARED,
        "claude-opus-5-5": ANTIGRAVITY_CLAUDE,
        "claude-sonnet-5-5": ANTIGRAVITY_CLAUDE,
      },
    },
    claudeCode: {
      providerId: "claude-code",
      label: "Claude Code",
      keys: ["claude-code", "claude", "claude-code-cli"],
      defaultModel: { windowTokens: 1_000_000, outputTokens: null },
      models: {},
    },
    codex: {
      providerId: "codex",
      label: "Codex",
      keys: ["codex", "codex-cli", "openai-codex"],
      defaultModel: { windowTokens: 272_000, outputTokens: null },
      models: {
        "gpt-6-astra": { windowTokens: 272_000, outputTokens: null },
        "gpt-6-1-sol": { windowTokens: 500_000, outputTokens: null },
      },
    },
    cursor: {
      providerId: "cursor",
      label: "Cursor / Grok Build",
      keys: ["cursor", "grok-build", "grok-build-editor", "grok"],
      defaultModel: null,
      models: {
        "composer-2-5": { windowTokens: 200_000, outputTokens: null },
        "grok-4-7": { windowTokens: 256_000, outputTokens: null },
      },
    },
  });

/** Antigravity is matched first so a Claude model on that roster stays 1M. */
const CATALOG_PROVIDER_ORDER: ReadonlyArray<string> = [
  "antigravity",
  "claudeCode",
  "codex",
  "cursor",
];

export function normalizeRomModelKey(value: string): string {
  return value
    .toLowerCase()
    .replace(/[^a-z0-9.]+/gu, "-")
    .replace(/\./gu, "-")
    .replace(/^-+|-+$/gu, "");
}

function modelLookupKeys(model: string): ReadonlyArray<string> {
  const trimmed = model.trim();
  if (trimmed === "") return [];
  const segment = trimmed.includes("/") ? trimmed.slice(trimmed.lastIndexOf("/") + 1) : trimmed;
  const primary = normalizeRomModelKey(segment);
  const whole = normalizeRomModelKey(trimmed);
  return primary === whole ? [primary] : [primary, whole];
}

export function lookupContextCatalog(
  provider: string,
  model: string,
): { readonly provider: RomContextCatalogProvider; readonly entry: RomContextCatalogModel } | null {
  const providerKey = normalizeRomModelKey(provider);
  for (const catalogKey of CATALOG_PROVIDER_ORDER) {
    const catalog = ROM_CONTEXT_WINDOW_CATALOG[catalogKey];
    if (catalog === undefined) continue;
    const matches =
      catalog.keys.includes(providerKey) ||
      providerKey.startsWith(catalog.providerId) ||
      providerKey.includes(catalog.providerId);
    if (!matches) continue;
    for (const key of modelLookupKeys(model)) {
      const entry = catalog.models[key];
      if (entry !== undefined) return { provider: catalog, entry };
    }
    if (catalog.defaultModel !== null) {
      return { provider: catalog, entry: catalog.defaultModel };
    }
    return null;
  }
  return null;
}

function clamp01(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(1, Math.max(0, value));
}

function positiveInt(value: unknown): number | null {
  if (typeof value !== "number" || !Number.isFinite(value)) return null;
  const rounded = Math.round(value);
  if (rounded <= 0) return null;
  return rounded;
}

export function formatTokenExact(tokens: number): string {
  const rounded = Math.round(Number.isFinite(tokens) ? Math.max(0, tokens) : 0);
  return rounded.toString().replace(/\B(?=(\d{3})+(?!\d))/gu, ",");
}

function trimDecimal(value: number, digits: number): string {
  return Number(value.toFixed(digits)).toString();
}

export function formatTokenShort(tokens: number): string {
  const value = Math.max(0, Math.round(Number.isFinite(tokens) ? tokens : 0));
  if (value >= 1_000_000) return `${trimDecimal(value / 1_000_000, 2)}M`;
  if (value >= 1_000) return `${trimDecimal(value / 1_000, 1)}K`;
  return String(value);
}

/**
 * Some windows are binary (1,048,576); quarters of those are 256K in the units
 * people actually quote, so the label divides by 1024 instead of 1000.
 */
export function formatTickLabel(windowTokens: number, tokens: number): string {
  const binary = windowTokens > 1_000_000 && windowTokens % 1024 === 0 && tokens % 1024 === 0;
  if (binary) return `${tokens / 1024}K`;
  return formatTokenShort(tokens);
}

export function formatWindowTokens(windowTokens: number | null): string {
  if (windowTokens === null) return ROM_CONTEXT_WINDOW_UNREPORTED;
  if (windowTokens === 1_048_576) return "1M";
  return formatTokenShort(windowTokens);
}

export function formatQuotaPercent(percent: number): string {
  const value = Number.isFinite(percent) ? Math.min(100, Math.max(0, percent)) : 0;
  return `${Math.round(value)}%`;
}

export function formatSharePercent(share: number | null, digits = 1): string {
  if (share === null || !Number.isFinite(share)) return "Not reported";
  return `${trimDecimal(clamp01(share) * 100, digits)}%`;
}

export interface RomVialTick {
  readonly tokens: number;
  readonly share: number;
  readonly label: string;
}

const TICK_PRESETS: ReadonlyArray<{
  readonly windowTokens: number;
  readonly ticks: ReadonlyArray<number>;
}> = [
  { windowTokens: 1_048_576, ticks: [262_144, 524_288, 786_432] },
  { windowTokens: 1_000_000, ticks: [250_000, 500_000, 750_000] },
  { windowTokens: 524_288, ticks: [131_072, 262_144, 393_216] },
  { windowTokens: 512_000, ticks: [128_000, 256_000, 384_000] },
  { windowTokens: 500_000, ticks: [125_000, 250_000, 375_000] },
  { windowTokens: 272_000, ticks: [68_000, 136_000, 204_000] },
  { windowTokens: 256_000, ticks: [64_000, 128_000, 192_000] },
  { windowTokens: 200_000, ticks: [50_000, 100_000, 150_000] },
  { windowTokens: 128_000, ticks: [32_000, 64_000, 96_000] },
];

export function vialTicks(windowTokens: number | null): ReadonlyArray<RomVialTick> {
  if (windowTokens === null) return [];
  const window = positiveInt(windowTokens);
  if (window === null) return [];
  const preset = TICK_PRESETS.find((candidate) => candidate.windowTokens === window);
  const values =
    preset === undefined
      ? [Math.round(window / 4), Math.round(window / 2), Math.round((window * 3) / 4)]
      : preset.ticks;
  return values.map((tokens) => ({
    tokens,
    share: clamp01(tokens / window),
    label: formatTickLabel(window, tokens),
  }));
}

export function replyReserveShare(replyReserveTokens: number, windowTokens: number | null): number {
  if (windowTokens === null || windowTokens <= 0) return 0;
  return Math.min(ROM_REPLY_RESERVE_MAX_SHARE, clamp01(replyReserveTokens / windowTokens));
}

export interface RomContextWindowInput {
  readonly provider: string;
  readonly model: string;
  readonly instanceId?: string | null;
  readonly contextWindowOption?: RomContextWindowOption | null;
  readonly reportedMaxTokens?: number | null;
  readonly replyReserveTokens?: number | null;
  readonly usedTokens?: number;
  readonly overrides?: RomProviderContextOverrides;
}

export interface RomContextWindowResolution {
  readonly windowTokens: number | null;
  readonly outputTokens: number | null;
  readonly replyReserveTokens: number;
  readonly replyReserveShare: number;
  readonly source: RomContextWindowSource;
  readonly sourceLabel: string;
  readonly catalogLabel: string | null;
  readonly usedTokens: number;
  readonly usedShare: number;
  readonly freeShare: number;
  readonly ticks: ReadonlyArray<RomVialTick>;
  readonly reportedStale: boolean;
}

const SOURCE_LABELS: Readonly<Record<RomContextWindowSource, string>> = {
  live: "Live",
  selection: "Selection",
  catalog: "Catalog",
  override: "Override",
  unknown: "Unreported",
};

export function contextWindowSourceLabel(source: RomContextWindowSource): string {
  return SOURCE_LABELS[source];
}

export function resolveContextWindow(input: RomContextWindowInput): RomContextWindowResolution {
  const usedTokens = Math.max(0, Math.round(input.usedTokens ?? 0));
  const selection = input.contextWindowOption ?? null;
  const reportedRaw = positiveInt(input.reportedMaxTokens ?? null);
  const reportedValid = reportedRaw !== null && reportedRaw >= usedTokens ? reportedRaw : null;
  const reportedStale =
    selection === "1m" &&
    reportedValid !== null &&
    reportedValid < ROM_CONTEXT_WINDOW_SELECTIONS["1m"];

  const catalog = lookupContextCatalog(input.provider, input.model);
  const overrideRaw =
    input.instanceId === undefined || input.instanceId === null || input.overrides === undefined
      ? null
      : (input.overrides[input.instanceId.trim()] ?? null);
  const overrideTokens = positiveInt(overrideRaw);

  let windowTokens: number | null = null;
  let outputTokens: number | null = null;
  let source: RomContextWindowSource = "unknown";

  if (reportedValid !== null && !reportedStale) {
    windowTokens = reportedValid;
    outputTokens = catalog?.entry.outputTokens ?? null;
    source = "live";
  } else if (selection !== null) {
    windowTokens = ROM_CONTEXT_WINDOW_SELECTIONS[selection];
    outputTokens = catalog?.entry.outputTokens ?? null;
    source = "selection";
  } else if (catalog !== null) {
    windowTokens = catalog.entry.windowTokens;
    outputTokens = catalog.entry.outputTokens;
    source = "catalog";
  } else if (overrideTokens !== null) {
    windowTokens = overrideTokens;
    outputTokens = null;
    source = "override";
  }

  const declaredReserve = positiveInt(input.replyReserveTokens ?? null);
  const reserve =
    declaredReserve ?? (outputTokens !== null ? positiveInt(outputTokens) : null) ?? 0;
  const usedShare = windowTokens === null ? 0 : clamp01(usedTokens / windowTokens);

  return {
    windowTokens,
    outputTokens,
    replyReserveTokens: reserve,
    replyReserveShare: replyReserveShare(reserve, windowTokens),
    source,
    sourceLabel: SOURCE_LABELS[source],
    catalogLabel: catalog?.provider.label ?? null,
    usedTokens,
    usedShare,
    freeShare: windowTokens === null ? 0 : 1 - usedShare,
    ticks: vialTicks(windowTokens),
    reportedStale,
  };
}

export const ROM_QUOTA_WINDOW_LABELS: Readonly<Record<RomQuotaWindowInput["kind"], string>> =
  Object.freeze({
    session: "5h",
    weekly: "Weekly",
    monthly: "Monthly",
    other: "Window",
  });

export const ROM_MONITORING_WINDOW_LABELS: Readonly<Record<RomQuotaWindowInput["kind"], string>> =
  Object.freeze({
    session: "5-Hour",
    weekly: "Weekly",
    monthly: "Monthly",
    other: "Window",
  });

export function quotaWindowFor(
  windows: ReadonlyArray<RomQuotaWindowInput>,
  kind: RomQuotaWindowInput["kind"],
): RomQuotaWindowInput | null {
  return windows.find((candidate) => candidate.kind === kind) ?? null;
}

export function quotaRemainingPercent(window: RomQuotaWindowInput): number {
  const used = Number.isFinite(window.usedPercent)
    ? Math.min(100, Math.max(0, window.usedPercent))
    : 0;
  return Math.round((100 - used) * 10) / 10;
}

export interface RomQuotaExposure {
  readonly supported: boolean;
  readonly message: string | null;
}

export function describeQuotaExposure(
  windows: ReadonlyArray<RomQuotaWindowInput>,
): RomQuotaExposure {
  return windows.length === 0
    ? { supported: false, message: ROM_QUOTA_UNEXPOSED }
    : { supported: true, message: null };
}

const ISO_PATTERN = /^\d{4}-\d{2}-\d{2}T/u;

function parseIso(value: string | null | undefined): number | null {
  if (typeof value !== "string" || !ISO_PATTERN.test(value)) return null;
  const parsed = Date.parse(value);
  return Number.isNaN(parsed) ? null : parsed;
}

export function formatResetCountdown(
  resetsAt: string | null | undefined,
  nowIso: string | null | undefined,
): string | null {
  const reset = parseIso(resetsAt);
  const now = parseIso(nowIso);
  if (reset === null || now === null) return null;
  const diff = reset - now;
  if (diff <= 0) return "now";
  const mins = Math.round(diff / 60_000);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h ${mins % 60}m`;
  const days = Math.floor(hours / 24);
  return `${days}d ${hours % 24}h`;
}

export function formatResetInstant(resetsAt: string | null | undefined): string | null {
  const reset = parseIso(resetsAt);
  if (reset === null) return null;
  const iso = new Date(reset).toISOString();
  const day = iso.slice(0, 10);
  const clock = iso.slice(11, 16);
  return `resets ${day} ${clock} UTC`;
}

export function describeReset(
  resetsAt: string | null | undefined,
  nowIso: string | null | undefined,
): string | null {
  const countdown = formatResetCountdown(resetsAt, nowIso);
  if (countdown !== null) return `resets ${countdown}`;
  return formatResetInstant(resetsAt);
}

export type RomTokenSegmentKey = "cached" | "fresh" | "output" | "replyReserve";

export interface RomTokenSegment {
  readonly key: RomTokenSegmentKey;
  readonly label: string;
  readonly tokens: number;
  readonly share: number;
}

export const ROM_TOKEN_SEGMENT_LABELS: Readonly<Record<RomTokenSegmentKey, string>> = Object.freeze(
  {
    cached: "cached",
    fresh: "fresh",
    output: "output",
    replyReserve: "reply reserve",
  },
);

export interface RomTokenSplit {
  readonly cachedTokens: number;
  readonly freshInputTokens: number;
  readonly outputTokens: number;
  readonly replyReserveTokens: number;
  readonly windowTokens: number | null;
}

export function tokenSegments(split: RomTokenSplit): ReadonlyArray<RomTokenSegment> {
  const denominators = [
    split.cachedTokens,
    split.freshInputTokens,
    split.outputTokens,
    split.replyReserveTokens,
  ];
  const total = denominators.reduce((sum, value) => sum + Math.max(0, value), 0);
  const denominator =
    split.windowTokens !== null && split.windowTokens > 0
      ? Math.max(split.windowTokens, total)
      : Math.max(total, 1);
  const values: ReadonlyArray<readonly [RomTokenSegmentKey, number]> = [
    ["cached", split.cachedTokens],
    ["fresh", split.freshInputTokens],
    ["output", split.outputTokens],
    ["replyReserve", split.replyReserveTokens],
  ];
  return values.map(([key, raw]) => {
    const tokens = Math.max(0, Math.round(Number.isFinite(raw) ? raw : 0));
    return {
      key,
      label: ROM_TOKEN_SEGMENT_LABELS[key],
      tokens,
      share: clamp01(tokens / denominator),
    };
  });
}

export interface RomComposerVialPillInput {
  readonly windowTokens: number | null;
  readonly usedTokens: number;
  readonly quotaWindow?: RomQuotaWindowInput | null;
  readonly cacheHitShare?: number | null;
}

export interface RomComposerVialPillModel {
  readonly quotaText: string | null;
  readonly cacheText: string | null;
  readonly contextPercent: number | null;
  readonly ringPercent: number;
  readonly contextText: string;
  readonly title: string;
}

export function describeComposerVialPill(
  input: RomComposerVialPillInput,
): RomComposerVialPillModel {
  const quota = input.quotaWindow ?? null;
  const quotaText =
    quota === null
      ? null
      : `${ROM_QUOTA_WINDOW_LABELS[quota.kind]} ${formatQuotaPercent(quotaRemainingPercent(quota))} left`;
  const cacheHitShare = input.cacheHitShare ?? null;
  const cacheText = cacheHitShare === null ? null : `Cache ${formatSharePercent(cacheHitShare, 1)}`;
  const usedTokens = Math.max(0, Math.round(input.usedTokens));
  const contextPercent =
    input.windowTokens === null || input.windowTokens <= 0
      ? null
      : Math.round(clamp01(usedTokens / input.windowTokens) * 100);
  const contextText =
    contextPercent === null ? `${formatTokenExact(usedTokens)} tok` : `${contextPercent}%`;
  const title =
    contextPercent === null
      ? `Context: ${formatTokenExact(usedTokens)} tokens used, ${ROM_CONTEXT_WINDOW_UNREPORTED}`
      : `Context: ${contextPercent}% of ${formatWindowTokens(input.windowTokens)} used`;
  return {
    quotaText,
    cacheText,
    contextPercent,
    ringPercent: contextPercent ?? 0,
    contextText,
    title,
  };
}

export interface RomVialPopoverRow {
  readonly key: string;
  readonly label: string;
  readonly value: string;
}

export interface RomVialPopoverInput {
  readonly activeModel: string;
  readonly context: RomContextWindowResolution;
  readonly cachedTokens: number;
  readonly freshInputTokens: number;
  readonly outputTokens: number;
  readonly tokensPerSecond?: number | null;
  readonly timeToFirstTokenMs?: number | null;
  readonly windows: ReadonlyArray<RomQuotaWindowInput>;
  readonly now?: string | null;
}

export interface RomVialPopoverModel {
  readonly contextPercent: number | null;
  readonly usedText: string;
  readonly freeText: string;
  readonly windowLabel: string;
  readonly segments: ReadonlyArray<RomTokenSegment>;
  readonly rows: ReadonlyArray<RomVialPopoverRow>;
  readonly throughputText: string;
  readonly tokensPerSecondText: string;
  readonly timeToFirstTokenText: string;
}

function quotaRowValue(
  window: RomQuotaWindowInput | null,
  nowIso: string | null | undefined,
): string {
  if (window === null) return "Not exposed";
  const reset = describeReset(window.resetsAt ?? null, nowIso ?? null);
  const used = formatQuotaPercent(window.usedPercent);
  return reset === null ? `${used} used` : `${used} used · ${reset}`;
}

function windowMatchesModel(
  window: RomQuotaWindowInput,
  normalizedModel: string,
): "exact" | "family" | null {
  if (normalizedModel.length === 0) return null;
  if (window.modelIds && window.modelIds.length > 0) {
    for (const candidate of window.modelIds) {
      const normalizedCandidate = normalizeRomModelKey(candidate);
      if (
        normalizedCandidate === normalizedModel ||
        normalizedModel.startsWith(normalizedCandidate) ||
        normalizedCandidate.startsWith(normalizedModel)
      ) {
        return "exact";
      }
    }
  }
  const haystack = `${window.id} ${window.label}`.toLowerCase();
  const isGeminiModel =
    normalizedModel.includes("gemini") || normalizedModel.includes("orchestrator");
  const isClaudeModel =
    normalizedModel.includes("claude") ||
    normalizedModel.includes("opus") ||
    normalizedModel.includes("sonnet") ||
    normalizedModel.includes("haiku");
  const isGptModel =
    normalizedModel.includes("gpt") ||
    normalizedModel.startsWith("o1") ||
    normalizedModel.startsWith("o3") ||
    normalizedModel.startsWith("o4");

  if (isGeminiModel && haystack.includes("gemini")) {
    return "family";
  }
  if (isClaudeModel) {
    if (normalizedModel.includes("sonnet") && haystack.includes("sonnet")) return "exact";
    if (normalizedModel.includes("opus") && haystack.includes("opus")) return "exact";
    if (
      haystack.includes("claude") ||
      haystack.includes("3p") ||
      haystack.includes("third-party")
    ) {
      return "family";
    }
  }
  if (isGptModel && (haystack.includes("gpt") || haystack.includes("3p"))) {
    return "family";
  }
  return null;
}

/**
 * Picks the quota windows that govern `activeModel` when a provider exposes multiple pools
 * of the same kind (for example, Antigravity's separate Gemini and Claude/GPT pools).
 */
export function selectQuotaWindowsForModel(
  windows: ReadonlyArray<RomQuotaWindowInput>,
  activeModel: string | null | undefined,
): ReadonlyArray<RomQuotaWindowInput> {
  if (windows.length <= 1 || !activeModel || activeModel.trim().length === 0) {
    return windows;
  }
  const normalizedModel = normalizeRomModelKey(activeModel);
  const exact: Array<RomQuotaWindowInput> = [];
  const family: Array<RomQuotaWindowInput> = [];
  for (const window of windows) {
    const match = windowMatchesModel(window, normalizedModel);
    if (match === "exact") {
      exact.push(window);
    } else if (match === "family") {
      family.push(window);
    }
  }
  const matched = exact.length > 0 ? exact : family;
  if (matched.length === 0) {
    return windows;
  }
  const coveredKinds = new Set(matched.map((window) => window.kind));
  const fallbackOthers = windows.filter(
    (window) =>
      !coveredKinds.has(window.kind) &&
      (!window.modelIds || window.modelIds.length === 0) &&
      !window.id.toLowerCase().includes("3p") &&
      !window.id.toLowerCase().includes("gemini"),
  );
  return [...matched, ...fallbackOthers];
}

function compactQuotaPoolLabel(window: RomQuotaWindowInput): string {
  const shortKind = ROM_QUOTA_WINDOW_LABELS[window.kind];
  const raw = window.label.trim();
  const base = raw
    .split("·")[0]
    ?.trim()
    .replace(/\s+models$/iu, "")
    .replace(/claude\s+and\s+gpt/iu, "Claude/GPT");
  if (!base || base.toLowerCase() === shortKind.toLowerCase()) {
    return shortKind;
  }
  return `${base} · ${shortKind}`;
}

export function describeVialPopover(input: RomVialPopoverInput): RomVialPopoverModel {
  const { context } = input;
  const contextPercent = context.windowTokens === null ? null : Math.round(context.usedShare * 100);
  const tokensPerSecond =
    typeof input.tokensPerSecond === "number" && input.tokensPerSecond > 0
      ? input.tokensPerSecond
      : null;
  const ttft =
    typeof input.timeToFirstTokenMs === "number" && input.timeToFirstTokenMs > 0
      ? input.timeToFirstTokenMs
      : null;
  const scopedWindows = selectQuotaWindowsForModel(input.windows, input.activeModel);
  const session = quotaWindowFor(scopedWindows, "session");
  const weekly = quotaWindowFor(scopedWindows, "weekly");
  const monthly = quotaWindowFor(scopedWindows, "monthly");
  const rows: Array<RomVialPopoverRow> = [
    { key: "model", label: "Active Model", value: input.activeModel },
    { key: "session", label: "5h Quota", value: quotaRowValue(session, input.now) },
    { key: "weekly", label: "Weekly Quota", value: quotaRowValue(weekly, input.now) },
  ];
  if (monthly !== null) {
    rows.push({ key: "monthly", label: "Monthly Quota", value: quotaRowValue(monthly, input.now) });
  }
  rows.push({
    key: "throughput",
    label: "Throughput",
    value:
      tokensPerSecond === null && ttft === null
        ? "Not reported"
        : [
            tokensPerSecond === null ? null : `${trimDecimal(tokensPerSecond, 1)} tok/s`,
            ttft === null ? null : `TTFT ${formatTokenExact(ttft)} ms`,
          ]
            .filter((part): part is string => part !== null)
            .join(" · "),
  });
  const cached = Math.max(0, input.cachedTokens);
  const fresh = Math.max(0, input.freshInputTokens);
  const cacheShare = cached + fresh === 0 ? null : cached / (cached + fresh);
  rows.push({
    key: "cache",
    label: "Cache",
    value: cacheShare === null ? "Not reported" : `${formatSharePercent(cacheShare, 1)} hit`,
  });

  return {
    contextPercent,
    usedText:
      contextPercent === null
        ? `${formatTokenExact(context.usedTokens)} used · ${ROM_CONTEXT_WINDOW_UNREPORTED}`
        : `${contextPercent}% used`,
    freeText: contextPercent === null ? "n/a" : `${100 - contextPercent}% free`,
    windowLabel: formatWindowTokens(context.windowTokens),
    segments: tokenSegments({
      cachedTokens: cached,
      freshInputTokens: fresh,
      outputTokens: input.outputTokens,
      replyReserveTokens: context.replyReserveTokens,
      windowTokens: context.windowTokens,
    }),
    rows,
    throughputText: tokensPerSecond === null ? "n/a" : `${trimDecimal(tokensPerSecond, 1)} tok/s`,
    tokensPerSecondText: tokensPerSecond === null ? "n/a" : trimDecimal(tokensPerSecond, 1),
    timeToFirstTokenText: ttft === null ? "n/a" : `${formatTokenExact(ttft)} ms`,
  };
}

const HEALTH_LABELS: Readonly<Record<RomProviderHealth, string>> = {
  ok: "Healthy",
  degraded: "Degraded",
  offline: "Offline",
  unknown: "Unknown",
};

export function providerHealthLabel(health: RomProviderHealth): string {
  return HEALTH_LABELS[health];
}

export function providerHealthTone(health: RomProviderHealth): string {
  switch (health) {
    case "ok":
      return "text-emerald-600 dark:text-emerald-400";
    case "degraded":
      return "text-amber-600 dark:text-amber-400";
    case "offline":
      return "text-rose-600 dark:text-rose-400";
    case "unknown":
      return "text-muted-foreground";
  }
}

export interface RomProviderQuotaTabBar {
  readonly key: string;
  readonly label: string;
  readonly usedPercent: number;
  readonly remainingPercent: number;
  readonly resetText: string | null;
  readonly warning: boolean;
}

export interface RomProviderQuotaTab {
  readonly instanceId: string;
  readonly label: string;
  readonly petId: RomPetId;
  readonly activeModel: string;
  readonly health: RomProviderHealth;
  readonly healthLabel: string;
  readonly healthTone: string;
  readonly bars: ReadonlyArray<RomProviderQuotaTabBar>;
  readonly swarmChip: string | null;
  readonly exposureMessage: string | null;
}

export interface RomProviderQuotaTabInput {
  readonly instanceId: string;
  readonly provider: string;
  readonly displayName: string;
  readonly activeModel: string;
  readonly health?: RomProviderHealth;
  readonly windows?: ReadonlyArray<RomQuotaWindowInput>;
  readonly subagentCount?: number | null;
  readonly now?: string | null;
}

const QUOTA_BAR_ORDER: ReadonlyArray<RomQuotaWindowInput["kind"]> = [
  "session",
  "weekly",
  "monthly",
];

export function describeProviderQuotaTab(input: RomProviderQuotaTabInput): RomProviderQuotaTab {
  const windows = input.windows ?? [];
  const health = input.health ?? "unknown";
  const bars: Array<RomProviderQuotaTabBar> = [];

  const countsByKind = new Map<RomQuotaWindowInput["kind"], number>();
  for (const window of windows) {
    countsByKind.set(window.kind, (countsByKind.get(window.kind) ?? 0) + 1);
  }
  const hasMultiPool = Array.from(countsByKind.values()).some((count) => count > 1);

  if (hasMultiPool) {
    const preferred = selectQuotaWindowsForModel(windows, input.activeModel);
    const preferredIds = new Set(preferred.map((window) => window.id));
    const orderedWindows = [
      ...preferred,
      ...windows.filter((window) => !preferredIds.has(window.id)),
    ];
    for (const kind of QUOTA_BAR_ORDER) {
      for (const window of orderedWindows) {
        if (window.kind !== kind) continue;
        const remainingPercent = quotaRemainingPercent(window);
        bars.push({
          key: window.id,
          label: compactQuotaPoolLabel(window),
          usedPercent: Math.min(100, Math.max(0, window.usedPercent)),
          remainingPercent,
          resetText: describeReset(window.resetsAt ?? null, input.now ?? null),
          warning: remainingPercent <= ROM_QUOTA_WARNING_PERCENT,
        });
      }
    }
  } else {
    for (const kind of QUOTA_BAR_ORDER) {
      const window = quotaWindowFor(windows, kind);
      if (window === null) continue;
      const remainingPercent = quotaRemainingPercent(window);
      bars.push({
        key: kind,
        label: ROM_QUOTA_WINDOW_LABELS[kind],
        usedPercent: Math.min(100, Math.max(0, window.usedPercent)),
        remainingPercent,
        resetText: describeReset(window.resetsAt ?? null, input.now ?? null),
        warning: remainingPercent <= ROM_QUOTA_WARNING_PERCENT,
      });
    }
  }
  const subagentCount = input.subagentCount ?? 0;
  return {
    instanceId: input.instanceId,
    label: input.displayName,
    petId: resolveRomPetId(input.provider),
    activeModel: input.activeModel,
    health,
    healthLabel: providerHealthLabel(health),
    healthTone: providerHealthTone(health),
    bars,
    swarmChip: subagentCount > 0 ? `Swarm/Sub · ${subagentCount}` : null,
    exposureMessage: windows.length === 0 ? ROM_QUOTA_UNEXPOSED : null,
  };
}

export function describeProviderQuotaTabs(
  inputs: ReadonlyArray<RomProviderQuotaTabInput>,
): ReadonlyArray<RomProviderQuotaTab> {
  return inputs.map(describeProviderQuotaTab);
}

export interface RomMonitoringVial {
  readonly key: RomQuotaWindowInput["kind"];
  readonly label: string;
  readonly remainingPercent: number;
  readonly usedPercent: number;
  readonly resetText: string | null;
  readonly warning: boolean;
}

export interface RomLocalTotals {
  readonly tokensProcessed: number;
  readonly cacheHitShare: number | null;
  readonly tokensPerSecond: number | null;
}

export interface RomProviderUsageInput {
  readonly instanceId: string;
  readonly provider: string;
  readonly displayName: string;
  readonly activeModel: string;
  readonly contextWindowOption?: RomContextWindowOption | null;
  readonly reportedMaxTokens?: number | null;
  readonly usedTokens: number;
  readonly replyReserveTokens?: number | null;
  readonly cachedTokens?: number;
  readonly freshInputTokens?: number;
  readonly outputTokens?: number;
  readonly tokensPerSecond?: number | null;
  readonly timeToFirstTokenMs?: number | null;
  readonly windows?: ReadonlyArray<RomQuotaWindowInput>;
  readonly health?: RomProviderHealth;
  readonly accentColor?: string | null;
  readonly monogram?: string | null;
  readonly subagentCount?: number | null;
  readonly localTotals?: RomLocalTotals | null;
  readonly now?: string | null;
}

export interface RomProviderUsageCardModel {
  readonly instanceId: string;
  readonly provider: string;
  readonly label: string;
  readonly petId: RomPetId;
  readonly monogram: string | null;
  readonly accentColor: string | null;
  readonly activeModel: string;
  readonly health: RomProviderHealth;
  readonly healthLabel: string;
  readonly healthTone: string;
  readonly context: RomContextWindowResolution;
  readonly monitoringVials: ReadonlyArray<RomMonitoringVial>;
  readonly quotaExposure: RomQuotaExposure;
  readonly localRows: ReadonlyArray<RomVialPopoverRow>;
  readonly swarmChip: string | null;
  readonly subagentCount: number;
}

export function resolveProviderUsageCard(
  input: RomProviderUsageInput,
  overrides: RomProviderContextOverrides = {},
): RomProviderUsageCardModel {
  const windows = input.windows ?? [];
  const health = input.health ?? "unknown";
  const context = resolveContextWindow({
    provider: input.provider,
    model: input.activeModel,
    instanceId: input.instanceId,
    contextWindowOption: input.contextWindowOption ?? null,
    reportedMaxTokens: input.reportedMaxTokens ?? null,
    replyReserveTokens: input.replyReserveTokens ?? null,
    usedTokens: input.usedTokens,
    overrides,
  });
  const monitoringVials: Array<RomMonitoringVial> = [];
  for (const kind of QUOTA_BAR_ORDER) {
    const window = quotaWindowFor(windows, kind);
    if (window === null) continue;
    const remainingPercent = quotaRemainingPercent(window);
    monitoringVials.push({
      key: kind,
      label: ROM_MONITORING_WINDOW_LABELS[kind],
      remainingPercent,
      usedPercent: Math.min(100, Math.max(0, window.usedPercent)),
      resetText: describeReset(window.resetsAt ?? null, input.now ?? null),
      warning: remainingPercent <= ROM_QUOTA_WARNING_PERCENT,
    });
  }
  const totals = input.localTotals ?? null;
  const localRows: Array<RomVialPopoverRow> =
    totals === null
      ? []
      : [
          {
            key: "localTokens",
            label: "Local tokens",
            value: formatTokenExact(totals.tokensProcessed),
          },
          {
            key: "localCache",
            label: "Cache hit rate",
            value: formatSharePercent(totals.cacheHitShare, 1),
          },
          {
            key: "localThroughput",
            label: "Throughput",
            value:
              totals.tokensPerSecond === null || totals.tokensPerSecond <= 0
                ? "Not reported"
                : `${trimDecimal(totals.tokensPerSecond, 1)} tok/s`,
          },
        ];
  const subagentCount = input.subagentCount ?? 0;
  return {
    instanceId: input.instanceId,
    provider: input.provider,
    label: input.displayName,
    petId: resolveRomPetId(input.provider),
    monogram: input.monogram ?? null,
    accentColor: input.accentColor ?? null,
    activeModel: input.activeModel,
    health,
    healthLabel: providerHealthLabel(health),
    healthTone: providerHealthTone(health),
    context,
    monitoringVials,
    quotaExposure: describeQuotaExposure(windows),
    localRows,
    swarmChip: subagentCount > 0 ? `Swarm/Sub · ${subagentCount}` : null,
    subagentCount,
  };
}
