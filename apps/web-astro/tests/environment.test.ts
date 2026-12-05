import { afterEach, describe, expect, test } from "bun:test";

import { isDesktop, isElectron, isTauriRuntime } from "~/bridge/environment";

type WindowPatch = { readonly __TAURI_INTERNALS__?: unknown; readonly desktopBridge?: unknown };

function setWindow(value: WindowPatch | undefined): void {
  const global = globalThis as { window?: unknown };
  if (value === undefined) delete global.window;
  else global.window = value;
}

afterEach(() => setWindow(undefined));

describe("desktop runtime detection", () => {
  test("no window is neither desktop nor electron", () => {
    setWindow(undefined);
    expect(isTauriRuntime()).toBe(false);
    expect(isDesktop()).toBe(false);
    expect(isElectron()).toBe(false);
  });

  test("a plain browser window is not desktop", () => {
    setWindow({});
    expect(isTauriRuntime()).toBe(false);
    expect(isDesktop()).toBe(false);
    expect(isElectron()).toBe(false);
  });

  test("Tauri internals mark the desktop runtime", () => {
    setWindow({ __TAURI_INTERNALS__: {} });
    expect(isTauriRuntime()).toBe(true);
    expect(isDesktop()).toBe(true);
    expect(isElectron()).toBe(true);
  });

  test("an installed bridge also marks the desktop runtime", () => {
    setWindow({ desktopBridge: {} });
    expect(isTauriRuntime()).toBe(false);
    expect(isDesktop()).toBe(true);
    expect(isElectron()).toBe(true);
  });
});
