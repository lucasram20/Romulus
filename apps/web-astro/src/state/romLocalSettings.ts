import { useSyncExternalStore } from "react";
import { createStore, type StoreApi } from "zustand/vanilla";

/**
 * Local-only Romulus presentation preferences: composer pet mode, vial visual
 * mode, and optional per-instance context-window overrides. Everything lives
 * in `localStorage` under `rom.*` keys; nothing is sent anywhere.
 */

export const ROM_PET_MODE_STORAGE_KEY = "rom.petMode";
export const ROM_VIAL_VISUAL_STORAGE_KEY = "rom.vialVisual";
export const ROM_PROVIDER_CONTEXT_OVERRIDES_STORAGE_KEY = "rom.providerContextOverrides";

export const ROM_PET_MODES = ["off", "calm", "lively"] as const;
export type RomPetMode = (typeof ROM_PET_MODES)[number];
export const DEFAULT_ROM_PET_MODE: RomPetMode = "calm";

export const ROM_VIAL_VISUALS = ["vial", "bars"] as const;
export type RomVialVisual = (typeof ROM_VIAL_VISUALS)[number];
export const DEFAULT_ROM_VIAL_VISUAL: RomVialVisual = "vial";

/** Guards against a typo turning the vial into a nonsense scale. */
export const MAX_CONTEXT_WINDOW_OVERRIDE_TOKENS = 100_000_000;

export type RomLocalSettingsStorage = Pick<Storage, "getItem" | "setItem">;

export type RomProviderContextOverrides = Readonly<Record<string, number>>;

export interface RomLocalSettings {
  readonly petMode: RomPetMode;
  readonly vialVisual: RomVialVisual;
  readonly providerContextOverrides: RomProviderContextOverrides;
}

export const DEFAULT_ROM_LOCAL_SETTINGS: RomLocalSettings = Object.freeze({
  petMode: DEFAULT_ROM_PET_MODE,
  vialVisual: DEFAULT_ROM_VIAL_VISUAL,
  providerContextOverrides: Object.freeze({}),
});

export function isRomPetMode(value: unknown): value is RomPetMode {
  return typeof value === "string" && (ROM_PET_MODES as ReadonlyArray<string>).includes(value);
}

export function isRomVialVisual(value: unknown): value is RomVialVisual {
  return typeof value === "string" && (ROM_VIAL_VISUALS as ReadonlyArray<string>).includes(value);
}

export function parseRomPetMode(value: unknown): RomPetMode {
  return isRomPetMode(value) ? value : DEFAULT_ROM_PET_MODE;
}

export function parseRomVialVisual(value: unknown): RomVialVisual {
  return isRomVialVisual(value) ? value : DEFAULT_ROM_VIAL_VISUAL;
}

export function isValidContextWindowOverride(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value > 0 &&
    value <= MAX_CONTEXT_WINDOW_OVERRIDE_TOKENS
  );
}

/**
 * Overrides are keyed by provider instance id. Unknown shapes, zero, negative,
 * fractional, and absurd values are dropped rather than repaired, so a corrupt
 * entry never silently becomes a fake window size.
 */
export function parseProviderContextOverrides(value: unknown): RomProviderContextOverrides {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return {};
  const entries: Array<readonly [string, number]> = [];
  for (const [rawKey, rawValue] of Object.entries(value)) {
    const key = rawKey.trim();
    if (key === "") continue;
    if (!isValidContextWindowOverride(rawValue)) continue;
    entries.push([key, rawValue] as const);
  }
  return Object.fromEntries(entries);
}

export function readProviderContextOverrides(
  storage: RomLocalSettingsStorage | null,
): RomProviderContextOverrides {
  if (!storage) return {};
  try {
    const raw = storage.getItem(ROM_PROVIDER_CONTEXT_OVERRIDES_STORAGE_KEY);
    if (raw === null) return {};
    const parsed: unknown = JSON.parse(raw);
    return parseProviderContextOverrides(parsed);
  } catch {
    return {};
  }
}

