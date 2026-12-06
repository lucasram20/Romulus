import { useEffect, useRef } from "react";

import type { RomPetScheme } from "~/components/pets/RomPetSprite";
import { ContextVialGlass } from "~/components/vial/ContextVialGlass";
import { RomProviderQuotaTabs } from "~/components/vial/RomProviderQuotaTabs";
import { RomUsageBar } from "~/components/vial/RomUsageBar";
import {
  describeVialPopover,
  formatTokenExact,
  type RomProviderQuotaTab,
  type RomTokenSegmentKey,
  type RomVialPopoverInput,
} from "~/components/vial/romContextVialModel";
import {
  ROM_VIAL_VISUALS,
  romLocalSettingsStore,
  useRomLocalSettings,
  type RomLocalSettingsStore,
  type RomVialVisual,
} from "~/state/romLocalSettings";

/**
 * Composer vial popover. Anchored above the pill by its parent (`bottom-full`),
 * dismissed with Escape, an outside pointer press, or its close button. Every
 * listener is a plain DOM subscription removed on close: no timers, no frames.
 */

const SEGMENT_FILL: Readonly<Record<RomTokenSegmentKey, string>> = {
  cached: "bg-sky-500",
  fresh: "bg-primary",
  output: "bg-amber-500",
  replyReserve: "bg-border",
};

export function isVialPopoverDismissKey(key: string): boolean {
  return key === "Escape";
}

export interface ContextVialPopoverProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly input: RomVialPopoverInput;
  readonly providerTabs?: ReadonlyArray<RomProviderQuotaTab>;
  /** Explicit visual wins; otherwise the stored `rom.vialVisual` preference applies. */
  readonly vialVisual?: RomVialVisual | null;
  readonly vialVisualStore?: RomLocalSettingsStore;
  readonly onVialVisualChange?: (visual: RomVialVisual) => void;
  readonly scheme?: RomPetScheme;
  readonly className?: string;
}

