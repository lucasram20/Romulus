/**
 * Clean-room Romulus pixel pets: every sprite, palette, and shape was drawn from scratch for
 * Romulus. Grids are 16x10 pixels (an optional 11th top row holds ears or tufts), flat fills
 * without outlines, facing right on the bottom baseline row, with 1x2 vertical ink eyes.
 * Palette characters: `.` transparent, `b` body, `s` shade, `a` accent, `i` ink, `r` rim.
 */

export const ROM_PET_GRID_WIDTH = 16;
export const ROM_PET_GRID_HEIGHT = 10;
export const ROM_PET_GRID_HEIGHT_WITH_TUFTS = 11;
export const ROM_PET_STATUS_ICON_SIZE = 7;

export type RomPetId =
  | "lupa"
  | "quill"
  | "drift"
  | "folio"
  | "caret"
  | "shell"
  | "hugin"
  | "timber"
  | "pika"
  | "lyra"
  | "flux"
  | "gust"
  | "relay";

export type RomPetPoseId =
  | "sit"
  | "focus"
  | "ponder"
  | "alert"
  | "slump"
  | "cheer"
  | "curl"
  | "focus2"
  | "ponder2";

export type RomPetRequiredPoseId = Exclude<RomPetPoseId, "focus2" | "ponder2">;

export const ROM_PET_REQUIRED_POSES: readonly RomPetRequiredPoseId[] = [
  "sit",
  "focus",
  "ponder",
  "alert",
  "slump",
  "cheer",
  "curl",
];

export type RomPetStatusIconId =
  | "thinking"
  | "approval"
  | "question"
  | "done"
  | "error"
  | "sleep"
  | "tool";

export type RomPetColorMode = "light" | "dark";

export interface RomPetPalette {
  readonly body: string;
  readonly shade?: string | undefined;
  readonly accent?: string | undefined;
  readonly ink: string;
  readonly rim?: string | undefined;
}

export interface RomPixelGridLayer {
  readonly char: string;
  readonly d: string;
}

export interface RomPixelGridPaths {
  readonly width: number;
  readonly height: number;
  readonly layers: readonly RomPixelGridLayer[];
}

export interface RomPetPoseFrame {
  readonly grid: readonly string[];
  /** Flux swaps its body color per state; other pets leave this unset. */
  readonly paletteOverride?: Readonly<
    Partial<Record<RomPetColorMode, Readonly<Partial<RomPetPalette>>>>
  >;
}

export interface RomPetPoseMap {
  readonly sit: RomPetPoseFrame;
  readonly focus: RomPetPoseFrame;
  readonly ponder: RomPetPoseFrame;
  readonly alert: RomPetPoseFrame;
  readonly slump: RomPetPoseFrame;
  readonly cheer: RomPetPoseFrame;
  readonly curl: RomPetPoseFrame;
  readonly focus2?: RomPetPoseFrame | undefined;
  readonly ponder2?: RomPetPoseFrame | undefined;
}

export interface RomPetDef {
  readonly id: RomPetId;
  readonly name: string;
  /** Romulus provider harness driver kinds this pet stands for. */
  readonly providers: readonly string[];
  readonly palette: Readonly<Record<RomPetColorMode, RomPetPalette>>;
  readonly poses: RomPetPoseMap;
  /** Relay only: the renderer replaces `body` with the instance accent color. */
  readonly bodyTintedByInstanceAccent?: boolean | undefined;
}

export interface RomPetStatusIconPalette {
  readonly ink: string;
  readonly accent?: string | undefined;
}

export interface RomPetStatusIcon {
  readonly id: RomPetStatusIconId;
  readonly grid: readonly string[];
  readonly palette: Readonly<Record<RomPetColorMode, RomPetStatusIconPalette>>;
}

export interface RomRelayMonogram {
  readonly letters: string;
  readonly grid: readonly string[];
  readonly paths: RomPixelGridPaths;
}

/**
 * Compiles a pixel grid into one SVG `<path>` `d` string per palette character, merging each
 * horizontal run into a single crisp subpath. Renderers draw `shape-rendering="crispEdges"`.
 * Memoized on the grid contents; the pet library is a closed set of static grids.
 */
export function compilePixelGridToPaths(grid: readonly string[]): RomPixelGridPaths {
  const key = grid.join("\n");
  const cached = compiledGridPaths.get(key);
  if (cached !== undefined) return cached;

  const height = grid.length;
  let width = 0;
  const layers = new Map<string, string[]>();
  for (let y = 0; y < height; y += 1) {
    const row = grid[y] ?? "";
    if (row.length > width) width = row.length;
    let x = 0;
    while (x < row.length) {
      const char = row[x]!;
      if (char === ".") {
        x += 1;
        continue;
      }
      let end = x + 1;
      while (end < row.length && row[end] === char) end += 1;
      const subpath = `M${x} ${y}h${end - x}v1h-${end - x}z`;
      let runs = layers.get(char);
      if (runs === undefined) {
        runs = [];
        layers.set(char, runs);
      }
      runs.push(subpath);
      x = end;
    }
  }

  const compiled: RomPixelGridPaths = {
    width,
    height,
    layers: [...layers.entries()].map(([char, runs]) => ({ char, d: runs.join(" ") })),
  };
  compiledGridPaths.set(key, compiled);
  return compiled;
}

const compiledGridPaths = new Map<string, RomPixelGridPaths>();

type RomGridCells = ReadonlyArray<readonly [number, number, string]>;

