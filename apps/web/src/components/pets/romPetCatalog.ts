/**
 * Clean-room pixel pets: 16x10 character grids compiled to flat SVG rect
 * paths. Original animals and objects only, never third-party sprite art, GPL
 * artwork, a provider mascot, a logo, a letter-mark, or a brand face.
 */

export const ROM_PET_GRID_WIDTH = 16;
export const ROM_PET_GRID_HEIGHT = 10;
export const ROM_PET_GRID_MAX_HEIGHT = 11;
export const ROM_PET_BASE_CELL_PX = 3;

export const ROM_PET_IDS = [
  "lupa",
  "quill",
  "drift",
  "folio",
  "caret",
  "shell",
  "hugin",
  "timber",
  "pika",
  "lyra",
  "flux",
  "gust",
  "relay",
] as const;
export type RomPetId = (typeof ROM_PET_IDS)[number];

export const ROM_PET_POSES = ["sit", "focus", "ponder", "alert", "slump", "cheer", "curl"] as const;
export type RomPetPose = (typeof ROM_PET_POSES)[number];

export const ROM_PET_FRAMES = ["base", "focus2"] as const;
export type RomPetFrame = (typeof ROM_PET_FRAMES)[number];

export const ROM_PET_STATUSES = [
  "idle",
  "working",
  "waiting",
  "queued",
  "done",
  "error",
  "sleeping",
] as const;
export type RomPetStatus = (typeof ROM_PET_STATUSES)[number];

export const ROM_PET_SLOTS = ["p", "s", "a", "i", "h", "k"] as const;
export type RomPetSlot = (typeof ROM_PET_SLOTS)[number];

export const ROM_PET_EMPTY_CELL = ".";

export type RomPetPalette = Readonly<Record<RomPetSlot, string>>;

export interface RomPetPalettePair {
  readonly light: RomPetPalette;
  readonly dark: RomPetPalette;
}

export interface RomPetDefinition {
  readonly id: RomPetId;
  readonly name: string;
  readonly providerLabel: string;
  /** Why this provider got this animal, in one line, for the settings preview. */
  readonly blurb: string;
  readonly palettes: RomPetPalettePair;
  readonly base: ReadonlyArray<string>;
  /** Hands of the clock that ears, tufts, or props need one extra row for. */
  readonly extraRow?: ReadonlyArray<string>;
}

function palette(
  primary: string,
  secondary: string,
  accent: string,
  ink: string,
  highlight: string,
  shade: string,
): RomPetPalette {
  return { p: primary, s: secondary, a: accent, i: ink, h: highlight, k: shade };
}

function palettePair(light: RomPetPalette, dark: RomPetPalette): RomPetPalettePair {
  return { light, dark };
}

