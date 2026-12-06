import { useEffect, useRef, useSyncExternalStore } from "react";

import type { RomAccentId } from "../theme/romThemePresets";
import { romThemeStudioStore, type RomThemeStudioStore } from "../theme/themeStudioStore";

const GLYPH_CHARSET = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const CELL_WIDTH = 10;
const CELL_HEIGHT = 17;
const MAX_DPR = 1.5;
const MAX_RIPPLES = 10;
const IDLE_FRAME_GAP_MS = 45;
const ACTIVE_SETTLE_MS = 1400;

interface RippleWave {
  x: number;
  y: number;
  birthMs: number;
  speed: number;
  maxRadius: number;
  strength: number;
  bandWidth: number;
}

interface BackdropWavePalette {
  readonly darkIdleRgb: readonly [number, number, number];
  readonly darkWavePrimary: readonly [number, number, number];
  readonly darkWaveSecondary: readonly [number, number, number];
  readonly darkBloom: string;
  readonly lightIdleRgb: readonly [number, number, number];
  readonly lightWavePrimary: readonly [number, number, number];
  readonly lightWaveSecondary: readonly [number, number, number];
  readonly lightBloom: string;
}

const BACKDROP_PALETTES: Readonly<Record<RomAccentId, BackdropWavePalette>> = {
  violet: {
    darkIdleRgb: [198, 214, 238],
    darkWavePrimary: [88, 178, 255],
    darkWaveSecondary: [168, 128, 255],
    darkBloom: "rgba(92, 166, 255, 0.13)",
    lightIdleRgb: [72, 92, 124],
    lightWavePrimary: [37, 99, 235],
    lightWaveSecondary: [124, 58, 237],
    lightBloom: "rgba(59, 130, 246, 0.1)",
  },
  cobalt: {
    darkIdleRgb: [192, 216, 240],
    darkWavePrimary: [76, 212, 255],
    darkWaveSecondary: [66, 133, 244],
    darkBloom: "rgba(56, 189, 248, 0.13)",
    lightIdleRgb: [68, 92, 122],
    lightWavePrimary: [2, 132, 199],
    lightWaveSecondary: [37, 99, 235],
    lightBloom: "rgba(14, 165, 233, 0.1)",
  },
  amber: {
    darkIdleRgb: [224, 212, 194],
    darkWavePrimary: [251, 191, 36],
    darkWaveSecondary: [244, 130, 74],
    darkBloom: "rgba(245, 158, 11, 0.12)",
    lightIdleRgb: [112, 92, 68],
    lightWavePrimary: [217, 119, 6],
    lightWaveSecondary: [234, 88, 12],
    lightBloom: "rgba(217, 119, 6, 0.09)",
  },
  emerald: {
    darkIdleRgb: [194, 224, 214],
    darkWavePrimary: [52, 211, 153],
    darkWaveSecondary: [45, 212, 191],
    darkBloom: "rgba(16, 185, 129, 0.12)",
    lightIdleRgb: [64, 102, 92],
    lightWavePrimary: [5, 150, 105],
    lightWaveSecondary: [13, 148, 136],
    lightBloom: "rgba(16, 185, 129, 0.09)",
  },
  mono: {
    darkIdleRgb: [204, 213, 225],
    darkWavePrimary: [241, 245, 249],
    darkWaveSecondary: [148, 163, 184],
    darkBloom: "rgba(203, 213, 225, 0.09)",
    lightIdleRgb: [82, 94, 110],
    lightWavePrimary: [51, 65, 85],
    lightWaveSecondary: [100, 116, 139],
    lightBloom: "rgba(100, 116, 139, 0.08)",
  },
};

function resolveBackdropWavePalette(accent: RomAccentId): BackdropWavePalette {
  return BACKDROP_PALETTES[accent] ?? BACKDROP_PALETTES.violet;
}

function mixChannel(a: number, b: number, t: number): number {
  return Math.round(a + (b - a) * t);
}

