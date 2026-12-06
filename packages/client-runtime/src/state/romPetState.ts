import { isToolLifecycleItemType } from "@t3tools/contracts";
import {
  ROM_PET_ACP_ALIASES,
  type RomPetId,
  type RomPetPoseId,
  type RomPetStatusIconId,
} from "@t3tools/shared/romPets";

import type { ThreadActivityStatus } from "./threadActivityAnnouncement.ts";

/** Idle threads past this window show their pet asleep, curled on the baseline. */
export const ROM_PET_SLEEP_AFTER_IDLE_MS = 300_000;

/** The stage shows at most this many subagent groups; the rest fold into an overflow count. */
export const ROM_PET_SUBAGENT_GROUP_LIMIT = 3;

/** Most-to-least urgent subagent states; groups sort by this so trouble is never hidden. */
export type RomPetUrgency =
  | "waiting"
  | "error"
  | "working"
  | "thinking"
  | "completed"
  | "idle"
  | "sleeping";

export const ROM_PET_URGENCY_ORDER: readonly RomPetUrgency[] = [
  "waiting",
  "error",
  "working",
  "thinking",
  "completed",
  "idle",
  "sleeping",
];

export type RomPetSubagentStatus =
  | "idle"
  | "pending"
  | "running"
  | "waiting"
  | "completed"
  | "failed"
  | "cancelled"
  | "interrupted";

export interface RomPetProviderInput {
  readonly driver: string | null | undefined;
  readonly providerInstanceId: string | null | undefined;
  /** ACP registry instances keep their registry agent id in the instance config. */
  readonly instanceConfig?: Readonly<{ readonly config?: unknown }> | null | undefined;
}

export interface RomPetSubagentInput extends RomPetProviderInput {
  readonly providerInstanceId: string;
  readonly status: RomPetSubagentStatus;
  /** True when a running subagent is between tools, generating rather than acting. */
  readonly thinking?: boolean | undefined;
  readonly idleMs?: number | null | undefined;
}

export interface RomPetStageStateInput {
  readonly activity: ThreadActivityStatus;
  /** The orchestration execution node or turn item kind currently active, if any. */
  readonly activeNodeKind?: string | null | undefined;
  /** How the thread's latest run settled, once it has settled. */
  readonly runOutcome?: "completed" | "failed" | "interrupted" | "cancelled" | null | undefined;
  /** How long the thread has been idle; only read while idle. */
  readonly idleMs?: number | null | undefined;
  readonly mainProvider?: RomPetProviderInput | null | undefined;
  readonly subagents?: ReadonlyArray<RomPetSubagentInput> | undefined;
}

export interface RomPetSubagentGroup {
  readonly petId: RomPetId;
  readonly providerInstanceId: string;
  readonly count: number;
  readonly urgency: RomPetUrgency;
}

export interface RomPetStageState {
  /** The pet on stage; Lupa, the coordinator, when no provider harness is driving. */
  readonly petId: RomPetId;
  readonly pose: RomPetPoseId;
  readonly statusIcon: RomPetStatusIconId | null;
  readonly sleeping: boolean;
  readonly subagentGroups: readonly RomPetSubagentGroup[];
  readonly subagentOverflowCount: number;
  /** True once at least two distinct provider harnesses are working at once. */
  readonly showCoordinator: boolean;
  readonly coordinatorPetId: "lupa";
}

const HARNESS_PETS: Readonly<Record<string, RomPetId>> = {
  claude: "quill",
  claudeagent: "quill",
  codex: "folio",
  cursor: "caret",
  opencode: "shell",
  grok: "hugin",
  kiro: "timber",
  pi: "pika",
  muse: "lyra",
  fx: "flux",
  antigravity: "drift",
  replay: "relay",
};

function acpAgentKey(value: string): string | null {
  const key = value.trim().toLowerCase().replaceAll("_", "-");
  return key.length === 0 ? null : key;
}

function acpAliasPet(key: string | null | undefined): RomPetId | null {
  return key === null || key === undefined ? null : (ROM_PET_ACP_ALIASES[key] ?? null);
}

function configAgentId(config: unknown): string | null {
  if (config === null || typeof config !== "object") return null;
  const agentId = (config as { readonly agentId?: unknown }).agentId;
  return typeof agentId === "string" && agentId.trim().length > 0 ? agentId : null;
}

function acpRegistryAgentPet(input: RomPetProviderInput): RomPetId | null {
  const candidates = [
    configAgentId(input.instanceConfig?.config),
    input.providerInstanceId?.replace(/^acpRegistry_/u, "").replace(/^acp:/u, ""),
  ];
  for (const candidate of candidates) {
    const pet = acpAliasPet(acpAgentKey(candidate ?? ""));
    if (pet !== null) return pet;
  }
  return null;
}

/**
 * Resolves the pet for a provider harness, never for a model family: Claude Opus running on
 * the Antigravity CLI harness shows Drift, not Quill. ACP registry instances resolve through
 * their registry agent id; unknown agents fall back to Relay, and no driver at all is Lupa.
 */
export function resolveRomPetId(input: RomPetProviderInput): RomPetId {
  const driver = input.driver?.trim().toLowerCase();
  if (driver === undefined || driver.length === 0) return "lupa";
  if (driver === "acpregistry") return acpRegistryAgentPet(input) ?? "relay";
  return HARNESS_PETS[driver] ?? "relay";
}

