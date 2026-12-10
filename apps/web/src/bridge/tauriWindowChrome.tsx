import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

import { isTauriRuntime } from "./environment";
import { TAURI_BRIDGE_COMMANDS } from "./tauriDesktopBridge";

// Keep this helper local so `bootstrap.ts` stays decoupled from app modules before
// `installTauriDesktopBridge()` installs `window.desktopBridge`.
function isWindowsPlatform(platform: string): boolean {
  return /^win(dows)?/i.test(platform);
}

const TAURI_WINDOWS_TITLEBAR_HEIGHT = 40;
const TAURI_WINDOWS_CONTROLS_WIDTH = 138;
const TAURI_WINDOWS_DRAG_THRESHOLD_PX = 3;
const TAURI_WCO_CLASS_NAME = "tauri-wco";
const TAURI_RUNTIME_CLASS_NAME = "tauri-runtime";

const NO_DRAG_SELECTOR = [
  "button",
  "a",
  "input",
  "textarea",
  "select",
  "option",
  "label",
  "summary",
  "[role='button']",
  "[role='checkbox']",
  "[role='combobox']",
  "[role='menuitem']",
  "[role='menuitemcheckbox']",
  "[role='menuitemradio']",
  "[role='slider']",
  "[role='switch']",
  "[role='tab']",
  "[contenteditable='true']",
  "[data-drag-region-clipped-no-drag]",
  "[data-tauri-no-drag]",
  "[data-tauri-window-controls]",
  ".no-drag",
].join(", ");

interface WindowControlsOverlayPolyfill {
  readonly visible: boolean;
  getTitlebarAreaRect(): DOMRect;
  addEventListener(type: string, listener: EventListener): void;
  removeEventListener(type: string, listener: EventListener): void;
}

let chromeRuntimeInstalled = false;

function resolveEventElement(target: EventTarget | null): Element | null {
  if (target instanceof Element) return target;
  if (target instanceof Node) return target.parentElement;
  return null;
}

function findDragRegionAncestor(target: EventTarget | null): Element | null {
  const element = resolveEventElement(target);
  if (element === null) return null;
  return element.closest(".drag-region, [data-tauri-drag-region]");
}

function isNoDragTarget(target: EventTarget | null, dragRegion: Element | null): boolean {
  const element = resolveEventElement(target);
  if (element === null) return true;
  if (element.closest(NO_DRAG_SELECTOR) !== null) return true;
  if (typeof window !== "undefined" && dragRegion !== null) {
    let cursor: Element | null = element;
    while (cursor !== null && cursor !== dragRegion) {
      const appRegion = window
        .getComputedStyle(cursor)
        .getPropertyValue("-webkit-app-region")
        .trim();
      if (appRegion === "no-drag") return true;
      cursor = cursor.parentElement;
    }
  }
  return false;
}

function isDraggableTitlebarMouseDown(event: MouseEvent, isWindows: boolean): boolean {
  const dragRegion = findDragRegionAncestor(event.target);
  const inTopStrip =
    isWindows && event.clientY >= 0 && event.clientY < TAURI_WINDOWS_TITLEBAR_HEIGHT;
  if (dragRegion === null && !inTopStrip) return false;
  return !isNoDragTarget(event.target, dragRegion);
}

function invokeNativeWindowDrag(anchorRatioX: number, offsetY: number): void {
  void tauriInvoke(TAURI_BRIDGE_COMMANDS.window.startDrag, {
    anchorRatioX,
    offsetY,
  }).catch(() =>
    getCurrentWindow()
      .startDragging()
      .catch(() => undefined),
  );
}