export function ContextVialPopover({
  open,
  onClose,
  input,
  providerTabs = [],
  vialVisual = null,
  vialVisualStore,
  onVialVisualChange,
  scheme = "light",
  className,
}: ContextVialPopoverProps) {
  const panelRef = useRef<HTMLDivElement | null>(null);
  const store = vialVisualStore ?? romLocalSettingsStore();
  const settings = useRomLocalSettings(store);
  const activeVisual = vialVisual ?? settings.vialVisual;

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- registers Escape and outside-click DOM listeners while the popover is open
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (isVialPopoverDismissKey(event.key)) onClose();
    };
    const onPointerDown = (event: MouseEvent) => {
      const panel = panelRef.current;
      if (panel !== null && event.target instanceof Node && panel.contains(event.target)) return;
      onClose();
    };
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("mousedown", onPointerDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("mousedown", onPointerDown);
    };
  }, [open, onClose]);

  if (!open) return null;

  const model = describeVialPopover(input);
  const context = input.context;
  const selectVisual = (visual: RomVialVisual) => {
    store.getState().setVialVisual(visual);
    if (onVialVisualChange) onVialVisualChange(visual);
  };

  return (
    <div
      ref={panelRef}
      role="dialog"
      aria-label="Context vial"
      aria-modal={false}
      data-rom-vial-popover=""
      data-rom-vial-visual={activeVisual}
      className={`border-border bg-popover text-popover-foreground absolute right-0 bottom-full z-40 mb-2 flex min-h-[330px] w-[400px] flex-col gap-2 rounded-lg border p-3 shadow-lg ${
        className ?? ""
      }`}
    >
      <header className="flex items-center justify-between gap-2">
        <div>
          <span className="text-foreground block text-xs font-semibold">Context vial</span>
          <span className="text-muted-foreground block text-[10px]">
            {`${model.windowLabel} · ${context.sourceLabel}`}
          </span>
        </div>
        <div className="flex items-center gap-1">
          <div role="group" aria-label="Vial visual" className="flex items-center gap-0.5">
            {ROM_VIAL_VISUALS.map((visual) => {
              const selected = visual === activeVisual;
              const label = visual === "vial" ? "Vial" : "Bars";
              return (
                <button
                  key={visual}
                  type="button"
                  aria-pressed={selected}
                  data-rom-vial-visual-option={visual}
                  onClick={() => selectVisual(visual)}
                  className={
                    selected
                      ? "bg-muted text-foreground rounded-full px-2 py-0.5 text-[10px] font-medium"
                      : "text-muted-foreground hover:text-foreground rounded-full px-2 py-0.5 text-[10px]"
                  }
                >
                  <span aria-hidden="true">• </span>
                  {label}
                </button>
              );
            })}
          </div>
          <button
            type="button"
            aria-label="Close vial"
            onClick={onClose}
            className="text-muted-foreground hover:text-foreground rounded px-1 text-xs leading-none"
          >
            ×
          </button>
        </div>
      </header>

      <div className="flex items-start gap-3">
        <div className="flex flex-col items-center gap-1">
          {activeVisual === "vial" ? (
            <ContextVialGlass
              windowTokens={context.windowTokens}
              usedTokens={context.usedTokens}
              replyReserveTokens={context.replyReserveTokens}
              ticks={context.ticks}
              scheme={scheme}
              label={
                context.windowTokens === null
                  ? "Context window limit not reported"
                  : `Context ${model.usedText} of ${model.windowLabel}`
              }
            />
          ) : (
            <div className="flex w-16 flex-col gap-2 pt-4">
              <RomUsageBar label="Context" usedPercent={context.usedShare * 100} mode="used" />
            </div>
          )}
          <span className="text-muted-foreground text-[10px] tabular-nums">
            {model.throughputText}
          </span>
        </div>

        <div className="flex min-w-0 flex-1 flex-col gap-2">
          <div className="flex items-baseline justify-between gap-2">
            <span className="text-foreground text-xs font-semibold tabular-nums">
              {model.usedText}
            </span>
            <span className="text-muted-foreground text-[10px] tabular-nums">{model.freeText}</span>
          </div>

          <div
            data-rom-vial-segments=""
            className="flex h-2 w-full overflow-hidden rounded-full"
            aria-hidden="true"
          >
            {model.segments.map((segment) => (
              <div
                key={segment.key}
                className={`h-full transition-[width] duration-300 ease-out motion-reduce:transition-none ${SEGMENT_FILL[segment.key]}`}
                style={{ width: `${(segment.share * 100).toFixed(2)}%` }}
              />
            ))}
          </div>
          <ul className="flex flex-wrap gap-x-2 gap-y-0.5 text-[10px]">
            {model.segments.map((segment) => (
              <li key={segment.key} className="text-muted-foreground tabular-nums">
                <span className="text-foreground font-medium">{segment.label}</span>
                {` ${formatTokenExact(segment.tokens)}`}
              </li>
            ))}
          </ul>

          <p className="text-muted-foreground text-[10px] tabular-nums">
            {`TTFT ${model.timeToFirstTokenText} · ${model.tokensPerSecondText} tok/s`}
          </p>

          <dl className="grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5 text-[10px]">
            {model.rows.map((row) => (
              <div key={row.key} className="contents">
                <dt className="text-muted-foreground">{row.label}</dt>
                <dd className="text-foreground truncate text-right tabular-nums">{row.value}</dd>
              </div>
            ))}
          </dl>
        </div>
      </div>

      {providerTabs.length === 0 ? null : (
        <div className="border-border mt-auto border-t pt-2">
          <span className="text-muted-foreground mb-1 block text-[10px] font-semibold tracking-wide uppercase">
            Providers
          </span>
          <RomProviderQuotaTabs tabs={providerTabs} />
        </div>
      )}
    </div>
  );
}