function setGridCells(grid: readonly string[], cells: RomGridCells): string[] {
  const rows = [...grid];
  for (const [x, y, char] of cells) {
    const row = rows[y];
    if (row === undefined || x < 0 || x >= row.length) continue;
    rows[y] = row.slice(0, x) + char + row.slice(x + 1);
  }
  return rows;
}

function shiftRowRange(grid: readonly string[], from: number, to: number, dx: 1 | -1): string[] {
  const rows = [...grid];
  const last = rows.length - 1;
  for (let y = Math.max(0, from); y <= Math.min(to, last); y += 1) {
    rows[y] = dx === 1 ? `.${rows[y]!.slice(0, rows[y]!.length - 1)}` : `${rows[y]!.slice(1)}.`;
  }
  return rows;
}

interface RomPetPosePlan {
  readonly sit: readonly string[];
  readonly curl: readonly string[];
  readonly headRows: readonly [number, number];
  readonly focusCells?: RomGridCells | undefined;
  readonly ponderCells?: RomGridCells | undefined;
  readonly alertCells: RomGridCells;
  readonly slumpCells: RomGridCells;
  readonly cheerCells: RomGridCells;
  readonly focus2Cells?: RomGridCells | undefined;
  readonly ponder2Cells?: RomGridCells | undefined;
  /** Per-pose palette overrides; Flux uses this to swap body color per state. */
  readonly paletteOverrides?:
    | Readonly<Partial<Record<RomPetPoseId, RomPetPoseFrame["paletteOverride"]>>>
    | undefined;
}

function frame(
  grid: readonly string[],
  paletteOverride?: RomPetPoseFrame["paletteOverride"],
): RomPetPoseFrame {
  return paletteOverride === undefined ? { grid } : { grid, paletteOverride };
}

function buildRomPetPoses(plan: RomPetPosePlan): RomPetPoseMap {
  const [headTop, headBottom] = plan.headRows;
  const overrideFor = (pose: RomPetPoseId) => plan.paletteOverrides?.[pose];
  const focus = frame(
    plan.focusCells === undefined
      ? shiftRowRange(plan.sit, headTop, headBottom, 1)
      : setGridCells(plan.sit, plan.focusCells),
    overrideFor("focus"),
  );
  const ponder = frame(
    plan.ponderCells === undefined
      ? shiftRowRange(plan.sit, headTop, headBottom, -1)
      : setGridCells(plan.sit, plan.ponderCells),
    overrideFor("ponder"),
  );
  return {
    sit: frame(plan.sit, overrideFor("sit")),
    focus,
    ponder,
    alert: frame(setGridCells(plan.sit, plan.alertCells), overrideFor("alert")),
    slump: frame(setGridCells(plan.sit, plan.slumpCells), overrideFor("slump")),
    cheer: frame(setGridCells(plan.sit, plan.cheerCells), overrideFor("cheer")),
    curl: frame(plan.curl, overrideFor("curl")),
    focus2: frame(
      plan.focus2Cells === undefined
        ? shiftRowRange(plan.sit, headTop, Math.min(headBottom + 1, plan.sit.length - 1), 1)
        : setGridCells(focus.grid, plan.focus2Cells),
      overrideFor("focus2"),
    ),
    ponder2: frame(
      plan.ponder2Cells === undefined
        ? shiftRowRange(plan.sit, Math.min(headTop + 1, headBottom), headBottom, -1)
        : setGridCells(ponder.grid, plan.ponder2Cells),
      overrideFor("ponder2"),
    ),
  };
}

/** `ROM_PET_ACP_ALIASES` keys are normalized agent ids: lowercase with `-` separators. */
export const ROM_PET_ACP_ALIASES: Readonly<Record<string, RomPetId>> = {
  // Antigravity CLI, served over ACP under its own or Gemini-tinted agent ids.
  antigravity: "drift",
  "antigravity-acp": "drift",
  "antigravity-cli": "drift",
  agy: "drift",
  gemini: "drift",
  "gemini-cli": "drift",
  // Claude Code over ACP still maps to the Claude harness pet.
  claude: "quill",
  "claude-acp": "quill",
  "claude-agent-acp": "quill",
  // Codex over ACP.
  codex: "folio",
  "codex-acp": "folio",
  // OpenCode over ACP.
  opencode: "shell",
  "opencode-acp": "shell",
  "opencode-v2": "shell",
  // Grok Build CLI over ACP.
  grok: "hugin",
  "grok-cli": "hugin",
  "grok-build": "hugin",
  // Mistral Vibe, whatever id shape the instance or registry produced.
  "mistral-vibe": "gust",
  "mistral-vibe-acp": "gust",
  mistral: "gust",
  vibe: "gust",
  "vibe-acp": "gust",
  // The generic ACP and replay harnesses fall through to Relay.
  replay: "relay",
};

const LUPA_SIT = [
  "...........bbaa.",
  "..........bbbbb.",
  "..........bbibb.",
  "..........bbibbb",
  "..........bbbb..",
  "........bbbbbbb.",
  "..bb.sbbbbbbbbbb",
  ".bbsbbbbbbbbbb..",
  ".bsbbbbbbbbb....",
  "..bbbbbbb..bbb..",
  "..bb.......bb...",
];

const LUPA_CURL = [
  "................",
  ".....bbbbaa.....",
  "...bbbbbbbbb....",
  "..bbbbbbbbbbb...",
  "..bbbbbbbbbibb..",
  "..bbbbbbbbbibb..",
  ".bbbbbbbbbbbb...",
  ".bbbbbbbbbbbb...",
  "..bbbbbbbbbss...",
  "...bbbbbbbb.....",
];

