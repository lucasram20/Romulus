import { createStore, type StoreApi } from "zustand/vanilla";

import type { DesktopBridge, DesktopTheme } from "@t3tools/contracts";

/** Theme controller: `light` / `dark` / `system`, mirrored onto the document
 * element, persisted in `localStorage`, and reported to the desktop shell.
 * Pure state flips; nothing repaints on a timer. */

export type ThemeChoice = DesktopTheme;

export const THEME_STORAGE_KEY = "rom-theme";

export const THEME_CHOICES: ReadonlyArray<ThemeChoice> = ["light", "dark", "system"];

export interface ThemeState {
  readonly choice: ThemeChoice;
  /** The resolved scheme currently applied to the document. */
  readonly resolved: "light" | "dark";
}

export interface ThemeActions {
  setTheme: (choice: ThemeChoice) => void;
}

export type ThemeStore = StoreApi<ThemeState & ThemeActions>;

export function isThemeChoice(value: string): value is ThemeChoice {
  return (THEME_CHOICES as ReadonlyArray<string>).includes(value);
}

export function readStoredTheme(storage: { getItem(key: string): string | null }): ThemeChoice {
  const stored = storage.getItem(THEME_STORAGE_KEY);
  return stored !== null && isThemeChoice(stored) ? stored : "system";
}

/** Resolves `system` against the media query; light is the default. */
export function resolveTheme(choice: ThemeChoice, systemPrefersDark: boolean): "light" | "dark" {
  if (choice === "system") return systemPrefersDark ? "dark" : "light";
  return choice;
}

export interface ThemeControllerOptions {
  readonly storage?: {
    getItem(key: string): string | null;
    setItem(key: string, value: string): void;
  };
  readonly bridge?: DesktopBridge | null;
  /** Test seam: the document element the scheme applies to. */
  readonly documentElement?: {
    classList: { toggle(name: string, value: boolean): void };
    dataset: Record<string, string | undefined>;
    style: { setProperty(name: string, value: string): void };
  };
  /** Test seam: subscribe to system scheme changes; returns an unsubscriber. */
  readonly onSystemChange?: (listener: () => void) => () => void;
  /** Test seam: whether the system currently prefers dark. */
  readonly systemPrefersDark?: boolean;
}

function systemMediaPrefersDark(): boolean {
  return typeof matchMedia !== "undefined" && matchMedia("(prefers-color-scheme: dark)").matches;
}

function defaultStorage(): ThemeControllerOptions["storage"] {
  if (typeof localStorage === "undefined") return undefined;
  return localStorage;
}

function defaultDocumentElement(): ThemeControllerOptions["documentElement"] {
  if (typeof document === "undefined") return undefined;
  return document.documentElement;
}

function defaultSystemChangeSubscription(listener: () => void): () => void {
  if (typeof matchMedia === "undefined") return () => undefined;
  const media = matchMedia("(prefers-color-scheme: dark)");
  media.addEventListener("change", listener);
  return () => media.removeEventListener("change", listener);
}

/**
 * Creates the theme store and applies the resolved scheme immediately, so a
 * controller created after the pre-paint boot script keeps paint consistent.
 */
export function createThemeController(options: ThemeControllerOptions = {}): ThemeStore {
  const storage = options.storage ?? defaultStorage();
  const element = options.documentElement ?? defaultDocumentElement();

  const apply = (choice: ThemeChoice): "light" | "dark" => {
    const resolved = resolveTheme(choice, readsSystemNow());
    element?.classList.toggle("dark", resolved === "dark");
    if (element) {
      element.dataset.theme = resolved;
      element.style.setProperty("color-scheme", resolved);
    }
    void options.bridge?.setTheme(choice).catch(() => undefined);
    return resolved;
  };

  const store = createStore<ThemeState & ThemeActions>()((set) => ({
    choice: "system",
    resolved: "light",
    setTheme: (choice) => {
      const resolved = apply(choice);
      set({ choice, resolved });
      storage?.setItem(THEME_STORAGE_KEY, choice);
    },
  }));

  const initialChoice = storage ? readStoredTheme(storage) : "system";
  const initialResolved = apply(initialChoice);
  store.setState({ choice: initialChoice, resolved: initialResolved });

  const subscribeSystemChange = options.onSystemChange ?? defaultSystemChangeSubscription;
  subscribeSystemChange(() => {
    if (store.getState().choice !== "system") return;
    // Re-resolve against the live media query and re-apply to the document,
    // so an OS light/dark switch repaints without a store consumer.
    const resolved = apply("system");
    store.setState({ resolved });
  });

  function readsSystemNow(): boolean {
    return options.systemPrefersDark ?? systemMediaPrefersDark();
  }

  return store;
}

let controller: ThemeStore | null = null;

/** The app's singleton theme controller, created lazily so SSR is safe. */
export function themeController(): ThemeStore {
  controller ??= createThemeController();
  return controller;
}
