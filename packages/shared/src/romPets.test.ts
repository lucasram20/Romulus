import { describe, expect, it } from "vite-plus/test";

import {
  buildRelayMonogramPaths,
  compilePixelGridToPaths,
  relayMonogramLetters,
  ROM_PET_ACP_ALIASES,
  ROM_PET_GRID_HEIGHT,
  ROM_PET_GRID_HEIGHT_WITH_TUFTS,
  ROM_PET_GRID_WIDTH,
  ROM_PET_IDS,
  ROM_PETS,
  ROM_PET_REQUIRED_POSES,
  ROM_PET_STATUS_ICONS,
  ROM_PET_STATUS_ICON_SIZE,
  romPetPaletteFor,
  romPetPoseFrame,
  type RomPetDef,
  type RomPetPoseId,
} from "./romPets.ts";

const AWAKE_POSES: readonly RomPetPoseId[] = ["sit", "focus", "ponder", "alert", "slump", "cheer"];

const ALL_POSES: readonly RomPetPoseId[] = [...ROM_PET_REQUIRED_POSES, "focus2", "ponder2"];

const VALID_PIXEL = /^[.bsair]$/u;
const OKLCH = /^oklch\([0-9.]+ [0-9.]+ [0-9.]+\)$/u;

function petGrids(pet: RomPetDef): ReadonlyArray<readonly [string, readonly string[]]> {
  return ALL_POSES.flatMap((pose) => {
    const frame = romPetPoseFrame(pet, pose);
    return frame === undefined ? [] : ([[pose, frame.grid]] as const);
  });
}

