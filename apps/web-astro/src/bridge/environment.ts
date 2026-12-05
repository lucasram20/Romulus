/**
 * Desktop runtime detection. The Tauri webview injects `__TAURI_INTERNALS__`
 * before any page script runs, and the bridge installs `window.desktopBridge`
 * synchronously, so module-load-time and call-time checks are both reliable.
 */
export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function isDesktop(): boolean {
  if (isTauriRuntime()) return true;
  return typeof window !== "undefined" && window.desktopBridge !== undefined;
}

/**
 * @deprecated Use `isDesktop()`. Kept as an alias so Milestone 1 Electron-era
 * call sites migrate to the Tauri-era name without a behavioral change.
 */
export function isElectron(): boolean {
  return isDesktop();
}
