import { useId } from "react";

import type { RomPetScheme } from "~/components/pets/RomPetSprite";
import {
  ROM_CONTEXT_WINDOW_UNREPORTED,
  ROM_QUOTA_WARNING_PERCENT,
  formatQuotaPercent,
  formatWindowTokens,
  replyReserveShare,
  vialTicks,
  type RomVialTick,
} from "~/components/vial/romContextVialModel";

/**
 * Inline SVG vial. The liquid is one clipped group moved with a CSS transform
 * transition, so a level change animates once and then stops: no keyframes, no
 * repeating timer, and reduced-motion users get the final level immediately.
 */

export type ContextVialVariant = "full" | "compact";
export type ContextVialTone = "context" | "quota" | "critical";

interface VialGeometry {
  readonly viewBox: string;
  readonly width: number;
  readonly height: number;
  readonly tubeX: number;
  readonly tubeY: number;
  readonly tubeWidth: number;
  readonly tubeHeight: number;
  readonly tubeRX: number;
  readonly innerX: number;
  readonly innerY: number;
  readonly innerWidth: number;
  readonly innerHeight: number;
}

const FULL_GEOMETRY: VialGeometry = {
  viewBox: "0 0 64 240",
  width: 64,
  height: 240,
  tubeX: 14,
  tubeY: 6,
  tubeWidth: 36,
  tubeHeight: 228,
  tubeRX: 18,
  innerX: 18,
  innerY: 10,
  innerWidth: 28,
  innerHeight: 220,
};

const COMPACT_GEOMETRY: VialGeometry = {
  viewBox: "0 0 40 170",
  width: 40,
  height: 170,
  tubeX: 9,
  tubeY: 4,
  tubeWidth: 22,
  tubeHeight: 138,
  tubeRX: 11,
  innerX: 12,
  innerY: 7,
  innerWidth: 16,
  innerHeight: 132,
};

interface VialColors {
  readonly liquid: string;
  readonly track: string;
  readonly stroke: string;
  readonly tick: string;
  readonly text: string;
  readonly meniscus: string;
  readonly bubble: string;
  readonly hatch: string;
  readonly specular: string;
}

const LIGHT_COLORS: Readonly<Record<ContextVialTone, VialColors>> = {
  context: {
    liquid: "oklch(0.72 0.13 255)",
    track: "oklch(0.96 0.006 260)",
    stroke: "oklch(0.82 0.012 260)",
    tick: "oklch(0.6 0.02 260)",
    text: "oklch(0.44 0.02 260)",
    meniscus: "oklch(0.88 0.06 255)",
    bubble: "oklch(0.94 0.03 255)",
    hatch: "oklch(0.7 0.02 260)",
    specular: "oklch(1 0 0 / 60%)",
  },
  quota: {
    liquid: "oklch(0.7 0.14 160)",
    track: "oklch(0.96 0.006 260)",
    stroke: "oklch(0.82 0.012 260)",
    tick: "oklch(0.6 0.02 260)",
    text: "oklch(0.44 0.02 260)",
    meniscus: "oklch(0.86 0.08 160)",
    bubble: "oklch(0.94 0.03 160)",
    hatch: "oklch(0.7 0.02 260)",
    specular: "oklch(1 0 0 / 60%)",
  },
  critical: {
    liquid: "oklch(0.64 0.19 26)",
    track: "oklch(0.96 0.006 260)",
    stroke: "oklch(0.82 0.012 260)",
    tick: "oklch(0.6 0.02 260)",
    text: "oklch(0.44 0.02 260)",
    meniscus: "oklch(0.86 0.09 26)",
    bubble: "oklch(0.94 0.04 26)",
    hatch: "oklch(0.7 0.02 260)",
    specular: "oklch(1 0 0 / 60%)",
  },
};

