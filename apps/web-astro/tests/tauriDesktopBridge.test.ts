import { afterEach, describe, expect, test } from "bun:test";

import type {
  DesktopPreviewAnnotationVoiceEvent,
  DesktopPreviewPointerEvent,
  DesktopPreviewTabState,
} from "@t3tools/contracts";

import {
  createTauriDesktopBridge,
  installTauriDesktopBridge,
  TAURI_BRIDGE_COMMANDS,
  TAURI_BRIDGE_COMMAND_NAMES,
  TAURI_BRIDGE_EVENTS,
  type TauriBridgeDeps,
} from "~/bridge/tauriDesktopBridge";

const flush = (): Promise<void> =>
  new Promise((resolve) => {
    setTimeout(resolve, 0);
  });

function windowBridge(): unknown {
  return (globalThis as { window?: { desktopBridge?: unknown } }).window?.desktopBridge;
}

interface RecordedInvoke {
  readonly command: string;
  readonly args: Record<string, unknown> | undefined;
}

interface RegisteredListener {
  readonly event: string;
  emit(payload: unknown): void;
}

const REPLIES: Record<string, unknown> = {
  [TAURI_BRIDGE_COMMANDS.environments.getLocalBootstraps]: [],
  [TAURI_BRIDGE_COMMANDS.environments.getLocalEnabled]: true,
  [TAURI_BRIDGE_COMMANDS.window.getFullscreenState]: true,
  [TAURI_BRIDGE_COMMANDS.window.getZoomFactor]: 1.25,
  [TAURI_BRIDGE_COMMANDS.audio.restartService]: true,
  [TAURI_BRIDGE_COMMANDS.shell.openExternal]: true,
};

function createDeps(): {
  readonly deps: TauriBridgeDeps;
  readonly invokes: Array<RecordedInvoke>;
  readonly listeners: Array<RegisteredListener>;
  readonly unlistens: Array<string>;
} {
  const invokes: Array<RecordedInvoke> = [];
  const listeners: Array<RegisteredListener> = [];
  const unlistens: Array<string> = [];
  const deps: TauriBridgeDeps = {
    async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
      invokes.push({ command, args: args === undefined ? undefined : { ...args } });
      return (REPLIES[command] ?? null) as T;
    },
    listen<T>(
      event: string,
      handler: (event: { readonly payload: T }) => void,
    ): Promise<() => void> {
      let active = true;
      listeners.push({
        event,
        emit: (payload) => {
          if (active) handler({ payload: payload as T });
        },
      });
      return Promise.resolve(() => {
        active = false;
        unlistens.push(event);
      });
    },
  };
  return { deps, invokes, listeners, unlistens };
}

