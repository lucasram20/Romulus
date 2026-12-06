import type { CSSProperties } from "react";

import {
  ROM_PET_STATUS_ICON_SIZE,
  buildRomPetStatusIconPath,
  deriveRomPetMonogram,
  normalizeRomProviderKey,
  resolveRomPetId,
  romPetStatusLabel,
  snapRomPetCell,
  type RomPetId,
  type RomPetPose,
  type RomPetStatus,
} from "~/components/pets/romPetCatalog";
import { RomPetSprite, type RomPetScheme } from "~/components/pets/RomPetSprite";
import type { RomPetMode } from "~/state/romLocalSettings";

/**
 * Composer perch: the pet strip sits on the composer's top border with its
 * feet two cells over the edge. Everything here is event-driven: poses come
 * from props, movement is a CSS transform transition, and nothing repaints on
 * a timer.
 */

export const ROM_PET_STAGE_LEADER_OFFSET_PX = 22;
export const ROM_PET_STAGE_PARTNER_GAP_PX = 24;
export const ROM_PET_STAGE_MAX_PARTNER_GROUPS = 3;
export const ROM_PET_STAGE_DEFAULT_CELL_PX = 3;
export const ROM_PET_STAGE_FOOT_OVERLAP_CELLS = 2;

export interface RomPetStageMemberInput {
  readonly instanceId: string;
  readonly provider: string;
  readonly displayName?: string;
  readonly pose?: RomPetPose;
  readonly status?: RomPetStatus;
  readonly subagentCount?: number;
  readonly accentColor?: string | null;
  readonly monogram?: string | null;
}

export interface RomPetStageSlot {
  readonly key: string;
  readonly instanceId: string;
  readonly provider: string;
  readonly label: string;
  readonly petId: RomPetId;
  readonly role: "coordinator" | "leader" | "partner";
  readonly rightPx: number;
  readonly liftCells: number;
  readonly offsetCells: number;
  readonly badge: string | null;
  readonly status: RomPetStatus;
  readonly pose: RomPetPose;
  readonly accentColor: string | null;
  readonly monogram: string | null;
}

export interface RomPetStageLayout {
  readonly slots: ReadonlyArray<RomPetStageSlot>;
  readonly overflow: number;
  readonly overflowRightPx: number | null;
  readonly animated: boolean;
}

const STATUS_POSES: Readonly<Record<RomPetStatus, RomPetPose>> = {
  idle: "sit",
  working: "focus",
  waiting: "ponder",
  queued: "sit",
  done: "cheer",
  error: "slump",
  sleeping: "curl",
};

const POSE_OFFSETS: Readonly<Record<RomPetPose, number>> = {
  sit: 0,
  focus: 0,
  ponder: 0,
  alert: -1,
  slump: 1,
  cheer: -1,
  curl: 1,
};

export function poseForStatus(status: RomPetStatus): RomPetPose {
  return STATUS_POSES[status];
}

interface ProviderGroup {
  readonly key: string;
  readonly members: Array<RomPetStageMemberInput>;
}

function groupByProvider(
  members: ReadonlyArray<RomPetStageMemberInput>,
): Array<ProviderGroup> {
  const order: Array<string> = [];
  const groups = new Map<string, Array<RomPetStageMemberInput>>();
  for (const member of members) {
    const key = normalizeRomProviderKey(member.provider) || member.instanceId;
    const existing = groups.get(key);
    if (existing === undefined) {
      order.push(key);
      groups.set(key, [member]);
    } else {
      existing.push(member);
    }
  }
  return order.map((key) => ({ key, members: groups.get(key) ?? [] }));
}

function groupBadge(group: ProviderGroup): string | null {
  const first = group.members[0];
  if (first === undefined) return null;
  const reported = first.subagentCount ?? 0;
  const count = Math.max(group.members.length, reported);
  return count > 1 ? `×${count}` : null;
}

function buildSlot(
  group: ProviderGroup,
  role: RomPetStageSlot["role"],
  rightPx: number,
  keySuffix: string,
): RomPetStageSlot | null {
  const first = group.members[0];
  if (first === undefined) return null;
  const status = first.status ?? "idle";
  const pose = first.pose ?? poseForStatus(status);
  const petId = role === "coordinator" ? "lupa" : resolveRomPetId(first.provider);
  const asleep = pose === "curl" || status === "sleeping";
  // Drift hovers one cell above the perch and settles once it falls asleep.
  const hover = petId === "drift" && !asleep ? 1 : 0;
  const label = first.displayName ?? first.provider;
  return {
    key: `${role}:${keySuffix}`,
    instanceId: first.instanceId,
    provider: first.provider,
    label,
    petId,
    role,
    rightPx,
    liftCells: hover,
    offsetCells: POSE_OFFSETS[pose],
    badge: role === "coordinator" ? null : groupBadge(group),
    status,
    pose,
    accentColor: first.accentColor ?? null,
    monogram: first.monogram ?? deriveRomPetMonogram(label),
  };
}

/**
 * Leader first (the active provider), then up to three partner provider
 * groups, then a `+N` chip for the rest. Lupa joins on the far left only when
 * two or more distinct providers are active, which is the swarm signal.
 */
