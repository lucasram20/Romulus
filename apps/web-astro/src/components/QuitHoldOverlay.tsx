import { useSyncExternalStore } from "react";

import { useI18n } from "~/i18n/I18nProvider";

/**
 * Fullscreen hint shown while the user holds the quit shortcut. Mirrors the
 * Milestone 1 overlay: an external-store subscription to the desktop bridge's
 * `onQuitShortcut` event, rendered only while the hold is in progress.
 */

const HOLD_HINT_LINGER_MS = 1200;

export type QuitHintMode = "hold" | "double-click";

interface QuitHintState {
  visible: QuitHintMode | null;
}

let visibleMode: QuitHintMode | null = null;
let pressedMode: QuitHintMode = "hold";
let hideTimer: ReturnType<typeof setTimeout> | undefined;
const listeners = new Set<() => void>();
let stopBridge: (() => void) | null = null;

function setVisibleMode(next: QuitHintMode | null) {
  if (next === visibleMode) return;
  visibleMode = next;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1) {
    stopBridge =
      window.desktopBridge?.onQuitShortcut((hint) => {
        clearTimeout(hideTimer);
        if (hint.state === "down") {
          pressedMode = hint.mode;
          setVisibleMode(hint.mode);
          return;
        }
        if (pressedMode === "double-click") {
          setVisibleMode(null);
          return;
        }
        hideTimer = setTimeout(() => setVisibleMode(null), HOLD_HINT_LINGER_MS);
      }) ?? null;
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size > 0) return;
    clearTimeout(hideTimer);
    stopBridge?.();
    stopBridge = null;
    visibleMode = null;
  };
}

const readSnapshot = (): QuitHintState => ({ visible: visibleMode });

function isMacPlatform(platform: string): boolean {
  return /Mac|iPhone|iPad/i.test(platform);
}

export function QuitHoldOverlay() {
  const state = useSyncExternalStore(subscribe, readSnapshot, readSnapshot);
  const { t } = useI18n();
  if (state.visible === null) return null;

  const mac =
    typeof navigator === "undefined" ? false : isMacPlatform(navigator.platform ?? navigator.userAgent);
  const shortcut = mac ? "Cmd+Q" : "Ctrl+Q";
  const message =
    state.visible === "hold"
      ? `Hold ${shortcut} or press twice to quit`
      : `Press ${shortcut} again to quit`;

  return (
    <div role="status" className="pointer-events-none fixed inset-x-0 top-[22%] z-100 flex justify-center">
      <div className="bg-foreground text-background rounded-full px-8 py-4 text-2xl font-bold shadow-xl">
        {message}
      </div>
    </div>
  );
}

/** Test seam: resets the module-level subscription state. */
export function resetQuitHintForTests(): void {
  listeners.clear();
  stopBridge?.();
  stopBridge = null;
  visibleMode = null;
  clearTimeout(hideTimer);
}
