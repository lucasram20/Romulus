import { useState } from "react";

import type { RomPetScheme } from "~/components/pets/RomPetSprite";
import { RomPetSprite } from "~/components/pets/RomPetSprite";
import { ContextVialGlass } from "~/components/vial/ContextVialGlass";
import {
  ROM_QUOTA_UNEXPOSED,
  formatTokenExact,
  formatWindowTokens,
  resolveProviderUsageCard,
  type RomProviderUsageCardModel,
  type RomProviderUsageInput,
} from "~/components/vial/romContextVialModel";
import {
  MAX_CONTEXT_WINDOW_OVERRIDE_TOKENS,
  isValidContextWindowOverride,
  romLocalSettingsStore,
  useRomLocalSettings,
  type RomLocalSettingsStore,
} from "~/state/romLocalSettings";

/**
 * Desktop `/usage` replacement. Each enabled provider becomes one Prism
 * monitoring card: its pet, its real local token work, and a vertical vial for
 * every quota window the provider actually exposes. Providers that expose
 * nothing get an explicit message instead of invented numbers.
 */

export interface UsageDashboardViewProps {
  readonly providers: ReadonlyArray<RomProviderUsageInput>;
  readonly overridesStore?: RomLocalSettingsStore;
  readonly scheme?: RomPetScheme;
  readonly className?: string;
}

function ContextWindowOverrideEditor({
  instanceId,
  label,
  store,
  currentOverride,
  resolvedWindowTokens,
}: {
  readonly instanceId: string;
  readonly label: string;
  readonly store: RomLocalSettingsStore;
  readonly currentOverride: number | null;
  readonly resolvedWindowTokens: number | null;
}) {
  const [draft, setDraft] = useState(
    currentOverride === null ? "" : String(currentOverride),
  );
  const parsed = draft.trim() === "" ? null : Number(draft);
  const valid = parsed !== null && isValidContextWindowOverride(parsed);

  return (
    <details data-rom-context-override={instanceId} className="border-border rounded-md border">
      <summary className="text-muted-foreground cursor-pointer px-2 py-1 text-[11px] font-medium">
        Context Window Override (Custom ACP / Local)
      </summary>
      <div className="flex flex-col gap-1.5 px-2 pt-1 pb-2">
        <label className="text-muted-foreground flex items-center gap-2 text-[11px]">
          <span>Window tokens</span>
          <input
            type="number"
            min={1}
            max={MAX_CONTEXT_WINDOW_OVERRIDE_TOKENS}
            step={1024}
            inputMode="numeric"
            value={draft}
            aria-label={`Context window override for ${label}`}
            onChange={(event) => setDraft(event.target.value)}
            className="border-border bg-background text-foreground w-32 rounded border px-1.5 py-0.5 tabular-nums"
          />
        </label>
        <p className="text-muted-foreground text-[10px]">
          {currentOverride === null
            ? `Not set. Resolved from ${formatWindowTokens(resolvedWindowTokens)}.`
            : `Saving ${formatTokenExact(currentOverride)} tokens for this instance.`}
        </p>
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            disabled={!valid}
            onClick={() => {
              if (parsed === null || !isValidContextWindowOverride(parsed)) return;
              store.getState().setContextWindowOverride(instanceId, parsed);
            }}
            className="border-border text-foreground rounded border px-2 py-0.5 text-[11px] disabled:opacity-40"
          >
            Save
          </button>
          <button
            type="button"
            onClick={() => {
              store.getState().setContextWindowOverride(instanceId, null);
              setDraft("");
            }}
            className="text-muted-foreground hover:text-foreground rounded px-2 py-0.5 text-[11px]"
          >
            Clear
          </button>
        </div>
      </div>
    </details>
  );
}

function MonitoringVials({
  card,
  scheme,
}: {
  readonly card: RomProviderUsageCardModel;
  readonly scheme: RomPetScheme;
}) {
  return (
    <div className="flex flex-wrap items-end gap-3">
      {card.monitoringVials.map((vial) => (
        <figure
          key={vial.key}
          data-rom-monitoring-vial={vial.key}
          data-rom-monitoring-warning={vial.warning ? "true" : "false"}
          className="flex flex-col items-center gap-1"
        >
          <ContextVialGlass
            variant="compact"
            remainingPercent={vial.remainingPercent}
            warning={vial.warning}
            scheme={scheme}
            label={`${card.label} ${vial.label} quota, ${Math.round(vial.remainingPercent)}% left`}
          />
          <figcaption className="flex flex-col items-center">
            <span className="text-foreground text-[11px] font-medium">{vial.label}</span>
            <span className="text-muted-foreground text-[10px] tabular-nums">
              {vial.resetText ?? "no reset reported"}
            </span>
          </figcaption>
        </figure>
      ))}
    </div>
  );
}