function installWindowsControlsOverlayPolyfill(): void {
  if (typeof window === "undefined" || typeof navigator === "undefined") return;
  if (!isWindowsPlatform(navigator.platform)) return;

  document.documentElement.classList.add(TAURI_WCO_CLASS_NAME);

  const nav = navigator as Navigator & {
    windowControlsOverlay?: WindowControlsOverlayPolyfill;
  };
  if (nav.windowControlsOverlay?.visible) return;

  const listeners = new Set<EventListener>();
  const overlay: WindowControlsOverlayPolyfill = {
    visible: true,
    getTitlebarAreaRect: () =>
      new DOMRect(
        0,
        0,
        Math.max(0, window.innerWidth - TAURI_WINDOWS_CONTROLS_WIDTH),
        TAURI_WINDOWS_TITLEBAR_HEIGHT,
      ),
    addEventListener: (type, listener) => {
      if (type === "geometrychange") listeners.add(listener);
    },
    removeEventListener: (type, listener) => {
      if (type === "geometrychange") listeners.delete(listener);
    },
  };

  try {
    Object.defineProperty(navigator, "windowControlsOverlay", {
      configurable: true,
      enumerable: true,
      get: () => overlay,
    });
  } catch {
    // Non-configurable navigator property in some test harnesses; CSS `.tauri-wco` still applies.
  }

  window.addEventListener("resize", () => {
    const event = new Event("geometrychange");
    for (const listener of listeners) {
      listener(event);
    }
  });
}

function installTauriWindowDragHandler(): void {
  if (typeof document === "undefined" || typeof window === "undefined") return;

  document.documentElement.classList.add(TAURI_RUNTIME_CLASS_NAME);
  const isWindows = typeof navigator !== "undefined" && isWindowsPlatform(navigator.platform);
  let cancelPendingDrag: (() => void) | null = null;

  // Use capture-phase `mousedown` on draggable titlebar areas so native Win32/macOS/Linux
  // dragging works reliably across multi-monitor and maximized states without affecting the
  // Obsidian-Prism backdrop or interactive titlebar controls.
  document.addEventListener(
    "mousedown",
    (event) => {
      cancelPendingDrag?.();
      cancelPendingDrag = null;

      if (event.button !== 0 || event.buttons !== 1) return;
      if (!isDraggableTitlebarMouseDown(event, isWindows)) return;

      event.preventDefault();
      if (event.detail === 2) {
        void getCurrentWindow()
          .toggleMaximize()
          .catch(() => undefined);
        return;
      }

      if (!isWindows) {
        void getCurrentWindow()
          .startDragging()
          .catch(() => undefined);
        return;
      }

      // On Windows, wait for a 3px drag movement before handing off to Win32's native caption
      // move loop (`desktop_start_window_drag`) so double-click maximize/restore stays crisp
      // and tearing off a maximized window onto another monitor pins cleanly under the cursor.
      const startX = event.clientX;
      const startY = event.clientY;
      const anchorRatioX = startX / Math.max(1, window.innerWidth);
      const offsetY = startY;

      function cleanup(): void {
        window.removeEventListener("mousemove", handleMove, true);
        window.removeEventListener("mouseup", cleanup, true);
        window.removeEventListener("blur", cleanup);
        window.removeEventListener("keydown", cleanup, true);
        if (cancelPendingDrag === cleanup) {
          cancelPendingDrag = null;
        }
      }

      function handleMove(moveEvent: MouseEvent): void {
        if ((moveEvent.buttons & 1) === 0) {
          cleanup();
          return;
        }
        const distance = Math.hypot(moveEvent.clientX - startX, moveEvent.clientY - startY);
        if (distance < TAURI_WINDOWS_DRAG_THRESHOLD_PX) return;
        cleanup();
        invokeNativeWindowDrag(anchorRatioX, offsetY);
      }

      cancelPendingDrag = cleanup;
      window.addEventListener("mousemove", handleMove, true);
      window.addEventListener("mouseup", cleanup, true);
      window.addEventListener("blur", cleanup);
      window.addEventListener("keydown", cleanup, true);
    },
    true,
  );
}

/**
 * Installs Tauri v2 desktop window chrome parity before `./main` runs:
 * - Polyfills `navigator.windowControlsOverlay` and applies `.tauri-wco` on Windows so the
 *   0.1.15 integrated 40px borderless titlebar geometry and right caption inset match Electron.
 * - Wires `.drag-region` and top-strip dragging / double-click maximize to native Tauri commands.
 */