export const ROM_PET_CATALOG: Readonly<Record<RomPetId, RomPetDefinition>> = {
  lupa: {
    id: "lupa",
    name: "Lupa",
    providerLabel: "Romulus",
    blurb: "Home and coordinator: a white she-wolf pup with an accent crest tuft.",
    palettes: palettePair(
      palette(
        "oklch(0.965 0.012 95)",
        "oklch(0.9 0.018 90)",
        "oklch(0.76 0.13 62)",
        "oklch(0.26 0.02 70)",
        "oklch(0.995 0.004 95)",
        "oklch(0.84 0.014 90)",
      ),
      palette(
        "oklch(0.9 0.014 95)",
        "oklch(0.78 0.02 90)",
        "oklch(0.78 0.14 62)",
        "oklch(0.18 0.015 70)",
        "oklch(0.97 0.006 95)",
        "oklch(0.7 0.016 90)",
      ),
    ),
    base: [
      "...pp......pp...",
      "...pp..aa..pp...",
      "..pppppppppppp..",
      ".pppppppppppppp.",
      ".ppppippppipppp.",
      ".ppppippppipppp.",
      ".ppsssssssssspp.",
      "..ppsssssssspp..",
      "..ppp..pp..ppp..",
      "..kkk..kk..kkk..",
    ],
  },
  quill: {
    id: "quill",
    name: "Quill",
    providerLabel: "Claude Code",
    blurb: "Sienna otter holding a quill. An original animal, not a branded crab.",
    palettes: palettePair(
      palette(
        "oklch(0.68 0.11 55)",
        "oklch(0.93 0.035 85)",
        "oklch(0.52 0.06 48)",
        "oklch(0.25 0.02 45)",
        "oklch(0.79 0.09 62)",
        "oklch(0.55 0.09 50)",
      ),
      palette(
        "oklch(0.74 0.1 55)",
        "oklch(0.88 0.03 85)",
        "oklch(0.86 0.09 70)",
        "oklch(0.19 0.02 45)",
        "oklch(0.85 0.08 62)",
        "oklch(0.6 0.08 50)",
      ),
    ),
    base: [
      "..........aa....",
      "....pp....aa....",
      "...pppp..aaa....",
      "..pppppppppp....",
      ".ppppippppippp..",
      ".ppppippppippp..",
      ".ppssssssssspp..",
      "..psssssssssp...",
      "..pp..pp..pp....",
      "..kk..kk..kk....",
    ],
  },
  drift: {
    id: "drift",
    name: "Drift",
    // oxlint-disable-next-line t3code/no-untranslated-copy -- provider brand label
    providerLabel: "Antigravity CLI ACP",
    blurb: "Lavender jellyfish that drifts one cell above the composer edge.",
    palettes: palettePair(
      palette(
        "oklch(0.78 0.09 300)",
        "oklch(0.9 0.05 300)",
        "oklch(0.68 0.14 320)",
        "oklch(0.28 0.04 300)",
        "oklch(0.88 0.07 300)",
        "oklch(0.66 0.1 300)",
      ),
      palette(
        "oklch(0.8 0.1 300)",
        "oklch(0.84 0.06 305)",
        "oklch(0.78 0.13 325)",
        "oklch(0.2 0.03 300)",
        "oklch(0.92 0.05 300)",
        "oklch(0.62 0.1 300)",
      ),
    ),
    base: [
      ".....pppppp.....",
      "...pppppppppp...",
      "..pppppppppppp..",
      "..pppppppppppp..",
      "..ppippppppipp..",
      "..ppippppppipp..",
      ".pppppppppppppp.",
      "...p..p..p..p...",
      "...s..s..s..s...",
      "...a..a..a..a...",
    ],
  },
  folio: {
    id: "folio",
    name: "Folio",
    providerLabel: "Codex",
    blurb: "Round owl perched on an open book.",
    palettes: palettePair(
      palette(
        "oklch(0.55 0.05 250)",
        "oklch(0.86 0.05 95)",
        "oklch(0.72 0.08 75)",
        "oklch(0.22 0.02 250)",
        "oklch(0.68 0.05 250)",
        "oklch(0.44 0.04 250)",
      ),
      palette(
        "oklch(0.62 0.06 250)",
        "oklch(0.8 0.04 95)",
        "oklch(0.78 0.08 75)",
        "oklch(0.16 0.02 250)",
        "oklch(0.72 0.05 250)",
        "oklch(0.48 0.04 250)",
      ),
    ),
    base: [
      "....pp....pp....",
      "...pppp..pppp...",
      "..pppppppppppp..",
      ".ppppippppipppp.",
      ".ppppippppipppp.",
      ".ppsssssssssspp.",
      "..pssssssssssp..",
      ".aaaaaaaaaaaaaa.",
      ".aaaahhhhhhaaaa.",
      "..kkk..kk..kkk..",
    ],
  },
  caret: {
    id: "caret",
    name: "Caret",
    // oxlint-disable-next-line t3code/no-untranslated-copy -- provider brand label
    providerLabel: "Cursor / Grok Build editor",
    blurb: "Silver mouse with an I-beam cursor tail.",
    palettes: palettePair(
      palette(
        "oklch(0.83 0.012 260)",
        "oklch(0.93 0.008 260)",
        "oklch(0.6 0.06 245)",
        "oklch(0.26 0.015 260)",
        "oklch(0.93 0.008 260)",
        "oklch(0.68 0.012 260)",
      ),
      palette(
        "oklch(0.78 0.014 260)",
        "oklch(0.86 0.01 260)",
        "oklch(0.72 0.08 245)",
        "oklch(0.18 0.01 260)",
        "oklch(0.9 0.008 260)",
        "oklch(0.62 0.012 260)",
      ),
    ),
    base: [
      "..pp........aa..",
      ".pppp.......aa..",
      ".pppppppppp.a...",
      ".pppipppppippp..",
      ".pppipppppippp..",
      ".ppssssssssspp..",
      "..ppsssssssspp..",
      "..pppppppppp.a..",
      "..kkk..kkk..aa..",
      "...kk..kk.......",
    ],
  },
  shell: {
    id: "shell",
    name: "Shell",
    providerLabel: "OpenCode",
    blurb: "Domed tortoise with a terminal prompt on its shell.",
    palettes: palettePair(
      palette(
        "oklch(0.6 0.07 150)",
        "oklch(0.82 0.05 140)",
        "oklch(0.55 0.1 190)",
        "oklch(0.24 0.02 150)",
        "oklch(0.7 0.06 150)",
        "oklch(0.46 0.06 150)",
      ),
      palette(
        "oklch(0.66 0.08 150)",
        "oklch(0.76 0.05 140)",
        "oklch(0.7 0.1 190)",
        "oklch(0.17 0.02 150)",
        "oklch(0.74 0.06 150)",
        "oklch(0.5 0.06 150)",
      ),
    ),
    base: [
      "....pppppp......",
      "..ppsssssspp....",
      ".pssssaasssspp..",
      ".pssssssssssspp.",
      ".pssssaassssspp.",
      "..ppsssssssspp..",
      "...pppppppppp...",
      "..pp..pppp..pp..",
      "..kk..pppp..kk..",
      "...k...kk...k...",
    ],
  },
  hugin: {
    id: "hugin",
    name: "Hugin",
    // oxlint-disable-next-line t3code/no-untranslated-copy -- provider brand label
    providerLabel: "Grok Build CLI",
    blurb: "Raven with a scroll, dark plumage and a bright beak.",
    palettes: palettePair(
      palette(
        "oklch(0.34 0.03 270)",
        "oklch(0.52 0.03 270)",
        "oklch(0.72 0.14 60)",
        "oklch(0.22 0.01 60)",
        "oklch(0.46 0.03 270)",
        "oklch(0.26 0.02 270)",
      ),
      palette(
        "oklch(0.56 0.04 270)",
        "oklch(0.66 0.03 270)",
        "oklch(0.8 0.14 60)",
        "oklch(0.15 0.01 60)",
        "oklch(0.64 0.03 270)",
        "oklch(0.42 0.03 270)",
      ),
    ),
    base: [
      "....pppppp......",
      "...pppppppp.....",
      "..ppppippppaa...",
      "..ppppipppppa...",
      ".ppppppppppp....",
      ".ppssssssspp....",
      ".ppssssssspp....",
      "..pp.sss.pp.....",
      "..ppppppppp.....",
      ".aaaaaaaaa......",
    ],
  },
  timber: {
    id: "timber",
    name: "Kiro",
    providerLabel: "Kiro",
    blurb: "Luminous pixel ghost with a floating violet spark.",
    palettes: palettePair(
      palette(
        "oklch(0.76 0.12 292)",
        "oklch(0.62 0.16 294)",
        "oklch(0.68 0.22 315)",
        "oklch(0.2 0.04 285)",
        "oklch(0.92 0.05 292)",
        "oklch(0.48 0.17 295)",
      ),
      palette(
        "oklch(0.93 0.035 292)",
        "oklch(0.74 0.15 294)",
        "oklch(0.75 0.22 315)",
        "oklch(0.16 0.04 285)",
        "oklch(0.99 0.01 292)",
        "oklch(0.58 0.18 295)",
      ),
    ),
    base: [
      ".....hhhhhh...a.",
      "...hhppppppph...",
      "..hppppppppppp..",
      "..ppppipppippp..",
      "..ppppipppippp..",
      "..pppappppappp..",
      "..ppsppppppspp..",
      "..pssspppppssp..",
      "..kksspppppskk..",
      "..k..kk..kk..k..",
    ],
  },
  pika: {
    id: "pika",
    name: "Pika",
    providerLabel: "Pi",
    blurb: "Tiny round pika next to a pebble.",
    palettes: palettePair(
      palette(
        "oklch(0.74 0.08 78)",
        "oklch(0.9 0.04 88)",
        "oklch(0.66 0.03 90)",
        "oklch(0.26 0.02 70)",
        "oklch(0.82 0.07 80)",
        "oklch(0.62 0.07 76)",
      ),
      palette(
        "oklch(0.78 0.09 78)",
        "oklch(0.85 0.04 88)",
        "oklch(0.72 0.04 90)",
        "oklch(0.19 0.02 70)",
        "oklch(0.86 0.07 80)",
        "oklch(0.64 0.07 76)",
      ),
    ),
    base: [
      ".....pppp.......",
      "....pppppp......",
      "...pppppppp.....",
      "...ppippipp.....",
      "...ppippipp.....",
      "....ssssss......",
      "...psssssssp....",
      "..pppppppppp.aa.",
      "..kk......kk.aa.",
      "...k......k.....",
    ],
  },
  lyra: {
    id: "lyra",
    name: "Lyra",
    providerLabel: "Muse Code",
    blurb: "Lyrebird with a fanned tail and two floating notes.",
    palettes: palettePair(
      palette(
        "oklch(0.66 0.08 330)",
        "oklch(0.84 0.05 20)",
        "oklch(0.62 0.12 320)",
        "oklch(0.25 0.02 330)",
        "oklch(0.78 0.07 330)",
        "oklch(0.52 0.07 330)",
      ),
      palette(
        "oklch(0.74 0.09 330)",
        "oklch(0.8 0.05 20)",
        "oklch(0.76 0.12 320)",
        "oklch(0.18 0.02 330)",
        "oklch(0.84 0.07 330)",
        "oklch(0.58 0.07 330)",
      ),
    ),
    base: [
      "..aa..aa........",
      "..a....a........",
      "....pppp........",
      "...pppppp.......",
      "..ppippippp.....",
      "..ppippippp.....",
      ".ppssssssppp....",
      ".ppsssssssssp...",
      ".aaaaaaaaaaa....",
      "..aa..aa..aa....",
    ],
  },
  flux: {
    id: "flux",
    name: "Flux",
    providerLabel: "fx",
    blurb: "Chameleon whose accent swaps color per state.",
    palettes: palettePair(
      palette(
        "oklch(0.66 0.11 165)",
        "oklch(0.85 0.05 165)",
        "oklch(0.58 0.14 40)",
        "oklch(0.24 0.02 165)",
        "oklch(0.76 0.1 165)",
        "oklch(0.5 0.1 165)",
      ),
      palette(
        "oklch(0.74 0.11 165)",
        "oklch(0.8 0.05 165)",
        "oklch(0.72 0.14 40)",
        "oklch(0.17 0.02 165)",
        "oklch(0.82 0.1 165)",
        "oklch(0.56 0.1 165)",
      ),
    ),
    base: [
      "....aa..aa......",
      "..pppppppppp....",
      ".pppppppppppp.a.",
      ".ppipppppipp.a..",
      ".ppipppppipp.a..",
      ".pssssssssss.pp.",
      "..pssssssssppp..",
      "..pppppppppp....",
      "...pp..pp.......",
      "...kk..kk.......",
    ],
  },
  gust: {
    id: "gust",
    name: "Gust",
    // oxlint-disable-next-line t3code/no-untranslated-copy -- provider brand label
    providerLabel: "Mistral Vibe",
    blurb: "Swift in flight with sunset wingtips. No cat, no letter mark.",
    palettes: palettePair(
      palette(
        "oklch(0.62 0.05 240)",
        "oklch(0.86 0.02 240)",
        "oklch(0.72 0.16 40)",
        "oklch(0.24 0.02 240)",
        "oklch(0.74 0.04 240)",
        "oklch(0.46 0.04 240)",
      ),
      palette(
        "oklch(0.72 0.06 240)",
        "oklch(0.82 0.02 240)",
        "oklch(0.78 0.15 40)",
        "oklch(0.17 0.02 240)",
        "oklch(0.8 0.04 240)",
        "oklch(0.52 0.04 240)",
      ),
    ),
    base: [
      "....pppppp......",
      "..pppppppppp....",
      ".ppipppppppa....",
      ".ppppppppppaaa..",
      "..psssssssppppa.",
      "...sssssssspp...",
      "...psssssspp....",
      "..ppp..pppp.....",
      "..kk....kk......",
      "...k......k.....",
    ],
  },
  relay: {
    id: "relay",
    name: "Relay",
    // oxlint-disable-next-line t3code/no-untranslated-copy -- provider brand label
    providerLabel: "Generic ACP / local ACP / Replay",
    blurb: "Small antenna robot tinted by the instance accent, with a 2-letter code.",
    palettes: palettePair(
      palette(
        "oklch(0.72 0.03 250)",
        "oklch(0.9 0.02 250)",
        "oklch(0.62 0.11 200)",
        "oklch(0.26 0.02 250)",
        "oklch(0.82 0.025 250)",
        "oklch(0.56 0.025 250)",
      ),
      palette(
        "oklch(0.8 0.03 250)",
        "oklch(0.86 0.02 250)",
        "oklch(0.74 0.11 200)",
        "oklch(0.18 0.02 250)",
        "oklch(0.88 0.025 250)",
        "oklch(0.62 0.025 250)",
      ),
    ),
    base: [
      ".......aa.......",
      ".......pp.......",
      "..ppppppppppp...",
      ".pppppppppppppp.",
      ".ppippppppipppp.",
      ".ppippppppipppp.",
      ".ppsssssssssspp.",
      ".ppsssssssssspp.",
      "..ppp......ppp..",
      "..kkk......kkk..",
    ],
  },
};