const QUILL_SIT = [
  "......bbbb....a.",
  "......bbib....a.",
  "......bbib...a..",
  ".....bbbbbb.a...",
  ".....bbabbbb....",
  "....bbaaaaa.....",
  "....bbaaaaa.....",
  "...bbbbaaaa.....",
  "..bbbbbbbbb.....",
  "..bbbbbbbbbb....",
];

const QUILL_CURL = [
  "................",
  "......bbbb......",
  "....bbbbbbbb....",
  "...bbbaabbbbb...",
  "..bbbaaaabbibb..",
  "..bbbaaaabbibb..",
  ".bbbbaaaabbbbb..",
  ".bbbbbbbbbbbbb..",
  "..bbbbbbbbbbbb..",
  "....bbbbbbbb....",
];

const DRIFT_SIT = [
  ".....bbbbb......",
  "....bbbbbbb.....",
  "...bbbaabib.....",
  "...bbbbbbibb....",
  "...bbbbbbbbb....",
  "....b..b..b.b...",
  "...b...b...b..b.",
  "....b...b...b.b.",
  "...b...b...b...b",
  "................",
];

const DRIFT_CURL = [
  "................",
  "................",
  ".....bbbbb......",
  "....bbbbbbb.....",
  "...bbbaabib.....",
  "...bbbbbbibb....",
  "...bbbbbbbbb....",
  "....b..b..b.b...",
  "...b...b...b..b.",
  "...b...b...b...b",
];

const FOLIO_SIT = [
  ".....bb...bb....",
  "....bbbbbbbb....",
  "....bbibbbbb....",
  "....bbibbbbb....",
  "...bbbbbbbbbb...",
  "...bbaaaaaabb...",
  "...bbaaaaaabb...",
  "...bbbbbbbbbb...",
  "..bbbbbbbbbbbb..",
  "...bbbb.aaaa....",
  "...bbb..aaaaa...",
];

const FOLIO_CURL = [
  ".....bb...bb....",
  "....bbbbbbbb....",
  "...bbbbbbbbbb...",
  "..bbbbibbbbbbb..",
  "..bbbbibbbbbbb..",
  "..bbbbbbbbbbbb..",
  "..bbaaaaaaaabb..",
  "..bbaaaaaaaabb..",
  "...bbbbbbbbbb...",
  "....bbbbbbbb....",
  "....aaaaaaa.....",
];

const CARET_SIT = [
  "................",
  "..........bb....",
  ".......bbbbbb...",
  "aa....bbbibbb...",
  "a.....bbbibbbb..",
  "a.sssssbbbbbbb..",
  "aa....bbbbbbbb..",
  ".......bbbbbb...",
  "......bbbbbbb...",
  "......bb...bbb..",
];

const CARET_CURL = [
  "................",
  "......bbbb......",
  "....bbbbbbbb....",
  "...bbbbbbbbbb...",
  "...bbbbbbibbb...",
  "..sbbbbbbibbb...",
  ".sssbbbbbbbbb...",
  "..ssbbbbbbbbb...",
  "...bbbbbbbbbb...",
  ".....bbbbbb.....",
];

const SHELL_SIT = [
  "................",
  "......bbbbb.....",
  "....bbbbbabbb...",
  "...bbbbbbabbb...",
  "..bbbbbbaabbbb..",
  "..bbbbbbbbbbbsi.",
  "..bbbbbbbbbbbsi.",
  "...bbbbbbbbbbss.",
  "....bbb..bbbs...",
  "...bbbb...bbb...",
];

const SHELL_CURL = [
  "................",
  "......bbbbb.....",
  "....bbbbbabbb...",
  "...bbbbbbabbb...",
  "..bbbbbbaabbbb..",
  "..bbbbbbbbbbbb..",
  "..bbbbbbbbbbbb..",
  "...bbbbbbbbbb...",
  "....bbbbbbbb....",
  "....bbbbbbbb....",
];

const HUGIN_SIT = [
  "..........bb....",
  ".........bbib...",
  ".........bbib...",
  ".........bbbbs..",
  "........bbbb....",
  ".....bbbbbbbaa..",
  "....bbssbbbbaa..",
  "...bbssbbbbbbaa.",
  "..bbbbbbbbbbbb..",
  "...bbbb...bbbb..",
  "....bb.....bb...",
];

const HUGIN_CURL = [
  "................",
  "..........bb....",
  ".......bbbbbb...",
  ".....bbbbbbibb..",
  "....bbbbbbbibb..",
  "...bbbbbbbbbbbb.",
  "...bbbbbbbbbbbb.",
  "..bbbbbbbbbbbbb.",
  "..bbbbbbbbbbbb..",
  "...bbbbbbbbbb...",
];

const TIMBER_SIT = [
  "..........bbb...",
  ".........bbibb..",
  ".........bbibb..",
  "........bbbb....",
  "......bbbbbbbaa.",
  ".....bbbbbbbaa..",
  "....bbbbbbbbaa..",
  "...sbbbbbbbbbb..",
  ".sssbbbbbbbbbb..",
  ".ssss...bbbbbb..",
];

const TIMBER_CURL = [
  "................",
  ".......bbbb.....",
  ".....bbbbbbbb...",
  "....bbbbbbbbbb..",
  "...bbbbbbbibbb..",
  "...bbbbbbbibbb..",
  "..bbbbbbbbbbbb..",
  ".sbbbbbbbbbbbb..",
  ".ssbbbbbbbbbbb..",
  "..ssbbbbbbbb....",
];