describe("Romulus pixel pet library", () => {
  it("ships all 13 pets keyed by id, each with the 7 required poses", () => {
    expect(ROM_PET_IDS).toHaveLength(13);
    expect(new Set(ROM_PET_IDS)).toEqual(new Set(Object.keys(ROM_PETS)));
    for (const petDef of Object.values(ROM_PETS)) {
      for (const pose of ROM_PET_REQUIRED_POSES) {
        expect(romPetPoseFrame(petDef, pose), `${petDef.id}:${pose}`).toBeDefined();
      }
    }
  });

  it("keeps every grid exactly 16 columns and 10 rows, or 11 with a tuft row", () => {
    for (const petDef of Object.values(ROM_PETS)) {
      for (const [pose, grid] of petGrids(petDef)) {
        expect(
          grid.length === ROM_PET_GRID_HEIGHT || grid.length === ROM_PET_GRID_HEIGHT_WITH_TUFTS,
          `${petDef.id}:${pose} row count`,
        ).toBe(true);
        for (const row of grid) {
          expect(row.length, `${petDef.id}:${pose} row width`).toBe(ROM_PET_GRID_WIDTH);
          for (const char of row)
            expect(VALID_PIXEL.test(char), `${petDef.id}:${pose} pixel`).toBe(true);
        }
      }
    }
  });

  it("stands every pet on the bottom baseline row, except Drift while it floats awake", () => {
    const emptyRow = ".".repeat(ROM_PET_GRID_WIDTH);
    for (const petDef of Object.values(ROM_PETS)) {
      for (const [pose, grid] of petGrids(petDef)) {
        const bottomRow = grid[grid.length - 1]!;
        if (petDef.id === "drift" && pose !== "curl") {
          // Drift's bell floats one cell above the composer edge while awake.
          expect(bottomRow, `${petDef.id}:${pose}`).toBe(emptyRow);
        } else {
          expect(bottomRow, `${petDef.id}:${pose}`).not.toBe(emptyRow);
        }
      }
    }
    // Asleep, Drift settles onto the baseline.
    expect(ROM_PETS.drift.poses.curl.grid.at(-1)).not.toBe(emptyRow);
  });

  it("gives every awake pose a 1x2 vertical ink eye", () => {
    for (const petDef of Object.values(ROM_PETS)) {
      for (const pose of AWAKE_POSES) {
        const grid = romPetPoseFrame(petDef, pose)!.grid;
        const hasEye = grid.some((row, y) =>
          row
            .split("")
            .some(
              (char, x) => char === "i" && grid[y + 1]?.[x] === "i" && grid[y - 1]?.[x] !== "i",
            ),
        );
        expect(hasEye, `${petDef.id}:${pose}`).toBe(true);
      }
    }
  });

  it("compiles grids into merged horizontal-run path data, memoized by contents", () => {
    const compiled = compilePixelGridToPaths(["aab.", ".bb."]);
    expect(compiled).toEqual({
      width: 4,
      height: 2,
      layers: [
        { char: "a", d: "M0 0h2v1h-2z" },
        { char: "b", d: "M2 0h1v1h-1z M1 1h2v1h-2z" },
      ],
    });

    const memoized = compilePixelGridToPaths(["aab.", ".bb."]);
    expect(memoized).toBe(compiled);

    // A 5-wide run of one color is a single subpath, not five 1px boxes.
    expect(compilePixelGridToPaths(["aaaaa"]).layers[0]).toEqual({
      char: "a",
      d: "M0 0h5v1h-5z",
    });
  });

  it("compiles every pet pose and status icon without losing palette layers", () => {
    for (const petDef of Object.values(ROM_PETS)) {
      for (const [pose, grid] of petGrids(petDef)) {
        const { width, height, layers } = compilePixelGridToPaths(grid);
        expect(width, `${petDef.id}:${pose}`).toBe(ROM_PET_GRID_WIDTH);
        expect(height, `${petDef.id}:${pose}`).toBe(grid.length);
        const expectedChars = new Set(grid.join("").replaceAll(".", ""));
        expect(new Set(layers.map((layer) => layer.char)), `${petDef.id}:${pose}`).toEqual(
          expectedChars,
        );
      }
    }
    for (const icon of Object.values(ROM_PET_STATUS_ICONS)) {
      expect(icon.grid).toHaveLength(ROM_PET_STATUS_ICON_SIZE);
      for (const row of icon.grid) expect(row).toHaveLength(ROM_PET_STATUS_ICON_SIZE);
      const { width, height } = compilePixelGridToPaths(icon.grid);
      expect(width).toBe(ROM_PET_STATUS_ICON_SIZE);
      expect(height).toBe(ROM_PET_STATUS_ICON_SIZE);
    }
  });

  it("defines every pet palette in OKLCH for both light and dark modes", () => {
    for (const petDef of Object.values(ROM_PETS)) {
      for (const mode of ["light", "dark"] as const) {
        const palette = petDef.palette[mode];
        expect(OKLCH.test(palette.body), `${petDef.id}:${mode} body`).toBe(true);
        expect(OKLCH.test(palette.ink), `${petDef.id}:${mode} ink`).toBe(true);
        for (const color of [palette.shade, palette.accent, palette.rim]) {
          if (color !== undefined) expect(OKLCH.test(color), `${petDef.id}:${mode}`).toBe(true);
        }
        // Ink must contrast with the body it sits on.
        expect(palette.ink).not.toBe(palette.body);
      }
    }
  });

  it("colors each pet with at most the four semantic roles plus optional rim", () => {
    for (const petDef of Object.values(ROM_PETS)) {
      for (const grid of petGrids(petDef).map(([, grid]) => grid)) {
        const chars = new Set(grid.join("").replaceAll(".", ""));
        expect([...chars].every((char) => "bsair".includes(char))).toBe(true);
      }
    }
  });

  it("marks Relay for instance-accent tinting and keeps its monogram off ACP branding", () => {
    expect(ROM_PETS.relay.bodyTintedByInstanceAccent).toBe(true);
    for (const petDef of Object.values(ROM_PETS)) {
      if (petDef.id !== "relay") expect(petDef.bodyTintedByInstanceAccent).toBeUndefined();
    }

    expect(relayMonogramLetters("Mistral Vibe")).toBe("MV");
    expect(relayMonogramLetters("ACP")).toBe("RL");
    expect(relayMonogramLetters("ACP Agent")).toBe("AG");
    expect(relayMonogramLetters("acp-relay")).toBe("RE");
    expect(relayMonogramLetters("Acme Corp")).toBe("AC");
    expect(relayMonogramLetters("Relay")).toBe("RE");

    const monogram = buildRelayMonogramPaths("Gemini CLI");
    expect(monogram.letters).toBe("GC");
    expect(monogram.paths.width).toBe(7);
    expect(monogram.paths.height).toBe(5);
    expect(monogram.paths.layers.map((layer) => layer.char)).toEqual(["i"]);
    expect(monogram.paths.layers[0]!.d).toMatch(/^M\d 0h\d+v1h-\d+z(?: |$)/u);

    // Glyphs outside the 3x5 font fall back to a filled placeholder instead of vanishing.
    const unknown = buildRelayMonogramPaths("磨码");
    expect(unknown.paths.width).toBe(7);
    expect(unknown.paths.layers[0]!.d.length).toBeGreaterThan(0);
  });

  it("swaps Flux's body color per state while other pets stay constant", () => {
    const bodies = new Set<string>();
    for (const pose of ALL_POSES) {
      const palette = romPetPaletteFor(ROM_PETS.flux, pose, "light");
      expect(OKLCH.test(palette.body)).toBe(true);
      bodies.add(palette.body);
    }
    // Seven states with distinct bodies; focus2 and ponder2 reuse their base pose's color.
    expect(bodies.size).toBe(7);

    const quillSit = romPetPaletteFor(ROM_PETS.quill, "sit", "light");
    const quillCheer = romPetPaletteFor(ROM_PETS.quill, "cheer", "light");
    expect(quillSit).toEqual(quillCheer);
  });

  it("keeps each pet's signature accessory on the sprite", () => {
    // Lupa's 2x1 accent crest tuft.
    expect(ROM_PETS.lupa.poses.sit.grid[0]).toContain("aa");
    // Quill holds its quill.
    expect(ROM_PETS.quill.poses.sit.grid.join("")).toContain("a");
    // Folio reads an open book on the baseline.
    expect(ROM_PETS.folio.poses.sit.grid.at(-1)).toContain("a");
    // Caret's tail ends in an I-beam cursor.
    expect(ROM_PETS.caret.poses.sit.grid[3]!.startsWith("aa")).toBe(true);
    // Shell wears a terminal prompt on its dome.
    expect(ROM_PETS.shell.poses.sit.grid.join("")).toContain("a");
    // Hugin holds a parchment scroll.
    expect(ROM_PETS.hugin.poses.sit.grid.join("")).toContain("a");
    // Timber carries the blueprint in the exact blueprint blue.
    expect(ROM_PETS.timber.palette.light.accent).toBe("oklch(0.60 0.12 245)");
    expect(ROM_PETS.timber.palette.dark.accent).toBe("oklch(0.60 0.12 245)");
    expect(ROM_PETS.timber.poses.sit.grid.join("")).toContain("a");
    // Pika keeps its pebble.
    expect(ROM_PETS.pika.poses.sit.grid.at(-1)).toContain("a");
    // Lyra trails musical notes.
    expect(ROM_PETS.lyra.poses.sit.grid[0]).toContain("a");
    // Gust wears sunset wingtips.
    expect(ROM_PETS.gust.poses.sit.grid.join("")).toContain("a");
  });

  it("maps ACP registry agent aliases to the pet of the harness that runs them", () => {
    expect(ROM_PET_ACP_ALIASES["mistral-vibe"]).toBe("gust");
    expect(ROM_PET_ACP_ALIASES["claude-acp"]).toBe("quill");
    expect(ROM_PET_ACP_ALIASES["codex-acp"]).toBe("folio");
    expect(ROM_PET_ACP_ALIASES["opencode-v2"]).toBe("shell");
    expect(ROM_PET_ACP_ALIASES["antigravity-acp"]).toBe("drift");
    expect(ROM_PET_ACP_ALIASES["gemini"]).toBe("drift");
    expect(ROM_PET_ACP_ALIASES["replay"]).toBe("relay");
  });

  it("keeps poses distinct so stage animation has frames to alternate", () => {
    for (const petDef of Object.values(ROM_PETS)) {
      const grids = new Set(
        ROM_PET_REQUIRED_POSES.map((pose) => romPetPoseFrame(petDef, pose)!.grid.join("\n")),
      );
      expect(grids.size, petDef.id).toBe(ROM_PET_REQUIRED_POSES.length);
    }
  });
});