export function isRomPetId(value: unknown): value is RomPetId {
  return typeof value === "string" && (ROM_PET_IDS as ReadonlyArray<string>).includes(value);
}

export function romPetDefinition(petId: RomPetId): RomPetDefinition {
  return ROM_PET_CATALOG[petId];
}

/** Lowercase, dash-separated provider key; model names never enter this. */
export function normalizeRomProviderKey(value: string): string {
  return value
    .toLowerCase()
    .replace(/[^a-z0-9]+/gu, "-")
    .replace(/^-+|-+$/gu, "");
}

const PROVIDER_PET_RULES: ReadonlyArray<{
  readonly test: (key: string) => boolean;
  readonly petId: RomPetId;
}> = [
  { test: (key) => key.includes("antigravity"), petId: "drift" },
  { test: (key) => key.includes("claude"), petId: "quill" },
  { test: (key) => key.includes("codex") || key.includes("openai"), petId: "folio" },
  {
    test: (key) => key.includes("grok") && /editor|ide/u.test(key),
    petId: "caret",
  },
  { test: (key) => key.includes("grok"), petId: "hugin" },
  { test: (key) => key.includes("cursor"), petId: "caret" },
  { test: (key) => key.includes("opencode") || key.includes("open-code"), petId: "shell" },
  { test: (key) => key.includes("kiro"), petId: "timber" },
  { test: (key) => key === "pi" || key === "pi-cli" || key === "pi-ai", petId: "pika" },
  { test: (key) => key.includes("muse"), petId: "lyra" },
  { test: (key) => key === "fx" || key.startsWith("fx-"), petId: "flux" },
  { test: (key) => key.includes("mistral") || key.includes("vibe"), petId: "gust" },
  { test: (key) => key.includes("romulus") || key === "rom", petId: "lupa" },
];

