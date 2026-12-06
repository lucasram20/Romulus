import { installTauriDesktopBridge } from "./bridge/tauriDesktopBridge";
import { installTauriWindowChromeRuntime } from "./bridge/tauriWindowChrome";
import { showBootError } from "./lib/bootError";
import { chunkLoadState, handleChunkLoadErrors } from "./lib/chunkReloadGuard";

handleChunkLoadErrors();

const tauriBridge = installTauriDesktopBridge();
if (tauriBridge !== null) {
  installTauriWindowChromeRuntime();
}

// Warm up Tauri desktop bootstrap state (local rom-server URLs + bearer token) and keep
// shared dev chunks behind the React refresh preamble. Catch failures before React mounts.
export const boot = (tauriBridge ? tauriBridge.warmup().catch(() => undefined) : Promise.resolve())
  .then(() => import("./main"))
  .then(({ startup }) => startup)
  .catch((error: unknown) => {
    if (!chunkLoadState.reloadScheduled) {
      showBootError(error);
      void window.desktopBridge?.revealWindow().catch(() => undefined);
    }
  });