export function UsageDashboardView({
  providers,
  overridesStore,
  scheme = "light",
  className,
}: UsageDashboardViewProps) {
  const store = overridesStore ?? romLocalSettingsStore();
  const settings = useRomLocalSettings(store);
  const cards = providers.map((provider) =>
    resolveProviderUsageCard(provider, settings.providerContextOverrides),
  );

  return (
    <section
      data-rom-usage-dashboard=""
      className={`flex flex-col gap-3 p-4 ${className ?? ""}`}
    >
      <header className="flex flex-col gap-1">
        <h1 className="text-foreground text-base font-semibold">Usage</h1>
        <p className="text-muted-foreground text-xs">
          Romulus Prism monitoring vials. Every number comes from what this machine already reads
          locally; providers that do not report a limit say so.
        </p>
      </header>

      {cards.length === 0 ? (
        <p data-rom-usage-empty="" className="text-muted-foreground text-xs">
          No providers configured.
        </p>
      ) : null}

      <div className="grid gap-3 lg:grid-cols-2">
        {cards.map((card) => {
          return (
            <article
              key={card.instanceId}
              data-rom-usage-card={card.instanceId}
              className="border-border bg-card text-card-foreground flex flex-col gap-3 rounded-lg border p-3"
            >
              <header className="flex items-start gap-2">
                <RomPetSprite
                  petId={card.petId}
                  cellSize={3}
                  scheme={scheme}
                  accentColor={card.accentColor}
                  monogram={card.monogram}
                  className="mt-0.5 shrink-0"
                />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5">
                    <h2 className="text-card-foreground truncate text-sm font-semibold">
                      {card.label}
                    </h2>
                    <span
                      data-rom-provider-health={card.health}
                      className={`shrink-0 text-[10px] font-medium ${card.healthTone}`}
                    >
                      {card.healthLabel}
                    </span>
                    {card.swarmChip === null ? null : (
                      <span className="border-border text-muted-foreground ml-auto shrink-0 rounded-full border px-1.5 py-0.5 text-[10px]">
                        {card.swarmChip}
                      </span>
                    )}
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5 text-[10px]">
                    <span className="text-muted-foreground truncate">{card.activeModel}</span>
                    <span
                      data-rom-context-source={card.context.source}
                      className="border-border text-muted-foreground rounded-full border px-1.5 py-0.5"
                    >
                      {card.context.sourceLabel}
                    </span>
                    <span
                      data-rom-context-window={card.context.windowTokens ?? "unknown"}
                      className="text-foreground tabular-nums"
                    >
                      {formatWindowTokens(card.context.windowTokens)}
                    </span>
                  </div>
                </div>
              </header>

              {card.monitoringVials.length === 0 ? (
                <p data-rom-quota-unexposed="" className="text-muted-foreground text-[11px]">
                  {card.quotaExposure.message ?? ROM_QUOTA_UNEXPOSED}
                </p>
              ) : (
                <MonitoringVials card={card} scheme={scheme} />
              )}

              {card.localRows.length === 0 ? null : (
                <dl
                  data-rom-local-totals={card.instanceId}
                  className="border-border grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5 border-t pt-2 text-[10px]"
                >
                  {card.localRows.map((row) => (
                    <div key={row.key} className="contents">
                      <dt className="text-muted-foreground">{row.label}</dt>
                      <dd className="text-foreground text-right tabular-nums">{row.value}</dd>
                    </div>
                  ))}
                </dl>
              )}

              <ContextWindowOverrideEditor
                instanceId={card.instanceId}
                label={card.label}
                store={store}
                currentOverride={
                  settings.providerContextOverrides[card.instanceId] ?? null
                }
                resolvedWindowTokens={card.context.windowTokens}
              />
            </article>
          );
        })}
      </div>
    </section>
  );
}