/**
 * Resolution is by provider only. A turn running `Claude Opus 5.5` on
 * Antigravity CLI ACP must draw Drift, so the model label is never inspected
 * here; it would otherwise mis-route every Claude model to Quill.
 */
export function resolveRomPetId(provider: string): RomPetId {
  const key = normalizeRomProviderKey(provider);
  for (const rule of PROVIDER_PET_RULES) {
    if (rule.test(key)) return rule.petId;
  }
  return "relay";
}

export function resolveRomPetIdForTurn(input: {
  readonly provider: string;
  readonly model?: string;
}): RomPetId {
  return resolveRomPetId(input.provider);
}

const MONOGRAM_ALPHABET = /[^A-Za-z0-9]/gu;

/**
 * A 2-letter instance code. `ACP` is rejected outright: the generic ACP pet
 * must read as a robot, never as a service monogram.
 */
export function sanitizeRomPetMonogram(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const letters = value.replace(MONOGRAM_ALPHABET, "").toUpperCase();
  if (letters.length === 0) return null;
  if (letters === "ACP") return null;
  return letters.slice(0, 2);
}

export function deriveRomPetMonogram(displayName: string): string | null {
  const words = displayName
    .trim()
    .split(/\s+/u)
    .filter((word) => word !== "");
  const first = words[0];
  if (first === undefined) return null;
  const second = words[1];
  if (second !== undefined) {
    return sanitizeRomPetMonogram(`${first.charAt(0)}${second.charAt(0)}`);
  }
  return sanitizeRomPetMonogram(first.slice(0, 2));
}

