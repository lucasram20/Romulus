import { useRef, useState, useSyncExternalStore } from "react";

import {
  backdropTintFromPixels,
  bakeBackdropImage,
  readBackdropTintPixels,
} from "~/theme/romBackdrop";
import {
  ROM_ACCENT_IDS,
  ROM_ACCENT_LABELS,
  ROM_BACKDROP_FIT_IDS,
  ROM_CORNER_IDS,
  ROM_SURFACE_IDS,
  ROM_THEME_PRESETS,
  type RomAccentId,
  type RomBackdropFit,
  type RomCornersId,
  type RomStudioSettings,
  type RomSurfaceId,
  type RomUiFontSize,
} from "~/theme/romThemePresets";
import {
  ROM_STUDIO_STORAGE_KEY,
  romThemeStudioStore,
  type RomThemeStudioStore,
} from "~/theme/themeStudioStore";
import { THEME_CHOICES, themeController } from "~/theme/themeStore";

/** Settings > Appearance: the Romulus Theme Studio. Self-contained: reads and
 * writes the theme studio store, mirrors it onto data attributes, offers a
 * sanitized JSON backup, and previews the live tokens in a two-column layout. */

const ACCENT_SWATCHES: Readonly<Record<RomAccentId, string>> = {
  violet: "oklch(0.55 0.23 293)",
  cobalt: "oklch(0.52 0.19 258)",
  amber: "oklch(0.58 0.13 70)",
  emerald: "oklch(0.56 0.13 162)",
  mono: "oklch(0.55 0 0)",
};

const PRESET_SWATCHES: Readonly<Record<string, readonly [string, string]>> = {
  "rom-default": ["oklch(1 0 0)", "oklch(0.145 0 0)"],
  "rom-prism": ["oklch(0.975 0.004 285)", "oklch(0.225 0.035 292)"],
  "rom-midnight": ["oklch(0.972 0.007 250)", "oklch(0.205 0.028 258)"],
  "rom-warm-carbon": ["oklch(0.968 0.008 75)", "oklch(0.215 0.012 65)"],
  "rom-slate-emerald": ["oklch(0.973 0.008 168)", "oklch(0.22 0.026 172)"],
  "rom-frost": ["oklch(0.985 0.005 240)", "oklch(0.225 0.03 250)"],
  "rom-parchment": ["oklch(0.965 0.013 88)", "oklch(0.23 0.014 82)"],
};

function optionButton(active: boolean): string {
  return `rounded-md border px-2.5 py-1 text-xs ${
    active
      ? "border-primary text-primary"
      : "border-border text-muted-foreground hover:text-foreground"
  }`;
}

function exportSettingsJson(settings: RomStudioSettings): void {
  const blob = new Blob([JSON.stringify({ version: 1, ...settings }, null, 2)], {
    type: "application/json",
  });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = `${ROM_STUDIO_STORAGE_KEY}-backup.json`;
  anchor.click();
  globalThis.setTimeout(() => URL.revokeObjectURL(url), 1_000);
}

