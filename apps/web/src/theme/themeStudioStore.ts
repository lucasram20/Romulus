import { createStore, type StoreApi } from "zustand/vanilla";

import {
  DEFAULT_ROM_STUDIO_SETTINGS,
  sanitizeRomStudioSettings,
  type RomStudioSettings,
} from "./romThemePresets";

/**
 * Theme studio store: holds every local, user-owned appearance setting
 * (preset, accent, corners, typography, density) and mirrors it onto
 * `document.documentElement` via `data-rom-*` attributes so static CSS in
 * `styles/rom-prism.css` can react without any repaint loop.
 *
 * When `preset === "rom-default"` and a control is still at its stock default,
 * the corresponding `data-rom-*` override is omitted so Romulus's stock 0.1.15
 * palette, primary accent, and typography remain completely untouched.
 */

export const ROM_STUDIO_STORAGE_KEY = "rom-theme-studio-v1";

export type RomThemeStudioState = RomStudioSettings & {
  update: (patch: Partial<RomStudioSettings>) => void;
  replaceAll: (raw: unknown) => void;
  reset: () => void;
};

export interface RomThemeStudioStoreOptions {
  /** Persistence seam; defaults to `localStorage` when available. */
  readonly storage?: {
    getItem(key: string): string | null;
    setItem(key: string, value: string): void;
  } | null;
  /** DOM seam for tests; defaults to `document.documentElement`. */
  readonly documentElement?: {
    dataset: Record<string, string | undefined>;
    style: { setProperty(name: string, value: string): void; removeProperty(name: string): void };
  } | null;
  /** Apply the settings to the document element on creation and every change. */
  readonly applyToDocument?: boolean;
}

export type RomThemeStudioStore = StoreApi<RomThemeStudioState>;

function readStoredSettings(
  storage: RomThemeStudioStoreOptions["storage"],
): Partial<RomStudioSettings> {
  if (!storage) return {};
  try {
    const raw = storage.getItem(ROM_STUDIO_STORAGE_KEY);
    if (!raw) return {};
    return sanitizeRomStudioSettings(JSON.parse(raw));
  } catch {
    return {};
  }
}

function persistSettings(
  storage: NonNullable<RomThemeStudioStoreOptions["storage"]>,
  settings: RomStudioSettings,
): void {
  try {
    storage.setItem(ROM_STUDIO_STORAGE_KEY, JSON.stringify(settings));
  } catch {
    // Quota or serialization failure: the in-memory state stays authoritative.
  }
}

export function createRomThemeStudioStore(
  options: RomThemeStudioStoreOptions = {},
): RomThemeStudioStore {
  const stored = readStoredSettings(options.storage);
  const defaults = sanitizeRomStudioSettings(null);

  const store = createStore<RomThemeStudioState>()((set) => ({
    ...defaults,
    ...stored,
    update: (patch) => {
      set((state) =>
        sanitizeRomStudioSettings({
          ...state,
          ...patch,
          backdrop: { ...state.backdrop, ...patch.backdrop },
        }),
      );
    },
    replaceAll: (raw) => {
      set(() => sanitizeRomStudioSettings(raw));
    },
    reset: () => {
      set(() => defaults);
    },
  }));

  const persist = options.storage;
  if (persist) {
    store.subscribe((state) => persistSettings(persist, state));
  }

  const element =
    options.documentElement ?? (typeof document === "undefined" ? null : document.documentElement);
  if (options.applyToDocument !== false && element) {
    const apply = () => applyRomStudioSettings(element, store.getState());
    apply();
    store.subscribe(apply);
  }

  return store;
}

export function applyRomStudioSettings(
  element: {
    dataset: Record<string, string | undefined>;
    style: { setProperty(name: string, value: string): void; removeProperty(name: string): void };
  },
  settings: RomStudioSettings,
): void {
  const isStockPreset = settings.preset === "rom-default";

  element.dataset.romPreset = settings.preset;

  // Keep Romulus's stock --primary/--ring untouched when preset is rom-default and accent is stock.
  if (!isStockPreset || settings.accent !== DEFAULT_ROM_STUDIO_SETTINGS.accent) {
    element.dataset.romAccent = settings.accent;
  } else {
    delete element.dataset.romAccent;
  }

  element.dataset.romCorners = settings.corners;
  element.dataset.romSurface = settings.surface;
  element.dataset.romAmbientAura = settings.ambientAura;
  element.dataset.romGlyphMatrix = String(settings.glyphMatrix);
  element.dataset.romHorizonAccent = String(settings.horizonAccent);

  const hasBackdropLayer =
    settings.ambientAura !== "off" ||
    settings.glyphMatrix ||
    (settings.backdrop.enabled && Boolean(settings.backdrop.dataUrl));
  if (hasBackdropLayer) {
    element.dataset.romBackdropActive = "true";
  } else {
    delete element.dataset.romBackdropActive;
  }

  // Only override root font-size when explicitly changed away from 16px so 0.1.15 typography stays intact.
  if (settings.uiFontSize !== DEFAULT_ROM_STUDIO_SETTINGS.uiFontSize) {
    element.dataset.romUiFont = String(settings.uiFontSize);
  } else {
    delete element.dataset.romUiFont;
  }

  element.dataset.romSidebarCompact = String(settings.sidebarCompact);
  element.dataset.romCodeLigatures = settings.codeLigatures ? "on" : "off";
  element.style.setProperty("--rom-backdrop-content-scrim", String(settings.backdrop.contentScrim));
  if (settings.backdrop.tintOklch) {
    element.style.setProperty("--rom-backdrop-tint", settings.backdrop.tintOklch);
  } else {
    element.style.removeProperty("--rom-backdrop-tint");
  }
  if (settings.uiFont) element.style.setProperty("--rom-font-ui", settings.uiFont);
  else element.style.removeProperty("--rom-font-ui");
  if (settings.codeFont) element.style.setProperty("--rom-font-code", settings.codeFont);
  else element.style.removeProperty("--rom-font-code");
}

let studioStore: RomThemeStudioStore | null = null;

/** The app's singleton theme studio store, created lazily so SSR is safe. */
export function romThemeStudioStore(): RomThemeStudioStore {
  studioStore ??= createRomThemeStudioStore({
    storage: typeof localStorage === "undefined" ? null : localStorage,
  });
  return studioStore;
}