function emptyRow(): string {
  return ROM_PET_EMPTY_CELL.repeat(ROM_PET_GRID_WIDTH);
}

function normalizeRows(rows: ReadonlyArray<string>): Array<string> {
  const height = Math.min(Math.max(rows.length, ROM_PET_GRID_HEIGHT), ROM_PET_GRID_MAX_HEIGHT);
  const padded: Array<string> = [];
  for (let index = 0; index < height; index += 1) {
    const row = rows[index] ?? emptyRow();
    padded.push(row.padEnd(ROM_PET_GRID_WIDTH, ROM_PET_EMPTY_CELL).slice(0, ROM_PET_GRID_WIDTH));
  }
  return padded;
}

function shiftRows(rows: ReadonlyArray<string>, delta: number): Array<string> {
  const height = rows.length;
  return Array.from({ length: height }, (_unused, index) => {
    const source = index - delta;
    return source >= 0 && source < height ? (rows[source] ?? emptyRow()) : emptyRow();
  });
}

function mapCells(
  rows: ReadonlyArray<string>,
  transform: (cell: string, column: number, row: number) => string,
): Array<string> {
  return rows.map((row, rowIndex) =>
    Array.from({ length: row.length }, (_unused, column) =>
      transform(row.charAt(column), column, rowIndex),
    ).join(""),
  );
}

