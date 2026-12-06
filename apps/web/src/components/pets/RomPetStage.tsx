import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
} from "react";

import {
  ROM_PET_GRID_WIDTH,
  ROM_PET_STATUS_ICON_SIZE,
  buildRomPetStatusIconPath,
  deriveRomPetMonogram,
  normalizeRomProviderKey,
  resolveRomPetId,
  romPetStatusLabel,
  snapRomPetCell,
  type RomPetFrame,
  type RomPetId,
  type RomPetPose,
  type RomPetStatus,
} from "~/components/pets/romPetCatalog";
import { RomPetSprite, type RomPetScheme } from "~/components/pets/RomPetSprite";
import { observeResize } from "~/lib/observeResize";
import type { RomPetMode } from "~/state/romLocalSettings";

/** Interactive composer perch with autonomous patrol, blinking, and drag/drop physics. */

export const ROM_PET_STAGE_LEADER_OFFSET_PX = 22;
export const ROM_PET_STAGE_PARTNER_GAP_PX = 24;
export const ROM_PET_STAGE_MAX_PARTNER_GROUPS = 3;
export const ROM_PET_STAGE_DEFAULT_CELL_PX = 3;
export const ROM_PET_STAGE_FOOT_OVERLAP_CELLS = 2;

const RAIL_EDGE_PADDING_PX = 14;
const DRAG_ACTIVATION_PX = 5;
const GRAVITY_PX_PER_S2 = 2400;
const BOUNCE_DAMPING = 0.34;
const MAX_TILT_DEG = 26;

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

