import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import {
  ROM_PET_BASE_CELL_PX,
  ROM_PET_CATALOG,
  ROM_PET_GRID_WIDTH,
  ROM_PET_IDS,
  ROM_PET_POSES,
  ROM_PET_STATUSES,
  ROM_PET_SLOTS,
  buildRomPetFrame,
  buildRomPetPathGroups,
  buildRomPetStatusIconPath,
  deriveRomPetMonogram,
  normalizeRomProviderKey,
  resolveRomPetId,
  resolveRomPetIdForTurn,
  romPetFrameHeight,
  sanitizeRomPetMonogram,
  snapRomPetCell,
} from "~/components/pets/romPetCatalog";
import { RomPetSettingsSection } from "~/components/pets/RomPetSettingsSection";
import { RomPetSprite, resolveRomPetPalette, romPetSpriteSize } from "~/components/pets/RomPetSprite";
import {
  layoutRomPetStage,
  poseForStatus,
  RomPetStage,
  ROM_PET_STAGE_LEADER_OFFSET_PX,
  ROM_PET_STAGE_MAX_PARTNER_GROUPS,
  ROM_PET_STAGE_PARTNER_GAP_PX,
} from "~/components/pets/RomPetStage";
import {
  DEFAULT_ROM_LOCAL_SETTINGS,
  MAX_CONTEXT_WINDOW_OVERRIDE_TOKENS,
  ROM_PET_MODE_STORAGE_KEY,
  ROM_PROVIDER_CONTEXT_OVERRIDES_STORAGE_KEY,
  ROM_VIAL_VISUAL_STORAGE_KEY,
  createRomLocalSettingsStore,
  isValidContextWindowOverride,
  parseProviderContextOverrides,
  parseRomPetMode,
  parseRomVialVisual,
  readProviderContextOverrides,
  readRomLocalSettings,
  setProviderContextOverride,
  writeProviderContextOverrides,
  writeRomPetMode,
  writeRomVialVisual,
  type RomLocalSettingsStore,
} from "~/state/romLocalSettings";

class MemoryStorage {
  readonly entries = new Map<string, string>();

  getItem(key: string): string | null {
    return this.entries.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.entries.set(key, value);
  }
}

function rectAreas(path: string): Array<{ x: number; y: number; width: number; height: number }> {
  const areas: Array<{ x: number; y: number; width: number; height: number }> = [];
  for (const match of path.matchAll(/M(\d+) (\d+)h(\d+)v(\d+)h-(\d+)z/gu)) {
    expect(match[3]).toBe(match[5]);
    areas.push({
      x: Number(match[1]),
      y: Number(match[2]),
      width: Number(match[3]),
      height: Number(match[4]),
    });
  }
  return areas;
}

function countCells(rows: ReadonlyArray<string>, slot: string): number {
  let total = 0;
  for (const row of rows) {
    for (const cell of row) {
      if (cell === slot) total += 1;
    }
  }
  return total;
}

const PET_PROVIDERS: Readonly<Record<string, string>> = {
  quill: "Claude Code",
  folio: "Codex",
  drift: "Antigravity CLI ACP",
  shell: "OpenCode",
  kiro: "Kiro",
  muse: "Muse Code",
  antigravity: "Antigravity CLI ACP",
  "claude-code": "Claude Code",
};

function pet(id: string) {
  return { instanceId: `inst:${id}`, provider: PET_PROVIDERS[id] ?? id };
}

