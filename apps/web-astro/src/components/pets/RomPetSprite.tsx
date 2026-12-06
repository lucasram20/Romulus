import type { CSSProperties } from "react";

import {
  ROM_PET_GRID_WIDTH,
  buildRomPetFrame,
  buildRomPetPathGroups,
  romPetDefinition,
  romPetFrameHeight,
  sanitizeRomPetMonogram,
  snapRomPetCell,
  type RomPetFrame,
  type RomPetId,
  type RomPetPalette,
  type RomPetPose,
  type RomPetSlot,
} from "~/components/pets/romPetCatalog";

/**
 * Crisp inline SVG sprite. The cell size lands on whole device pixels so the
 * 16x10 grid never blurs, and the sprite is decorative: the composer pet strip
 * and settings grid both carry their own text labels.
 */

export type RomPetScheme = "light" | "dark";

export interface RomPetSpriteProps {
  readonly petId: RomPetId;
  readonly pose?: RomPetPose;
  readonly frame?: RomPetFrame;
  readonly scheme?: RomPetScheme;
  readonly cellSize?: number;
  readonly accentColor?: string | null;
  readonly monogram?: string | null;
  readonly className?: string;
}

export function romPetSpriteSize(
  petId: RomPetId,
  cellSize: number = 3,
): { readonly width: number; readonly height: number; readonly cell: number } {
  const cell = snapRomPetCell(cellSize);
  return {
    width: ROM_PET_GRID_WIDTH * cell,
    height: romPetFrameHeight(petId) * cell,
    cell,
  };
}

export function resolveRomPetPalette(
  petId: RomPetId,
  scheme: RomPetScheme,
  accentColor?: string | null,
): RomPetPalette {
  const base = romPetDefinition(petId).palettes[scheme];
  const accent = typeof accentColor === "string" ? accentColor.trim() : "";
  if (accent === "") return base;
  const tinted: Record<RomPetSlot, string> = { ...base, a: accent };
  // The relay chassis reads as the instance, so its panels take the tint too.
  if (petId === "relay") tinted.s = accent;
  return tinted;
}

export function RomPetSprite({
  petId,
  pose = "sit",
  frame = "base",
  scheme = "light",
  cellSize = 3,
  accentColor = null,
  monogram = null,
  className,
}: RomPetSpriteProps) {
  const size = romPetSpriteSize(petId, cellSize);
  const rows = buildRomPetFrame(petId, pose, frame);
  const palette = resolveRomPetPalette(petId, scheme, accentColor);
  const groups = buildRomPetPathGroups(rows, palette);
  const code = petId === "relay" ? sanitizeRomPetMonogram(monogram) : null;
  const style = {
    "--rom-pet-cell": `${size.cell}px`,
    width: size.width,
    height: size.height,
  } as CSSProperties;

  return (
    <svg
      aria-hidden="true"
      focusable="false"
      role="presentation"
      data-rom-pet={petId}
      data-rom-pet-pose={pose}
      viewBox={`0 0 ${ROM_PET_GRID_WIDTH} ${rows.length}`}
      width={size.width}
      height={size.height}
      shapeRendering="crispEdges"
      className={className}
      style={style}
    >
      {groups.map((group) => (
        <path key={`${group.slot}:${group.fill}`} d={group.d} fill={group.fill} />
      ))}
      {code === null ? null : (
        <text
          x={8}
          y={8.4}
          textAnchor="middle"
          fontFamily="ui-monospace, SFMono-Regular, Menlo, Consolas, monospace"
          fontSize={3.6}
          fontWeight={700}
          letterSpacing={0.1}
          fill={palette.i}
        >
          {code}
        </text>
      )}
    </svg>
  );
}