function makeTabState(): DesktopPreviewTabState {
  return {
    tabId: "tab-1",
    webContentsId: 42,
    navStatus: { kind: "Idle" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    viewerSize: null,
    updatedAt: "2026-01-01T00:00:00.000Z",
  };
}

afterEach(() => {
  delete (globalThis as { window?: unknown }).window;
});

describe("TAURI_BRIDGE_COMMANDS manifest", () => {
  test("command names are unique and frozen", () => {
    expect(Object.isFrozen(TAURI_BRIDGE_COMMAND_NAMES)).toBe(true);
    expect(new Set(TAURI_BRIDGE_COMMAND_NAMES).size).toBe(TAURI_BRIDGE_COMMAND_NAMES.length);
  });

  test("covers the audio and shell command groups", () => {
    expect(TAURI_BRIDGE_COMMANDS.audio.restartService).toBe("desktop_restart_audio_service");
    expect(TAURI_BRIDGE_COMMANDS.shell.openExternal).toBe("desktop_open_external");
    expect(TAURI_BRIDGE_COMMAND_NAMES).toContain(TAURI_BRIDGE_COMMANDS.audio.restartService);
    expect(TAURI_BRIDGE_COMMAND_NAMES).toContain(TAURI_BRIDGE_COMMANDS.shell.openExternal);
  });

  test("exposes the set-theme and preview bounds commands", () => {
    expect(TAURI_BRIDGE_COMMANDS.window.setTheme).toBe("desktop_set_theme");
    expect(TAURI_BRIDGE_COMMANDS.preview.setBounds).toBe("preview_set_bounds");
  });
});

describe("createTauriDesktopBridge invoke wiring", () => {
  test("routes commands with cleaned arguments", async () => {
    const { deps, invokes } = createDeps();
    const bridge = createTauriDesktopBridge(deps);

    await bridge.preview.navigate("tab-1", "https://example.test/docs");
    await bridge.openExternal("https://example.test");
    await bridge.restartAudioService?.();
    await bridge.setTheme("dark");
    await bridge.setNotificationBadge({ count: 3, image: null });

    expect(invokes.map((call) => call.command)).toEqual([
      TAURI_BRIDGE_COMMANDS.preview.navigate,
      TAURI_BRIDGE_COMMANDS.shell.openExternal,
      TAURI_BRIDGE_COMMANDS.audio.restartService,
      TAURI_BRIDGE_COMMANDS.window.setTheme,
      TAURI_BRIDGE_COMMANDS.notifications.setBadge,
    ]);
    expect(invokes[0]?.args).toEqual({ tabId: "tab-1", url: "https://example.test/docs" });
    expect(invokes[3]?.args).toEqual({ theme: "dark" });
    expect(invokes[4]?.args).toEqual({ count: 3, image: null });
  });

  test("setTheme does not reuse the reveal-window command", async () => {
    const { deps, invokes } = createDeps();
    const bridge = createTauriDesktopBridge(deps);
    await bridge.setTheme("light");
    expect(invokes[0]?.command).toBe("desktop_set_theme");
    expect(invokes[0]?.command).not.toBe(TAURI_BRIDGE_COMMANDS.window.reveal);
  });

  test("drops undefined optional arguments", async () => {
    const { deps, invokes } = createDeps();
    const bridge = createTauriDesktopBridge(deps);
    await bridge.setUpdateChannel("nightly", undefined);
    await bridge.setConnectionCatalog("catalog");
    expect(invokes[0]?.args).toEqual({ channel: "nightly" });
    expect(invokes[1]?.args).toEqual({ catalog: "catalog" });
  });

  test("returns the values Rust resolves", async () => {
    const { deps } = createDeps();
    const bridge = createTauriDesktopBridge(deps);
    expect(await bridge.restartAudioService?.()).toBe(true);
    expect(await bridge.openExternal("https://example.test")).toBe(true);
  });
});

describe("subscription wiring", () => {
  test("delivers payloads and stops after unsubscribe", async () => {
    const { deps, listeners, unlistens } = createDeps();
    const bridge = createTauriDesktopBridge(deps);
    const actions: Array<string> = [];

    const off = bridge.onMenuAction((action) => actions.push(action));
    const menuListener = listeners.find((entry) => entry.event === TAURI_BRIDGE_EVENTS.menuAction);
    expect(menuListener).toBeDefined();

    menuListener?.emit("toggle-sidebar");
    expect(actions).toEqual(["toggle-sidebar"]);

    off();
    await flush();
    expect(unlistens).toEqual([TAURI_BRIDGE_EVENTS.menuAction]);
    menuListener?.emit("ignored");
    expect(actions).toEqual(["toggle-sidebar"]);
  });

  test("unsubscribing before registration resolves never delivers", async () => {
    let resolveListen: ((dispose: () => void) => void) | undefined;
    const deferred = new Promise<() => void>((resolve) => {
      resolveListen = resolve;
    });
    let unlistenCalls = 0;
    const deps: TauriBridgeDeps = {
      async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
        void command;
        void args;
        return null as T;
      },
      listen<T>(
        event: string,
        handler: (event: { readonly payload: T }) => void,
      ): Promise<() => void> {
        void event;
        void handler;
        return deferred;
      },
    };

    const bridge = createTauriDesktopBridge(deps);
    const events: Array<string> = [];
    const off = bridge.onMenuAction((action) => events.push(action));
    off();
    resolveListen?.(() => {
      unlistenCalls += 1;
    });
    await flush();

    expect(unlistenCalls).toBe(1);
    expect(events).toEqual([]);
  });

  test("onStateChange unwraps the two-argument { tabId, state } payload", () => {
    const { deps, listeners } = createDeps();
    const bridge = createTauriDesktopBridge(deps);
    const received: Array<[string, DesktopPreviewTabState]> = [];

    const off = bridge.preview.onStateChange((tabId, state) => received.push([tabId, state]));
    const stateListener = listeners.find(
      (entry) => entry.event === TAURI_BRIDGE_EVENTS.preview.stateChange,
    );
    const state = makeTabState();
    stateListener?.emit({ tabId: "tab-9", state });

    expect(received.length).toBe(1);
    expect(received[0]?.[0]).toBe("tab-9");
    expect(received[0]?.[1]).toBe(state);
    off();
  });

  test("preview.annotationVoice.onEvent unwraps the two-argument { tabId, event } payload", () => {
    const { deps, listeners } = createDeps();
    const bridge = createTauriDesktopBridge(deps);
    const received: Array<[string, DesktopPreviewAnnotationVoiceEvent]> = [];

    const voiceEvent: DesktopPreviewAnnotationVoiceEvent = {
      sessionId: "session-1",
      text: "hello world",
      cursor: 5,
      action: "sync",
    };
    const off = bridge.preview.annotationVoice.onEvent((tabId, event) =>
      received.push([tabId, event]),
    );
    const voiceListener = listeners.find(
      (entry) => entry.event === TAURI_BRIDGE_EVENTS.preview.annotationVoiceEvent,
    );
    voiceListener?.emit({ tabId: "tab-7", event: voiceEvent });

    expect(received.length).toBe(1);
    expect(received[0]?.[0]).toBe("tab-7");
    expect(received[0]?.[1]).toBe(voiceEvent);
    off();
  });

  test("single-payload events pass through unchanged", () => {
    const { deps, listeners } = createDeps();
    const bridge = createTauriDesktopBridge(deps);
    const received: Array<DesktopPreviewPointerEvent> = [];

    const off = bridge.preview.onPointerEvent((event) => received.push(event));
    const payload: DesktopPreviewPointerEvent = {
      tabId: "tab-3",
      phase: "move",
      x: 1,
      y: 2,
      sequence: 7,
      createdAt: "2026-01-01T00:00:00.000Z",
    };
    const pointerListener = listeners.find(
      (entry) => entry.event === TAURI_BRIDGE_EVENTS.preview.pointerEvent,
    );
    pointerListener?.emit(payload);

    expect(received.length).toBe(1);
    expect(received[0]).toBe(payload);
    off();
  });
});