const DARK_COLORS: Readonly<Record<ContextVialTone, VialColors>> = {
  context: {
    liquid: "oklch(0.62 0.15 255)",
    track: "oklch(0.24 0.008 260)",
    stroke: "oklch(0.4 0.012 260)",
    tick: "oklch(0.62 0.02 260)",
    text: "oklch(0.78 0.02 260)",
    meniscus: "oklch(0.76 0.09 255)",
    bubble: "oklch(0.8 0.05 255)",
    hatch: "oklch(0.58 0.02 260)",
    specular: "oklch(1 0 0 / 22%)",
  },
  quota: {
    liquid: "oklch(0.66 0.15 160)",
    track: "oklch(0.24 0.008 260)",
    stroke: "oklch(0.4 0.012 260)",
    tick: "oklch(0.62 0.02 260)",
    text: "oklch(0.78 0.02 260)",
    meniscus: "oklch(0.78 0.1 160)",
    bubble: "oklch(0.82 0.06 160)",
    hatch: "oklch(0.58 0.02 260)",
    specular: "oklch(1 0 0 / 22%)",
  },
  critical: {
    liquid: "oklch(0.7 0.19 26)",
    track: "oklch(0.24 0.008 260)",
    stroke: "oklch(0.4 0.012 260)",
    tick: "oklch(0.62 0.02 260)",
    text: "oklch(0.78 0.02 260)",
    meniscus: "oklch(0.8 0.1 26)",
    bubble: "oklch(0.82 0.06 26)",
    hatch: "oklch(0.58 0.02 260)",
    specular: "oklch(1 0 0 / 22%)",
  },
};

const BUBBLES: ReadonlyArray<readonly [number, number, number]> = [
  [24, 190, 1.6],
  [31, 168, 1.2],
  [37, 202, 1.4],
  [27, 140, 1.1],
  [35, 118, 1.5],
  [29, 96, 1.0],
];

function clampPercent(value: number | null | undefined): number | null {
  if (typeof value !== "number" || !Number.isFinite(value)) return null;
  return Math.min(100, Math.max(0, value));
}

export interface ContextVialGlassProps {
  readonly windowTokens?: number | null;
  readonly usedTokens?: number;
  readonly replyReserveTokens?: number;
  readonly ticks?: ReadonlyArray<RomVialTick>;
  readonly variant?: ContextVialVariant;
  readonly scheme?: RomPetScheme;
  readonly remainingPercent?: number | null;
  readonly warning?: boolean;
  readonly label?: string;
  readonly className?: string;
}

