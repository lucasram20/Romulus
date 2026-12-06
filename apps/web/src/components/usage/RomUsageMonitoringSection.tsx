import type {
  EnvironmentId,
  ServerProvider,
  ServerProviderUsageWindow,
  UsageProviderKind,
} from "@t3tools/contracts";
import type { MergedUsage } from "@t3tools/shared/usageMerge";

import { useTheme } from "../../hooks/useTheme";
import { UsageDashboardView } from "./UsageDashboardView";
import { PROVIDER_PRESENTATION } from "./usageProviders";
import type {
  RomProviderHealth,
  RomProviderUsageInput,
  RomQuotaWindowInput,
} from "../vial/romContextVialModel";

interface EnvironmentPresentationWithProviders {
  readonly serverConfig: {
    readonly providers: ReadonlyArray<ServerProvider>;
  } | null;
}

function mapUsageWindows(
  windows: ReadonlyArray<ServerProviderUsageWindow> | undefined,
): ReadonlyArray<RomQuotaWindowInput> {
  if (!windows || windows.length === 0) return [];
  return windows.map((window) => ({
    id: window.id,
    kind: window.kind,
    label: window.label,
    usedPercent: window.usedPercent,
    resetsAt: window.resetsAt ?? null,
  }));
}

function mapProviderHealth(provider: ServerProvider): RomProviderHealth {
  if (!provider.enabled || provider.status === "disabled") return "offline";
  if (provider.status === "error" || provider.status === "warning") return "degraded";
  return "ok";
}

function usageKindForDriver(driver: ServerProvider["driver"]): UsageProviderKind | null {
  for (const [kind, presentation] of Object.entries(PROVIDER_PRESENTATION)) {
    if (presentation.driverKind === driver) {
      return kind as UsageProviderKind;
    }
  }
  return null;
}

export interface RomUsageMonitoringSectionProps {
  readonly presentationsWithProviders: ReadonlyMap<
    EnvironmentId,
    EnvironmentPresentationWithProviders
  >;
  readonly selectedEnvironmentIds: ReadonlySet<EnvironmentId> | null;
  readonly hiddenProviders: ReadonlySet<UsageProviderKind>;
  readonly mergedProviders?: MergedUsage["providers"];
  readonly now?: number;
}

export function RomUsageMonitoringSection({
  presentationsWithProviders,
  selectedEnvironmentIds,
  hiddenProviders,
  mergedProviders,
  now,
}: RomUsageMonitoringSectionProps) {
  const { resolvedTheme } = useTheme();
  const nowIso = now !== undefined ? new Date(now).toISOString() : new Date().toISOString();
  const mergedByKind = new Map((mergedProviders ?? []).map((entry) => [entry.provider, entry]));

  const seenInstanceIds = new Set<string>();
  const providerInputs: Array<RomProviderUsageInput> = [];

  for (const [environmentId, presentation] of presentationsWithProviders) {
    if (selectedEnvironmentIds !== null && !selectedEnvironmentIds.has(environmentId)) continue;
    const providers = presentation.serverConfig?.providers ?? [];
    for (const provider of providers) {
      if (!provider.enabled) continue;
      const usageKind = usageKindForDriver(provider.driver);
      if (usageKind !== null && hiddenProviders.has(usageKind)) continue;
      const instanceKey = String(provider.instanceId);
      if (seenInstanceIds.has(instanceKey)) continue;
      seenInstanceIds.add(instanceKey);

      const merged = usageKind !== null ? mergedByKind.get(usageKind) : undefined;
      const defaultModel = provider.models[0];
      const totalTokens = merged?.totalTokens ?? 0;

      providerInputs.push({
        instanceId: instanceKey,
        provider: provider.driver,
        displayName: provider.displayName ?? provider.driver,
        activeModel: defaultModel?.slug ?? provider.driver,
        reportedMaxTokens: defaultModel?.limits?.contextWindowTokens ?? null,
        replyReserveTokens: defaultModel?.limits?.maxOutputTokens ?? null,
        usedTokens: 0,
        windows: mapUsageWindows(provider.usageLimits?.windows),
        health: mapProviderHealth(provider),
        accentColor: provider.accentColor ?? null,
        localTotals:
          totalTokens > 0
            ? {
                tokensProcessed: totalTokens,
                cacheHitShare: null,
                tokensPerSecond: null,
              }
            : null,
        now: nowIso,
      });
    }
  }

  if (providerInputs.length === 0) return null;

  return (
    <div className="mt-6 border-t border-border pt-6">
      <UsageDashboardView providers={providerInputs} scheme={resolvedTheme} className="p-0" />
    </div>
  );
}
