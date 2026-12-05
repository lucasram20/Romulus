import { useEffect, useRef, type ReactNode } from "react";

import type { DesktopBridge } from "@t3tools/contracts";

import type { PreviewHostBounds } from "~/bridge/tauriDesktopBridge";

export interface PreviewViewport {
  readonly width: number;
  readonly height: number;
}

function finiteOrZero(value: number): number {
  return Number.isFinite(value) ? value : 0;
}

/**
 * Clips a preview host rect to the window viewport. The Tauri host positions a
 * real child webview from this rect, so it must never fall outside the window:
 * origins floor to the viewport edge, sizes ceil, and an empty intersection
 * collapses to a zero rect that reports invisible.
 */
export function clampPreviewBounds(
  bounds: PreviewHostBounds,
  viewport: PreviewViewport,
): PreviewHostBounds {
  const viewportWidth = Math.max(0, Math.floor(finiteOrZero(viewport.width)));
  const viewportHeight = Math.max(0, Math.floor(finiteOrZero(viewport.height)));
  const left = Math.floor(finiteOrZero(bounds.x));
  const top = Math.floor(finiteOrZero(bounds.y));
  const right = left + Math.ceil(finiteOrZero(bounds.width));
  const bottom = top + Math.ceil(finiteOrZero(bounds.height));
  const x = Math.min(Math.max(left, 0), viewportWidth);
  const y = Math.min(Math.max(top, 0), viewportHeight);
  const width = Math.max(0, Math.min(Math.max(right, 0), viewportWidth) - x);
  const height = Math.max(0, Math.min(Math.max(bottom, 0), viewportHeight) - y);
  return { x, y, width, height, visible: bounds.visible && width > 0 && height > 0 };
}

/** Tauri v2 hosts position the child webview; the Milestone 1 contract predates it. */
export type DesktopPreviewBoundsHost = DesktopBridge & {
  readonly preview: {
    readonly setBounds: (tabId: string, bounds: PreviewHostBounds) => Promise<void>;
  };
};

export function isPreviewBoundsHost(bridge: DesktopBridge): bridge is DesktopPreviewBoundsHost {
  return "setBounds" in bridge.preview && typeof bridge.preview.setBounds === "function";
}

export interface DesktopBrowserHostProps {
  readonly tabId: string;
  readonly className?: string;
  readonly children?: ReactNode;
}

/**
 * Lays out a Tauri v2 child webview over this element: the element's viewport
 * rect is reported through `preview_set_bounds` on resize, scroll, and
 * intersection changes, so the native webview tracks layout and visibility.
 * Outside the desktop runtime it renders children untouched.
 */
export default function DesktopBrowserHost({ tabId, className, children }: DesktopBrowserHostProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const element = containerRef.current;
    if (!element || typeof window === "undefined") return;
    const bridge = window.desktopBridge;
    if (!bridge || !isPreviewBoundsHost(bridge)) return;
    const setBounds = bridge.preview.setBounds;

    let intersecting = false;
    let lastSent: string | null = null;

    const report = () => {
      const rect = element.getBoundingClientRect();
      const bounds = clampPreviewBounds(
        {
          x: rect.left,
          y: rect.top,
          width: rect.width,
          height: rect.height,
          visible: intersecting,
        },
        { width: window.innerWidth, height: window.innerHeight },
      );
      const key = `${bounds.x}:${bounds.y}:${bounds.width}:${bounds.height}:${bounds.visible}`;
      if (key === lastSent) return;
      lastSent = key;
      void setBounds(tabId, bounds).catch(() => {
        lastSent = null;
      });
    };

    const resizeObserver = new ResizeObserver(() => report());
    resizeObserver.observe(element);
    const intersectionObserver = new IntersectionObserver((entries) => {
      const entry = entries.at(-1);
      intersecting = entry?.isIntersecting === true && entry.intersectionRatio > 0;
      report();
    });
    intersectionObserver.observe(element);
    window.addEventListener("resize", report, { passive: true });
    window.addEventListener("scroll", report, { capture: true, passive: true });

    report();

    return () => {
      resizeObserver.disconnect();
      intersectionObserver.disconnect();
      window.removeEventListener("resize", report);
      window.removeEventListener("scroll", report, true);
      void setBounds(tabId, { x: 0, y: 0, width: 0, height: 0, visible: false }).catch(
        () => undefined,
      );
    };
  }, [tabId]);

  return (
    <div ref={containerRef} className={className} data-desktop-preview-tab={tabId}>
      {children}
    </div>
  );
}
