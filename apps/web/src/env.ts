import { isDesktop } from "./bridge/environment";

// Tauri injects `__TAURI_INTERNALS__` before any page script runs and bootstrap installs
// `window.desktopBridge` before `./main` loads, so module-load detection is reliable.
export const isElectron = isDesktop();