const PIKA_SIT = [
  "................",
  "........bb.bb...",
  ".......bbbbbb...",
  ".......bbibbb...",
  "......bbbibbbb..",
  ".....bbbbbbbbb..",
  ".....bbbbbbbbb..",
  ".....bbbbbbbb...",
  "......bbbbbb....",
  "......bbbbb.aa..",
];

const PIKA_CURL = [
  "................",
  ".......b..b.....",
  "......bbbbbb....",
  ".....bbbbbbbb...",
  ".....bbbbbbibb..",
  "....bbbbbbbibb..",
  "....bbbbbbbbbb..",
  "....bbbbbbbbbb..",
  ".....bbbbbbbb...",
  "......bbbbbb....",
];

const LYRA_SIT = [
  "....a........a..",
  "....a...bbbbb.a.",
  "...a....bbibb...",
  "...a...bbbibb...",
  "..a...bbbbbb....",
  "..a..bbbbbbb....",
  ".aa.bbbbbbbb....",
  ".aaabbbbbbbbb...",
  "..a..bbbb.bbb...",
  "......bb...bb...",
  ".....bb....bb...",
];

const LYRA_CURL = [
  "................",
  "..........bb....",
  ".......bbbbib...",
  "......bbbbbib...",
  "....bbbbbbbbbb..",
  "...bbbbbbbbbbb..",
  "..bbbbbbbbbbbb..",
  ".aabbbbbbbbbbb..",
  ".aaabbbbbbbbbb..",
  "..a..bbbbbbbb...",
];

const FLUX_SIT = [
  "................",
  ".........aa.....",
  "........bbbb....",
  "........bbibb...",
  "........bbibb...",
  "..b...bbbbbbb...",
  ".bb..bbbbbbbbb..",
  ".bbb.bbbbbbbbb..",
  "..bbb..bbbbbb...",
  "..bb..bb...bb...",
];

const FLUX_CURL = [
  "................",
  "......bbbb......",
  "....bbbbbbbb....",
  "...bbbbbbibbb...",
  "..bbbbbbbibbbb..",
  ".sbbbbbbbbbbbb..",
  ".ssbbbbbbbbbbb..",
  "..ssbbbbbbbbb...",
  "...ssbbbbbbb....",
  ".....bbbbbb.....",
];

const GUST_SIT = [
  "................",
  ".........bbbb...",
  "........bbibbb..",
  "........bbibbb..",
  "......sbbbbbbb..",
  "....ssbbbbbbbb..",
  ".aassbbbbbbbb...",
  "..a..bbbbbbbb...",
  "....bbbbbbbb....",
  ".....bb..bb.....",
];

const GUST_CURL = [
  "................",
  "..........bb....",
  "......bbbbbbbi..",
  "....bbbbbbbbbi..",
  "...bbbbbbbbbbb..",
  "..bbbbbbbbbbbb..",
  "..sbbbbbbbbbbb..",
  ".ssbbbbbbbbbb...",
  "..a..bbbbbbbb...",
  ".....bbbbbb.....",
];

const RELAY_SIT = [
  "........a.......",
  "........b.......",
  "......bbbbbb....",
  "......bbibbb....",
  ".....bbbibbb....",
  "....bbsssssbb...",
  "....bbsssssbb...",
  "....bbbbbbbbb...",
  "....bbb...bbb...",
  "...bbbb...bbb...",
];

const RELAY_CURL = [
  "................",
  ".........a......",
  "..........b.....",
  "......bbbbbb....",
  "......bbibbb....",
  "......bbibbb....",
  "....bbsssssbb...",
  "....bbbbbbbbb...",
  "...bbbb..bbbb...",
  "...bbbb..bbbb...",
];

// Flux swaps its body color per state, a discrete set of original OKLCH values.
const fluxBody = (light: string, dark: string): RomPetPoseFrame["paletteOverride"] => ({
  light: { body: light },
  dark: { body: dark },
});

const FLUX_POSE_PALETTE_OVERRIDES: Readonly<
  Partial<Record<RomPetPoseId, RomPetPoseFrame["paletteOverride"]>>
> = {
  sit: fluxBody("oklch(0.68 0.14 150)", "oklch(0.72 0.14 150)"),
  focus: fluxBody("oklch(0.64 0.15 310)", "oklch(0.68 0.15 310)"),
  focus2: fluxBody("oklch(0.64 0.15 310)", "oklch(0.68 0.15 310)"),
  ponder: fluxBody("oklch(0.72 0.11 200)", "oklch(0.75 0.11 200)"),
  ponder2: fluxBody("oklch(0.72 0.11 200)", "oklch(0.75 0.11 200)"),
  alert: fluxBody("oklch(0.72 0.13 45)", "oklch(0.75 0.13 45)"),
  slump: fluxBody("oklch(0.60 0.08 120)", "oklch(0.64 0.08 120)"),
  cheer: fluxBody("oklch(0.68 0.16 350)", "oklch(0.72 0.16 350)"),
  curl: fluxBody("oklch(0.58 0.10 275)", "oklch(0.62 0.10 275)"),
};

function pet(
  id: RomPetId,
  name: string,
  providers: readonly string[],
  palette: Readonly<Record<RomPetColorMode, RomPetPalette>>,
  plan: RomPetPosePlan,
  bodyTintedByInstanceAccent?: boolean,
): RomPetDef {
  return {
    id,
    name,
    providers,
    palette,
    poses: buildRomPetPoses(plan),
    ...(bodyTintedByInstanceAccent === undefined ? {} : { bodyTintedByInstanceAccent }),
  };
}

