import { useSyncExternalStore } from "react";

import { romThemeStudioStore, type RomThemeStudioStore } from "~/theme/themeStudioStore";

/**
 * Static backdrop layer for the theme studio: renders the user's baked
 * (downscaled + pre-blurred) image plus dim and scrim veils behind the app.
 * Mount once at the app root, e.g. inside `RomulusApp`. Every visual is a
 * static paint — no filters on full-screen DOM, no video, no repaint loop.
 */
export function RomulusBackdropLayer({
  store = romThemeStudioStore(),
}: {
  readonly store?: RomThemeStudioStore;
}) {
  const backdrop = useSyncExternalStore(
    store.subscribe,
    () => store.getState().backdrop,
    () => store.getState().backdrop,
  );

  if (!backdrop.enabled || !backdrop.dataUrl) return null;

  return (
    <div aria-hidden="true" className="pointer-events-none fixed inset-0 -z-10 overflow-hidden">
      <div
        data-rom-backdrop-image
        className="absolute inset-0 bg-center bg-no-repeat"
        style={{
          backgroundImage: `url("${backdrop.dataUrl}")`,
          backgroundSize: backdrop.fit,
          opacity: backdrop.opacity,
        }}
      />
      <div
        data-rom-backdrop-dim
        className="absolute inset-0 bg-black"
        style={{ opacity: backdrop.dimOverlay }}
      />
      <div
        data-rom-backdrop-scrim
        className="absolute inset-0"
        style={{ background: "oklch(0.03 0.01 285)", opacity: backdrop.contentScrim }}
      />
    </div>
  );
}
