import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import { RomulusBackdropLayer } from "~/components/RomulusBackdropLayer";
import { ThemeStudioSection } from "~/components/ThemeStudioSection";
import { backdropBakeBlurPx, backdropTintFromPixels } from "~/theme/romBackdrop";
import {
  DEFAULT_ROM_STUDIO_SETTINGS,
  ROM_ACCENT_IDS,
  ROM_CORNER_IDS,
  ROM_SURFACE_IDS,
  ROM_THEME_PRESETS,
  ROM_THEME_PRESET_IDS,
  isRomThemePresetId,
  sanitizeBackdropSettings,
  sanitizeFontFamily,
  sanitizeRomStudioSettings,
} from "~/theme/romThemePresets";
import {
  ROM_STUDIO_STORAGE_KEY,
  applyRomStudioSettings,
  createRomThemeStudioStore,
} from "~/theme/themeStudioStore";

/**
 * Theme studio: the preset vocabulary, the sanitizer that guards every
 * persisted payload, the store that mirrors settings onto data-rom-*
 * attributes, and the two components. All flips are one-shot state writes;
 * nothing here schedules repaints.
 */

class MemoryStorage {
  private readonly entries = new Map<string, string>();

  getItem(key: string): string | null {
    return this.entries.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.entries.set(key, value);
  }
}

function observedElement() {
  const dataset: Record<string, string | undefined> = {};
  const properties: Record<string, string> = {};
  const removed: Array<string> = [];
  return {
    element: {
      dataset,
      style: {
        setProperty: (name: string, value: string) => {
          properties[name] = value;
        },
        removeProperty: (name: string) => {
          removed.push(name);
        },
      },
    },
    dataset,
    properties,
    removed,
  };
}

const TRANSPARENT_PIXEL = [0, 0, 0, 0];

describe("theme preset vocabulary", () => {
  test("ships rom-default first plus six clean-room palettes", () => {
    expect(ROM_THEME_PRESET_IDS[0]).toBe("rom-default");
    expect(ROM_THEME_PRESET_IDS).toContain("rom-prism");
    expect(ROM_THEME_PRESET_IDS).toHaveLength(7);
    expect(ROM_THEME_PRESETS.map((preset) => preset.id)).toEqual([...ROM_THEME_PRESET_IDS]);
    expect(new Set(ROM_THEME_PRESETS.map((preset) => preset.label)).size).toBe(7);
  });

  test("the prism preset is selectable and the default is the stock look", () => {
    expect(isRomThemePresetId("rom-prism")).toBe(true);
    expect(isRomThemePresetId("obsidian-prism")).toBe(false);
    expect(DEFAULT_ROM_STUDIO_SETTINGS.preset).toBe("rom-default");
    expect(DEFAULT_ROM_STUDIO_SETTINGS.surface).toBe("solid");
    expect(DEFAULT_ROM_STUDIO_SETTINGS.ambientAura).toBe("off");
    expect(DEFAULT_ROM_STUDIO_SETTINGS.glyphMatrix).toBe(false);
    expect(DEFAULT_ROM_STUDIO_SETTINGS.horizonAccent).toBe(false);
  });

  test("accent, corner, and surface vocabularies stay fixed", () => {
    expect(ROM_ACCENT_IDS).toEqual(["violet", "cobalt", "amber", "emerald", "mono"]);
    expect(ROM_CORNER_IDS).toEqual(["sharp", "balanced", "soft"]);
    expect(ROM_SURFACE_IDS).toEqual(["solid", "faceted", "glass"]);
  });
});