function narrowEyes(rows: ReadonlyArray<string>): Array<string> {
  return mapCells(rows, (cell, column, row) => {
    if (cell !== "i") return cell;
    const above = rows[row - 1]?.charAt(column);
    return above === "i" ? "p" : cell;
  });
}

function blinkEyes(rows: ReadonlyArray<string>): Array<string> {
  return mapCells(rows, (cell) => (cell === "i" ? "p" : cell));
}

function headTilt(rows: ReadonlyArray<string>): Array<string> {
  return rows.map((row, index) => {
    if (index < 2 || index > 5) return row;
    const shifted = `${ROM_PET_EMPTY_CELL}${row.slice(0, ROM_PET_GRID_WIDTH - 1)}`;
    return shifted;
  });
}

function raiseArms(rows: ReadonlyArray<string>): Array<string> {
  const armRow = 3;
  return rows.map((row, index) => {
    if (index !== armRow) return row;
    const cells = Array.from(row);
    if (cells[0] === ROM_PET_EMPTY_CELL) cells[0] = "p";
    if (cells[ROM_PET_GRID_WIDTH - 1] === ROM_PET_EMPTY_CELL) {
      cells[ROM_PET_GRID_WIDTH - 1] = "p";
    }
    return cells.join("");
  });
}

function composePose(rows: ReadonlyArray<string>, pose: RomPetPose): Array<string> {
  switch (pose) {
    case "sit":
      return [...rows];
    case "focus":
      return narrowEyes(rows);
    case "ponder":
      return headTilt(rows);
    case "alert":
      return shiftRows(rows, -1);
    case "slump":
      return shiftRows(rows, 1);
    case "cheer":
      return raiseArms(rows);
    case "curl":
      return blinkEyes(shiftRows(rows, 2));
  }
}

export function buildRomPetFrame(
  petId: RomPetId,
  pose: RomPetPose,
  frame: RomPetFrame = "base",
): ReadonlyArray<string> {
  const definition = ROM_PET_CATALOG[petId];
  const source =
    definition.extraRow === undefined
      ? definition.base
      : [...definition.extraRow, ...definition.base];
  const posed = composePose(normalizeRows(source), pose);
  if (pose === "focus" && frame === "focus2") return blinkEyes(posed);
  return posed;
}

export function romPetFrameHeight(petId: RomPetId): number {
  const definition = ROM_PET_CATALOG[petId];
  return Math.min(
    ROM_PET_GRID_MAX_HEIGHT,
    Math.max(ROM_PET_GRID_HEIGHT, definition.base.length + (definition.extraRow?.length ?? 0)),
  );
}

export interface RomPetPathGroup {
  readonly slot: RomPetSlot;
  readonly fill: string;
  readonly d: string;
}

/**
 * Each slot becomes one `<path>` of merged rectangles. A rect grows downward,
 * then rightward while the whole column slice matches, so a 16x10 sprite lands
 * in a handful of compact commands instead of path-per-pixel.
 */