describe("romPetCatalog", () => {
  test("ships thirteen original pets with a complete palette pair", () => {
    expect(ROM_PET_IDS).toHaveLength(13);
    expect(new Set(ROM_PET_IDS).size).toBe(13);
    for (const petId of ROM_PET_IDS) {
      const definition = ROM_PET_CATALOG[petId];
      expect(definition.id).toBe(petId);
      expect(definition.name.length).toBeGreaterThan(0);
      expect(definition.providerLabel.length).toBeGreaterThan(0);
      for (const slot of ROM_PET_SLOTS) {
        expect(definition.palettes.light[slot]).toContain("oklch(");
        expect(definition.palettes.dark[slot]).toContain("oklch(");
      }
    }
  });

  test("every base frame is a 16-wide grid of 10 or 11 rows", () => {
    for (const petId of ROM_PET_IDS) {
      const definition = ROM_PET_CATALOG[petId];
      expect(definition.base.length).toBeGreaterThanOrEqual(10);
      expect(definition.base.length).toBeLessThanOrEqual(11);
      expect(romPetFrameHeight(petId)).toBe(definition.base.length);
      for (const row of definition.base) {
        expect(row).toHaveLength(ROM_PET_GRID_WIDTH);
        expect(row).toMatch(/^[.psaihk]+$/u);
      }
    }
  });

  test("every pose builds a full-width frame with eyes only where intended", () => {
    for (const petId of ROM_PET_IDS) {
      const height = romPetFrameHeight(petId);
      for (const pose of ROM_PET_POSES) {
        const rows = buildRomPetFrame(petId, pose);
        expect(rows).toHaveLength(height);
        for (const row of rows) expect(row).toHaveLength(ROM_PET_GRID_WIDTH);
      }
    }
    const sit = buildRomPetFrame("lupa", "sit");
    expect(countCells(sit, "i")).toBe(4);
    const focus = buildRomPetFrame("lupa", "focus");
    expect(countCells(focus, "i")).toBe(2);
    const blink = buildRomPetFrame("lupa", "focus", "focus2");
    expect(countCells(blink, "i")).toBe(0);
    const curled = buildRomPetFrame("lupa", "curl");
    expect(countCells(curled, "i")).toBe(0);
  });

  test("poses move the silhouette instead of redrawing the face", () => {
    const sit = buildRomPetFrame("quill", "sit");
    const alert = buildRomPetFrame("quill", "alert");
    const slump = buildRomPetFrame("quill", "slump");
    const cheer = buildRomPetFrame("quill", "cheer");
    const ponder = buildRomPetFrame("quill", "ponder");
    expect(alert[0]).toBe(sit[1]);
    expect(slump[1]).toBe(sit[0]);
    expect(cheer[3]?.charAt(0)).toBe("p");
    expect(ponder[2]).not.toBe(sit[2]);
  });

  test("path groups merge cells into closed rects with no leftovers", () => {
    for (const petId of ROM_PET_IDS) {
      const rows = buildRomPetFrame(petId, "sit");
      const groups = buildRomPetPathGroups(rows, ROM_PET_CATALOG[petId].palettes.light);
      expect(groups.length).toBeGreaterThan(0);
      for (const group of groups) {
        const areas = rectAreas(group.d);
        const covered = areas.reduce((sum, area) => sum + area.width * area.height, 0);
        expect(covered).toBe(countCells(rows, group.slot));
        for (const area of areas) {
          expect(area.x + area.width).toBeLessThanOrEqual(ROM_PET_GRID_WIDTH);
          expect(area.y + area.height).toBeLessThanOrEqual(rows.length);
        }
      }
      const total = groups.reduce(
        (sum, group) => sum + rectAreas(group.d).reduce((inner, area) => inner + area.width * area.height, 0),
        0,
      );
      expect(total).toBe(ROM_PET_GRID_WIDTH * rows.length - countCells(rows, "."));
    }
  });

  test("status icons are 7x7 crisp paths", () => {
    expect(ROM_PET_STATUSES).toHaveLength(7);
    for (const status of ROM_PET_STATUSES) {
      const d = buildRomPetStatusIconPath(status);
      expect(d.length).toBeGreaterThan(0);
      const areas = rectAreas(d);
      const covered = areas.reduce((sum, area) => sum + area.width * area.height, 0);
      expect(covered).toBeGreaterThan(0);
      for (const area of areas) {
        expect(area.x + area.width).toBeLessThanOrEqual(7);
        expect(area.y + area.height).toBeLessThanOrEqual(7);
      }
    }
  });

  test("provider resolution keys on the provider, never the model label", () => {
    expect(resolveRomPetId("Claude Code")).toBe("quill");
    expect(resolveRomPetId("antigravity-cli-acp")).toBe("drift");
    expect(resolveRomPetId("Codex")).toBe("folio");
    expect(resolveRomPetId("Cursor")).toBe("caret");
    expect(resolveRomPetId("OpenCode")).toBe("shell");
    expect(resolveRomPetId("Grok Build CLI")).toBe("hugin");
    expect(resolveRomPetId("Grok Build editor")).toBe("caret");
    expect(resolveRomPetId("Kiro")).toBe("timber");
    expect(resolveRomPetId("pi")).toBe("pika");
    expect(resolveRomPetId("Muse Code")).toBe("lyra");
    expect(resolveRomPetId("fx")).toBe("flux");
    expect(resolveRomPetId("Mistral Vibe")).toBe("gust");
    expect(resolveRomPetId("Romulus")).toBe("lupa");
    expect(resolveRomPetId("custom local acp")).toBe("relay");

    expect(
      resolveRomPetIdForTurn({ provider: "Antigravity CLI ACP", model: "Claude Opus 5.5" }),
    ).toBe("drift");
    expect(resolveRomPetIdForTurn({ provider: "Claude Code", model: "Claude Opus 5.5" })).toBe(
      "quill",
    );
    expect(normalizeRomProviderKey("  Antigravity CLI ACP  ")).toBe("antigravity-cli-acp");
  });

  test("monograms are two letters and never ACP", () => {
    expect(sanitizeRomPetMonogram("ACP")).toBeNull();
    expect(sanitizeRomPetMonogram("acp")).toBeNull();
    expect(sanitizeRomPetMonogram("replay (dev)")).toBe("RE");
    expect(sanitizeRomPetMonogram("x")).toBe("X");
    expect(sanitizeRomPetMonogram("")).toBeNull();
    expect(sanitizeRomPetMonogram(null)).toBeNull();
    expect(deriveRomPetMonogram("Replay")).toBe("RE");
    expect(deriveRomPetMonogram("Local ACP")).toBe("LA");
    expect(deriveRomPetMonogram("")).toBeNull();
  });

  test("cell size snaps to whole device pixels", () => {
    expect(snapRomPetCell(2.6)).toBe(3);
    expect(snapRomPetCell(0.2)).toBe(1);
    expect(snapRomPetCell(Number.NaN)).toBe(ROM_PET_BASE_CELL_PX);
    expect(romPetSpriteSize("lupa", 3)).toEqual({ width: 48, height: 30, cell: 3 });
    expect(romPetSpriteSize("lupa", 2.4)).toEqual({ width: 32, height: 20, cell: 2 });
  });
});