describe("sanitizeRomStudioSettings", () => {
  test("keeps every known value and drops every unknown one", () => {
    const sanitized = sanitizeRomStudioSettings({
      preset: "rom-prism",
      accent: "cobalt",
      corners: "soft",
      surface: "glass",
      uiFontSize: 12,
      uiFont: "JetBrains Mono",
      codeFont: "Fira Code",
      codeLigatures: false,
      sidebarCompact: true,
      ambientAura: "subtle",
      glyphMatrix: true,
      horizonAccent: true,
      backdrop: { enabled: true, opacity: 0.6, blurPx: 12 },
    });

    expect(sanitized.preset).toBe("rom-prism");
    expect(sanitized.accent).toBe("cobalt");
    expect(sanitized.corners).toBe("soft");
    expect(sanitized.surface).toBe("glass");
    expect(sanitized.uiFontSize).toBe(12);
    expect(sanitized.uiFont).toBe("JetBrains Mono");
    expect(sanitized.codeLigatures).toBe(false);
    expect(sanitized.sidebarCompact).toBe(true);
    expect(sanitized.ambientAura).toBe("subtle");
    expect(sanitized.glyphMatrix).toBe(true);
    expect(sanitized.horizonAccent).toBe(true);
    expect(sanitized.backdrop.enabled).toBe(true);
    expect(sanitized.backdrop.opacity).toBe(0.6);
  });

  test("clamps backdrop ranges and rejects foreign payloads", () => {
    const sanitized = sanitizeRomStudioSettings({
      preset: "obsidian-prism",
      accent: "rainbow",
      corners: "wobbly",
      surface: "holographic",
      uiFontSize: 99,
      uiFont: '"); drop table users; --',
      backdrop: {
        enabled: "yes",
        opacity: 5,
        blurPx: -4,
        dimOverlay: 2,
        contentScrim: -1,
        fit: "stretch",
        dataUrl: "https://cdn.example.net/track.png",
        tintOklch: "oklch(0.7 0.1 293)",
      },
    });

    expect(sanitized.preset).toBe("rom-default");
    expect(sanitized.accent).toBe("violet");
    expect(sanitized.corners).toBe("balanced");
    expect(sanitized.surface).toBe("solid");
    expect(sanitized.uiFontSize).toBe(16);
    expect(sanitized.uiFont).not.toContain(";");
    expect(sanitized.uiFont).not.toContain("(");
    expect(sanitized.uiFont).not.toContain('"');
    expect(sanitized.backdrop.enabled).toBe(false);
    expect(sanitized.backdrop.opacity).toBe(0.9);
    expect(sanitized.backdrop.blurPx).toBe(0);
    expect(sanitized.backdrop.dimOverlay).toBe(0.85);
    expect(sanitized.backdrop.contentScrim).toBe(0);
    expect(sanitized.backdrop.fit).toBe("cover");
    expect(sanitized.backdrop.dataUrl).toBeNull();
    expect(sanitized.backdrop.tintOklch).toBe("oklch(0.7 0.1 293)");
  });

  test("code ligatures stay on unless explicitly disabled", () => {
    expect(sanitizeRomStudioSettings(null).codeLigatures).toBe(true);
    expect(sanitizeRomStudioSettings({}).codeLigatures).toBe(true);
    expect(sanitizeRomStudioSettings({ codeLigatures: false }).codeLigatures).toBe(false);
  });

  test("sanitizeBackdropSettings clamps every knob independently", () => {
    const clamped = sanitizeBackdropSettings({
      opacity: -1,
      blurPx: 99,
      dimOverlay: 0.5,
      contentScrim: 0.5,
      fit: "contain",
    });
    expect(clamped.opacity).toBe(0.05);
    expect(clamped.blurPx).toBe(24);
    expect(clamped.dimOverlay).toBe(0.5);
    expect(clamped.contentScrim).toBe(0.5);
    expect(clamped.fit).toBe("contain");
    expect(clamped.tintOklch).toBeNull();
  });

  test("font families keep only safe characters", () => {
    expect(sanitizeFontFamily("JetBrains Mono")).toBe("JetBrains Mono");
    const hostile = sanitizeFontFamily("url(http://evil.net); color: red}");
    expect(hostile).not.toContain(";");
    expect(hostile).not.toContain("(");
    expect(hostile).not.toContain("}");
    expect(hostile.length).toBeLessThanOrEqual(120);
    expect(sanitizeFontFamily(42)).toBe("");
  });
});