export const ROM_PETS: Readonly<Record<RomPetId, RomPetDef>> = {
  lupa: pet(
    "lupa",
    "Lupa",
    ["romulus"],
    {
      light: {
        body: "oklch(0.96 0.005 270)",
        shade: "oklch(0.80 0.015 265)",
        accent: "oklch(0.75 0.14 60)",
        ink: "oklch(0.30 0.03 265)",
      },
      dark: {
        body: "oklch(0.92 0.01 270)",
        shade: "oklch(0.70 0.02 265)",
        accent: "oklch(0.78 0.14 60)",
        ink: "oklch(0.35 0.03 265)",
      },
    },
    {
      sit: LUPA_SIT,
      curl: LUPA_CURL,
      headRows: [0, 4],
      alertCells: [
        [10, 0, "b"],
        [1, 5, "b"],
      ],
      // A slump droops the gaze: the 1x2 eye slides one row down, tail sinks to the ground.
      slumpCells: [
        [12, 2, "b"],
        [12, 4, "i"],
        [0, 8, "b"],
      ],
      cheerCells: [
        [14, 7, "b"],
        [14, 8, "b"],
      ],
    },
  ),
  quill: pet(
    "quill",
    "Quill",
    ["claudeAgent", "claude"],
    {
      light: {
        body: "oklch(0.62 0.11 45)",
        shade: "oklch(0.48 0.10 42)",
        accent: "oklch(0.92 0.04 85)",
        ink: "oklch(0.25 0.03 45)",
      },
      dark: {
        body: "oklch(0.66 0.11 45)",
        shade: "oklch(0.52 0.10 42)",
        accent: "oklch(0.88 0.05 85)",
        ink: "oklch(0.30 0.03 45)",
      },
    },
    {
      sit: QUILL_SIT,
      curl: QUILL_CURL,
      headRows: [0, 3],
      alertCells: [
        [5, 0, "b"],
        [1, 8, "b"],
      ],
      slumpCells: [
        [8, 1, "b"],
        [8, 3, "i"],
      ],
      cheerCells: [
        [11, 2, "b"],
        [12, 1, "b"],
      ],
    },
  ),
  drift: pet(
    "drift",
    "Drift",
    ["antigravity"],
    {
      light: {
        body: "oklch(0.74 0.10 300)",
        shade: "oklch(0.60 0.12 305)",
        accent: "oklch(0.82 0.08 350)",
        ink: "oklch(0.30 0.05 300)",
      },
      dark: {
        body: "oklch(0.70 0.11 300)",
        shade: "oklch(0.56 0.12 305)",
        accent: "oklch(0.78 0.09 350)",
        ink: "oklch(0.33 0.05 300)",
      },
    },
    {
      sit: DRIFT_SIT,
      curl: DRIFT_CURL,
      headRows: [0, 4],
      alertCells: [
        [8, 2, "a"],
        [6, 6, "b"],
      ],
      slumpCells: [
        [9, 2, "b"],
        [9, 4, "i"],
      ],
      cheerCells: [
        [5, 6, "b"],
        [13, 5, "b"],
      ],
      focus2Cells: [[12, 5, "b"]],
    },
  ),
  folio: pet(
    "folio",
    "Folio",
    ["codex"],
    {
      light: {
        body: "oklch(0.70 0.09 70)",
        shade: "oklch(0.52 0.09 55)",
        accent: "oklch(0.93 0.03 90)",
        ink: "oklch(0.26 0.04 50)",
      },
      dark: {
        body: "oklch(0.74 0.09 70)",
        shade: "oklch(0.56 0.09 55)",
        accent: "oklch(0.89 0.04 90)",
        ink: "oklch(0.31 0.04 50)",
      },
    },
    {
      sit: FOLIO_SIT,
      curl: FOLIO_CURL,
      headRows: [0, 3],
      alertCells: [
        [4, 0, "b"],
        [12, 0, "b"],
      ],
      slumpCells: [
        [6, 2, "b"],
        [6, 4, "i"],
      ],
      cheerCells: [
        [2, 4, "b"],
        [14, 6, "b"],
      ],
    },
  ),
  caret: pet(
    "caret",
    "Caret",
    ["cursor"],
    {
      light: {
        body: "oklch(0.78 0.015 260)",
        shade: "oklch(0.62 0.02 260)",
        accent: "oklch(0.60 0.13 250)",
        ink: "oklch(0.28 0.02 260)",
      },
      dark: {
        body: "oklch(0.82 0.02 260)",
        shade: "oklch(0.66 0.02 260)",
        accent: "oklch(0.66 0.13 250)",
        ink: "oklch(0.32 0.02 260)",
      },
    },
    {
      sit: CARET_SIT,
      curl: CARET_CURL,
      headRows: [1, 5],
      // The I-beam tail pins columns 0-1, so poses edit head pixels instead of shifting rows.
      focusCells: [
        [13, 3, "b"],
        [13, 4, "b"],
      ],
      ponderCells: [[10, 0, "b"]],
      alertCells: [
        [9, 1, "b"],
        [12, 1, "b"],
        [1, 4, "s"],
      ],
      slumpCells: [
        [9, 3, "b"],
        [9, 5, "i"],
      ],
      cheerCells: [
        [10, 0, "b"],
        [2, 2, "s"],
        [1, 3, "s"],
      ],
      focus2Cells: [
        [14, 3, "b"],
        [14, 4, "b"],
      ],
      ponder2Cells: [[11, 0, "b"]],
    },
  ),
  shell: pet(
    "shell",
    "Shell",
    ["opencode"],
    {
      light: {
        body: "oklch(0.62 0.10 60)",
        shade: "oklch(0.55 0.08 130)",
        accent: "oklch(0.78 0.17 150)",
        ink: "oklch(0.28 0.04 60)",
      },
      dark: {
        body: "oklch(0.66 0.10 60)",
        shade: "oklch(0.58 0.08 130)",
        accent: "oklch(0.80 0.17 150)",
        ink: "oklch(0.32 0.04 60)",
      },
    },
    {
      sit: SHELL_SIT,
      curl: SHELL_CURL,
      headRows: [4, 6],
      // The dome stays planted; poses poke the head, prompt, and legs instead of shifting rows.
      focusCells: [
        [15, 5, "s"],
        [15, 6, "s"],
        [10, 4, "a"],
      ],
      ponderCells: [[14, 4, "s"]],
      alertCells: [
        [13, 4, "s"],
        [14, 4, "s"],
        [15, 4, "s"],
      ],
      slumpCells: [
        [14, 5, "s"],
        [14, 7, "i"],
      ],
      cheerCells: [
        [10, 3, "a"],
        [11, 3, "a"],
        [14, 4, "s"],
      ],
      focus2Cells: [
        [15, 5, "s"],
        [15, 6, "s"],
        [9, 4, "a"],
      ],
      ponder2Cells: [[15, 4, "s"]],
    },
  ),
  hugin: pet(
    "hugin",
    "Hugin",
    ["grok"],
    {
      light: {
        body: "oklch(0.35 0.04 265)",
        shade: "oklch(0.25 0.03 265)",
        accent: "oklch(0.90 0.05 90)",
        ink: "oklch(0.80 0.13 75)",
      },
      dark: {
        body: "oklch(0.45 0.05 265)",
        shade: "oklch(0.36 0.04 265)",
        accent: "oklch(0.86 0.06 90)",
        ink: "oklch(0.82 0.13 75)",
      },
    },
    {
      sit: HUGIN_SIT,
      curl: HUGIN_CURL,
      headRows: [0, 4],
      alertCells: [
        [9, 0, "b"],
        [12, 0, "b"],
      ],
      slumpCells: [
        [11, 1, "b"],
        [11, 3, "i"],
      ],
      cheerCells: [
        [13, 4, "a"],
        [14, 4, "a"],
        [2, 6, "s"],
      ],
    },
  ),
  timber: pet(
    "timber",
    "Timber",
    ["kiro"],
    {
      light: {
        body: "oklch(0.58 0.09 55)",
        shade: "oklch(0.42 0.08 50)",
        accent: "oklch(0.60 0.12 245)",
        ink: "oklch(0.26 0.03 55)",
      },
      dark: {
        body: "oklch(0.62 0.09 55)",
        shade: "oklch(0.46 0.08 50)",
        accent: "oklch(0.60 0.12 245)",
        ink: "oklch(0.30 0.03 55)",
      },
    },
    {
      sit: TIMBER_SIT,
      curl: TIMBER_CURL,
      headRows: [0, 3],
      alertCells: [
        [0, 8, "s"],
        [9, 0, "b"],
      ],
      slumpCells: [
        [11, 1, "b"],
        [11, 3, "i"],
      ],
      cheerCells: [
        [13, 3, "a"],
        [14, 3, "a"],
      ],
    },
  ),
  pika: pet(
    "pika",
    "Pika",
    ["pi"],
    {
      light: {
        body: "oklch(0.76 0.08 80)",
        shade: "oklch(0.60 0.07 70)",
        accent: "oklch(0.70 0.03 240)",
        ink: "oklch(0.28 0.03 60)",
      },
      dark: {
        body: "oklch(0.79 0.08 80)",
        shade: "oklch(0.63 0.07 70)",
        accent: "oklch(0.74 0.03 240)",
        ink: "oklch(0.32 0.03 60)",
      },
    },
    {
      sit: PIKA_SIT,
      curl: PIKA_CURL,
      headRows: [1, 4],
      alertCells: [
        [8, 0, "b"],
        [11, 0, "b"],
      ],
      slumpCells: [
        [9, 3, "b"],
        [9, 5, "i"],
      ],
      cheerCells: [
        [8, 0, "b"],
        [11, 0, "b"],
        [12, 8, "a"],
      ],
    },
  ),
  lyra: pet(
    "lyra",
    "Lyra",
    ["muse"],
    {
      light: {
        body: "oklch(0.60 0.05 70)",
        shade: "oklch(0.45 0.08 45)",
        accent: "oklch(0.68 0.11 180)",
        ink: "oklch(0.26 0.03 70)",
      },
      dark: {
        body: "oklch(0.64 0.05 70)",
        shade: "oklch(0.50 0.08 45)",
        accent: "oklch(0.70 0.11 180)",
        ink: "oklch(0.30 0.03 70)",
      },
    },
    {
      sit: LYRA_SIT,
      curl: LYRA_CURL,
      headRows: [0, 3],
      alertCells: [
        [5, 0, "a"],
        [0, 6, "a"],
      ],
      slumpCells: [
        [10, 2, "b"],
        [10, 4, "i"],
        [4, 0, "."],
      ],
      cheerCells: [
        [12, 0, "a"],
        [15, 1, "a"],
      ],
    },
  ),
  flux: pet(
    "flux",
    "Flux",
    ["fx"],
    {
      light: {
        body: "oklch(0.68 0.14 150)",
        shade: "oklch(0.45 0.10 155)",
        accent: "oklch(0.78 0.12 85)",
        ink: "oklch(0.28 0.04 150)",
      },
      dark: {
        body: "oklch(0.72 0.14 150)",
        shade: "oklch(0.50 0.10 155)",
        accent: "oklch(0.80 0.12 85)",
        ink: "oklch(0.32 0.04 150)",
      },
    },
    {
      sit: FLUX_SIT,
      curl: FLUX_CURL,
      headRows: [1, 4],
      // Flux is the state-swap pet: each pose wears a different discrete body color.
      paletteOverrides: FLUX_POSE_PALETTE_OVERRIDES,
      alertCells: [
        [9, 0, "b"],
        [10, 0, "b"],
      ],
      slumpCells: [
        [10, 3, "b"],
        [10, 5, "i"],
      ],
      cheerCells: [
        [8, 1, "b"],
        [11, 1, "b"],
        [1, 5, "b"],
      ],
    },
  ),
  gust: pet(
    "gust",
    "Gust",
    ["mistral-vibe", "acpRegistry"],
    {
      light: {
        body: "oklch(0.72 0.03 250)",
        shade: "oklch(0.58 0.04 255)",
        accent: "oklch(0.72 0.15 40)",
        ink: "oklch(0.28 0.02 250)",
      },
      dark: {
        body: "oklch(0.78 0.03 250)",
        shade: "oklch(0.64 0.04 255)",
        accent: "oklch(0.75 0.15 40)",
        ink: "oklch(0.32 0.02 250)",
      },
    },
    {
      sit: GUST_SIT,
      curl: GUST_CURL,
      headRows: [1, 3],
      alertCells: [
        [2, 2, "s"],
        [3, 3, "s"],
      ],
      slumpCells: [
        [10, 2, "b"],
        [10, 4, "i"],
      ],
      cheerCells: [
        [1, 2, "a"],
        [2, 3, "a"],
        [3, 4, "a"],
      ],
    },
  ),
  relay: pet(
    "relay",
    "Relay",
    ["acpRegistry", "replay"],
    {
      light: {
        body: "oklch(0.75 0.01 260)",
        shade: "oklch(0.55 0.01 260)",
        accent: "oklch(0.80 0.13 85)",
        ink: "oklch(0.30 0.01 260)",
      },
      dark: {
        body: "oklch(0.70 0.01 260)",
        shade: "oklch(0.60 0.01 260)",
        accent: "oklch(0.82 0.13 85)",
        ink: "oklch(0.34 0.01 260)",
      },
    },
    {
      sit: RELAY_SIT,
      curl: RELAY_CURL,
      headRows: [0, 4],
      alertCells: [
        [7, 1, "b"],
        [9, 1, "b"],
      ],
      // A powered-down slump only droops the antenna; the eye stays lit.
      slumpCells: [[9, 1, "b"]],
      cheerCells: [
        [3, 4, "b"],
        [13, 4, "b"],
      ],
    },
    true,
  ),
};

