import { formatQuotaPercent } from "~/components/vial/romContextVialModel";

/**
 * One horizontal quota bar. The fill is the honest computed share that the
 * caller already resolved from provider-reported windows; nothing here invents
 * a percentage.
 */

export type RomUsageBarMode = "remaining" | "used";

export interface RomUsageBarProps {
  readonly label: string;
  readonly usedPercent: number;
  readonly remainingPercent?: number;
  readonly resetText?: string | null;
  readonly warning?: boolean;
  readonly mode?: RomUsageBarMode;
  readonly accentColor?: string | null;
  readonly className?: string;
}

export function romUsageBarShare(
  usedPercent: number,
  mode: RomUsageBarMode = "remaining",
  remainingPercent?: number,
): number {
  const used = Number.isFinite(usedPercent) ? Math.min(100, Math.max(0, usedPercent)) : 0;
  if (mode === "used") return used / 100;
  const remaining =
    typeof remainingPercent === "number" && Number.isFinite(remainingPercent)
      ? remainingPercent
      : 100 - used;
  return Math.min(100, Math.max(0, remaining)) / 100;
}

export function RomUsageBar({
  label,
  usedPercent,
  remainingPercent,
  resetText = null,
  warning = false,
  mode = "remaining",
  accentColor = null,
  className,
}: RomUsageBarProps) {
  const share = romUsageBarShare(usedPercent, mode, remainingPercent);
  const shownPercent = mode === "used" ? Math.min(100, Math.max(0, usedPercent)) : share * 100;
  const fillClass = warning
    ? "bg-rose-500"
    : mode === "used"
      ? "bg-primary"
      : "bg-emerald-500";

  return (
    <div data-rom-usage-bar={label} className={`flex flex-col gap-1 ${className ?? ""}`}>
      <div className="flex items-baseline justify-between gap-2 text-[11px]">
        <span className="text-muted-foreground font-medium">{label}</span>
        <span className="text-foreground tabular-nums">
          {formatQuotaPercent(shownPercent)}
          {mode === "remaining" ? " left" : " used"}
        </span>
      </div>
      <div
        role="progressbar"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(shownPercent)}
        className="bg-muted h-1.5 w-full overflow-hidden rounded-full"
      >
        <div
          className={`h-full rounded-full transition-[width] duration-300 ease-out motion-reduce:transition-none ${fillClass}`}
          style={{
            width: `${(share * 100).toFixed(1)}%`,
            backgroundColor: accentColor ?? undefined,
          }}
        />
      </div>
      {resetText === null ? null : (
        <span className="text-muted-foreground text-[10px] tabular-nums">{resetText}</span>
      )}
    </div>
  );
}
