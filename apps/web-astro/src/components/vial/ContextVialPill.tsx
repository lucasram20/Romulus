import {
  describeComposerVialPill,
  type RomComposerVialPillModel,
  type RomQuotaWindowInput,
} from "~/components/vial/romContextVialModel";

/**
 * Composer footer trigger. Reads as one short line: 5h quota left, cache hit
 * rate, and a ring for the share of the context window in use. When the window
 * is unknown the ring is replaced by honest raw token counts.
 */

export function contextVialRingDash(percent: number | null): string {
  const value = percent === null ? 0 : Math.min(100, Math.max(0, percent));
  return `${value} 100`;
}

function Ring({ percent }: { readonly percent: number }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 16 16"
      width={12}
      height={12}
      className="shrink-0"
      data-rom-vial-ring={percent}
    >
      <circle
        cx={8}
        cy={8}
        r={6}
        fill="none"
        stroke="currentColor"
        strokeOpacity={0.22}
        strokeWidth={2}
      />
      <circle
        cx={8}
        cy={8}
        r={6}
        fill="none"
        stroke="currentColor"
        strokeWidth={2}
        strokeLinecap="round"
        pathLength={100}
        strokeDasharray={contextVialRingDash(percent)}
        transform="rotate(-90 8 8)"
        className="transition-[stroke-dasharray] duration-300 ease-out motion-reduce:transition-none"
      />
    </svg>
  );
}

export interface ContextVialPillProps {
  readonly windowTokens: number | null;
  readonly usedTokens: number;
  readonly quotaWindow?: RomQuotaWindowInput | null;
  readonly cacheHitShare?: number | null;
  readonly expanded?: boolean;
  readonly onToggle?: () => void;
  readonly className?: string;
}

interface PillSegment {
  readonly key: string;
  readonly text: string;
  readonly ring: number | null;
}

export function contextVialPillSegments(
  model: RomComposerVialPillModel,
): ReadonlyArray<PillSegment> {
  const segments: Array<PillSegment> = [];
  if (model.quotaText !== null) {
    segments.push({ key: "quota", text: model.quotaText, ring: null });
  }
  if (model.cacheText !== null) {
    segments.push({ key: "cache", text: model.cacheText, ring: null });
  }
  segments.push({
    key: "context",
    text: model.contextText,
    ring: model.contextPercent,
  });
  return segments;
}

export function ContextVialPill({
  windowTokens,
  usedTokens,
  quotaWindow = null,
  cacheHitShare = null,
  expanded = false,
  onToggle,
  className,
}: ContextVialPillProps) {
  const model = describeComposerVialPill({ windowTokens, usedTokens, quotaWindow, cacheHitShare });
  const segments = contextVialPillSegments(model);

  return (
    <button
      type="button"
      aria-haspopup="dialog"
      aria-expanded={expanded}
      aria-label={model.title}
      data-rom-vial-pill=""
      onClick={onToggle}
      className={`border-border bg-card text-muted-foreground hover:text-foreground inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] tabular-nums ${
        className ?? ""
      }`}
    >
      {segments.map((segment, index) => (
        <span key={segment.key} className="inline-flex items-center gap-1">
          {index === 0 ? null : (
            <span aria-hidden="true" className="text-border">
              ·
            </span>
          )}
          {segment.ring === null ? null : <Ring percent={segment.ring} />}
          <span data-rom-vial-pill-segment={segment.key}>{segment.text}</span>
        </span>
      ))}
    </button>
  );
}