export function buildRomPetPathGroups(
  rows: ReadonlyArray<string>,
  palette: RomPetPalette,
): Array<RomPetPathGroup> {
  const height = rows.length;
  const width = ROM_PET_GRID_WIDTH;
  const groups: Array<RomPetPathGroup> = [];
  for (const slot of ROM_PET_SLOTS) {
    const used = new Set<string>();
    const commands: Array<string> = [];
    for (let row = 0; row < height; row += 1) {
      for (let column = 0; column < width; column += 1) {
        const key = `${column},${row}`;
        if (used.has(key) || (rows[row]?.charAt(column) ?? ROM_PET_EMPTY_CELL) !== slot) continue;
        let tall = 1;
        while (
          row + tall < height &&
          (rows[row + tall]?.charAt(column) ?? ROM_PET_EMPTY_CELL) === slot &&
          !used.has(`${column},${row + tall}`)
        ) {
          tall += 1;
        }
        let wide = 1;
        while (column + wide < width) {
          let fits = true;
          for (let offset = 0; offset < tall && fits; offset += 1) {
            const probe = `${column + wide},${row + offset}`;
            const cell = rows[row + offset]?.charAt(column + wide) ?? ROM_PET_EMPTY_CELL;
            if (cell !== slot || used.has(probe)) fits = false;
          }
          if (!fits) break;
          wide += 1;
        }
        for (let rowOffset = 0; rowOffset < tall; rowOffset += 1) {
          for (let columnOffset = 0; columnOffset < wide; columnOffset += 1) {
            used.add(`${column + columnOffset},${row + rowOffset}`);
          }
        }
        commands.push(`M${column} ${row}h${wide}v${tall}h-${wide}z`);
      }
    }
    if (commands.length > 0) {
      groups.push({ slot, fill: palette[slot], d: commands.join("") });
    }
  }
  return groups;
}

const STATUS_ICONS: Readonly<Record<RomPetStatus, ReadonlyArray<string>>> = {
  idle: [".......", "..###..", ".#...#.", ".#...#.", ".#...#.", "..###..", "......."],
  working: ["....#..", "...##..", "..##...", ".######", "...##..", "..##...", "..#...."],
  waiting: ["#######", ".#...#.", "..#.#..", "...#...", "..#.#..", ".#...#.", "#######"],
  queued: [".......", "#######", ".......", "#######", ".......", "#######", "......."],
  done: [".....##", "....##.", "...##..", "#.##...", "###....", ".#.....", "......."],
  error: ["##...##", "###.###", ".#####.", "..###..", ".#####.", "###.###", "##...##"],
  sleeping: [".......", "#####..", "...#...", "..#....", ".#.....", "#####..", "......."],
};

export const ROM_PET_STATUS_ICON_SIZE = 7;

export function buildRomPetStatusIconPath(status: RomPetStatus): string {
  const rows = STATUS_ICONS[status];
  const commands: Array<string> = [];
  for (let row = 0; row < rows.length; row += 1) {
    const line = rows[row] ?? "";
    let column = 0;
    while (column < line.length) {
      if (line.charAt(column) !== "#") {
        column += 1;
        continue;
      }
      let wide = 1;
      while (line.charAt(column + wide) === "#") wide += 1;
      commands.push(`M${column} ${row}h${wide}v1h-${wide}z`);
      column += wide;
    }
  }
  return commands.join("");
}

export function snapRomPetCell(px: number): number {
  if (!Number.isFinite(px)) return ROM_PET_BASE_CELL_PX;
  return Math.max(1, Math.round(px));
}

export function romPetStatusLabel(status: RomPetStatus): string {
  switch (status) {
    case "idle":
      // oxlint-disable-next-line t3code/no-untranslated-copy -- pet status label shared with web-astro catalog
      return "Idle";
    case "working":
      // oxlint-disable-next-line t3code/no-untranslated-copy -- pet status label shared with web-astro catalog
      return "Working";
    case "waiting":
      // oxlint-disable-next-line t3code/no-untranslated-copy -- pet status label shared with web-astro catalog
      return "Waiting";
    case "queued":
      // oxlint-disable-next-line t3code/no-untranslated-copy -- pet status label shared with web-astro catalog
      return "Queued";
    case "done":
      // oxlint-disable-next-line t3code/no-untranslated-copy -- pet status label shared with web-astro catalog
      return "Done";
    case "error":
      // oxlint-disable-next-line t3code/no-untranslated-copy -- pet status label shared with web-astro catalog
      return "Error";
    case "sleeping":
      // oxlint-disable-next-line t3code/no-untranslated-copy -- pet status label shared with web-astro catalog
      return "Sleeping";
  }
}
