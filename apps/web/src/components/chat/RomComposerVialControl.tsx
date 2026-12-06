import type {
  EnvironmentId,
  ProviderInstanceId,
  ServerProvider,
  ServerProviderUsageWindow,
  ThreadId,
} from "@t3tools/contracts";
import * as Option from "effect/Option";
import { useRef, useState } from "react";

import type { SessionPhase } from "../../types";
import { useEnvironmentThread } from "../../state/threads";
import { romLocalSettingsStore, useRomLocalSettings } from "../../state/romLocalSettings";
import type { RomPetStatus } from "../pets/romPetCatalog";
import { RomPetStage, type RomPetStageMemberInput } from "../pets/RomPetStage";
import { ContextVialPill } from "../vial/ContextVialPill";
import { ContextVialPopover } from "../vial/ContextVialPopover";
import {
  describeProviderQuotaTabs,
  quotaWindowFor,
  resolveContextWindow,
  selectQuotaWindowsForModel,
  type RomContextWindowOption,
  type RomProviderHealth,
  type RomQuotaWindowInput,
} from "../vial/romContextVialModel";

function mapUsageWindows(
  windows: ReadonlyArray<ServerProviderUsageWindow> | undefined,
): ReadonlyArray<RomQuotaWindowInput> {
  if (!windows || windows.length === 0) return [];
  return windows.map((window) => ({
    id: window.id,
    kind: window.kind,
    label: window.label,
    ...(window.modelIds ? { modelIds: window.modelIds } : {}),
    usedPercent: window.usedPercent,
    resetsAt: window.resetsAt ?? null,
  }));
}

function mapProviderHealth(provider: ServerProvider | null | undefined): RomProviderHealth {
  if (!provider) return "unknown";
  if (!provider.enabled || provider.status === "disabled") return "offline";
  if (provider.status === "error" || provider.status === "warning") return "degraded";
  return "ok";
}

function mapPhaseToPetStatus(phase: SessionPhase): RomPetStatus {
  if (phase === "running") return "working";
  if (phase === "connecting") return "waiting";
  return "idle";
}

function parseContextWindowOption(
  options:
    | ReadonlyArray<{ readonly id: string; readonly value: string | boolean }>
    | null
    | undefined,
): RomContextWindowOption | null {
  const entry = options?.find((item) => item.id === "contextWindow");
  if (entry?.value === "1m" || entry?.value === "200k") return entry.value;
  return null;
}

export interface RomComposerPetPerchProps {
  readonly environmentId: EnvironmentId;
  readonly activeThreadId: ThreadId | null;
  readonly selectedInstanceId: ProviderInstanceId;
  readonly selectedProviderStatus: ServerProvider | null;
  readonly providerStatuses: ReadonlyArray<ServerProvider>;
  readonly phase: SessionPhase;
  readonly resolvedTheme: "light" | "dark";
}

export function RomComposerPetPerch({
  environmentId,
  activeThreadId,
  selectedInstanceId,
  selectedProviderStatus,
  providerStatuses,
  phase,
  resolvedTheme,
}: RomComposerPetPerchProps) {
  const settings = useRomLocalSettings(romLocalSettingsStore());
  const threadState = useEnvironmentThread(environmentId, activeThreadId);
  if (settings.petMode === "off") return null;

  const projection = Option.getOrNull(threadState.data);
  const leaderProvider = selectedProviderStatus?.driver ?? String(selectedInstanceId);
  const leaderStatus = mapPhaseToPetStatus(phase);

  const members: Array<RomPetStageMemberInput> = [
    {
      instanceId: String(selectedInstanceId),
      provider: leaderProvider,
      displayName: selectedProviderStatus?.displayName ?? leaderProvider,
      status: leaderStatus,
      accentColor: selectedProviderStatus?.accentColor ?? null,
    },
  ];

  // Add distinct active subagent/partner providers on the thread when present.
  if (projection) {
    const providerById = new Map(
      providerStatuses.map((provider) => [provider.instanceId, provider]),
    );
    const seenInstances = new Set<string>([String(selectedInstanceId)]);
    for (const providerThread of projection.providerThreads) {
      const instanceKey = String(providerThread.providerInstanceId);
      if (seenInstances.has(instanceKey)) continue;
      seenInstances.add(instanceKey);
      const status = providerById.get(providerThread.providerInstanceId);
      const driver = status?.driver ?? instanceKey;
      members.push({
        instanceId: instanceKey,
        provider: driver,
        displayName: status?.displayName ?? driver,
        status: phase === "running" ? "working" : "idle",
        accentColor: status?.accentColor ?? null,
      });
    }
  }

  return <RomPetStage members={members} petMode={settings.petMode} scheme={resolvedTheme} />;
}

export interface RomComposerVialControlProps {
  readonly environmentId: EnvironmentId;
  readonly activeThreadId: ThreadId | null;
  readonly selectedInstanceId: ProviderInstanceId;
  readonly selectedModel: string;
  readonly selectedModelOptions?:
    | ReadonlyArray<{ readonly id: string; readonly value: string | boolean }>
    | null
    | undefined;
  readonly selectedProviderStatus: ServerProvider | null;
  readonly providerStatuses: ReadonlyArray<ServerProvider>;
  readonly resolvedTheme: "light" | "dark";
}

