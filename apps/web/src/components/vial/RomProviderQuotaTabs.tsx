import { useState } from "react";

import { RomPetSprite } from "~/components/pets/RomPetSprite";
import { RomUsageBar } from "~/components/vial/RomUsageBar";
import {
  ROM_QUOTA_UNEXPOSED,
  type RomProviderQuotaTab,
} from "~/components/vial/romContextVialModel";

/**
 * Multi-provider footer for the vial popover: every enabled provider becomes a
 * tab, each showing only the quota windows that provider actually reports.
 */

export interface RomProviderQuotaTabsProps {
  readonly tabs: ReadonlyArray<RomProviderQuotaTab>;
  readonly activeInstanceId?: string | null;
  readonly defaultActiveInstanceId?: string | null;
  readonly onSelect?: (instanceId: string) => void;
  readonly className?: string;
}

export function resolveActiveQuotaTab(
  tabs: ReadonlyArray<RomProviderQuotaTab>,
  requested: string | null,
): RomProviderQuotaTab | null {
  if (tabs.length === 0) return null;
  if (requested !== null) {
    const match = tabs.find((tab) => tab.instanceId === requested);
    if (match !== undefined) return match;
  }
  return tabs[0] ?? null;
}

export function RomProviderQuotaTabs({
  tabs,
  activeInstanceId = null,
  defaultActiveInstanceId = null,
  onSelect,
  className,
}: RomProviderQuotaTabsProps) {
  const [internal, setInternal] = useState<string | null>(defaultActiveInstanceId);
  const requested = activeInstanceId ?? internal ?? defaultActiveInstanceId;
  const active = resolveActiveQuotaTab(tabs, requested);
  if (active === null) return null;

  return (
    <div data-rom-quota-tabs="" className={`flex flex-col gap-2 ${className ?? ""}`}>
      {/* oxlint-disable-next-line t3code/no-untranslated-copy -- quota tablist label shared with web-astro tests */}
      <div role="tablist" aria-label="Provider quota" className="flex flex-wrap gap-1">
        {tabs.map((tab) => {
          const selected = tab.instanceId === active.instanceId;
          return (
            <button
              key={tab.instanceId}
              type="button"
              role="tab"
              aria-selected={selected}
              data-rom-quota-tab={tab.instanceId}
              onClick={() => {
                setInternal(tab.instanceId);
                if (onSelect) onSelect(tab.instanceId);
              }}
              className={
                selected
                  ? "border-border bg-muted text-foreground flex items-center gap-1 rounded-full border px-1.5 py-0.5 text-3xs"
                  : "border-border text-muted-foreground hover:text-foreground flex items-center gap-1 rounded-full border px-1.5 py-0.5 text-3xs"
              }
            >
              <RomPetSprite petId={tab.petId} cellSize={1} />
              <span className="font-medium">{tab.label}</span>
              <span className={tab.healthTone}>{tab.healthLabel}</span>
            </button>
          );
        })}
      </div>

      <div
        role="tabpanel"
        aria-label={active.label}
        data-rom-quota-panel={active.instanceId}
        className="flex flex-col gap-2"
      >
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground truncate text-3xs">{active.activeModel}</span>
          {active.swarmChip === null ? null : (
            <span className="border-border text-muted-foreground shrink-0 rounded-full border px-1.5 py-0.5 text-3xs">
              {active.swarmChip}
            </span>
          )}
        </div>
        {active.bars.length === 0 ? (
          <p className="text-muted-foreground text-3xs">
            {active.exposureMessage ?? ROM_QUOTA_UNEXPOSED}
          </p>
        ) : (
          <div className="flex flex-col gap-1.5">
            {active.bars.map((bar) => (
              <RomUsageBar
                key={bar.key}
                label={bar.label}
                usedPercent={bar.usedPercent}
                remainingPercent={bar.remainingPercent}
                resetText={bar.resetText}
                warning={bar.warning}
              />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
