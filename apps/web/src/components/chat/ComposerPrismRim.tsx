import { useEffect, useRef } from "react";

import { observeResize } from "~/lib/observeResize";
import { romThemeStudioStore, type RomThemeStudioStore } from "~/theme/themeStudioStore";
import type { RomAccentId } from "~/theme/romThemePresets";

const CANVAS_BLEED_PX = 14;
const PROXIMITY_RADIUS_PX = 96;
const PULSE_DURATION_MS = 460;
const MAX_DPR = 2;

type ColorStop = readonly [offset: number, color: string];

interface PrismRimPalette {
  readonly dark: ReadonlyArray<ColorStop>;
  readonly light: ReadonlyArray<ColorStop>;
  readonly darkSheen: string;
  readonly lightSheen: string;
  readonly darkCore: string;
  readonly lightCore: string;
}

const PRISM_RIM_PALETTES: Readonly<Record<RomAccentId, PrismRimPalette>> = {
  violet: {
    dark: [
      [0, "rgba(255, 255, 255, 0.96)"],
      [0.24, "rgba(66, 133, 244, 0.95)"],
      [0.5, "rgba(155, 114, 203, 0.92)"],
      [0.74, "rgba(234, 67, 53, 0.84)"],
      [0.9, "rgba(251, 188, 4, 0.62)"],
      [1, "rgba(251, 188, 4, 0)"],
    ],
    light: [
      [0, "rgba(14, 165, 233, 0.96)"],
      [0.25, "rgba(37, 99, 235, 0.92)"],
      [0.52, "rgba(124, 58, 237, 0.9)"],
      [0.76, "rgba(225, 29, 72, 0.82)"],
      [0.92, "rgba(217, 119, 6, 0.55)"],
      [1, "rgba(217, 119, 6, 0)"],
    ],
    darkSheen: "rgba(130, 178, 255, 0.075)",
    lightSheen: "rgba(99, 102, 241, 0.065)",
    darkCore: "rgba(255, 255, 255, 0.96)",
    lightCore: "rgba(255, 255, 255, 0.88)",
  },
  cobalt: {
    dark: [
      [0, "rgba(240, 249, 255, 0.96)"],
      [0.28, "rgba(103, 232, 249, 0.94)"],
      [0.58, "rgba(66, 133, 244, 0.9)"],
      [0.86, "rgba(59, 130, 246, 0.56)"],
      [1, "rgba(29, 78, 216, 0)"],
    ],
    light: [
      [0, "rgba(14, 165, 233, 0.96)"],
      [0.3, "rgba(2, 132, 199, 0.9)"],
      [0.62, "rgba(37, 99, 235, 0.84)"],
      [0.88, "rgba(79, 70, 229, 0.48)"],
      [1, "rgba(79, 70, 229, 0)"],
    ],
    darkSheen: "rgba(103, 232, 249, 0.075)",
    lightSheen: "rgba(14, 165, 233, 0.06)",
    darkCore: "rgba(240, 249, 255, 0.96)",
    lightCore: "rgba(255, 255, 255, 0.85)",
  },
  amber: {
    dark: [
      [0, "rgba(255, 251, 235, 0.96)"],
      [0.28, "rgba(253, 230, 138, 0.94)"],
      [0.56, "rgba(245, 158, 11, 0.9)"],
      [0.84, "rgba(234, 88, 12, 0.58)"],
      [1, "rgba(217, 119, 6, 0)"],
    ],
    light: [
      [0, "rgba(245, 158, 11, 0.96)"],
      [0.3, "rgba(217, 119, 6, 0.9)"],
      [0.62, "rgba(234, 88, 12, 0.84)"],
      [0.88, "rgba(180, 83, 9, 0.48)"],
      [1, "rgba(180, 83, 9, 0)"],
    ],
    darkSheen: "rgba(251, 191, 36, 0.075)",
    lightSheen: "rgba(245, 158, 11, 0.06)",
    darkCore: "rgba(255, 251, 235, 0.96)",
    lightCore: "rgba(255, 255, 255, 0.85)",
  },
  emerald: {
    dark: [
      [0, "rgba(236, 253, 245, 0.96)"],
      [0.28, "rgba(110, 231, 183, 0.94)"],
      [0.58, "rgba(16, 185, 129, 0.9)"],
      [0.86, "rgba(20, 184, 166, 0.56)"],
      [1, "rgba(13, 148, 136, 0)"],
    ],
    light: [
      [0, "rgba(16, 185, 129, 0.95)"],
      [0.3, "rgba(5, 150, 105, 0.9)"],
      [0.62, "rgba(13, 148, 136, 0.84)"],
      [0.88, "rgba(4, 120, 87, 0.48)"],
      [1, "rgba(4, 120, 87, 0)"],
    ],
    darkSheen: "rgba(52, 211, 153, 0.07)",
    lightSheen: "rgba(16, 185, 129, 0.055)",
    darkCore: "rgba(236, 253, 245, 0.95)",
    lightCore: "rgba(255, 255, 255, 0.85)",
  },
  mono: {
    dark: [
      [0, "rgba(255, 255, 255, 0.94)"],
      [0.3, "rgba(226, 232, 240, 0.88)"],
      [0.62, "rgba(148, 163, 184, 0.72)"],
      [0.88, "rgba(100, 116, 139, 0.36)"],
      [1, "rgba(100, 116, 139, 0)"],
    ],
    light: [
      [0, "rgba(51, 65, 85, 0.88)"],
      [0.32, "rgba(71, 85, 105, 0.82)"],
      [0.64, "rgba(100, 116, 139, 0.68)"],
      [0.9, "rgba(148, 163, 184, 0.34)"],
      [1, "rgba(148, 163, 184, 0)"],
    ],
    darkSheen: "rgba(226, 232, 240, 0.055)",
    lightSheen: "rgba(71, 85, 105, 0.05)",
    darkCore: "rgba(255, 255, 255, 0.92)",
    lightCore: "rgba(255, 255, 255, 0.82)",
  },
};

