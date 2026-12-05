import { describe, expect, test } from "bun:test";

import type { DesktopBridge } from "@t3tools/contracts";

import {
  THEME_CHOICES,
  THEME_STORAGE_KEY,
  createThemeController,
  isThemeChoice,
  readStoredTheme,
  resolveTheme,
  themeController,
} from "~/theme/themeStore";

/**
 * Theme controller: the pre-paint boot script and this controller must agree on
 * `rom-theme`, `dark` on the document element, `data-theme`, and `color-scheme`.
 * Flips are one-shot, so nothing repaints on a timer.
 */

class MemoryStorage {
  private readonly entries = new Map<string, string>();

  getItem(key: string): string | null {
    return this.entries.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.entries.set(key, value);
  }

  has(key: string): boolean {
    return this.entries.has(key);
  }
}

interface ObservedElement {
  readonly element: {
    classList: { toggle(name: string, value: boolean): void };
    dataset: Record<string, string | undefined>;
    style: { setProperty(name: string, value: string): void };
  };
  readonly toggles: Array<{ name: string; value: boolean }>;
  readonly dataset: Record<string, string | undefined>;
  readonly properties: Record<string, string>;
}

function observedElement(): ObservedElement {
  const toggles: Array<{ name: string; value: boolean }> = [];
  const dataset: Record<string, string | undefined> = {};
  const properties: Record<string, string> = {};
  return {
    element: {
      classList: {
        toggle: (name: string, value: boolean) => {
          toggles.push({ name, value });
        },
      },
      dataset,
      style: {
        setProperty: (name: string, value: string) => {
          properties[name] = value;
        },
      },
    },
    toggles,
    dataset,
    properties,
  };
}

function bridgeRecorder(): { bridge: DesktopBridge; calls: Array<string> } {
  const calls: Array<string> = [];
  const bridge = {
    setTheme: async (theme: string) => {
      calls.push(theme);
    },
  } as unknown as DesktopBridge;
  return { bridge, calls };
}

describe("theme vocabulary", () => {
  test("accepts exactly light, dark, and system", () => {
    expect(THEME_CHOICES).toEqual(["light", "dark", "system"]);
    expect(isThemeChoice("dark")).toBe(true);
    expect(isThemeChoice("system")).toBe(true);
    expect(isThemeChoice("sepia")).toBe(false);
    expect(isThemeChoice("")).toBe(false);
  });

  test("the storage key stays rom-theme", () => {
    expect(THEME_STORAGE_KEY).toBe("rom-theme");
  });

  test("reads a stored choice and falls back to system", () => {
    const storage = new MemoryStorage();
    expect(readStoredTheme(storage)).toBe("system");

    storage.setItem(THEME_STORAGE_KEY, "dark");
    expect(readStoredTheme(storage)).toBe("dark");

    storage.setItem(THEME_STORAGE_KEY, "neon");
    expect(readStoredTheme(storage)).toBe("system");
  });

  test("resolves system against the media query", () => {
    expect(resolveTheme("system", true)).toBe("dark");
    expect(resolveTheme("system", false)).toBe("light");
    expect(resolveTheme("light", true)).toBe("light");
    expect(resolveTheme("dark", false)).toBe("dark");
  });
});

describe("createThemeController", () => {
  test("applies the stored choice before first paint", () => {
    const storage = new MemoryStorage();
    storage.setItem(THEME_STORAGE_KEY, "dark");
    const observed = observedElement();

    const store = createThemeController({
      storage,
      documentElement: observed.element,
      systemPrefersDark: false,
      onSystemChange: () => () => undefined,
    });

    expect(store.getState().choice).toBe("dark");
    expect(store.getState().resolved).toBe("dark");
    expect(observed.dataset["theme"]).toBe("dark");
    expect(observed.properties["color-scheme"]).toBe("dark");
    expect(observed.toggles).toEqual([{ name: "dark", value: true }]);
  });

  test("a fresh store defaults to system and reports the resolved scheme", () => {
    const observed = observedElement();
    const store = createThemeController({
      storage: new MemoryStorage(),
      documentElement: observed.element,
      systemPrefersDark: true,
      onSystemChange: () => () => undefined,
    });

    expect(store.getState().choice).toBe("system");
    expect(store.getState().resolved).toBe("dark");
    expect(observed.properties["color-scheme"]).toBe("dark");
  });

  test("setTheme updates state, the document, and storage", () => {
    const storage = new MemoryStorage();
    const observed = observedElement();
    const store = createThemeController({
      storage,
      documentElement: observed.element,
      systemPrefersDark: true,
      onSystemChange: () => () => undefined,
    });

    store.getState().setTheme("light");

    expect(store.getState().choice).toBe("light");
    expect(store.getState().resolved).toBe("light");
    expect(observed.toggles.at(-1)).toEqual({ name: "dark", value: false });
    expect(observed.dataset["theme"]).toBe("light");
    expect(observed.properties["color-scheme"]).toBe("light");
    expect(storage.getItem(THEME_STORAGE_KEY)).toBe("light");
  });

  test("every change is reported to the desktop shell", () => {
    const { bridge, calls } = bridgeRecorder();
    const store = createThemeController({
      storage: new MemoryStorage(),
      documentElement: observedElement().element,
      systemPrefersDark: false,
      bridge,
      onSystemChange: () => () => undefined,
    });

    // The initial apply reports too, so the shell matches the first paint.
    expect(calls).toEqual(["system"]);
    store.getState().setTheme("dark");
    expect(calls).toEqual(["system", "dark"]);
  });

  test("a missing bridge and document are tolerated", () => {
    const store = createThemeController({
      storage: new MemoryStorage(),
      systemPrefersDark: false,
      bridge: null,
      onSystemChange: () => () => undefined,
    });
    store.getState().setTheme("dark");
    expect(store.getState().resolved).toBe("dark");
  });

  test("system changes only move a system choice", () => {
    let listener: (() => void) | null = null;
    const store = createThemeController({
      storage: new MemoryStorage(),
      documentElement: observedElement().element,
      systemPrefersDark: true,
      onSystemChange: (next) => {
        listener = next;
        return () => undefined;
      },
    });

    expect(store.getState().resolved).toBe("dark");
    const fire = listener as (() => void) | null;
    if (fire === null) throw new Error("no system listener was registered");
    fire();
    expect(store.getState().resolved).toBe("dark");

    store.getState().setTheme("light");
    fire();
    expect(store.getState().resolved).toBe("light");
  });

  test("broadcasters observe theme transitions", () => {
    const store = createThemeController({
      storage: new MemoryStorage(),
      documentElement: observedElement().element,
      systemPrefersDark: false,
      onSystemChange: () => () => undefined,
    });
    const seen: Array<string> = [];
    const unsubscribe = store.subscribe((state) => seen.push(state.choice));
    store.getState().setTheme("dark");
    store.getState().setTheme("system");
    unsubscribe();
    store.getState().setTheme("light");
    expect(seen).toEqual(["dark", "system"]);
  });
});

describe("themeController singleton", () => {
  test("is created lazily once and works without a DOM", () => {
    const first = themeController();
    expect(themeController()).toBe(first);
    // No localStorage, matchMedia, or document exists in a Bun test process.
    expect(first.getState().choice).toBe("system");
    expect(first.getState().resolved).toBe("light");
  });
});