describe("RomPetSprite", () => {
  test("renders a crisp 16x10 inline SVG with flat palette fills", () => {
    const markup = renderToStaticMarkup(
      <RomPetSprite petId="lupa" pose="sit" scheme="light" cellSize={3} />,
    );
    expect(markup).toContain('viewBox="0 0 16 10"');
    expect(markup).toContain('shape-rendering="crispEdges"');
    expect(markup).toContain('aria-hidden="true"');
    expect(markup).toContain('width="48"');
    expect(markup).toContain('height="30"');
    expect(markup).toContain("--rom-pet-cell:3px");
    expect(markup).toContain(ROM_PET_CATALOG.lupa.palettes.light.p);
    expect(markup).not.toContain("<image");
  });

  test("tints the relay chassis with the instance accent and prints its code", () => {
    const accent = "oklch(0.6 0.12 200)";
    const palette = resolveRomPetPalette("relay", "dark", accent);
    expect(palette.a).toBe(accent);
    expect(palette.s).toBe(accent);
    const markup = renderToStaticMarkup(
      <RomPetSprite petId="relay" accentColor={accent} monogram="re" scheme="dark" />,
    );
    expect(markup).toContain(accent);
    expect(markup).toContain(">RE</text>");
    expect(markup).not.toContain(">ACP<");
  });

  test("an ACP monogram never reaches the sprite", () => {
    const markup = renderToStaticMarkup(<RomPetSprite petId="relay" monogram="ACP" />);
    expect(markup).not.toContain("<text");
  });
});