function readKey(storage: RomLocalSettingsStorage | null, key: string): string | null {
  if (!storage) return null;
  try {
    return storage.getItem(key);
  } catch {
    return null;
  }
}

export function readRomLocalSettings(storage: RomLocalSettingsStorage | null): RomLocalSettings {
  return {
    petMode: parseRomPetMode(readKey(storage, ROM_PET_MODE_STORAGE_KEY)),
    vialVisual: parseRomVialVisual(readKey(storage, ROM_VIAL_VISUAL_STORAGE_KEY)),
    providerContextOverrides: readProviderContextOverrides(storage),
  };
}

function writeKey(storage: RomLocalSettingsStorage | null, key: string, value: string): void {
  if (!storage) return;
  try {
    storage.setItem(key, value);
  } catch {
    // Storage can be full or blocked in private mode; preferences then stay in memory.
  }
}

export function writeRomPetMode(storage: RomLocalSettingsStorage | null, mode: RomPetMode): void {
  writeKey(storage, ROM_PET_MODE_STORAGE_KEY, mode);
}

export function writeRomVialVisual(
  storage: RomLocalSettingsStorage | null,
  visual: RomVialVisual,
): void {
  writeKey(storage, ROM_VIAL_VISUAL_STORAGE_KEY, visual);
}

export function writeProviderContextOverrides(
  storage: RomLocalSettingsStorage | null,
  overrides: RomProviderContextOverrides,
): void {
  writeKey(
    storage,
    ROM_PROVIDER_CONTEXT_OVERRIDES_STORAGE_KEY,
    JSON.stringify(parseProviderContextOverrides(overrides)),
  );
}

export function setProviderContextOverride(
  overrides: RomProviderContextOverrides,
  instanceId: string,
  windowTokens: number | null,
): RomProviderContextOverrides {
  const key = instanceId.trim();
  const next: Record<string, number> = { ...overrides };
  if (key !== "") delete next[key];
  if (key === "" || windowTokens === null || !isValidContextWindowOverride(windowTokens)) {
    return next;
  }
  next[key] = windowTokens;
  return next;
}

export interface RomLocalSettingsState extends RomLocalSettings {
  readonly setPetMode: (mode: RomPetMode) => void;
  readonly setVialVisual: (visual: RomVialVisual) => void;
  readonly setContextWindowOverride: (instanceId: string, windowTokens: number | null) => void;
  readonly reload: () => void;
}

export type RomLocalSettingsStore = StoreApi<RomLocalSettingsState>;

function defaultStorage(): RomLocalSettingsStorage | null {
  if (typeof window === "undefined") return null;
  try {
    const storage = window.localStorage;
    return typeof storage?.getItem === "function" && typeof storage?.setItem === "function"
      ? storage
      : null;
  } catch {
    return null;
  }
}

export function createRomLocalSettingsStore(
  storage: RomLocalSettingsStorage | null = defaultStorage(),
): RomLocalSettingsStore {
  return createStore<RomLocalSettingsState>()((set, get) => {
    const snapshot = readRomLocalSettings(storage);
    return {
      ...snapshot,
      setPetMode: (mode) => {
        writeRomPetMode(storage, mode);
        set({ petMode: mode });
      },
      setVialVisual: (visual) => {
        writeRomVialVisual(storage, visual);
        set({ vialVisual: visual });
      },
      setContextWindowOverride: (instanceId, windowTokens) => {
        const overrides = setProviderContextOverride(
          get().providerContextOverrides,
          instanceId,
          windowTokens,
        );
        writeProviderContextOverrides(storage, overrides);
        set({ providerContextOverrides: overrides });
      },
      reload: () => set(readRomLocalSettings(storage)),
    };
  });
}

let singletonStore: RomLocalSettingsStore | null = null;

export function romLocalSettingsStore(): RomLocalSettingsStore {
  if (singletonStore === null) {
    singletonStore = createRomLocalSettingsStore();
  }
  return singletonStore;
}

export function useRomLocalSettings(
  store: RomLocalSettingsStore = romLocalSettingsStore(),
): RomLocalSettingsState {
  return useSyncExternalStore(store.subscribe, store.getState, store.getState);
}