export function ContextVialGlass({
  windowTokens = null,
  usedTokens = 0,
  replyReserveTokens = 0,
  ticks,
  variant = "full",
  scheme = "light",
  remainingPercent = null,
  warning = false,
  label,
  className,
}: ContextVialGlassProps) {
  const rawId = useId();
  const idPrefix = `rom-vial-${rawId.replace(/[^a-zA-Z0-9-]/gu, "")}`;
  const clipId = `${idPrefix}-clip`;
  const hatchId = `${idPrefix}-hatch`;
  const geometry = variant === "compact" ? COMPACT_GEOMETRY : FULL_GEOMETRY;
  const remaining = clampPercent(remainingPercent);
  const tone: ContextVialTone =
    remaining === null
      ? warning
        ? "critical"
        : "context"
      : remaining <= ROM_QUOTA_WARNING_PERCENT || warning
        ? "critical"
        : "quota";
  const colors = (scheme === "dark" ? DARK_COLORS : LIGHT_COLORS)[tone];
  const empty = windowTokens === null && remaining === null;
  const centerX = geometry.tubeX + geometry.tubeWidth / 2;
  const fillShare =
    remaining !== null
      ? remaining / 100
      : windowTokens !== null && windowTokens > 0
        ? Math.min(1, Math.max(0, usedTokens / windowTokens))
        : 0;
  const offset = (1 - fillShare) * geometry.innerHeight;
  const reserve = replyReserveShare(replyReserveTokens, windowTokens);
  const tickList = ticks ?? vialTicks(windowTokens);
  const levelText =
    remaining !== null
      ? formatQuotaPercent(remaining)
      : empty
        ? ROM_CONTEXT_WINDOW_UNREPORTED
        : formatWindowTokens(windowTokens);
  const ariaLabel = label ?? (empty ? ROM_CONTEXT_WINDOW_UNREPORTED : `Context vial ${levelText}`);

  return (
    <svg
      role="img"
      aria-label={ariaLabel}
      data-rom-vial={variant}
      data-rom-vial-tone={tone}
      viewBox={geometry.viewBox}
      width={geometry.width}
      height={geometry.height}
      className={className}
    >
      <defs>
        <clipPath id={clipId}>
          <rect
            x={geometry.innerX}
            y={geometry.innerY}
            width={geometry.innerWidth}
            height={geometry.innerHeight}
            rx={geometry.innerWidth / 2}
          />
        </clipPath>
        <pattern
          id={hatchId}
          width="6"
          height="6"
          patternUnits="userSpaceOnUse"
          patternTransform="rotate(45)"
        >
          <line
            x1="0"
            y1="0"
            x2="0"
            y2="6"
            stroke={colors.hatch}
            strokeWidth="2"
            opacity="0.55"
          />
        </pattern>
      </defs>

      <rect
        x={geometry.tubeX}
        y={geometry.tubeY}
        width={geometry.tubeWidth}
        height={geometry.tubeHeight}
        rx={geometry.tubeRX}
        fill="none"
        stroke={colors.stroke}
        strokeWidth="2"
        strokeDasharray={empty ? "4 5" : undefined}
      />

      <g clipPath={`url(#${clipId})`}>
        <rect
          x={geometry.innerX}
          y={geometry.innerY}
          width={geometry.innerWidth}
          height={geometry.innerHeight}
          fill={colors.track}
        />
        {empty ? null : (
          <g
            className="transition-transform duration-[360ms] ease-out motion-reduce:transition-none"
            style={{ transform: `translateY(${offset}px)` }}
          >
            <rect
              x={geometry.innerX}
              y={geometry.innerY}
              width={geometry.innerWidth}
              height={geometry.innerHeight}
              fill={colors.liquid}
            />
            <ellipse
              cx={geometry.innerX + geometry.innerWidth / 2}
              cy={geometry.innerY}
              rx={geometry.innerWidth / 2}
              ry={variant === "compact" ? 2 : 3}
              fill={colors.meniscus}
            />
          </g>
        )}
        {reserve > 0 && !empty ? (
          <rect
            x={geometry.innerX}
            y={geometry.innerY}
            width={geometry.innerWidth}
            height={reserve * geometry.innerHeight}
            fill={`url(#${hatchId})`}
          />
        ) : null}
        {BUBBLES.map(([cx, cy, r]) => (
          <circle
            key={`${cx}-${cy}`}
            cx={geometry.innerX + (cx - 18) * (geometry.innerWidth / 28)}
            cy={geometry.innerY + (cy - 10) * (geometry.innerHeight / 220)}
            r={variant === "compact" ? r * 0.6 : r}
            fill={colors.bubble}
            opacity="0.75"
          />
        ))}
      </g>

      {variant === "full" && !empty
        ? tickList.map((tick) => {
            const y = geometry.innerY + (1 - tick.share) * geometry.innerHeight;
            return (
              <g key={`tick-${tick.tokens}`} data-rom-vial-tick={tick.tokens}>
                <line
                  x1={geometry.tubeX + 1}
                  y1={y}
                  x2={geometry.tubeX + 8}
                  y2={y}
                  stroke={colors.tick}
                  strokeWidth="1"
                />
                <text
                  x={geometry.tubeX + 10}
                  y={y + 2.4}
                  fontSize="6.5"
                  fill={colors.tick}
                  fontFamily="ui-monospace, SFMono-Regular, Menlo, Consolas, monospace"
                >
                  {tick.label}
                </text>
              </g>
            );
          })
        : null}

      {variant === "full" ? (
        <rect
          x={geometry.tubeX + 5}
          y={geometry.tubeY + 10}
          width="5"
          height={geometry.innerHeight * 0.5}
          rx="2.5"
          fill={colors.specular}
        />
      ) : null}

      {empty ? (
        <g data-rom-vial-empty="">
          <text
            x={centerX}
            y={variant === "compact" ? 82 : 122}
            textAnchor="middle"
            fontSize={variant === "compact" ? 7 : 8}
            fill={colors.text}
          >
            Limit
          </text>
          <text
            x={centerX}
            y={variant === "compact" ? 92 : 132}
            textAnchor="middle"
            fontSize={variant === "compact" ? 7 : 8}
            fill={colors.text}
          >
            not reported
          </text>
        </g>
      ) : null}

      {variant === "compact" ? (
        <text
          x={20}
          y={162}
          textAnchor="middle"
          fontSize="13"
          fontWeight="700"
          fill={colors.text}
          fontFamily="ui-monospace, SFMono-Regular, Menlo, Consolas, monospace"
        >
          {remaining === null ? "n/a" : formatQuotaPercent(remaining)}
        </text>
      ) : null}
    </svg>
  );
}