export const ROM_PET_IDS: readonly RomPetId[] = [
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
];

export function romPetPoseFrame(pet: RomPetDef, pose: RomPetPoseId): RomPetPoseFrame | undefined {
  return pet.poses[pose];
}

/** Merges a pose's palette override (Flux's state colors) into the pet's base palette. */
export function romPetPaletteFor(
  pet: RomPetDef,
  pose: RomPetPoseId,
  mode: RomPetColorMode,
): RomPetPalette {
  const base = pet.palette[mode];
  const override = pet.poses[pose]?.paletteOverride?.[mode];
  if (override === undefined) return base;
  return {
    body: override.body ?? base.body,
    shade: override.shade ?? base.shade,
    accent: override.accent ?? base.accent,
    ink: override.ink ?? base.ink,
    rim: override.rim ?? base.rim,
  };
}

const ROM_PET_STATUS_ICON_PALETTE: Readonly<Record<RomPetColorMode, RomPetStatusIconPalette>> = {
  light: { ink: "oklch(0.35 0.04 265)", accent: "oklch(0.70 0.15 45)" },
  dark: { ink: "oklch(0.88 0.02 265)", accent: "oklch(0.74 0.15 45)" },
};

function statusIcon(id: RomPetStatusIconId, grid: readonly string[]): RomPetStatusIcon {
  return { id, grid, palette: ROM_PET_STATUS_ICON_PALETTE };
}