function resolvePrismRimPalette(accent: RomAccentId): PrismRimPalette {
  return PRISM_RIM_PALETTES[accent] ?? PRISM_RIM_PALETTES.violet;
}

/** Distance from `(x, y)` to a box `[0..width, 0..height]`; returns 0 when inside. */
function distanceToBox(x: number, y: number, width: number, height: number): number {
  const dx = x < 0 ? -x : x > width ? x - width : 0;
  const dy = y < 0 ? -y : y > height ? y - height : 0;
  return Math.hypot(dx, dy);
}

function traceRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  const r = Math.min(radius, width * 0.5, height * 0.5);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.lineTo(x + width - r, y);
  ctx.quadraticCurveTo(x + width, y, x + width, y + r);
  ctx.lineTo(x + width, y + height - r);
  ctx.quadraticCurveTo(x + width, y + height, x + width - r, y + height);
  ctx.lineTo(x + r, y + height);
  ctx.quadraticCurveTo(x, y + height, x, y + height - r);
  ctx.lineTo(x, y + r);
  ctx.quadraticCurveTo(x, y, x + r, y);
  ctx.closePath();
}

function applyGradientStops(
  gradient: CanvasGradient,
  stops: ReadonlyArray<ColorStop>,
): CanvasGradient {
  for (const [offset, color] of stops) {
    gradient.addColorStop(offset, color);
  }
  return gradient;
}

/**
 * Cursor-reactive optical prism border rim for the chat composer surface.
 * Tracks pointer hover, soft proximity illumination, inner glass caustic sheen,
 * and click/focus specular pulses while dropping to 0fps idle sleep at rest.
 */
