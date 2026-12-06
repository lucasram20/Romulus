import { useSyncExternalStore } from "react";

import { romThemeStudioStore, type RomThemeStudioStore } from "../theme/themeStudioStore";

/**
 * Static Obsidian-Prism + custom backdrop layer for the theme studio.
 * Renders behind `#root` (`z-index: 0`, `pointer-events: none`) with zero
 * continuous animations, zero timers, and zero per-frame repaints:
 *   1. Atmospheric sapphire/cyan/indigo bottom horizon aura
 *   2. Static monospace alphanumeric glyph matrix with radial depth fade
 *   3. Frosted horizon ridge + static pinpoint starfield dots
 *   4. Optional user-uploaded pre-baked static image + dim & scrim veils
 */
export function RomulusBackdropLayer({
  store = romThemeStudioStore(),
}: {
  readonly store?: RomThemeStudioStore;
}) {
  const settings = useSyncExternalStore(
    store.subscribe,
    () => store.getState(),
    () => store.getState(),
  );
  const { ambientAura, glyphMatrix, backdrop } = settings;
  const hasCustomImage = backdrop.enabled && Boolean(backdrop.dataUrl);
  const hasAmbient = ambientAura !== "off" || glyphMatrix;

  if (!hasAmbient && !hasCustomImage) return null;

  return (
    <div aria-hidden="true" className="rom-backdrop-layer" data-rom-backdrop-layer="true">
      {glyphMatrix ? <div data-rom-glyph-layer="" /> : null}
      {ambientAura !== "off" ? <div data-rom-aura-layer={ambientAura} /> : null}
      {hasCustomImage && backdrop.dataUrl ? (
        <>
          <div
            data-rom-backdrop-image=""
            style={{
              backgroundImage: `url("${backdrop.dataUrl}")`,
              backgroundSize: backdrop.fit,
              opacity: backdrop.opacity,
            }}
          />
          <div data-rom-backdrop-dim="" style={{ opacity: backdrop.dimOverlay }} />
          <div data-rom-backdrop-scrim="" style={{ opacity: backdrop.contentScrim }} />
        </>
      ) : null}
    </div>
  );
}