export const ROM_PET_STATUS_ICONS: Readonly<Record<RomPetStatusIconId, RomPetStatusIcon>> = {
  thinking: statusIcon("thinking", [
    "..aaa..",
    "..aaa..",
    ".......",
    "...a...",
    ".....a.",
    ".......",
    ".......",
  ]),
  approval: statusIcon("approval", [
    ".......",
    ".iiiii.",
    ".i..ai.",
    ".i.a.i.",
    ".ia..i.",
    ".iiiii.",
    ".......",
  ]),
  question: statusIcon("question", [
    "..iii..",
    ".i...i.",
    ".....i.",
    "...ii..",
    "..i....",
    ".......",
    "..i....",
  ]),
  done: statusIcon("done", [
    ".......",
    "......a",
    ".a...a.",
    "..a.a..",
    "...a...",
    ".......",
    ".......",
  ]),
  error: statusIcon("error", [
    "i.....i",
    ".i...i.",
    "..i.i..",
    "...i...",
    "..i.i..",
    ".i...i.",
    ".......",
  ]),
  sleep: statusIcon("sleep", [
    ".......",
    "...aaaa",
    ".....a.",
    "....a..",
    "...aaaa",
    ".......",
    ".......",
  ]),
  tool: statusIcon("tool", [
    ".......",
    ".aaaa..",
    ".aaaa..",
    "...a...",
    "...a...",
    "...a...",
    "...a...",
  ]),
};

