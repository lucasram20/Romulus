import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const originalWindow = globalThis.window;

afterEach(() => {
  vi.resetModules();
  if (originalWindow === undefined) {
    delete (globalThis as { window?: unknown }).window;
  } else {
    (globalThis as { window?: unknown }).window = originalWindow;
  }
});

describe("Tauri desktop runtime detection", () => {
  it("reports isElectron as true when Tauri injects __TAURI_INTERNALS__ before desktopBridge", async () => {
    (globalThis as { window?: unknown }).window = { __TAURI_INTERNALS__: {} };
    const env = await import("../env");
    expect(env.isElectron).toBe(true);
  });

  it("reports isElectron as false in a plain browser without Tauri or desktopBridge", async () => {
    (globalThis as { window?: unknown }).window = {};
    const env = await import("../env");
    expect(env.isElectron).toBe(false);
  });
});
