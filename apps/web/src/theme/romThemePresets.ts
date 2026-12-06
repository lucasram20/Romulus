/** Theme studio vocabulary: presets, accents, corners, surfaces, typography,
 * plus the sanitizer that keeps persisted values inside the vocabulary.
 * Presets render as OKLCH token overrides keyed by `data-rom-preset` in
 * global.css; nothing here is derived from any other theme project. */

export const ROM_THEME_PRESET_IDS = [
  "rom-default",
  "rom-prism",
  "rom-midnight",
  "rom-warm-carbon",
  "rom-slate-emerald",
  "rom-frost",
  "rom-parchment",
] as const;

export type RomThemePresetId = (typeof ROM_THEME_PRESET_IDS)[number];

export interface RomThemePreset {
  readonly id: RomThemePresetId;
  readonly label: string;
  readonly description: string;
}

export const ROM_THEME_PRESETS: ReadonlyArray<RomThemePreset> = [
  {
    id: "rom-default",
    label: "Romulus Default",
    description: "The stock Romulus look: neutral surfaces, solid cards, no ambient layers.",
  },
  {
    id: "rom-prism",
    label: "Romulus Prism",
    description:
      "Deep twilight-indigo dark mode, crisp prism-frost light mode, faceted surfaces and a faint static glyph matrix.",
  },
  {
    id: "rom-midnight",
    label: "Midnight Slate",
    description: "Cool deep slate with a cobalt lean, in both schemes.",
  },
  {
    id: "rom-warm-carbon",
    label: "Warm Carbon",
    description: "Warm graphite surfaces with an amber-leaning accent.",
  },
  {
    id: "rom-slate-emerald",
    label: "Slate Emerald",
    description: "Muted evergreen slate, quiet in both schemes.",
  },
  {
    id: "rom-frost",
    label: "Frost",
    description: "Crisp cool daylight tones with a bright cobalt accent.",
  },
  {
    id: "rom-parchment",
    label: "Parchment",
    description: "Warm editorial paper tones with a clay accent.",
  },
];

export function isRomThemePresetId(value: string): value is RomThemePresetId {
  return (ROM_THEME_PRESET_IDS as ReadonlyArray<string>).includes(value);
}

export const ROM_ACCENT_IDS = ["violet", "cobalt", "amber", "emerald", "mono"] as const;

export type RomAccentId = (typeof ROM_ACCENT_IDS)[number];

export const ROM_ACCENT_LABELS: Readonly<Record<RomAccentId, string>> = {
  violet: "Violet",
  cobalt: "Cobalt",
  amber: "Amber",
  emerald: "Emerald",
  mono: "Mono",
};

export const ROM_CORNER_IDS = ["sharp", "balanced", "soft"] as const;

export type RomCornersId = (typeof ROM_CORNER_IDS)[number];

export const ROM_SURFACE_IDS = ["solid", "faceted", "glass"] as const;

export type RomSurfaceId = (typeof ROM_SURFACE_IDS)[number];

export const ROM_AMBIENT_AURA_IDS = ["off", "subtle", "balanced"] as const;

export type RomAmbientAuraId = (typeof ROM_AMBIENT_AURA_IDS)[number];

export const ROM_UI_FONT_SIZES = [12, 14, 16] as const;

export type RomUiFontSize = (typeof ROM_UI_FONT_SIZES)[number];

export const ROM_BACKDROP_FIT_IDS = ["cover", "contain"] as const;

export type RomBackdropFit = (typeof ROM_BACKDROP_FIT_IDS)[number];

export interface RomBackdropSettings {
  readonly enabled: boolean;
  readonly opacity: number;
  readonly blurPx: number;
  readonly dimOverlay: number;
  readonly contentScrim: number;
  readonly fit: RomBackdropFit;
  /** Downscaled, pre-blurred image data URL produced one-shot on selection. */
  readonly dataUrl: string | null;
  /** OKLCH tint string sampled one-shot from the image thumbnail. */
  readonly tintOklch: string | null;
}

export interface RomStudioSettings {
  readonly preset: RomThemePresetId;
  readonly accent: RomAccentId;
  readonly corners: RomCornersId;
  readonly surface: RomSurfaceId;
  readonly uiFontSize: RomUiFontSize;
  /** Optional user font family name for UI text; empty keeps the default stack. */
  readonly uiFont: string;
  /** Optional user font family name for code; empty keeps the default stack. */
  readonly codeFont: string;
  readonly codeLigatures: boolean;
  readonly sidebarCompact: boolean;
  readonly ambientAura: RomAmbientAuraId;
  readonly glyphMatrix: boolean;
  readonly horizonAccent: boolean;
  readonly backdrop: RomBackdropSettings;
}

export const DEFAULT_ROM_BACKDROP_SETTINGS: RomBackdropSettings = {
  enabled: false,
  opacity: 0.35,
  blurPx: 6,
  dimOverlay: 0.35,
  contentScrim: 0.25,
  fit: "cover",
  dataUrl: null,
  tintOklch: null,
};