export function ThemeStudioSection({
  store = romThemeStudioStore(),
}: {
  readonly store?: RomThemeStudioStore;
}) {
  const settings = useSyncExternalStore(
    store.subscribe,
    () => store.getState(),
    () => store.getState(),
  );
  const theme = useSyncExternalStore(
    (listener) => themeController().subscribe(listener),
    () => themeController().getState(),
    () => themeController().getState(),
  );
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const importInputRef = useRef<HTMLInputElement | null>(null);
  const backdropFileRef = useRef<File | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const updateBackdrop = (patch: Partial<RomStudioSettings["backdrop"]>): void => {
    store.getState().update({ backdrop: { ...settings.backdrop, ...patch } });
  };

  const pickBackdropFile = async (file: File): Promise<void> => {
    backdropFileRef.current = file;
    const baked = await bakeBackdropImage(file, settings.backdrop.blurPx);
    if (!baked) {
      setNotice("This image could not be processed locally.");
      return;
    }
    updateBackdrop({ dataUrl: baked, enabled: true });
    setNotice(null);
  };

  const rebakeBackdropBlur = async (): Promise<void> => {
    const file = backdropFileRef.current;
    if (!file) return;
    const baked = await bakeBackdropImage(file, settings.backdrop.blurPx);
    if (baked) updateBackdrop({ dataUrl: baked });
  };

  const sampleBackdropTint = async (file: File): Promise<void> => {
    const baked = await bakeBackdropImage(file, 0);
    if (!baked) return;
    const image = new Image();
    image.src = baked;
    await image.decode();
    const pixels = readBackdropTintPixels(image);
    if (pixels) {
      const tint = sampleBackdropTintFromPixels(pixels);
      updateBackdrop({ tintOklch: tint });
    }
  };

  return (
    <section className="mb-8" data-rom-theme-studio>
      <h2 className="mb-1 text-sm font-semibold">Theme Studio</h2>
      <p className="text-muted-foreground text-sm">
        Every setting is stored locally on this device. Presets, accents, and ambient layers are
        static CSS: nothing repaints on a timer.
      </p>

      <div className="mt-4 grid items-start gap-6 lg:grid-cols-[minmax(0,1fr)_320px]">
        <div className="space-y-5">
          <fieldset>
            <legend className="mb-2 text-xs font-medium uppercase tracking-wide text-muted-foreground">
              Theme preset
            </legend>
            <div className="grid gap-2 sm:grid-cols-2">
              {ROM_THEME_PRESETS.map((preset) => (
                <button
                  key={preset.id}
                  type="button"
                  aria-pressed={settings.preset === preset.id}
                  className={`rounded-lg border p-3 text-left ${
                    settings.preset === preset.id
                      ? "border-primary bg-primary/5"
                      : "border-border hover:border-foreground/30"
                  }`}
                  onClick={() => store.getState().update({ preset: preset.id })}
                >
                  <span className="flex items-center gap-2 text-sm font-medium">
                    <span
                      aria-hidden="true"
                      className="inline-flex h-4 w-8 overflow-hidden rounded-full border border-border"
                    >
                      <span
                        className="h-full w-1/2"
                        style={{ background: PRESET_SWATCHES[preset.id]?.[0] ?? "transparent" }}
                      />
                      <span
                        className="h-full w-1/2"
                        style={{ background: PRESET_SWATCHES[preset.id]?.[1] ?? "transparent" }}
                      />
                    </span>
                    {preset.label}
                  </span>
                  <span className="text-muted-foreground mt-1 block text-xs">
                    {preset.description}
                  </span>
                </button>
              ))}
            </div>
          </fieldset>

          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              Appearance
            </h3>
            {THEME_CHOICES.map((choice) => (
              <button
                key={choice}
                type="button"
                className={optionButton(theme.choice === choice)}
                onClick={() => themeController().getState().setTheme(choice)}
              >
                {choice}
              </button>
            ))}
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              Accent
            </h3>
            {ROM_ACCENT_IDS.map((accent) => (
              <button
                key={accent}
                type="button"
                aria-pressed={settings.accent === accent}
                className={`inline-flex items-center gap-1.5 ${optionButton(settings.accent === accent)}`}
                onClick={() => store.getState().update({ accent })}
              >
                <span
                  aria-hidden="true"
                  className="h-2.5 w-2.5 rounded-full"
                  style={{ background: ACCENT_SWATCHES[accent] }}
                />
                {ROM_ACCENT_LABELS[accent]}
              </button>
            ))}
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              Surface
            </h3>
            {ROM_SURFACE_IDS.map((surface: RomSurfaceId) => (
              <button
                key={surface}
                type="button"
                className={optionButton(settings.surface === surface)}
                onClick={() => store.getState().update({ surface })}
              >
                {surface}
              </button>
            ))}
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              Corners
            </h3>
            {ROM_CORNER_IDS.map((corners: RomCornersId) => (
              <button
                key={corners}
                type="button"
                className={optionButton(settings.corners === corners)}
                onClick={() => store.getState().update({ corners })}
              >
                {corners}
              </button>
            ))}
          </div>

          <fieldset className="space-y-2">
            <legend className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              Typography and density
            </legend>
            <label className="text-foreground flex items-center justify-between gap-3 text-xs">
              UI font family
              <input
                className="border-input bg-background w-56 rounded-md border px-2 py-1 text-xs"
                placeholder="Installed font name"
                value={settings.uiFont}
                onChange={(event) => store.getState().update({ uiFont: event.target.value })}
              />
            </label>
            <label className="text-foreground flex items-center justify-between gap-3 text-xs">
              Code font family
              <input
                className="border-input bg-background w-56 rounded-md border px-2 py-1 text-xs"
                placeholder="Installed font name"
                value={settings.codeFont}
                onChange={(event) => store.getState().update({ codeFont: event.target.value })}
              />
            </label>
            <label className="text-foreground flex items-center justify-between gap-3 text-xs">
              UI font size
              <select
                className="border-input bg-background rounded-md border px-2 py-1 text-xs"
                value={settings.uiFontSize}
                onChange={(event) =>
                  store.getState().update({
                    uiFontSize: Number(event.target.value) as RomUiFontSize,
                  })
                }
              >
                <option value={12}>12 px</option>
                <option value={14}>14 px</option>
                <option value={16}>16 px</option>
              </select>
            </label>
            <label className="text-foreground flex items-center justify-between gap-3 text-xs">
              Code ligatures
              <input
                type="checkbox"
                checked={settings.codeLigatures}
                onChange={(event) =>
                  store.getState().update({ codeLigatures: event.target.checked })
                }
              />
            </label>
            <label className="text-foreground flex items-center justify-between gap-3 text-xs">
              Compact sidebar
              <input
                type="checkbox"
                checked={settings.sidebarCompact}
                onChange={(event) =>
                  store.getState().update({ sidebarCompact: event.target.checked })
                }
              />
            </label>
          </fieldset>

          <fieldset className="space-y-2">
            <legend className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              Ambient accents
            </legend>
            <div className="flex flex-wrap items-center gap-2">
              {(["off", "subtle", "balanced"] as const).map((aura) => (
                <button
                  key={aura}
                  type="button"
                  className={optionButton(settings.ambientAura === aura)}
                  onClick={() => store.getState().update({ ambientAura: aura })}
                >
                  Aura: {aura}
                </button>
              ))}
            </div>
            <label className="text-foreground flex items-center justify-between gap-3 text-xs">
              Glyph matrix accent
              <input
                type="checkbox"
                checked={settings.glyphMatrix}
                onChange={(event) => store.getState().update({ glyphMatrix: event.target.checked })}
              />
            </label>
            <label className="text-foreground flex items-center justify-between gap-3 text-xs">
              Horizon accent
              <input
                type="checkbox"
                checked={settings.horizonAccent}
                onChange={(event) =>
                  store.getState().update({ horizonAccent: event.target.checked })
                }
              />
            </label>
          </fieldset>

          <fieldset className="space-y-2">
            <legend className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
              Static backdrop
            </legend>
            <label className="text-foreground flex items-center justify-between gap-3 text-xs">
              Backdrop image
              <input
                type="checkbox"
                checked={settings.backdrop.enabled}
                onChange={(event) => updateBackdrop({ enabled: event.target.checked })}
              />
            </label>
            <div className="flex flex-wrap items-center gap-2 text-xs">
              <input
                ref={fileInputRef}
                type="file"
                accept="image/*"
                className="text-muted-foreground text-xs"
                onChange={(event) => {
                  const file = event.target.files?.[0];
                  if (file) void pickBackdropFile(file);
                  if (file) void sampleBackdropTint(file);
                  event.target.value = "";
                }}
              />
              {settings.backdrop.dataUrl && (
                <button
                  type="button"
                  className={optionButton(false)}
                  onClick={() => {
                    backdropFileRef.current = null;
                    updateBackdrop({ dataUrl: null, tintOklch: null, enabled: false });
                  }}
                >
                  Remove image
                </button>
              )}
            </div>
            {(
              [
                ["Opacity", "opacity", 0.05, 0.9, 0.01],
                ["Blur", "blurPx", 0, 24, 1],
                ["Dim overlay", "dimOverlay", 0, 0.85, 0.01],
                ["Content scrim", "contentScrim", 0, 0.95, 0.01],
              ] as const
            ).map(([label, key, min, max, step]) => (
              <label
                key={key}
                className="text-foreground flex items-center justify-between gap-3 text-xs"
              >
                {label}
                <input
                  type="range"
                  min={min}
                  max={max}
                  step={step}
                  value={settings.backdrop[key]}
                  onChange={(event) => {
                    const value = Number(event.target.value);
                    if (key === "opacity") updateBackdrop({ opacity: value });
                    else if (key === "blurPx") updateBackdrop({ blurPx: value });
                    else if (key === "dimOverlay") updateBackdrop({ dimOverlay: value });
                    else updateBackdrop({ contentScrim: value });
                  }}
                  onPointerUp={() => {
                    if (key === "blurPx") void rebakeBackdropBlur();
                  }}
                  onKeyUp={() => {
                    if (key === "blurPx") void rebakeBackdropBlur();
                  }}
                />
              </label>
            ))}
            <div className="flex flex-wrap items-center gap-2">
              {(["focus", "balanced", "airy"] as const).map((preset) => (
                <button
                  key={preset}
                  type="button"
                  className={optionButton(false)}
                  onClick={() => {
                    if (preset === "focus") {
                      updateBackdrop({
                        opacity: 0.45,
                        blurPx: 0,
                        dimOverlay: 0.55,
                        contentScrim: 0.4,
                      });
                    } else if (preset === "balanced") {
                      updateBackdrop({
                        opacity: 0.35,
                        blurPx: 6,
                        dimOverlay: 0.35,
                        contentScrim: 0.25,
                      });
                    } else {
                      updateBackdrop({
                        opacity: 0.18,
                        blurPx: 14,
                        dimOverlay: 0.2,
                        contentScrim: 0.1,
                      });
                    }
                  }}
                >
                  {preset}
                </button>
              ))}
              <label className="text-foreground flex items-center gap-2 text-xs">
                Fit
                <select
                  className="border-input bg-background rounded-md border px-2 py-1 text-xs"
                  value={settings.backdrop.fit}
                  onChange={(event) =>
                    updateBackdrop({ fit: event.target.value as RomBackdropFit })
                  }
                >
                  {ROM_BACKDROP_FIT_IDS.map((fit) => (
                    <option key={fit} value={fit}>
                      {fit}
                    </option>
                  ))}
                </select>
              </label>
            </div>
          </fieldset>

          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              className={optionButton(false)}
              onClick={() => exportSettingsJson(store.getState())}
            >
              Export backup
            </button>
            <button
              type="button"
              className={optionButton(false)}
              onClick={() => importInputRef.current?.click()}
            >
              Import backup
            </button>
            <input
              ref={importInputRef}
              type="file"
              accept="application/json,.json"
              className="hidden"
              onChange={async (event) => {
                const file = event.target.files?.[0];
                event.target.value = "";
                if (!file) return;
                try {
                  store.getState().replaceAll(JSON.parse(await file.text()));
                  setNotice(null);
                } catch {
                  setNotice("That file is not a valid theme studio backup.");
                }
              }}
            />
            <button
              type="button"
              className={optionButton(false)}
              onClick={() => store.getState().reset()}
            >
              Reset to Romulus Default
            </button>
          </div>
          {notice && <p className="text-xs text-[oklch(0.55_0.2_25)]">{notice}</p>}
        </div>

        <div className="border-border rounded-xl border p-4">
          <p className="text-muted-foreground mb-3 text-xs font-medium uppercase tracking-wide">
            Live preview
          </p>
          <div className="rounded-lg border bg-background p-3">
            <div
              className={`rounded-md border bg-card p-3 text-card-foreground ${
                settings.surface === "faceted" ? "rom-faceted" : ""
              } ${settings.surface === "glass" ? "rom-glass" : ""}`}
            >
              <p className="text-sm font-medium">Card surface</p>
              <p className="text-muted-foreground mt-1 text-xs">
                Preset: {settings.preset} · Accent: {settings.accent}
              </p>
              <div className="border-border mt-2 rounded-md border bg-muted p-2">
                <code className="font-mono text-xs">const rom = "prism";</code>
              </div>
            </div>
            <div
              className={`border-border bg-popover mt-3 rounded-md border p-3 ${
                settings.surface === "glass" ? "rom-glass" : ""
              }`}
            >
              <p className="text-foreground text-xs">Popover surface</p>
              <div className="border-primary bg-primary/10 mt-2 rounded-md border px-2 py-1 text-xs">
                Primary action
              </div>
            </div>
            <div className="border-border mt-3 rounded-md border border-dashed p-2">
              <p className="text-muted-foreground text-center text-xs">Composer area</p>
            </div>
          </div>
          <p className="text-muted-foreground mt-3 text-xs">
            Backdrop, aura, glyph matrix, and horizon accents render behind app content when the
            layer is mounted.
          </p>
        </div>
      </div>
    </section>
  );
}

function sampleBackdropTintFromPixels(pixels: ArrayLike<number>): string | null {
  return backdropTintFromPixels(pixels).oklch;
}