describe("RomPetStage", () => {
  test("hides every pet when the mode is off", () => {
    const layout = layoutRomPetStage([pet("quill"), pet("folio")], "off");
    expect(layout.slots).toHaveLength(0);
    expect(layout.overflow).toBe(0);
    expect(layout.animated).toBe(false);
    expect(renderToStaticMarkup(<RomPetStage members={[pet("quill")]} petMode="off" />)).toBe("");
  });

  test("perches the leader at 22px and spaces partners 24px to the left", () => {
    const layout = layoutRomPetStage(
      [pet("quill"), pet("folio"), pet("drift"), pet("shell")],
      "calm",
    );
    expect(layout.slots.map((slot) => slot.rightPx)).toEqual([
      ROM_PET_STAGE_LEADER_OFFSET_PX,
      ROM_PET_STAGE_LEADER_OFFSET_PX + ROM_PET_STAGE_PARTNER_GAP_PX,
      ROM_PET_STAGE_LEADER_OFFSET_PX + 2 * ROM_PET_STAGE_PARTNER_GAP_PX,
      ROM_PET_STAGE_LEADER_OFFSET_PX + 3 * ROM_PET_STAGE_PARTNER_GAP_PX,
      // Lupa joins on the far left of three partner groups.
      ROM_PET_STAGE_LEADER_OFFSET_PX + 4 * ROM_PET_STAGE_PARTNER_GAP_PX,
    ]);
    expect(layout.slots.map((slot) => slot.petId)).toEqual([
      "quill",
      "folio",
      "drift",
      "shell",
      "lupa",
    ]);
    expect(layout.slots.at(-1)?.role).toBe("coordinator");
    expect(layout.overflow).toBe(0);
  });

  test("caps visible partner groups at three and chips the rest", () => {
    const members = [
      pet("quill"),
      pet("folio"),
      pet("drift"),
      pet("shell"),
      pet("kiro"),
      pet("muse"),
    ];
    const layout = layoutRomPetStage(members, "calm");
    const partners = layout.slots.filter((slot) => slot.role === "partner");
    expect(partners).toHaveLength(ROM_PET_STAGE_MAX_PARTNER_GROUPS);
    expect(layout.overflow).toBe(2);
    expect(layout.overflowRightPx).toBe(
      ROM_PET_STAGE_LEADER_OFFSET_PX + 4 * ROM_PET_STAGE_PARTNER_GAP_PX,
    );
    const coordinator = layout.slots.find((slot) => slot.role === "coordinator");
    expect(coordinator?.rightPx).toBe(
      ROM_PET_STAGE_LEADER_OFFSET_PX + 5 * ROM_PET_STAGE_PARTNER_GAP_PX,
    );
  });

  test("groups subagents per provider with an xN badge", () => {
    const layout = layoutRomPetStage(
      [
        { instanceId: "claude-a", provider: "Claude Code", subagentCount: 3 },
        { instanceId: "claude-b", provider: "Claude Code" },
        { instanceId: "codex-a", provider: "Codex" },
      ],
      "lively",
    );
    expect(layout.slots[0]?.badge).toBe("×3");
    expect(layout.slots[1]?.badge).toBeNull();
    expect(layout.animated).toBe(true);
    expect(layout.slots).toHaveLength(3);
  });

  test("drift hovers one cell up and settles when asleep", () => {
    const awake = layoutRomPetStage([{ ...pet("antigravity"), status: "working" }], "calm");
    expect(awake.slots[0]?.petId).toBe("drift");
    expect(awake.slots[0]?.liftCells).toBe(1);

    const asleep = layoutRomPetStage(
      [{ ...pet("antigravity"), status: "sleeping" }],
      "calm",
    );
    expect(asleep.slots[0]?.liftCells).toBe(0);
    expect(asleep.slots[0]?.pose).toBe("curl");

    const curled = layoutRomPetStage([{ ...pet("antigravity"), pose: "curl" }], "calm");
    expect(curled.slots[0]?.liftCells).toBe(0);
  });

  test("statuses drive poses", () => {
    expect(poseForStatus("working")).toBe("focus");
    expect(poseForStatus("waiting")).toBe("ponder");
    expect(poseForStatus("error")).toBe("slump");
    expect(poseForStatus("done")).toBe("cheer");
    expect(poseForStatus("sleeping")).toBe("curl");
  });

  test("lupa joins only once two providers are active", () => {
    expect(layoutRomPetStage([pet("quill")], "calm").slots).toHaveLength(1);
    expect(layoutRomPetStage([pet("quill")], "calm").slots[0]?.role).toBe("leader");
    expect(layoutRomPetStage([pet("quill"), pet("codex")], "calm").slots).toHaveLength(3);
  });

  test("renders the perch on the composer border with overlap below the edge", () => {
    const markup = renderToStaticMarkup(
      <RomPetStage members={[pet("claude-code"), pet("codex")]} petMode="lively" />,
    );
    expect(markup).toContain("data-rom-pet-stage");
    expect(markup).toContain(
      "bottom:calc(100% - 2 * var(--rom-pet-cell, 3px))",
    );
    expect(markup).toContain("--rom-pet-cell:3px");
    expect(markup).toContain("right:22px");
    expect(markup).toContain("transition-transform");
    expect(markup).toContain("motion-reduce:transition-none");
    expect(markup).toContain("Provider companions:");
  });
});