export function layoutRomPetStage(
  members: ReadonlyArray<RomPetStageMemberInput>,
  petMode: RomPetMode = "calm",
): RomPetStageLayout {
  if (petMode === "off" || members.length === 0) {
    return { slots: [], overflow: 0, overflowRightPx: null, animated: false };
  }
  const groups = groupByProvider(members);
  const leaderGroup = groups[0];
  if (leaderGroup === undefined) {
    return { slots: [], overflow: 0, overflowRightPx: null, animated: false };
  }

  const partnerGroups = groups.slice(1);
  const visiblePartners = partnerGroups.slice(0, ROM_PET_STAGE_MAX_PARTNER_GROUPS);
  const overflow = Math.max(0, partnerGroups.length - visiblePartners.length);

  const slots: Array<RomPetStageSlot> = [];
  const leader = buildSlot(leaderGroup, "leader", ROM_PET_STAGE_LEADER_OFFSET_PX, leaderGroup.key);
  if (leader !== null) slots.push(leader);

  let column = 1;
  for (const group of visiblePartners) {
    const slot = buildSlot(
      group,
      "partner",
      ROM_PET_STAGE_LEADER_OFFSET_PX + column * ROM_PET_STAGE_PARTNER_GAP_PX,
      group.key,
    );
    if (slot !== null) slots.push(slot);
    column += 1;
  }

  const overflowRightPx =
    overflow > 0 ? ROM_PET_STAGE_LEADER_OFFSET_PX + column * ROM_PET_STAGE_PARTNER_GAP_PX : null;
  if (overflow > 0) column += 1;

  if (groups.length >= 2) {
    const coordinator = buildSlot(
      leaderGroup,
      "coordinator",
      ROM_PET_STAGE_LEADER_OFFSET_PX + column * ROM_PET_STAGE_PARTNER_GAP_PX,
      "romulus",
    );
    if (coordinator !== null) slots.push(coordinator);
  }

  return {
    slots,
    overflow,
    overflowRightPx,
    animated: petMode === "lively",
  };
}

export interface RomPetStageProps {
  readonly members: ReadonlyArray<RomPetStageMemberInput>;
  readonly petMode?: RomPetMode;
  readonly cellSize?: number;
  readonly scheme?: RomPetScheme;
  readonly className?: string;
}

export function RomPetStage({
  members,
  petMode = "calm",
  cellSize = ROM_PET_STAGE_DEFAULT_CELL_PX,
  scheme = "light",
  className,
}: RomPetStageProps) {
  const layout = layoutRomPetStage(members, petMode);
  if (layout.slots.length === 0) return null;

  const cell = snapRomPetCell(cellSize);
  const rootStyle = {
    bottom: `calc(100% - ${ROM_PET_STAGE_FOOT_OVERLAP_CELLS} * var(--rom-pet-cell, ${cell}px))`,
    "--rom-pet-cell": `${cell}px`,
  } as CSSProperties;
  const motion = layout.animated
    ? "transition-transform duration-200 ease-out motion-reduce:transition-none"
    : "transition-none";
  const summary = layout.slots
    .map((slot) => `${slot.label} ${romPetStatusLabel(slot.status)}`)
    .join(", ");

  return (
    <div
      data-rom-pet-stage=""
      data-rom-pet-mode={petMode}
      className={`pointer-events-none absolute right-0 h-0 select-none ${className ?? ""}`}
      style={rootStyle}
    >
      <span className="sr-only">{`Provider companions: ${summary}`}</span>
      {layout.slots.map((slot) => {
        const icon = slot.status === "idle" ? null : buildRomPetStatusIconPath(slot.status);
        const shift = (slot.offsetCells - slot.liftCells) * cell;
        return (
          <div
            key={slot.key}
            data-rom-pet-slot={slot.role}
            data-rom-pet-provider={slot.provider}
            className="absolute bottom-0"
            style={{ right: `${slot.rightPx}px`, transform: `translateY(${shift}px)` }}
          >
            <div className={motion}>
              <RomPetSprite
                petId={slot.petId}
                pose={slot.pose}
                scheme={scheme}
                cellSize={cell}
                accentColor={slot.accentColor}
                monogram={slot.monogram}
              />
            </div>
            {slot.badge === null ? null : (
              <span className="border-border bg-card text-card-foreground absolute -top-1 -left-1 rounded-full border px-1 text-[9px] leading-3 font-semibold tabular-nums">
                {slot.badge}
              </span>
            )}
            {icon === null ? null : (
              <svg
                aria-hidden="true"
                viewBox={`0 0 ${ROM_PET_STATUS_ICON_SIZE} ${ROM_PET_STATUS_ICON_SIZE}`}
                width={ROM_PET_STATUS_ICON_SIZE}
                height={ROM_PET_STATUS_ICON_SIZE}
                shapeRendering="crispEdges"
                className="text-muted-foreground bg-card absolute -bottom-1 -left-1 rounded-sm p-px"
              >
                <path d={icon} fill="currentColor" />
              </svg>
            )}
          </div>
        );
      })}
      {layout.overflowRightPx === null ? null : (
        <span
          data-rom-pet-overflow=""
          className="border-border bg-card text-muted-foreground absolute bottom-0 rounded-full border px-1 text-[9px] leading-3 font-semibold tabular-nums"
          style={{ right: `${layout.overflowRightPx}px` }}
        >
          {`+${layout.overflow}`}
        </span>
      )}
    </div>
  );
}