/** Default desktop look: Obsidian-Prism ambient layers with deep obsidian surfaces.
 * Users can switch back to flat `rom-default` in one click inside Theme Studio. */
export const DEFAULT_ROM_STUDIO_SETTINGS: RomStudioSettings = {
  preset: "rom-prism",
  accent: "violet",
  corners: "balanced",
  surface: "faceted",
  uiFontSize: 16,
  uiFont: "",
  codeFont: "",
  codeLigatures: true,
  sidebarCompact: false,
  ambientAura: "balanced",
  glyphMatrix: true,
  horizonAccent: false,
  backdrop: DEFAULT_ROM_BACKDROP_SETTINGS,
};

function pickId<const T extends string>(
  candidates: ReadonlyArray<T>,
  value: unknown,
  fallback: T,
): T {
  return (candidates as ReadonlyArray<string>).includes(value as string) ? (value as T) : fallback;
}

function pickNumber<T extends number>(
  candidates: ReadonlyArray<T>,
  value: unknown,
  fallback: T,
): T {
  return (candidates as ReadonlyArray<number>).includes(value as number) ? (value as T) : fallback;
}

function clampRange(value: unknown, min: number, max: number, fallback: number): number {
  const parsed = typeof value === "number" && Number.isFinite(value) ? value : fallback;
  return Math.min(max, Math.max(min, parsed));
}

/**
 * Strips characters that could break out of a CSS font-family declaration.
 * The result is only ever used inside `var(--rom-font-ui, ...)` fallback
 * chains, so letters, digits, spaces, commas and hyphens survive.
 */
export function sanitizeFontFamily(value: unknown): string {
  if (typeof value !== "string") return "";
  return value
    .replace(/[^a-zA-Z0-9\s,.-]/g, "")
    .trim()
    .slice(0, 120);
}

export function sanitizeBackdropSettings(raw: unknown): RomBackdropSettings {
  const source = (raw ?? {}) as Record<string, unknown>;
  const dataUrl =
    typeof source.dataUrl === "string" && source.dataUrl.startsWith("data:image/")
      ? source.dataUrl
      : null;
  const tintOklch =
    typeof source.tintOklch === "string" &&
    source.tintOklch.startsWith("oklch(") &&
    source.tintOklch.length <= 80
      ? source.tintOklch
      : null;
  return {
    enabled: source.enabled === true,
    opacity: clampRange(source.opacity, 0.05, 0.9, DEFAULT_ROM_BACKDROP_SETTINGS.opacity),
    blurPx: clampRange(source.blurPx, 0, 24, DEFAULT_ROM_BACKDROP_SETTINGS.blurPx),
    dimOverlay: clampRange(source.dimOverlay, 0, 0.85, DEFAULT_ROM_BACKDROP_SETTINGS.dimOverlay),
    contentScrim: clampRange(
      source.contentScrim,
      0,
      0.95,
      DEFAULT_ROM_BACKDROP_SETTINGS.contentScrim,
    ),
    fit: pickId(ROM_BACKDROP_FIT_IDS, source.fit, "cover"),
    dataUrl,
    tintOklch,
  };
}

export function sanitizeRomStudioSettings(raw: unknown): RomStudioSettings {
  const source = (raw ?? {}) as Record<string, unknown>;
  return {
    preset: pickId(ROM_THEME_PRESET_IDS, source.preset, DEFAULT_ROM_STUDIO_SETTINGS.preset),
    accent: pickId(ROM_ACCENT_IDS, source.accent, DEFAULT_ROM_STUDIO_SETTINGS.accent),
    corners: pickId(ROM_CORNER_IDS, source.corners, DEFAULT_ROM_STUDIO_SETTINGS.corners),
    surface: pickId(ROM_SURFACE_IDS, source.surface, DEFAULT_ROM_STUDIO_SETTINGS.surface),
    uiFontSize: pickNumber(
      ROM_UI_FONT_SIZES,
      source.uiFontSize,
      DEFAULT_ROM_STUDIO_SETTINGS.uiFontSize,
    ),
    uiFont: sanitizeFontFamily(source.uiFont),
    codeFont: sanitizeFontFamily(source.codeFont),
    codeLigatures: source.codeLigatures !== false,
    sidebarCompact: source.sidebarCompact === true,
    ambientAura: pickId(
      ROM_AMBIENT_AURA_IDS,
      source.ambientAura,
      DEFAULT_ROM_STUDIO_SETTINGS.ambientAura,
    ),
    glyphMatrix:
      typeof source.glyphMatrix === "boolean"
        ? source.glyphMatrix
        : DEFAULT_ROM_STUDIO_SETTINGS.glyphMatrix,
    horizonAccent:
      typeof source.horizonAccent === "boolean"
        ? source.horizonAccent
        : DEFAULT_ROM_STUDIO_SETTINGS.horizonAccent,
    backdrop: sanitizeBackdropSettings(source.backdrop),
  };
}