/** Deterministic fast hash for per-cell glyph selection and subtle ambient twinkle. */
function cellHash(col: number, row: number): number {
  let h = (col * 374_761_393 + row * 668_265_263) ^ 0x5bf0_3635;
  h = Math.imul(h ^ (h >>> 13), 1_274_126_177);
  return (h ^ (h >>> 16)) >>> 0;
}

/** Smooth 2D atmospheric cloud factor in `[0, 1]` using low-frequency wave harmonics. */
function cloudField(x: number, y: number, timeSec: number): number {
  const sx = x * 0.0046;
  const sy = y * 0.0052;
  const v1 = Math.sin(sx + timeSec * 0.24) * Math.cos(sy - timeSec * 0.18);
  const v2 = Math.sin(sx * 1.9 - sy * 1.4 + timeSec * 0.31) * 0.55;
  const v3 = Math.cos(sx * 0.7 + sy * 2.1 - timeSec * 0.15) * 0.35;
  return Math.max(0, Math.min(1, 0.54 + (v1 + v2 + v3) * 0.34));
}

function InteractiveGlyphWaveCanvas({ store }: { readonly store: RomThemeStudioStore }) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- drives imperative 2D canvas glyph wavefield and window pointer/visibility listeners
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || typeof window === "undefined") return;

    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const reducedMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches ?? false;

    let rafId = 0;
    let disposed = false;
    let width = 0;
    let height = 0;
    let dpr = 1;
    let cols = 0;
    let rows = 0;
    let glyphIndices = new Uint8Array(0);
    let cellEnergy = new Float32Array(0);

    const ripples: RippleWave[] = [];
    let pointerX = -9999;
    let pointerY = -9999;
    let smoothPtrX = -9999;
    let smoothPtrY = -9999;
    let pointerActive = false;
    let pointerStrength = 0;
    let lastSpawnX = -9999;
    let lastSpawnY = -9999;
    let lastInteractionMs = 0;
    let lastDrawMs = 0;
    let windowFocused = typeof document !== "undefined" ? document.hasFocus() : true;

    const rebuildGrid = () => {
      width = Math.max(1, window.innerWidth);
      height = Math.max(1, window.innerHeight);
      dpr = Math.min(window.devicePixelRatio || 1, MAX_DPR);
      canvas.width = Math.ceil(width * dpr);
      canvas.height = Math.ceil(height * dpr);

      cols = Math.ceil(width / CELL_WIDTH) + 1;
      rows = Math.ceil(height / CELL_HEIGHT) + 1;
      const total = cols * rows;
      glyphIndices = new Uint8Array(total);
      cellEnergy = new Float32Array(total);
      for (let r = 0; r < rows; r += 1) {
        for (let c = 0; c < cols; c += 1) {
          glyphIndices[r * cols + c] = cellHash(c, r) % GLYPH_CHARSET.length;
        }
      }
    };

    const spawnRipple = (
      x: number,
      y: number,
      strength: number,
      maxRadius: number,
      speed: number,
    ) => {
      if (reducedMotion) return;
      if (ripples.length >= MAX_RIPPLES) {
        ripples.shift();
      }
      ripples.push({
        x,
        y,
        birthMs: performance.now(),
        speed,
        maxRadius,
        strength,
        bandWidth: 46 + strength * 24,
      });
    };

    const renderFrame = (nowMs: number, forceDraw: boolean) => {
      if (forceDraw && rafId !== 0) {
        window.cancelAnimationFrame(rafId);
      }
      rafId = 0;
      if (disposed || width <= 0 || height <= 0) return;

      const isActiveInteraction =
        ripples.length > 0 ||
        pointerStrength > 0.015 ||
        nowMs - lastInteractionMs < ACTIVE_SETTLE_MS;

      if (!forceDraw && !isActiveInteraction && nowMs - lastDrawMs < IDLE_FRAME_GAP_MS) {
        if (!reducedMotion && !document.hidden && windowFocused) {
          rafId = window.requestAnimationFrame((t) => renderFrame(t, false));
        }
        return;
      }

      const dtMs = lastDrawMs > 0 ? Math.min(48, Math.max(1, nowMs - lastDrawMs)) : 16.67;
      lastDrawMs = nowMs;
      const dtSec = dtMs / 1000;
      const timeSec = nowMs / 1000;

      // Smooth pointer tracking & fade
      const targetPtrStrength = pointerActive ? 1 : 0;
      pointerStrength += (targetPtrStrength - pointerStrength) * (1 - Math.exp(-dtMs * 0.01));
      if (pointerActive) {
        if (smoothPtrX < -1000) {
          smoothPtrX = pointerX;
          smoothPtrY = pointerY;
        } else {
          const ease = 1 - Math.exp(-dtMs * 0.018);
          smoothPtrX += (pointerX - smoothPtrX) * ease;
          smoothPtrY += (pointerY - smoothPtrY) * ease;
        }
      }

      // Prune finished ripples
      for (let i = ripples.length - 1; i >= 0; i -= 1) {
        const rip = ripples[i]!;
        const ageSec = (nowMs - rip.birthMs) / 1000;
        if (ageSec * rip.speed > rip.maxRadius + rip.bandWidth) {
          ripples.splice(i, 1);
        }
      }

      const isDark = document.documentElement.classList.contains("dark");
      const currentSettings = store.getState();
      const palette = resolveBackdropWavePalette(currentSettings.accent);
      const auraScale =
        currentSettings.ambientAura === "balanced"
          ? 1
          : currentSettings.ambientAura === "subtle"
            ? 0.72
            : 0.55;

      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, width, height);

      // Subtle cursor-following atmospheric horizon bloom behind the glyph field
      if (!reducedMotion && pointerStrength > 0.01 && smoothPtrX > -500) {
        const bloomRadius = Math.min(420, Math.max(240, width * 0.28));
        const bloom = ctx.createRadialGradient(
          smoothPtrX,
          smoothPtrY,
          0,
          smoothPtrX,
          smoothPtrY,
          bloomRadius,
        );
        bloom.addColorStop(0, isDark ? palette.darkBloom : palette.lightBloom);
        bloom.addColorStop(1, "rgba(0, 0, 0, 0)");
        ctx.save();
        ctx.globalAlpha = pointerStrength * auraScale;
        ctx.fillStyle = bloom;
        ctx.fillRect(0, 0, width, height);
        ctx.restore();
      }

      const idleRgb = isDark ? palette.darkIdleRgb : palette.lightIdleRgb;
      const wave1Rgb = isDark ? palette.darkWavePrimary : palette.lightWavePrimary;
      const wave2Rgb = isDark ? palette.darkWaveSecondary : palette.lightWaveSecondary;
      const baseIdleAlpha = (isDark ? 0.115 : 0.135) * auraScale;
      const decayFactor = Math.exp(-dtSec * 3.1);
      const pointerRadius = 148;
      const pointerRadiusSq = pointerRadius * pointerRadius;
      const centerX = width * 0.54;
      const centerY = height * 0.58;
      const invRx = 1 / Math.max(1, width * 0.62);
      const invRy = 1 / Math.max(1, height * 0.66);

      ctx.font = '10px ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace';
      ctx.textBaseline = "middle";
      ctx.textAlign = "center";

      const idleColorPrefix = `rgba(${idleRgb[0]},${idleRgb[1]},${idleRgb[2]},`;
      const rippleCount = ripples.length;

      for (let r = 0; r < rows; r += 1) {
        const cy = r * CELL_HEIGHT + CELL_HEIGHT * 0.5;
        const ny = (cy - centerY) * invRy;
        const nySq = ny * ny;

        for (let c = 0; c < cols; c += 1) {
          const cx = c * CELL_WIDTH + CELL_WIDTH * 0.5;
          const idx = r * cols + c;

          // Radial elliptical depth feathering
          const nx = (cx - centerX) * invRx;
          const distNorm = Math.sqrt(nx * nx + nySq);
          const vignette = Math.max(0.14, 1 - Math.max(0, distNorm - 0.2) * 0.86);

          // Organic slow-drifting cloud envelope
          const cloud = cloudField(cx, cy, reducedMotion ? 0 : timeSec);

          // Pointer hover wake excitation
          let excitation = 0;
          let hueBlend = 0;

          if (pointerStrength > 0.01 && smoothPtrX > -500) {
            const dx = cx - smoothPtrX;
            const dy = cy - smoothPtrY;
            const dSq = dx * dx + dy * dy;
            if (dSq < pointerRadiusSq) {
              const falloff = 1 - Math.sqrt(dSq) / pointerRadius;
              const hoverBoost = falloff * falloff * pointerStrength * 0.92;
              excitation = Math.max(excitation, hoverBoost);
              hueBlend = Math.min(1, falloff * 0.7);
            }
          }

          // Expanding outward radial wave ripples
          for (let k = 0; k < rippleCount; k += 1) {
            const rip = ripples[k]!;
            const ageSec = (nowMs - rip.birthMs) / 1000;
            const radius = ageSec * rip.speed;
            const dx = cx - rip.x;
            const dy = cy - rip.y;
            const dist = Math.hypot(dx, dy);
            const delta = Math.abs(dist - radius);
            if (delta < rip.bandWidth) {
              const ringShape = Math.cos((delta / rip.bandWidth) * (Math.PI * 0.5));
              const lifeFade = Math.max(0, 1 - radius / rip.maxRadius);
              const waveBoost = ringShape * ringShape * lifeFade * rip.strength;
              if (waveBoost > excitation) {
                excitation = waveBoost;
                hueBlend = Math.min(1, 0.35 + (radius / rip.maxRadius) * 0.65);
              }
            }
          }

          // Smooth persistence tail so passing waves glow gently before subsiding
          let energy = cellEnergy[idx]! * decayFactor;
          if (excitation > energy) {
            energy = excitation;
          }
          cellEnergy[idx] = energy < 0.003 ? 0 : energy;

          // Subtle character shimmer on wave crests or rare ambient ticks
          let glyphIdx = glyphIndices[idx]!;
          if (!reducedMotion) {
            if (energy > 0.28 && (cellHash(c + Math.floor(nowMs / 70), r) & 7) === 0) {
              glyphIdx = (glyphIdx + 1) % GLYPH_CHARSET.length;
              glyphIndices[idx] = glyphIdx;
            } else if (
              !isActiveInteraction &&
              (cellHash(c, r + Math.floor(nowMs / 420)) & 511) === 0
            ) {
              glyphIdx = (glyphIdx + 1) % GLYPH_CHARSET.length;
              glyphIndices[idx] = glyphIdx;
            }
          }

          const alpha = Math.min(
            isDark ? 0.88 : 0.76,
            baseIdleAlpha * cloud * vignette + energy * (isDark ? 0.68 : 0.54) * auraScale,
          );
          if (alpha < 0.015) continue;

          if (energy > 0.04) {
            const t = Math.min(1, energy * 1.15);
            const wr = mixChannel(wave1Rgb[0], wave2Rgb[0], hueBlend);
            const wg = mixChannel(wave1Rgb[1], wave2Rgb[1], hueBlend);
            const wb = mixChannel(wave1Rgb[2], wave2Rgb[2], hueBlend);
            const cr = mixChannel(idleRgb[0], wr, t);
            const cg = mixChannel(idleRgb[1], wg, t);
            const cb = mixChannel(idleRgb[2], wb, t);
            ctx.fillStyle = `rgba(${cr},${cg},${cb},${alpha.toFixed(3)})`;
          } else {
            ctx.fillStyle = `${idleColorPrefix}${alpha.toFixed(3)})`;
          }

          ctx.fillText(GLYPH_CHARSET[glyphIdx]!, cx, cy);
        }
      }

      if (!reducedMotion && !document.hidden && windowFocused && rafId === 0) {
        rafId = window.requestAnimationFrame((t) => renderFrame(t, false));
      }
    };

    const ensureLoop = () => {
      if (disposed || reducedMotion || document.hidden || !windowFocused || rafId !== 0) return;
      rafId = window.requestAnimationFrame((t) => renderFrame(t, false));
    };

    const handlePointerMove = (event: PointerEvent) => {
      if (reducedMotion) return;
      pointerX = event.clientX;
      pointerY = event.clientY;
      pointerActive = true;
      lastInteractionMs = performance.now();

      const moved = Math.hypot(pointerX - lastSpawnX, pointerY - lastSpawnY);
      if (lastSpawnX < -1000 || moved >= 58) {
        const speedBoost = Math.min(1, moved / 140);
        spawnRipple(
          pointerX,
          pointerY,
          0.42 + speedBoost * 0.34,
          175 + speedBoost * 110,
          240 + speedBoost * 120,
        );
        lastSpawnX = pointerX;
        lastSpawnY = pointerY;
      }
      ensureLoop();
    };

    const handlePointerDown = (event: PointerEvent) => {
      if (reducedMotion) return;
      pointerX = event.clientX;
      pointerY = event.clientY;
      pointerActive = true;
      lastInteractionMs = performance.now();
      spawnRipple(pointerX, pointerY, 0.96, 360, 340);
      lastSpawnX = pointerX;
      lastSpawnY = pointerY;
      ensureLoop();
    };

    const handlePointerLeave = () => {
      pointerActive = false;
      lastSpawnX = -9999;
      lastSpawnY = -9999;
    };

    const handleResize = () => {
      rebuildGrid();
      renderFrame(performance.now(), true);
    };

    const handleFocus = () => {
      windowFocused = true;
      ensureLoop();
    };

    const handleBlur = () => {
      windowFocused = false;
      pointerActive = false;
      if (rafId !== 0) {
        window.cancelAnimationFrame(rafId);
        rafId = 0;
      }
    };

    const handleVisibilityChange = () => {
      if (document.hidden) {
        if (rafId !== 0) {
          window.cancelAnimationFrame(rafId);
          rafId = 0;
        }
      } else if (windowFocused) {
        ensureLoop();
      }
    };

    rebuildGrid();
    renderFrame(performance.now(), true);

    const unsubscribeStore = store.subscribe(() => {
      renderFrame(performance.now(), true);
    });
    const classObserver =
      typeof MutationObserver !== "undefined"
        ? new MutationObserver(() => {
            renderFrame(performance.now(), true);
          })
        : null;
    classObserver?.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });

    window.addEventListener("pointermove", handlePointerMove, { passive: true });
    window.addEventListener("pointerdown", handlePointerDown, { passive: true });
    document.addEventListener("pointerleave", handlePointerLeave, { passive: true });
    window.addEventListener("resize", handleResize, { passive: true });
    window.addEventListener("focus", handleFocus);
    window.addEventListener("blur", handleBlur);
    document.addEventListener("visibilitychange", handleVisibilityChange);

    return () => {
      disposed = true;
      if (rafId !== 0) window.cancelAnimationFrame(rafId);
      unsubscribeStore();
      classObserver?.disconnect();
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerdown", handlePointerDown);
      document.removeEventListener("pointerleave", handlePointerLeave);
      window.removeEventListener("resize", handleResize);
      window.removeEventListener("focus", handleFocus);
      window.removeEventListener("blur", handleBlur);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [store]);

  return (
    <canvas
      ref={canvasRef}
      aria-hidden="true"
      data-rom-glyph-layer="interactive"
      className="rom-backdrop-canvas"
    />
  );
}

/**
 * Interactive Obsidian-Prism backdrop rendered behind `#root` (`pointer-events: none`).
 * Suspends canvas rendering to 0fps when hidden, blurred, or reduced-motion is enabled.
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
  const { ambientAura, glyphMatrix, horizonAccent, backdrop } = settings;
  const hasCustomImage = backdrop.enabled && Boolean(backdrop.dataUrl);
  const hasAmbient = ambientAura !== "off" || glyphMatrix || horizonAccent;

  if (!hasAmbient && !hasCustomImage) return null;

  return (
    <div aria-hidden="true" className="rom-backdrop-layer" data-rom-backdrop-layer="true">
      {glyphMatrix ? <InteractiveGlyphWaveCanvas store={store} /> : null}
      {ambientAura !== "off" ? <div data-rom-aura-layer={ambientAura} /> : null}
      {horizonAccent ? <div data-rom-horizon-layer="" /> : null}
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