export function ComposerPrismRim({
  store = romThemeStudioStore(),
}: {
  readonly store?: RomThemeStudioStore;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- drives imperative 2D canvas rim and window pointer/focus listeners
  useEffect(() => {
    const canvas = canvasRef.current;
    const host = canvas?.parentElement;
    if (!canvas || !host || typeof window === "undefined") return;

    const reducedMotionQuery = window.matchMedia?.("(prefers-reduced-motion: reduce)");
    if (reducedMotionQuery?.matches) return;

    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let rafId = 0;
    let disposed = false;
    let width = 0;
    let height = 0;
    let radius = 16;
    let dpr = 1;

    let hasPointer = false;
    let isFocused = false;
    let targetX = 0;
    let targetY = 0;
    let smoothX = 0;
    let smoothY = 0;
    let targetIntensity = 0;
    let smoothIntensity = 0;
    let pulseStartMs = -1;
    let pulseX = 0;
    let pulseY = 0;
    let lastFrameMs = 0;

    const syncSize = () => {
      const rect = host.getBoundingClientRect();
      width = Math.max(0, rect.width);
      height = Math.max(0, rect.height);
      const parsedRadius = Number.parseFloat(window.getComputedStyle(host).borderTopLeftRadius);
      radius = Number.isFinite(parsedRadius) && parsedRadius > 0 ? parsedRadius : 16;
      dpr = Math.min(window.devicePixelRatio || 1, MAX_DPR);

      const cw = Math.ceil((width + CANVAS_BLEED_PX * 2) * dpr);
      const ch = Math.ceil((height + CANVAS_BLEED_PX * 2) * dpr);
      if (canvas.width !== cw || canvas.height !== ch) {
        canvas.width = cw;
        canvas.height = ch;
      }
      if (!hasPointer && width > 0) {
        targetX = width * 0.5;
        targetY = 0;
        smoothX = targetX;
        smoothY = targetY;
      }
    };

    const drawFrame = (nowMs: number) => {
      rafId = 0;
      if (disposed || width <= 0 || height <= 0) return;

      const dtMs = lastFrameMs > 0 ? Math.min(40, Math.max(1, nowMs - lastFrameMs)) : 16.67;
      lastFrameMs = nowMs;

      const posEase = 1 - Math.exp(-dtMs * 0.022);
      const alphaEase = 1 - Math.exp(-dtMs * 0.014);

      smoothX += (targetX - smoothX) * posEase;
      smoothY += (targetY - smoothY) * posEase;
      smoothIntensity += (targetIntensity - smoothIntensity) * alphaEase;

      let pulseStrength = 0;
      let pulseProgress = 0;
      if (pulseStartMs >= 0) {
        const elapsed = nowMs - pulseStartMs;
        if (elapsed < PULSE_DURATION_MS) {
          pulseProgress = elapsed / PULSE_DURATION_MS;
          pulseStrength = Math.sin(pulseProgress * Math.PI) * (1 - pulseProgress * 0.45);
        } else {
          pulseStartMs = -1;
        }
      }

      const activeAlpha = Math.min(1, smoothIntensity + pulseStrength * 0.45);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, width + CANVAS_BLEED_PX * 2, height + CANVAS_BLEED_PX * 2);

      if (activeAlpha > 0.004) {
        const isDark = document.documentElement.classList.contains("dark");
        const palette = resolvePrismRimPalette(store.getState().accent);
        const stops = isDark ? palette.dark : palette.light;

        const ox = CANVAS_BLEED_PX;
        const oy = CANVAS_BLEED_PX;
        const px = ox + Math.max(-36, Math.min(width + 36, smoothX));
        const py = oy + Math.max(-36, Math.min(height + 36, smoothY));
        const rimRadius = Math.max(150, Math.min(270, width * 0.34));

        // 1. Subtle inner glass caustic sheen near the pointer
        ctx.save();
        traceRoundedRect(ctx, ox + 1, oy + 1, width - 2, height - 2, Math.max(2, radius - 1));
        ctx.clip();
        const sheenRadius = Math.max(170, Math.min(310, width * 0.42));
        const sheen = ctx.createRadialGradient(px, py, 0, px, py, sheenRadius);
        sheen.addColorStop(0, isDark ? palette.darkSheen : palette.lightSheen);
        sheen.addColorStop(1, "rgba(0, 0, 0, 0)");
        ctx.globalAlpha = activeAlpha * 0.9;
        ctx.fillStyle = sheen;
        ctx.fillRect(ox, oy, width, height);
        ctx.restore();

        // 2. Soft diffused outer spectral bloom hugging the rounded border
        ctx.save();
        traceRoundedRect(ctx, ox + 0.5, oy + 0.5, width - 1, height - 1, radius);
        const outerGrad = applyGradientStops(
          ctx.createRadialGradient(px, py, 0, px, py, rimRadius * 1.18),
          stops,
        );
        ctx.strokeStyle = outerGrad;
        ctx.lineWidth = 10;
        ctx.globalAlpha = activeAlpha * (isDark ? 0.16 : 0.12);
        ctx.stroke();

        ctx.lineWidth = 4.2;
        ctx.globalAlpha = activeAlpha * (isDark ? 0.34 : 0.24);
        ctx.stroke();

        // 3. Sharp refracted optical prism rim hairline
        const sharpGrad = applyGradientStops(
          ctx.createRadialGradient(px, py, 0, px, py, rimRadius),
          stops,
        );
        ctx.strokeStyle = sharpGrad;
        ctx.lineWidth = 1.65;
        ctx.globalAlpha = activeAlpha * (isDark ? 0.98 : 0.9);
        ctx.stroke();

        // 4. Crisp specular white pinpoint highlight right under the cursor edge
        const coreGrad = ctx.createRadialGradient(px, py, 0, px, py, 64);
        coreGrad.addColorStop(0, isDark ? palette.darkCore : palette.lightCore);
        coreGrad.addColorStop(0.45, "rgba(255, 255, 255, 0.24)");
        coreGrad.addColorStop(1, "rgba(255, 255, 255, 0)");
        ctx.strokeStyle = coreGrad;
        ctx.lineWidth = 1.9;
        ctx.globalAlpha = activeAlpha * (isDark ? 0.92 : 0.72);
        ctx.stroke();

        // 5. Optional expanding click/focus specular wave along the border
        if (pulseStrength > 0.01) {
          const waveRadius = 40 + pulseProgress * Math.max(width * 0.75, 260);
          const wx = ox + pulseX;
          const wy = oy + pulseY;
          const pulseGrad = applyGradientStops(
            ctx.createRadialGradient(wx, wy, Math.max(0, waveRadius - 56), wx, wy, waveRadius + 14),
            stops,
          );
          ctx.strokeStyle = pulseGrad;
          ctx.lineWidth = 2.1;
          ctx.globalAlpha = pulseStrength * (isDark ? 0.65 : 0.45);
          ctx.stroke();
        }
        ctx.restore();
      }

      const posSettled = Math.abs(targetX - smoothX) < 0.35 && Math.abs(targetY - smoothY) < 0.35;
      const alphaSettled = Math.abs(targetIntensity - smoothIntensity) < 0.004;
      const shouldKeepRunning =
        !document.hidden && (pulseStartMs >= 0 || !posSettled || !alphaSettled);

      if (shouldKeepRunning) {
        rafId = window.requestAnimationFrame(drawFrame);
      } else {
        smoothX = targetX;
        smoothY = targetY;
        smoothIntensity = targetIntensity;
        lastFrameMs = 0;
      }
    };

    const scheduleFrame = () => {
      if (disposed || document.hidden || rafId !== 0) return;
      rafId = window.requestAnimationFrame(drawFrame);
    };

    const handlePointerMove = (event: PointerEvent) => {
      if (width <= 0 || height <= 0) return;
      const rect = host.getBoundingClientRect();
      const localX = event.clientX - rect.left;
      const localY = event.clientY - rect.top;
      const dist = distanceToBox(localX, localY, rect.width, rect.height);

      if (dist <= PROXIMITY_RADIUS_PX) {
        const proximity = dist === 0 ? 1 : Math.pow(1 - dist / PROXIMITY_RADIUS_PX, 2) * 0.54;
        if (!hasPointer) {
          smoothX = localX;
          smoothY = localY;
        }
        hasPointer = true;
        targetX = localX;
        targetY = localY;
        targetIntensity = Math.max(proximity, isFocused ? 0.46 : 0);
        scheduleFrame();
      } else if (hasPointer) {
        hasPointer = false;
        targetIntensity = isFocused ? 0.46 : 0;
        if (isFocused) {
          targetX = width * 0.5;
          targetY = 0;
        }
        scheduleFrame();
      }
    };

    const handlePointerDown = (event: PointerEvent) => {
      const rect = host.getBoundingClientRect();
      const localX = event.clientX - rect.left;
      const localY = event.clientY - rect.top;
      if (distanceToBox(localX, localY, rect.width, rect.height) === 0) {
        pulseX = localX;
        pulseY = localY;
        pulseStartMs = performance.now();
        targetX = localX;
        targetY = localY;
        targetIntensity = 1;
        scheduleFrame();
      }
    };

    const handlePointerLeaveWindow = () => {
      hasPointer = false;
      targetIntensity = isFocused ? 0.46 : 0;
      scheduleFrame();
    };

    const handleFocusIn = () => {
      isFocused = true;
      if (!hasPointer) {
        targetX = width * 0.5;
        targetY = 0;
        pulseX = targetX;
        pulseY = targetY;
        pulseStartMs = performance.now();
      }
      targetIntensity = Math.max(targetIntensity, 0.52);
      scheduleFrame();
    };

    const handleFocusOut = (event: FocusEvent) => {
      if (event.relatedTarget instanceof Node && host.contains(event.relatedTarget)) {
        return;
      }
      isFocused = false;
      if (!hasPointer) {
        targetIntensity = 0;
        scheduleFrame();
      }
    };

    const handleVisibilityChange = () => {
      if (document.hidden && rafId !== 0) {
        window.cancelAnimationFrame(rafId);
        rafId = 0;
        lastFrameMs = 0;
      }
    };

    syncSize();
    const unobserveResize = observeResize(host, () => {
      syncSize();
      if (smoothIntensity > 0.004 || targetIntensity > 0.004) {
        scheduleFrame();
      }
    });

    const unsubscribeStore = store.subscribe(() => {
      if (smoothIntensity > 0.004 || targetIntensity > 0.004) {
        scheduleFrame();
      }
    });

    window.addEventListener("pointermove", handlePointerMove, { passive: true });
    window.addEventListener("pointerdown", handlePointerDown, { passive: true });
    document.addEventListener("pointerleave", handlePointerLeaveWindow, { passive: true });
    window.addEventListener("blur", handlePointerLeaveWindow);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    host.addEventListener("focusin", handleFocusIn);
    host.addEventListener("focusout", handleFocusOut);

    return () => {
      disposed = true;
      if (rafId !== 0) window.cancelAnimationFrame(rafId);
      unsubscribeStore();
      unobserveResize();
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerdown", handlePointerDown);
      document.removeEventListener("pointerleave", handlePointerLeaveWindow);
      window.removeEventListener("blur", handlePointerLeaveWindow);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
      host.removeEventListener("focusin", handleFocusIn);
      host.removeEventListener("focusout", handleFocusOut);
    };
  }, [store]);

  return (
    <canvas
      ref={canvasRef}
      aria-hidden="true"
      data-rom-composer-prism-canvas="true"
      className="rom-composer-prism-canvas"
    />
  );
}
