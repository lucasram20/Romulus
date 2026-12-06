/* oxlint-disable t3code/no-untranslated-copy -- Romulus vial popover telemetry labels shared with web-astro tests */
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";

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
import { observeResize } from "~/lib/observeResize";
import {
  ROM_VIAL_VISUALS,
  romLocalSettingsStore,
  useRomLocalSettings,
  type RomLocalSettingsStore,
  type RomVialVisual,
} from "~/state/romLocalSettings";

/**
 * Composer vial popover. When `anchorRef` is provided in a browser viewport,
 * portals into `document.body` and clamps coordinates inside the visible window
 * so the dialog never clips off the top edge on centered New Thread screens.
 */

const SEGMENT_FILL: Readonly<Record<RomTokenSegmentKey, string>> = {
  cached: "bg-sky-500",
  fresh: "bg-primary",
  output: "bg-amber-500",
  replyReserve: "bg-border",
};

const VIEWPORT_TOP_MARGIN_PX = 48;
const VIEWPORT_EDGE_MARGIN_PX = 12;
const ANCHOR_GAP_PX = 8;

export function isVialPopoverDismissKey(key: string): boolean {
  return key === "Escape";
}

export interface ContextVialPopoverProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly input: RomVialPopoverInput;
  readonly anchorRef?: RefObject<HTMLElement | null>;
  readonly activeProviderInstanceId?: string | null;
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
  anchorRef,
  activeProviderInstanceId = null,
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
  const usePortal = anchorRef !== undefined && typeof document !== "undefined";
  const [fixedStyle, setFixedStyle] = useState<CSSProperties | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- measures anchor and panel rects against viewport bounds while open
  useLayoutEffect(() => {
    if (!open || !usePortal || !anchorRef) return;

    const updatePosition = () => {
      const anchor = anchorRef.current;
      const panel = panelRef.current;
      if (!anchor || !panel) return;
      const anchorRect = anchor.getBoundingClientRect();
      const viewportW = window.innerWidth;
      const viewportH = window.innerHeight;
      const maxHeight = Math.max(240, viewportH - VIEWPORT_TOP_MARGIN_PX - VIEWPORT_EDGE_MARGIN_PX);
      const panelWidth = Math.min(
        panel.offsetWidth || 400,
        viewportW - VIEWPORT_EDGE_MARGIN_PX * 2,
      );
      const panelHeight = Math.min(panel.scrollHeight || 360, maxHeight);

      const preferredLeft = anchorRect.right - panelWidth;
      const left = Math.max(
        VIEWPORT_EDGE_MARGIN_PX,
        Math.min(preferredLeft, viewportW - panelWidth - VIEWPORT_EDGE_MARGIN_PX),
      );

      const spaceAbove = anchorRect.top - VIEWPORT_TOP_MARGIN_PX - ANCHOR_GAP_PX;
      const spaceBelow = viewportH - anchorRect.bottom - VIEWPORT_EDGE_MARGIN_PX - ANCHOR_GAP_PX;
      let top: number;
      if (spaceAbove >= panelHeight || spaceAbove >= spaceBelow) {
        top = Math.max(VIEWPORT_TOP_MARGIN_PX, anchorRect.top - panelHeight - ANCHOR_GAP_PX);
      } else {
        top = Math.min(
          anchorRect.bottom + ANCHOR_GAP_PX,
          viewportH - panelHeight - VIEWPORT_EDGE_MARGIN_PX,
        );
      }
      top = Math.max(
        VIEWPORT_TOP_MARGIN_PX,
        Math.min(top, viewportH - panelHeight - VIEWPORT_EDGE_MARGIN_PX),
      );

      setFixedStyle({
        position: "fixed",
        left: `${Math.round(left)}px`,
        top: `${Math.round(top)}px`,
        maxHeight: `${Math.round(maxHeight)}px`,
        maxWidth: `${Math.round(viewportW - VIEWPORT_EDGE_MARGIN_PX * 2)}px`,
      });
    };

    updatePosition();
    const stopObserving = panelRef.current ? observeResize(panelRef.current, updatePosition) : null;
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", updatePosition, true);
    return () => {
      stopObserving?.();
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", updatePosition, true);
    };
  }, [open, usePortal, anchorRef]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- registers Escape and outside-click DOM listeners while the popover is open
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (isVialPopoverDismissKey(event.key)) onClose();
    };
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      const panel = panelRef.current;
      if (panel !== null && panel.contains(target)) return;
      const anchor = anchorRef?.current ?? null;
      if (anchor !== null && anchor.contains(target)) return;
      onClose();
    };
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("mousedown", onPointerDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("mousedown", onPointerDown);
    };
  }, [open, onClose, anchorRef]);

  if (!open) return null;

  const model = describeVialPopover(input);
  const context = input.context;
  const selectVisual = (visual: RomVialVisual) => {
    store.getState().setVialVisual(visual);
    if (onVialVisualChange) onVialVisualChange(visual);
  };

  const positioningClass = usePortal
    ? "fixed z-50 overflow-y-auto overscroll-contain"
    : "absolute right-0 bottom-full z-40 mb-2";

  const panel = (
    <div
      ref={panelRef}
      role="dialog"
      aria-label="Context vial"
      aria-modal={false}
      data-rom-vial-popover=""
      data-rom-vial-visual={activeVisual}
      style={
        usePortal
          ? (fixedStyle ?? { position: "fixed", left: "12px", top: "48px", visibility: "hidden" })
          : undefined
      }
      className={`border-border bg-popover text-popover-foreground ${positioningClass} flex min-h-[330px] w-[400px] flex-col gap-2 rounded-lg border p-3 shadow-lg ${
        className ?? ""
      }`}
    >
      <header className="flex items-center justify-between gap-2">
        <div>
          <span className="text-foreground block text-xs font-semibold">Context vial</span>
          <span className="text-muted-foreground block text-3xs">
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
                      ? "bg-muted text-foreground rounded-full px-2 py-0.5 text-3xs font-medium"
                      : "text-muted-foreground hover:text-foreground rounded-full px-2 py-0.5 text-3xs"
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
        <div className="flex shrink-0 flex-col items-center gap-1">
          {activeVisual === "vial" ? (
            <ContextVialGlass
              windowTokens={context.windowTokens}
              usedTokens={context.usedTokens}
              replyReserveTokens={context.replyReserveTokens}
              ticks={context.ticks}
              scheme={scheme}
              className="h-48 w-auto"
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
          <span className="text-muted-foreground text-3xs tabular-nums">
            {model.throughputText}
          </span>
        </div>

        <div className="flex min-w-0 flex-1 flex-col gap-2">
          <div className="flex items-baseline justify-between gap-2">
            <span className="text-foreground text-xs font-semibold tabular-nums">
              {model.usedText}
            </span>
            <span className="text-muted-foreground text-3xs tabular-nums">{model.freeText}</span>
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
          <ul className="flex flex-wrap gap-x-2 gap-y-0.5 text-3xs">
            {model.segments.map((segment) => (
              <li key={segment.key} className="text-muted-foreground tabular-nums">
                <span className="text-foreground font-medium">{segment.label}</span>
                {` ${formatTokenExact(segment.tokens)}`}
              </li>
            ))}
          </ul>

          <p className="text-muted-foreground text-3xs tabular-nums">
            {`TTFT ${model.timeToFirstTokenText} · ${model.tokensPerSecondText} tok/s`}
          </p>

          <dl className="grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5 text-3xs">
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
          <span className="text-muted-foreground mb-1 block text-3xs font-semibold tracking-wide uppercase">
            Providers
          </span>
          <RomProviderQuotaTabs
            tabs={providerTabs}
            defaultActiveInstanceId={activeProviderInstanceId}
          />
        </div>
      )}
    </div>
  );

  return usePortal ? createPortal(panel, document.body) : panel;
}