export function installTauriWindowChromeRuntime(): void {
  if (chromeRuntimeInstalled || !isTauriRuntime()) return;
  chromeRuntimeInstalled = true;
  installWindowsControlsOverlayPolyfill();
  installTauriWindowDragHandler();
}

/**
 * Windows 11 native-matching frameless window caption controls (Minimize, Maximize/Restore, Close)
 * aligned to the 40px × 138px Window Controls Overlay inset reserved by `.tauri-wco`.
 */
export function TauriWindowControlsOverlay() {
  const isWindowsTauri =
    typeof navigator !== "undefined" && isTauriRuntime() && isWindowsPlatform(navigator.platform);
  const [maximized, setMaximized] = useState(false);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- subscribes to native Tauri window resize events to sync maximized state
  useEffect(() => {
    if (!isWindowsTauri) return;
    const win = getCurrentWindow();
    let disposed = false;
    const syncMaximized = () => {
      void win
        .isMaximized()
        .then((next) => {
          if (!disposed) setMaximized(next);
        })
        .catch(() => undefined);
    };
    syncMaximized();
    let unlistenResize: (() => void) | null = null;
    void win
      .onResized(() => {
        syncMaximized();
      })
      .then((unlisten) => {
        if (disposed) {
          unlisten();
        } else {
          unlistenResize = unlisten;
        }
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      unlistenResize?.();
    };
  }, [isWindowsTauri]);

  if (!isWindowsTauri) return null;

  const handleMinimize = () => {
    void getCurrentWindow()
      .minimize()
      .catch(() => undefined);
  };

  const handleToggleMaximize = () => {
    const win = getCurrentWindow();
    void win
      .toggleMaximize()
      .then(() => win.isMaximized())
      .then((next) => setMaximized(next))
      .catch(() => undefined);
  };

  const handleClose = () => {
    void getCurrentWindow()
      .close()
      .catch(() => undefined);
  };

  return (
    <div
      data-tauri-window-controls
      data-tauri-no-drag
      className="fixed top-0 right-0 z-[9999] flex h-[40px] w-[138px] select-none items-stretch"
    >
      <button
        type="button"
        // oxlint-disable-next-line t3code/no-untranslated-copy -- native Windows caption control aria-label
        aria-label="Minimize window"
        onClick={handleMinimize}
        className="flex h-full w-[46px] items-center justify-center text-foreground/80 transition-colors hover:bg-foreground/10 hover:text-foreground active:bg-foreground/15"
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0 5h10" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
      <button
        type="button"
        // oxlint-disable-next-line t3code/no-untranslated-copy -- native Windows caption control aria-label
        aria-label={maximized ? "Restore window" : "Maximize window"}
        onClick={handleToggleMaximize}
        className="flex h-full w-[46px] items-center justify-center text-foreground/80 transition-colors hover:bg-foreground/10 hover:text-foreground active:bg-foreground/15"
      >
        {maximized ? (
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
            <path d="M2.5 2.5V0.5H9.5V7.5H7.5" stroke="currentColor" strokeWidth="1" />
            <rect x="0.5" y="2.5" width="7" height="7" stroke="currentColor" strokeWidth="1" />
          </svg>
        ) : (
          <svg width="10" height="10" viewBox="0 0 10 10" fill="none" aria-hidden="true">
            <rect x="0.5" y="0.5" width="9" height="9" stroke="currentColor" strokeWidth="1" />
          </svg>
        )}
      </button>
      <button
        type="button"
        // oxlint-disable-next-line t3code/no-untranslated-copy -- native Windows caption control aria-label
        aria-label="Close window"
        onClick={handleClose}
        className="flex h-full w-[46px] items-center justify-center text-foreground/80 transition-colors hover:bg-destructive hover:text-white active:bg-destructive/80 active:text-white"
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
    </div>
  );
}
