import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

import { isWindowsPlatform } from "~/lib/utils";

import { isTauriRuntime } from "./environment";

const TAURI_WINDOWS_TITLEBAR_HEIGHT = 40;
const TAURI_WINDOWS_CONTROLS_WIDTH = 138;
const TAURI_WCO_CLASS_NAME = "tauri-wco";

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
  "[role='menuitem']",
  "[role='menuitemcheckbox']",
  "[role='menuitemradio']",
  "[role='tab']",
  "[role='slider']",
  "[contenteditable='true']",
  "[data-drag-region-clipped-no-drag]",
  "[data-tauri-no-drag]",
  ".no-drag",
].join(", ");

interface WindowControlsOverlayPolyfill {
  readonly visible: boolean;
  getTitlebarAreaRect(): DOMRect;
  addEventListener(type: string, listener: EventListener): void;
  removeEventListener(type: string, listener: EventListener): void;
}

let chromeRuntimeInstalled = false;

function isNoDragTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return true;
  if (target.closest(NO_DRAG_SELECTOR) !== null) return true;
  if (typeof window !== "undefined") {
    const appRegion = window.getComputedStyle(target).getPropertyValue("-webkit-app-region").trim();
    if (appRegion === "no-drag") return true;
  }
  return false;
}

function isInsideDragRegion(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  return target.closest(".drag-region") !== null;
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
  if (typeof document === "undefined") return;

  document.addEventListener("pointerdown", (event) => {
    if (event.button !== 0 || event.buttons !== 1 || event.detail > 1) return;
    if (!isInsideDragRegion(event.target) || isNoDragTarget(event.target)) return;
    void getCurrentWindow()
      .startDragging()
      .catch(() => undefined);
  });

  document.addEventListener("dblclick", (event) => {
    if (event.button !== 0) return;
    if (!isInsideDragRegion(event.target) || isNoDragTarget(event.target)) return;
    void getCurrentWindow()
      .toggleMaximize()
      .catch(() => undefined);
  });
}

/**
 * Installs Tauri v2 desktop window chrome parity before `./main` runs:
 * - Polyfills `navigator.windowControlsOverlay` and applies `.tauri-wco` on Windows so the
 *   0.1.15 integrated 40px borderless titlebar geometry and right caption inset match Electron.
 * - Wires `.drag-region` left-drag and double-click maximize to `getCurrentWindow()`.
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
        aria-label="Minimize window"
        title="Minimize"
        onClick={handleMinimize}
        className="flex h-full w-[46px] items-center justify-center text-foreground/80 transition-colors hover:bg-foreground/10 hover:text-foreground active:bg-foreground/15"
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0 5h10" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
      <button
        type="button"
        aria-label={maximized ? "Restore window" : "Maximize window"}
        title={maximized ? "Restore" : "Maximize"}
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
        aria-label="Close window"
        title="Close"
        onClick={handleClose}
        className="flex h-full w-[46px] items-center justify-center text-foreground/80 transition-colors hover:bg-[#e81123] hover:text-white active:bg-[#f1707a] active:text-white"
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
    </div>
  );
}