// A 3x5 pixel font for Relay's two-letter monogram. `#` marks a filled pixel.
const ROM_MONOGRAM_FONT: Readonly<Record<string, readonly string[]>> = {
  A: [".#.", "#.#", "###", "#.#", "#.#"],
  B: ["##.", "#.#", "##.", "#.#", "##."],
  C: [".##", "#..", "#..", "#..", ".##"],
  D: ["##.", "#.#", "#.#", "#.#", "##."],
  E: ["###", "#..", "##.", "#..", "###"],
  F: ["###", "#..", "##.", "#..", "#.."],
  G: [".##", "#..", "#.#", "#.#", ".##"],
  H: ["#.#", "#.#", "###", "#.#", "#.#"],
  I: ["###", ".#.", ".#.", ".#.", "###"],
  J: ["..#", "..#", "..#", "#.#", ".#."],
  K: ["#.#", "#.#", "##.", "#.#", "#.#"],
  L: ["#..", "#..", "#..", "#..", "###"],
  M: ["#.#", "###", "###", "#.#", "#.#"],
  N: ["#.#", "###", "#.#", "#.#", "#.#"],
  O: [".##", "#.#", "#.#", "#.#", ".##"],
  P: ["##.", "#.#", "##.", "#..", "#.."],
  Q: [".##", "#.#", "#.#", ".##", "..#"],
  R: ["##.", "#.#", "##.", "#.#", "#.#"],
  S: [".##", "#..", ".#.", "..#", "##."],
  T: ["###", ".#.", ".#.", ".#.", ".#."],
  U: ["#.#", "#.#", "#.#", "#.#", "###"],
  V: ["#.#", "#.#", "#.#", ".#.", ".#."],
  W: ["#.#", "#.#", "###", "###", "#.#"],
  X: ["#.#", "#.#", ".#.", "#.#", "#.#"],
  Y: ["#.#", "#.#", ".#.", ".#.", ".#."],
  Z: ["###", "..#", ".#.", "#..", "###"],
  "0": [".##", "#.#", "#.#", "#.#", ".##"],
  "1": [".#.", "##.", ".#.", ".#.", "###"],
  "2": ["##.", "..#", ".#.", "#..", "###"],
  "3": ["##.", "..#", ".#.", "..#", "##."],
  "4": ["#.#", "#.#", "###", "..#", "..#"],
  "5": ["###", "#..", "##.", "..#", "##."],
  "6": [".##", "#..", "###", "#.#", ".##"],
  "7": ["###", "..#", ".#.", ".#.", ".#."],
  "8": [".##", "#.#", ".##", "#.#", ".##"],
  "9": [".##", "#.#", "###", "..#", ".##"],
};

const ROM_MONOGRAM_FALLBACK_GLYPH: readonly string[] = [".#.", "###", "###", "###", ".#."];
const ROM_MONOGRAM_DEFAULT_LETTERS = "RL";

const glyphs = (word: string) => Array.from(word);

/**
 * Relay's monogram letters come from the agent's display name. ACP-shaped names never
 * spell "ACP" back: those tokens are skipped, and a name with nothing left falls back
 * to the Relay default.
 */
export function relayMonogramLetters(displayName: string): string {
  const tokens = displayName
    .normalize("NFKC")
    .split(/[\s_\-.:/\\+]+/u)
    .map((token) => token.trim())
    .filter((token) => token.length > 0);
  const significant = tokens.filter((token) => !/^acp$/iu.test(token));
  const initials = significant
    .map((token) => glyphs(token)[0] ?? "")
    .filter((glyph) => /[\p{L}\p{N}]/u.test(glyph))
    .map((glyph) => glyph.toUpperCase());
  const first = initials[0];
  const second = initials[1] ?? (first === undefined ? undefined : glyphs(significant[0]!)[1]);
  if (first === undefined || second === undefined || second.length === 0) {
    return ROM_MONOGRAM_DEFAULT_LETTERS;
  }
  return `${first}${second.toUpperCase()}`;
}

/**
 * Builds Relay's 3x5-per-letter, two-letter monogram as ink-colored path layers in a 7x5
 * grid. Renderers translate it onto the robot's chest panel and fill it with the pet's
 * ink color.
 */
export function buildRelayMonogramPaths(displayName: string): RomRelayMonogram {
  const letters = relayMonogramLetters(displayName);
  const grid: string[] = [];
  for (let row = 0; row < 5; row += 1) {
    let line = "";
    for (let slot = 0; slot < 2; slot += 1) {
      if (slot === 1) line += ".";
      const glyph = ROM_MONOGRAM_FONT[letters[slot] ?? ""] ?? ROM_MONOGRAM_FALLBACK_GLYPH;
      line += (glyph[row] ?? "...").replaceAll("#", "i");
    }
    grid.push(line);
  }
  return { letters, grid, paths: compilePixelGridToPaths(grid) };
}