function subagentUrgency(subagent: RomPetSubagentInput): RomPetUrgency {
  switch (subagent.status) {
    case "waiting":
      return "waiting";
    case "failed":
      return "error";
    case "running":
    case "pending":
      return subagent.thinking === true ? "thinking" : "working";
    case "completed":
    case "cancelled":
    case "interrupted":
      return "completed";
    case "idle":
      return (subagent.idleMs ?? 0) >= ROM_PET_SLEEP_AFTER_IDLE_MS ? "sleeping" : "idle";
  }
}

const isActiveSubagentStatus = (status: RomPetSubagentStatus): boolean =>
  status === "pending" || status === "running" || status === "waiting";

function urgencyRank(urgency: RomPetUrgency): number {
  return ROM_PET_URGENCY_ORDER.indexOf(urgency);
}

function buildSubagentGroups(subagents: ReadonlyArray<RomPetSubagentInput>): {
  readonly groups: readonly RomPetSubagentGroup[];
  readonly overflowCount: number;
  readonly activeProviderIds: ReadonlySet<string>;
} {
  const byInstance = new Map<string, RomPetSubagentGroup>();
  const activeProviderIds = new Set<string>();
  for (const subagent of subagents) {
    const urgency = subagentUrgency(subagent);
    if (isActiveSubagentStatus(subagent.status)) activeProviderIds.add(subagent.providerInstanceId);
    const existing = byInstance.get(subagent.providerInstanceId);
    if (existing === undefined) {
      byInstance.set(subagent.providerInstanceId, {
        providerInstanceId: subagent.providerInstanceId,
        petId: resolveRomPetId(subagent),
        count: 1,
        urgency,
      });
      continue;
    }
    const merged: RomPetSubagentGroup = {
      ...existing,
      count: existing.count + 1,
      urgency: urgencyRank(urgency) < urgencyRank(existing.urgency) ? urgency : existing.urgency,
    };
    byInstance.set(subagent.providerInstanceId, merged);
  }
  const ordered = [...byInstance.values()].sort((a, b) => {
    const byUrgency = urgencyRank(a.urgency) - urgencyRank(b.urgency);
    if (byUrgency !== 0) return byUrgency;
    if (b.count !== a.count) return b.count - a.count;
    return a.providerInstanceId < b.providerInstanceId ? -1 : 1;
  });
  const shown = ordered.slice(0, ROM_PET_SUBAGENT_GROUP_LIMIT);
  const overflowCount = ordered
    .slice(ROM_PET_SUBAGENT_GROUP_LIMIT)
    .reduce((total, group) => total + group.count, 0);
  return { groups: shown, overflowCount, activeProviderIds };
}

function workingPoseAndIcon(activeNodeKind: string | null): {
  readonly pose: RomPetPoseId;
  readonly statusIcon: RomPetStatusIconId;
} {
  if (activeNodeKind === "subagent") return { pose: "ponder", statusIcon: "thinking" };
  if (
    activeNodeKind === "tool_call" ||
    (activeNodeKind !== null && isToolLifecycleItemType(activeNodeKind))
  ) {
    return { pose: "focus", statusIcon: "tool" };
  }
  return { pose: "focus", statusIcon: "thinking" };
}

function idlePoseAndIcon(input: RomPetStageStateInput): {
  readonly pose: RomPetPoseId;
  readonly statusIcon: RomPetStatusIconId | null;
} {
  switch (input.runOutcome) {
    case "completed":
      return { pose: "cheer", statusIcon: "done" };
    case "failed":
    case "interrupted":
    case "cancelled":
      return { pose: "slump", statusIcon: "error" };
    default:
      return { pose: "sit", statusIcon: null };
  }
}

/**
 * Derives the whole pet stage: the main pet's pose and status icon, its subagent groups
 * ordered by urgency, and whether Lupa, the coordinator, must stand in because several
 * distinct provider harnesses are working at once.
 */
export function deriveRomPetStageState(input: RomPetStageStateInput): RomPetStageState {
  const { groups, overflowCount, activeProviderIds } = buildSubagentGroups(input.subagents ?? []);
  const sleeping = input.activity === "idle" && (input.idleMs ?? 0) >= ROM_PET_SLEEP_AFTER_IDLE_MS;

  let pose: RomPetPoseId;
  let statusIcon: RomPetStatusIconId | null;
  if (sleeping) {
    pose = "curl";
    statusIcon = "sleep";
  } else {
    switch (input.activity) {
      case "working": {
        const working = workingPoseAndIcon(input.activeNodeKind ?? null);
        pose = working.pose;
        statusIcon = working.statusIcon;
        break;
      }
      case "approval":
        pose = "alert";
        statusIcon = "approval";
        break;
      case "input":
        pose = "alert";
        statusIcon = "question";
        break;
      case "idle": {
        const idle = idlePoseAndIcon(input);
        pose = idle.pose;
        statusIcon = idle.statusIcon;
        break;
      }
    }
  }

  const mainProviderId = input.mainProvider?.providerInstanceId;
  const distinctActiveProviders = new Set(activeProviderIds);
  if (input.activity !== "idle" && mainProviderId != null && mainProviderId.length > 0) {
    distinctActiveProviders.add(mainProviderId);
  }

  return {
    petId:
      input.mainProvider === null || input.mainProvider === undefined
        ? "lupa"
        : resolveRomPetId(input.mainProvider),
    pose,
    statusIcon,
    sleeping,
    subagentGroups: groups,
    subagentOverflowCount: overflowCount,
    showCoordinator: distinctActiveProviders.size >= 2,
    coordinatorPetId: "lupa",
  };
}