describe("romLocalSettings", () => {
  test("defaults are calm, vial, and no overrides under rom keys", () => {
    const storage = new MemoryStorage();
    expect(readRomLocalSettings(storage)).toEqual(DEFAULT_ROM_LOCAL_SETTINGS);
    expect(ROM_PET_MODE_STORAGE_KEY).toBe("rom.petMode");
    expect(ROM_VIAL_VISUAL_STORAGE_KEY).toBe("rom.vialVisual");
    expect(ROM_PROVIDER_CONTEXT_OVERRIDES_STORAGE_KEY).toBe("rom.providerContextOverrides");
    expect(DEFAULT_ROM_LOCAL_SETTINGS.petMode).toBe("calm");
    expect(DEFAULT_ROM_LOCAL_SETTINGS.vialVisual).toBe("vial");
  });

  test("unknown stored values fall back instead of throwing", () => {
    const storage = new MemoryStorage();
    storage.setItem(ROM_PET_MODE_STORAGE_KEY, "party");
    storage.setItem(ROM_VIAL_VISUAL_STORAGE_KEY, "lava-lamp");
    storage.setItem(ROM_PROVIDER_CONTEXT_OVERRIDES_STORAGE_KEY, "{not json");
    expect(readRomLocalSettings(storage)).toEqual(DEFAULT_ROM_LOCAL_SETTINGS);
    expect(parseRomPetMode("lively")).toBe("lively");
    expect(parseRomPetMode(42)).toBe("calm");
    expect(parseRomVialVisual("bars")).toBe("bars");
    expect(parseRomVialVisual(null)).toBe("vial");
    expect(readProviderContextOverrides(null)).toEqual({});
  });

  test("override parsing keeps only sane positive integers", () => {
    const parsed = parseProviderContextOverrides({
      " custom-acp ": 131_072,
      zero: 0,
      negative: -4,
      fractional: 1.5,
      huge: MAX_CONTEXT_WINDOW_OVERRIDE_TOKENS + 1,
      text: "128000",
      "": 1_000,
    });
    expect(parsed).toEqual({ "custom-acp": 131_072 });
    expect(parseProviderContextOverrides([1, 2, 3])).toEqual({});
    expect(parseProviderContextOverrides(null)).toEqual({});
    expect(isValidContextWindowOverride(128_000)).toBe(true);
    expect(isValidContextWindowOverride(0)).toBe(false);
    expect(isValidContextWindowOverride(Number.NaN)).toBe(false);
  });

  test("writes each preference to its own key", () => {
    const storage = new MemoryStorage();
    writeRomPetMode(storage, "lively");
    writeRomVialVisual(storage, "bars");
    writeProviderContextOverrides(storage, { "local-ollama": 32_768 });
    expect(storage.getItem(ROM_PET_MODE_STORAGE_KEY)).toBe("lively");
    expect(storage.getItem(ROM_VIAL_VISUAL_STORAGE_KEY)).toBe("bars");
    expect(storage.getItem(ROM_PROVIDER_CONTEXT_OVERRIDES_STORAGE_KEY)).toBe(
      JSON.stringify({ "local-ollama": 32_768 }),
    );
    expect(readRomLocalSettings(storage)).toEqual({
      petMode: "lively",
      vialVisual: "bars",
      providerContextOverrides: { "local-ollama": 32_768 },
    });
  });

  test("setProviderContextOverride adds and clears without mutating", () => {
    const original = { alpha: 4_096 };
    const added = setProviderContextOverride(original, "beta", 8_192);
    expect(added).toEqual({ alpha: 4_096, beta: 8_192 });
    expect(original).toEqual({ alpha: 4_096 });
    const cleared = setProviderContextOverride(added, "beta", null);
    expect(cleared).toEqual({ alpha: 4_096 });
    expect(setProviderContextOverride(added, "beta", 0)).toEqual({ alpha: 4_096 });
    expect(setProviderContextOverride(added, "   ", 1_024)).toEqual({
      alpha: 4_096,
      beta: 8_192,
    });
  });

  test("the store persists, notifies, and reloads", () => {
    const storage = new MemoryStorage();
    const store: RomLocalSettingsStore = createRomLocalSettingsStore(storage);
    let notifications = 0;
    const unsubscribe = store.subscribe(() => {
      notifications += 1;
    });

    store.getState().setPetMode("lively");
    store.getState().setVialVisual("bars");
    store.getState().setContextWindowOverride("local-vllm", 64_000);
    expect(store.getState().petMode).toBe("lively");
    expect(store.getState().vialVisual).toBe("bars");
    expect(store.getState().providerContextOverrides).toEqual({ "local-vllm": 64_000 });
    expect(notifications).toBe(3);

    const reopened = createRomLocalSettingsStore(storage);
    expect(reopened.getState().petMode).toBe("lively");
    expect(reopened.getState().providerContextOverrides).toEqual({ "local-vllm": 64_000 });

    reopened.getState().setContextWindowOverride("local-vllm", null);
    expect(reopened.getState().providerContextOverrides).toEqual({});
    expect(storage.getItem(ROM_PROVIDER_CONTEXT_OVERRIDES_STORAGE_KEY)).toBe("{}");

    reopened.getState().setPetMode("calm");
    expect(reopened.getState().petMode).toBe("calm");
    reopened.getState().reload();
    expect(reopened.getState().petMode).toBe("calm");
    unsubscribe();
  });

  test("works without any storage (SSR and private mode)", () => {
    const store = createRomLocalSettingsStore(null);
    expect(store.getState().petMode).toBe("calm");
    store.getState().setPetMode("off");
    store.getState().setContextWindowOverride("x", 1_024);
    expect(store.getState().petMode).toBe("off");
    expect(store.getState().providerContextOverrides).toEqual({ x: 1_024 });
    expect(readRomLocalSettings(null)).toEqual(DEFAULT_ROM_LOCAL_SETTINGS);
  });
});

describe("RomPetSettingsSection", () => {
  test("renders the three modes and a preview of all thirteen pets", () => {
    const storage = new MemoryStorage();
    const store = createRomLocalSettingsStore(storage);
    store.getState().setPetMode("lively");
    const markup = renderToStaticMarkup(<RomPetSettingsSection store={store} />);
    expect(markup).toContain('role="radiogroup"');
    expect(markup).toContain('data-rom-pet-mode-option="off"');
    expect(markup).toContain('data-rom-pet-mode-option="calm"');
    expect(markup).toContain('data-rom-pet-mode-option="lively"');
    expect(markup).toContain('aria-checked="true" data-rom-pet-mode-option="lively"');
    for (const petId of ROM_PET_IDS) {
      expect(markup).toContain(`data-rom-pet-preview="${petId}"`);
    }
    expect(markup).toContain(ROM_PET_CATALOG.drift.providerLabel);
    expect(markup).toContain(ROM_PET_CATALOG.gust.providerLabel);
  });

  test("defaults to calm without storage", () => {
    const markup = renderToStaticMarkup(
      <RomPetSettingsSection store={createRomLocalSettingsStore(null)} />,
    );
    expect(markup).toContain('aria-checked="true" data-rom-pet-mode-option="calm"');
  });
});