describe("createRomThemeStudioStore", () => {
  test("starts from defaults, persists updates, and resets", () => {
    const storage = new MemoryStorage();
    const store = createRomThemeStudioStore({ storage });

    expect(store.getState().preset).toBe("rom-default");
    store.getState().update({ preset: "rom-prism", accent: "cobalt" });
    expect(store.getState().preset).toBe("rom-prism");

    const persisted = JSON.parse(storage.getItem(ROM_STUDIO_STORAGE_KEY) ?? "{}");
    expect(persisted.preset).toBe("rom-prism");
    expect(persisted.accent).toBe("cobalt");

    store.getState().reset();
    expect(store.getState().preset).toBe("rom-default");
    expect(JSON.parse(storage.getItem(ROM_STUDIO_STORAGE_KEY) ?? "{}").preset).toBe("rom-default");
  });

  test("loads and sanitizes a stored payload", () => {
    const storage = new MemoryStorage();
    storage.setItem(
      ROM_STUDIO_STORAGE_KEY,
      JSON.stringify({ preset: "rom-midnight", surface: "faceted", backdrop: { opacity: 99 } }),
    );
    const store = createRomThemeStudioStore({ storage });
    expect(store.getState().preset).toBe("rom-midnight");
    expect(store.getState().surface).toBe("faceted");
    expect(store.getState().backdrop.opacity).toBe(0.9);
  });

  test("a corrupted payload falls back to defaults", () => {
    const storage = new MemoryStorage();
    storage.setItem(ROM_STUDIO_STORAGE_KEY, "{not json");
    const store = createRomThemeStudioStore({ storage });
    expect(store.getState().preset).toBe("rom-default");
  });

  test("replaceAll sanitizes imported backups", () => {
    const store = createRomThemeStudioStore({ storage: new MemoryStorage() });
    store.getState().replaceAll({
      preset: "rom-parchment",
      backdrop: { opacity: 42, dataUrl: "data:image/jpeg;base64,abc" },
    });
    expect(store.getState().preset).toBe("rom-parchment");
    expect(store.getState().backdrop.opacity).toBe(0.9);
    expect(store.getState().backdrop.dataUrl).toBe("data:image/jpeg;base64,abc");
  });

  test("mirrors settings onto data-rom-* attributes and font variables", () => {
    const observed = observedElement();
    const store = createRomThemeStudioStore({
      storage: new MemoryStorage(),
      documentElement: observed.element,
    });
    store.getState().update({
      preset: "rom-prism",
      accent: "emerald",
      uiFont: "JetBrains Mono",
      backdrop: {
        ...store.getState().backdrop,
        contentScrim: 0.4,
        tintOklch: "oklch(0.6 0.1 293)",
      },
    });

    expect(observed.dataset["romPreset"]).toBe("rom-prism");
    expect(observed.dataset["romAccent"]).toBe("emerald");
    expect(observed.dataset["romSurface"]).toBe("solid");
    expect(observed.dataset["romAmbientAura"]).toBe("off");
    expect(observed.dataset["romGlyphMatrix"]).toBe("false");
    expect(observed.properties["--rom-font-ui"]).toBe("JetBrains Mono");
    expect(observed.properties["--rom-backdrop-content-scrim"]).toBe("0.4");
    expect(observed.properties["--rom-backdrop-tint"]).toBe("oklch(0.6 0.1 293)");

    store.getState().update({ uiFont: "" });
    expect(observed.removed).toContain("--rom-font-ui");
  });

  test("applyRomStudioSettings writes every studio attribute", () => {
    const observed = observedElement();
    applyRomStudioSettings(observed.element, {
      ...DEFAULT_ROM_STUDIO_SETTINGS,
      preset: "rom-slate-emerald",
      corners: "sharp",
      surface: "faceted",
      glyphMatrix: true,
      horizonAccent: true,
      sidebarCompact: true,
      codeLigatures: false,
    });
    expect(observed.dataset["romPreset"]).toBe("rom-slate-emerald");
    expect(observed.dataset["romCorners"]).toBe("sharp");
    expect(observed.dataset["romSurface"]).toBe("faceted");
    expect(observed.dataset["romAmbientAura"]).toBe("off");
    expect(observed.dataset["romGlyphMatrix"]).toBe("true");
    expect(observed.dataset["romHorizonAccent"]).toBe("true");
    expect(observed.dataset["romUiFont"]).toBe("16");
    expect(observed.dataset["romSidebarCompact"]).toBe("true");
    expect(observed.dataset["romCodeLigatures"]).toBe("off");
  });
});

describe("static backdrop pipeline", () => {
  test("the tint sampler averages pixels into OKLCH", () => {
    const white = new Array(30 * 17 * 4).fill(255);
    const whiteSample = backdropTintFromPixels(white);
    expect(whiteSample.lightness).toBeGreaterThan(0.95);
    expect(whiteSample.oklch).toMatch(/^oklch\(/);

    const red: Array<number> = [];
    for (let index = 0; index < 30 * 17; index += 1) red.push(255, 0, 0, 255);
    const redSample = backdropTintFromPixels(red);
    expect(redSample.lightness).toBeGreaterThan(0.5);
    expect(redSample.oklch).toMatch(/^oklch\(/);

    expect(backdropTintFromPixels(TRANSPARENT_PIXEL)).toEqual({
      oklch: "oklch(0.5 0 0)",
      lightness: 0.5,
    });
  });

  test("bake blur scales with the thumbnail and caps at 24", () => {
    expect(backdropBakeBlurPx(0, 4000)).toBe(0);
    expect(backdropBakeBlurPx(12, 1920)).toBeGreaterThan(0);
    expect(backdropBakeBlurPx(12, 1920)).toBeLessThanOrEqual(12);
    expect(backdropBakeBlurPx(24, 4096)).toBeLessThanOrEqual(24);
    expect(backdropBakeBlurPx(12, 0)).toBe(0);
  });
});

describe("theme studio components", () => {
  test("ThemeStudioSection renders the preset picker and backup controls", () => {
    const markup = renderToStaticMarkup(
      <ThemeStudioSection store={createRomThemeStudioStore({ storage: new MemoryStorage() })} />,
    );
    expect(markup).toContain("Theme Studio");
    expect(markup).toContain("Romulus Default");
    expect(markup).toContain("Romulus Prism");
    expect(markup).toContain("Reset to Romulus Default");
    expect(markup).toContain("Export backup");
    expect(markup).toContain("Live preview");
    expect(markup).toContain("data-rom-theme-studio");
  });

  test("RomulusBackdropLayer renders only when enabled with an image", () => {
    const storage = new MemoryStorage();
    const store = createRomThemeStudioStore({ storage });

    expect(renderToStaticMarkup(<RomulusBackdropLayer store={store} />)).toBe("");

    store.getState().update({
      backdrop: {
        ...store.getState().backdrop,
        enabled: true,
        dataUrl: "data:image/jpeg;base64,romtest",
        opacity: 0.5,
      },
    });
    const markup = renderToStaticMarkup(<RomulusBackdropLayer store={store} />);
    expect(markup).toContain("data-rom-backdrop-image");
    expect(markup).toContain("data-rom-backdrop-dim");
    expect(markup).toContain("data-rom-backdrop-scrim");
    expect(markup).toContain("data:image/jpeg;base64,romtest");
  });
});