function groupByProvider(members: ReadonlyArray<RomPetStageMemberInput>): Array<ProviderGroup> {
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
  const hover = (petId === "drift" || petId === "timber") && !asleep ? 1 : 0;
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
 * two or more distinct providers are active.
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

interface PetPhysicsState {
  /** Horizontal offset relative to the slot's default `rightPx` (negative = left). */
  dx: number;
  /** Vertical offset relative to the composer perch (negative = above perch). */
  dy: number;
  vx: number;
  vy: number;
  tiltDeg: number;
  scaleX: number;
  scaleY: number;
  facing: 1 | -1;
  mode: "idle" | "walk" | "hop" | "drag" | "fall";
  targetDx: number;
  nextActionMs: number;
  nextBlinkMs: number;
  blinkUntilMs: number;
  patUntilMs: number;
  stridePhase: number;
  squashUntilMs: number;
  seed: number;
}

interface SlotDisplayOverride {
  readonly frame: RomPetFrame;
  readonly pose: RomPetPose | null;
  readonly dragging: boolean;
}

interface ActiveDrag {
  readonly key: string;
  readonly pointerId: number;
  readonly startClientX: number;
  readonly startClientY: number;
  readonly startDx: number;
  readonly startDy: number;
  lastClientX: number;
  lastClientY: number;
  lastTimeMs: number;
  moved: boolean;
}

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

function hashSeed(input: string): number {
  let h = 2166136261;
  for (let index = 0; index < input.length; index += 1) {
    h ^= input.charCodeAt(index);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0) % 1000;
}

function createInitialPhysics(key: string, nowMs: number): PetPhysicsState {
  const seed = hashSeed(key);
  return {
    dx: 0,
    dy: 0,
    vx: 0,
    vy: 0,
    tiltDeg: 0,
    scaleX: 1,
    scaleY: 1,
    facing: 1,
    mode: "idle",
    targetDx: 0,
    nextActionMs: nowMs + 1800 + (seed % 2600),
    nextBlinkMs: nowMs + 2200 + ((seed * 7) % 3000),
    blinkUntilMs: 0,
    patUntilMs: 0,
    stridePhase: (seed % 628) / 100,
    squashUntilMs: 0,
    seed,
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
  const cell = snapRomPetCell(cellSize);
  const spriteWidth = ROM_PET_GRID_WIDTH * cell;

  const stageRef = useRef<HTMLDivElement | null>(null);
  const stageWidthRef = useRef<number>(480);
  const slotElsRef = useRef(new Map<string, HTMLDivElement>());
  const spriteElsRef = useRef(new Map<string, HTMLDivElement>());
  const physicsRef = useRef(new Map<string, PetPhysicsState>());
  const dragRef = useRef<ActiveDrag | null>(null);
  const slotsRef = useRef<ReadonlyArray<RomPetStageSlot>>(layout.slots);

  const [displayOverrides, setDisplayOverrides] = useState<
    Readonly<Record<string, SlotDisplayOverride>>
  >({});

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- synchronizes latest slot poses/statuses into the ref read by the rAF animation loop without tearing down active physics
  useEffect(() => {
    slotsRef.current = layout.slots;
  }, [layout.slots]);

  const hasSlots = layout.slots.length > 0;

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- tracks composer perch width via ResizeObserver so roaming and drop bounds match the live composer
  useEffect(() => {
    if (!hasSlots) return;
    const stageEl = stageRef.current;
    if (!stageEl) return;
    const readWidth = () => {
      const width = stageEl.getBoundingClientRect().width;
      if (width > 0) stageWidthRef.current = width;
    };
    readWidth();
    return observeResize(stageEl, readWidth);
  }, [hasSlots]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- runs the interactive pet animation and drop-physics rAF loop synchronized with visibility and reduced-motion preferences
  useEffect(() => {
    if (typeof window === "undefined" || layout.slots.length === 0) return;

    const mediaQuery =
      typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-motion: reduce)")
        : null;
    let reducedMotion = mediaQuery?.matches ?? false;
    let pageHidden = typeof document !== "undefined" ? document.hidden : false;
    let rafId = 0;
    let lastTs = performance.now();

    const syncOverrides = (next: Record<string, SlotDisplayOverride>) => {
      setDisplayOverrides((prev) => {
        const prevKeys = Object.keys(prev);
        const nextKeys = Object.keys(next);
        if (prevKeys.length !== nextKeys.length) return next;
        for (const key of nextKeys) {
          const a = prev[key];
          const b = next[key];
          if (!a || !b || a.frame !== b.frame || a.pose !== b.pose || a.dragging !== b.dragging) {
            return next;
          }
        }
        return prev;
      });
    };

    const getRailBounds = (slot: RomPetStageSlot) => {
      const stageWidth = Math.max(stageWidthRef.current, spriteWidth + RAIL_EDGE_PADDING_PX * 2);
      const maxLeft = -(stageWidth - slot.rightPx - spriteWidth - RAIL_EDGE_PADDING_PX);
      const maxRight = Math.max(0, slot.rightPx - RAIL_EDGE_PADDING_PX);
      return { minDx: Math.min(0, maxLeft), maxDx: maxRight };
    };

    const tick = (nowMs: number) => {
      rafId = 0;
      const dt = Math.min(0.05, Math.max(0.001, (nowMs - lastTs) / 1000));
      lastTs = nowMs;

      const slots = slotsRef.current;
      const activeKeys = new Set(slots.map((slot) => slot.key));
      for (const existingKey of physicsRef.current.keys()) {
        if (!activeKeys.has(existingKey)) {
          physicsRef.current.delete(existingKey);
        }
      }

      const lively = petMode === "lively";
      const nextOverrides: Record<string, SlotDisplayOverride> = {};
      let needsAnotherFrame = !pageHidden && !reducedMotion;

      for (const slot of slots) {
        let state = physicsRef.current.get(slot.key);
        if (!state) {
          state = createInitialPhysics(slot.key, nowMs);
          physicsRef.current.set(slot.key, state);
        }

        const { minDx, maxDx } = getRailBounds(slot);
        const isDragged = dragRef.current?.key === slot.key && dragRef.current.moved;
        const asleep = slot.status === "sleeping" || slot.pose === "curl";
        const working = slot.status === "working";
        const cheering = slot.status === "done";
        const floats = slot.petId === "drift" || slot.petId === "timber";

        if (isDragged) {
          state.mode = "drag";
          const targetTilt = clamp(state.vx * 0.045, -MAX_TILT_DEG, MAX_TILT_DEG);
          state.tiltDeg += (targetTilt - state.tiltDeg) * Math.min(1, dt * 16);
          state.stridePhase += dt * 14;
          state.scaleX = 1.04;
          state.scaleY = 0.96;
          needsAnotherFrame = true;
        } else if (state.mode === "fall") {
          state.vy += GRAVITY_PX_PER_S2 * dt;
          state.dx = clamp(state.dx + state.vx * dt, minDx, maxDx);
          state.vx *= Math.pow(0.08, dt);
          state.dy += state.vy * dt;
          state.tiltDeg += (0 - state.tiltDeg) * Math.min(1, dt * 12);

          if (state.dy >= 0) {
            state.dy = 0;
            if (Math.abs(state.vy) > 150) {
              state.vy = -state.vy * BOUNCE_DAMPING;
              state.squashUntilMs = nowMs + 140;
            } else {
              state.vy = 0;
              state.vx = 0;
              state.mode = "idle";
              state.squashUntilMs = nowMs + 160;
              state.nextActionMs = nowMs + (lively ? 1400 : 2800);
            }
          }
          needsAnotherFrame = true;
        } else if (!reducedMotion && !pageHidden) {
          state.dx = clamp(state.dx, minDx, maxDx);
          state.tiltDeg += (0 - state.tiltDeg) * Math.min(1, dt * 12);

          if (asleep) {
            state.mode = "idle";
            state.dy = 0;
          } else if (state.mode === "hop") {
            state.vy += GRAVITY_PX_PER_S2 * 0.72 * dt;
            state.dy += state.vy * dt;
            if (state.dy >= 0) {
              state.dy = 0;
              state.vy = 0;
              state.mode = "idle";
              state.squashUntilMs = nowMs + 130;
              state.nextActionMs = nowMs + (lively ? 1600 : 3400) + ((state.seed * 13) % 1800);
            }
          } else if (state.mode === "walk") {
            const delta = state.targetDx - state.dx;
            const speed = lively ? 56 : 32;
            if (Math.abs(delta) <= speed * dt + 1) {
              state.dx = state.targetDx;
              state.dy = 0;
              state.mode = "idle";
              state.nextActionMs = nowMs + (lively ? 1800 : 4200) + ((state.seed * 17) % 2400);
            } else {
              const dir: 1 | -1 = delta >= 0 ? 1 : -1;
              state.facing = dir;
              state.dx = clamp(state.dx + dir * speed * dt, minDx, maxDx);
              state.stridePhase += dt * (lively ? 13 : 9);
              state.dy = floats
                ? Math.sin(state.stridePhase * 0.7) * 2.5 - 1.5
                : -Math.abs(Math.sin(state.stridePhase)) * (lively ? 5.5 : 3);
            }
          } else {
            // Idle, working, or cheering subtle ambient animation on the perch.
            const t = nowMs / 1000 + state.seed * 0.13;
            if (working) {
              state.dy = -Math.abs(Math.sin(t * 5.2)) * 2.4;
            } else if (cheering) {
              state.dy = -Math.abs(Math.sin(t * 7.4)) * 6.5;
            } else if (floats) {
              state.dy = Math.sin(t * 2.6) * 2.8;
            } else {
              state.dy = Math.sin(t * 2.1) * 0.8;
            }

            if (nowMs >= state.nextActionMs && !working) {
              const span = maxDx - minDx;
              const roll = Math.random();
              if (span > 44 && roll < (lively ? 0.68 : 0.32)) {
                const maxStep = lively ? Math.min(span, 240) : Math.min(span, 110);
                const candidate = clamp(state.dx + (Math.random() * 2 - 1) * maxStep, minDx, maxDx);
                if (Math.abs(candidate - state.dx) > 16) {
                  state.targetDx = candidate;
                  state.mode = "walk";
                } else {
                  state.nextActionMs = nowMs + 1800;
                }
              } else if (roll < (lively ? 0.9 : 0.55)) {
                state.mode = "hop";
                state.vy = lively ? -260 : -195;
              } else {
                state.facing = state.facing === 1 ? -1 : 1;
                state.nextActionMs = nowMs + (lively ? 1600 : 3200);
              }
            }
          }

          // Natural blinking cadence.
          if (nowMs >= state.nextBlinkMs && !asleep) {
            state.blinkUntilMs = nowMs + 145;
            state.nextBlinkMs = nowMs + (working ? 1800 : 3000) + Math.random() * 2600;
          }
        }

        // Squash-and-stretch recovery on landing or breathing.
        if (state.mode !== "drag") {
          if (nowMs < state.squashUntilMs) {
            state.scaleX = 1.15;
            state.scaleY = 0.86;
          } else {
            state.scaleX += (1 - state.scaleX) * Math.min(1, dt * 14);
            state.scaleY += (1 - state.scaleY) * Math.min(1, dt * 14);
          }
        }

        const baseShift = (slot.offsetCells - slot.liftCells) * cell;
        const slotEl = slotElsRef.current.get(slot.key);
        if (slotEl) {
          const tx = Math.round(state.dx * 10) / 10;
          const ty = Math.round((baseShift + state.dy) * 10) / 10;
          slotEl.style.transform = `translate3d(${tx}px, ${ty}px, 0)`;
          slotEl.style.zIndex = state.mode === "drag" ? "60" : state.mode === "fall" ? "40" : "";
        }

        const spriteEl = spriteElsRef.current.get(slot.key);
        if (spriteEl) {
          const sx = (state.facing * state.scaleX).toFixed(3);
          const sy = state.scaleY.toFixed(3);
          const rot =
            state.mode === "drag"
              ? (state.tiltDeg + Math.sin(state.stridePhase) * 4.5).toFixed(1)
              : state.tiltDeg.toFixed(1);
          spriteEl.style.transform = `rotate(${rot}deg) scale(${sx}, ${sy})`;
          spriteEl.style.filter =
            state.mode === "drag" ? "drop-shadow(0 8px 10px rgba(0, 0, 0, 0.42))" : "";
        }

        const blinking = !asleep && nowMs < state.blinkUntilMs;
        const patted = nowMs < state.patUntilMs;
        const dragWiggle = state.mode === "drag" && Math.floor(nowMs / 150) % 2 === 1;
        const frame: RomPetFrame = blinking || dragWiggle ? "focus2" : "base";
        const poseOverride: RomPetPose | null =
          state.mode === "drag" ? "alert" : patted ? "cheer" : null;

        if (frame !== "base" || poseOverride !== null || state.mode === "drag") {
          nextOverrides[slot.key] = {
            frame,
            pose: poseOverride,
            dragging: state.mode === "drag",
          };
        }
      }

      syncOverrides(nextOverrides);
      if (needsAnotherFrame) {
        rafId = window.requestAnimationFrame(tick);
      }
    };

    const schedule = () => {
      if (rafId === 0) {
        lastTs = performance.now();
        rafId = window.requestAnimationFrame(tick);
      }
    };

    const handleVisibility = () => {
      pageHidden = document.hidden;
      if (!pageHidden && !reducedMotion) schedule();
    };

    const handleReducedMotion = () => {
      reducedMotion = mediaQuery?.matches ?? false;
      if (!reducedMotion && !pageHidden) schedule();
    };

    const handleKick = () => {
      schedule();
    };

    const stageEl = stageRef.current;
    stageEl?.addEventListener("rom-pet-kick", handleKick);
    document.addEventListener("visibilitychange", handleVisibility);
    mediaQuery?.addEventListener?.("change", handleReducedMotion);

    if (!pageHidden && !reducedMotion) {
      schedule();
    }

    return () => {
      if (rafId !== 0) window.cancelAnimationFrame(rafId);
      stageEl?.removeEventListener("rom-pet-kick", handleKick);
      document.removeEventListener("visibilitychange", handleVisibility);
      mediaQuery?.removeEventListener?.("change", handleReducedMotion);
    };
  }, [cell, layout.slots.length, petMode, spriteWidth]);

  if (layout.slots.length === 0) return null;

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

  const kickLoop = () => {
    stageRef.current?.dispatchEvent(new Event("rom-pet-kick"));
  };

  const handlePointerDown = (slot: RomPetStageSlot, event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    const nowMs = performance.now();
    let state = physicsRef.current.get(slot.key);
    if (!state) {
      state = createInitialPhysics(slot.key, nowMs);
      physicsRef.current.set(slot.key, state);
    }
    dragRef.current = {
      key: slot.key,
      pointerId: event.pointerId,
      startClientX: event.clientX,
      startClientY: event.clientY,
      startDx: state.dx,
      startDy: state.dy,
      lastClientX: event.clientX,
      lastClientY: event.clientY,
      lastTimeMs: nowMs,
      moved: false,
    };
    event.currentTarget.setPointerCapture(event.pointerId);
    kickLoop();
  };

  const handlePointerMove = (slot: RomPetStageSlot, event: ReactPointerEvent<HTMLDivElement>) => {
    const active = dragRef.current;
    if (!active || active.key !== slot.key || active.pointerId !== event.pointerId) return;
    const totalDx = event.clientX - active.startClientX;
    const totalDy = event.clientY - active.startClientY;
    if (!active.moved && Math.hypot(totalDx, totalDy) < DRAG_ACTIVATION_PX) return;
    active.moved = true;

    const nowMs = performance.now();
    const dt = Math.max(0.008, (nowMs - active.lastTimeMs) / 1000);
    const state = physicsRef.current.get(slot.key);
    if (state) {
      const stepVx = (event.clientX - active.lastClientX) / dt;
      const stepVy = (event.clientY - active.lastClientY) / dt;
      state.vx = state.vx * 0.55 + clamp(stepVx, -1200, 1200) * 0.45;
      state.vy = state.vy * 0.55 + clamp(stepVy, -1200, 1200) * 0.45;
      if (Math.abs(stepVx) > 25) {
        state.facing = stepVx >= 0 ? 1 : -1;
      }
      state.dx = active.startDx + totalDx;
      state.dy = Math.min(28, active.startDy + totalDy);
      state.mode = "drag";
    }
    active.lastClientX = event.clientX;
    active.lastClientY = event.clientY;
    active.lastTimeMs = nowMs;
    kickLoop();
  };

  const finishDrag = (slot: RomPetStageSlot, event: ReactPointerEvent<HTMLDivElement>) => {
    const active = dragRef.current;
    if (!active || active.key !== slot.key || active.pointerId !== event.pointerId) return;
    dragRef.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }

    const nowMs = performance.now();
    const state = physicsRef.current.get(slot.key);
    if (!state) return;

    if (!active.moved) {
      // Quick pat/click gives a happy jump reaction.
      state.mode = "hop";
      state.vy = -275;
      state.patUntilMs = nowMs + 520;
      state.nextActionMs = nowMs + 2200;
    } else {
      state.mode = "fall";
      state.vx = clamp(state.vx * 0.35, -420, 420);
      state.vy = clamp(state.vy * 0.25, -360, 260);
      if (state.dy >= 0) {
        state.dy = -4;
        state.vy = -120;
      }
    }
    kickLoop();
  };

  return (
    <div
      ref={stageRef}
      data-rom-pet-stage=""
      data-rom-pet-mode={petMode}
      className={`pointer-events-none absolute inset-x-0 h-0 select-none ${className ?? ""}`}
      style={rootStyle}
    >
      {/* oxlint-disable-next-line t3code/no-untranslated-copy -- screen-reader pet status summary */}
      <span className="sr-only">{`Provider companions: ${summary}`}</span>
      {layout.slots.map((slot) => {
        const icon = slot.status === "idle" ? null : buildRomPetStatusIconPath(slot.status);
        const shift = (slot.offsetCells - slot.liftCells) * cell;
        const override = displayOverrides[slot.key];
        const effectivePose = override?.pose ?? slot.pose;
        const effectiveFrame = override?.frame ?? "base";
        const isDragging = override?.dragging ?? false;
        return (
          <div
            key={slot.key}
            ref={(el) => {
              if (el) slotElsRef.current.set(slot.key, el);
              else slotElsRef.current.delete(slot.key);
            }}
            data-rom-pet-slot={slot.role}
            data-rom-pet-provider={slot.provider}
            data-rom-pet-dragging={isDragging ? "true" : undefined}
            onPointerDown={(event) => handlePointerDown(slot, event)}
            onPointerMove={(event) => handlePointerMove(slot, event)}
            onPointerUp={(event) => finishDrag(slot, event)}
            onPointerCancel={(event) => finishDrag(slot, event)}
            className="pointer-events-auto absolute bottom-0 cursor-grab touch-none active:cursor-grabbing"
            style={{
              right: `${slot.rightPx}px`,
              transform: `translateY(${shift}px)`,
            }}
          >
            <div
              ref={(el) => {
                if (el) spriteElsRef.current.set(slot.key, el);
                else spriteElsRef.current.delete(slot.key);
              }}
              className={isDragging ? "transition-none" : motion}
              style={{ transformOrigin: "50% 85%" }}
            >
              <RomPetSprite
                petId={slot.petId}
                pose={effectivePose}
                frame={effectiveFrame}
                scheme={scheme}
                cellSize={cell}
                accentColor={slot.accentColor}
                monogram={slot.monogram}
              />
            </div>
            {slot.badge === null ? null : (
              <span className="border-border bg-card text-card-foreground pointer-events-none absolute -top-1 -left-1 rounded-full border px-1 text-3xs leading-3 font-semibold tabular-nums">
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
                className="text-muted-foreground bg-card pointer-events-none absolute -bottom-1 -left-1 rounded-sm p-px"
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
          className="border-border bg-card text-muted-foreground absolute bottom-0 rounded-full border px-1 text-3xs leading-3 font-semibold tabular-nums"
          style={{ right: `${layout.overflowRightPx}px` }}
        >
          {`+${layout.overflow}`}
        </span>
      )}
    </div>
  );
}