describe("warmup caches", () => {
  test("fills the synchronous getters from Rust", async () => {
    const { deps, invokes } = createDeps();
    const bridge = createTauriDesktopBridge(deps);

    expect(bridge.getWindowFullscreenState()).toBe(false);
    expect(bridge.getWindowZoomFactor()).toBe(1);
    await bridge.warmup();

    expect(bridge.getWindowFullscreenState()).toBe(true);
    expect(bridge.getWindowZoomFactor()).toBe(1.25);
    expect(bridge.getLocalEnvironmentEnabled()).toBe(true);
    expect(bridge.getLocalEnvironmentBootstraps()).toEqual([]);
    expect(invokes.map((call) => call.command)).toEqual([
      TAURI_BRIDGE_COMMANDS.environments.getLocalBootstraps,
      TAURI_BRIDGE_COMMANDS.environments.getLocalEnabled,
      TAURI_BRIDGE_COMMANDS.window.getFullscreenState,
      TAURI_BRIDGE_COMMANDS.window.getZoomFactor,
    ]);
  });
});

describe("installTauriDesktopBridge", () => {
  test("installs the bridge on the window and warms it up inside Tauri", async () => {
    (globalThis as { window?: unknown }).window = { __TAURI_INTERNALS__: {} };
    const { deps, invokes } = createDeps();

    const installed = installTauriDesktopBridge(deps);
    expect(installed).not.toBeNull();
    expect(windowBridge()).toBe(installed);

    await flush();
    expect(invokes.map((call) => call.command)).toEqual([
      TAURI_BRIDGE_COMMANDS.environments.getLocalBootstraps,
      TAURI_BRIDGE_COMMANDS.environments.getLocalEnabled,
      TAURI_BRIDGE_COMMANDS.window.getFullscreenState,
      TAURI_BRIDGE_COMMANDS.window.getZoomFactor,
    ]);
    expect(installTauriDesktopBridge(deps)).toBe(installed);
  });

  test("returns null outside Tauri and never overwrites a foreign bridge", () => {
    (globalThis as { window?: unknown }).window = {};
    expect(installTauriDesktopBridge()).toBeNull();
    expect(windowBridge()).toBeUndefined();

    const foreign = { openExternal: () => undefined };
    (globalThis as { window?: unknown }).window = { desktopBridge: foreign };
    expect(installTauriDesktopBridge()).toBeNull();
    expect(windowBridge()).toBe(foreign);
  });
});