export function RomComposerVialControl({
  environmentId,
  activeThreadId,
  selectedInstanceId,
  selectedModel,
  selectedModelOptions,
  selectedProviderStatus,
  providerStatuses,
  resolvedTheme,
}: RomComposerVialControlProps) {
  const [open, setOpen] = useState(false);
  const [openedAtIso, setOpenedAtIso] = useState<string | null>(null);
  const anchorRef = useRef<HTMLDivElement | null>(null);
  const settings = useRomLocalSettings(romLocalSettingsStore());
  const threadState = useEnvironmentThread(environmentId, activeThreadId);
  const projection = Option.getOrNull(threadState.data);

  const activeProviderThread =
    projection?.providerThreads.find((pt) => pt.providerInstanceId === selectedInstanceId) ??
    projection?.providerThreads.at(-1);

  const latestTurn = projection?.providerTurns.at(-1);
  const contextUsage = activeProviderThread?.contextUsage ?? null;
  const turnUsage = latestTurn?.tokenUsage ?? null;
  const turnTokenUsage = latestTurn?.turnTokenUsage ?? null;

  const modelEntry = selectedProviderStatus?.models.find((model) => model.slug === selectedModel);
  const manifestWindow = modelEntry?.limits?.contextWindowTokens ?? null;
  const manifestOutput = modelEntry?.limits?.maxOutputTokens ?? null;

  const usedTokens =
    contextUsage?.usedTokens ??
    turnUsage?.usedTokens ??
    (turnTokenUsage ? (turnTokenUsage.inputTokens ?? 0) + (turnTokenUsage.outputTokens ?? 0) : 0);
  const reportedMaxTokens =
    contextUsage?.maxTokens ?? turnUsage?.maxTokens ?? manifestWindow ?? null;

  const cachedTokens =
    turnUsage?.cachedInputTokens ??
    turnTokenUsage?.cachedInputTokens ??
    contextUsage?.cachedInputTokens ??
    0;
  const rawInputTokens =
    turnUsage?.inputTokens ?? turnTokenUsage?.inputTokens ?? contextUsage?.inputTokens ?? 0;
  const freshInputTokens = Math.max(0, rawInputTokens - cachedTokens);
  const outputTokens =
    turnUsage?.outputTokens ?? turnTokenUsage?.outputTokens ?? contextUsage?.outputTokens ?? 0;

  const cacheHitShare =
    cachedTokens + freshInputTokens > 0 ? cachedTokens / (cachedTokens + freshInputTokens) : null;

  const timeToFirstTokenMs = latestTurn?.timing?.firstOutputMs ?? null;
  const outputDurationMs = latestTurn?.timing?.outputMs ?? null;
  const tokensPerSecond =
    outputTokens > 0 && outputDurationMs !== null && outputDurationMs > 0
      ? Math.round((outputTokens / (outputDurationMs / 1_000)) * 10) / 10
      : null;

  const context = resolveContextWindow({
    provider: selectedProviderStatus?.driver ?? String(selectedInstanceId),
    model: selectedModel,
    instanceId: String(selectedInstanceId),
    contextWindowOption: parseContextWindowOption(selectedModelOptions),
    reportedMaxTokens,
    replyReserveTokens: manifestOutput,
    usedTokens,
    overrides: settings.providerContextOverrides,
  });

  const activeWindows = mapUsageWindows(selectedProviderStatus?.usageLimits?.windows);
  const activeModelWindows = selectQuotaWindowsForModel(activeWindows, selectedModel);
  const sessionQuota = quotaWindowFor(activeModelWindows, "session");
  const nowIso = open ? openedAtIso : null;

  const handleToggle = () => {
    setOpen((previous) => {
      const next = !previous;
      setOpenedAtIso(next ? new Date().toISOString() : null);
      return next;
    });
  };

  const handleClose = () => {
    setOpen(false);
    setOpenedAtIso(null);
  };

  const providerTabs = open
    ? describeProviderQuotaTabs(
        providerStatuses
          .filter((provider) => provider.enabled)
          .map((provider) => ({
            instanceId: String(provider.instanceId),
            provider: provider.driver,
            displayName: provider.displayName ?? provider.driver,
            activeModel:
              provider.instanceId === selectedInstanceId
                ? selectedModel
                : (provider.models[0]?.slug ?? "default"),
            health: mapProviderHealth(provider),
            windows: mapUsageWindows(provider.usageLimits?.windows),
            now: nowIso,
          })),
      )
    : [];

  return (
    <div ref={anchorRef} className="relative flex shrink-0 items-center">
      <ContextVialPill
        windowTokens={context.windowTokens}
        usedTokens={context.usedTokens}
        quotaWindow={sessionQuota}
        cacheHitShare={cacheHitShare}
        expanded={open}
        onToggle={handleToggle}
      />
      <ContextVialPopover
        open={open}
        onClose={handleClose}
        anchorRef={anchorRef}
        activeProviderInstanceId={String(selectedInstanceId)}
        scheme={resolvedTheme}
        providerTabs={providerTabs}
        input={{
          activeModel: selectedModel || "default",
          context,
          cachedTokens,
          freshInputTokens,
          outputTokens,
          tokensPerSecond,
          timeToFirstTokenMs,
          windows: activeWindows,
          now: nowIso,
        }}
      />
    </div>
  );
}
