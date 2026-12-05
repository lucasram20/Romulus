import { describe, expect, test } from "bun:test";

import type { DesktopBridge } from "@t3tools/contracts";

import {
  clampPreviewBounds,
  isPreviewBoundsHost,
  type PreviewViewport,
} from "~/components/DesktopBrowserHost";

const VIEWPORT: PreviewViewport = { width: 1280, height: 800 };

describe("clampPreviewBounds", () => {
  test("keeps interior bounds untouched and visible", () => {
    expect(
      clampPreviewBounds({ x: 10, y: 20, width: 300, height: 200, visible: true }, VIEWPORT),
    ).toEqual({ x: 10, y: 20, width: 300, height: 200, visible: true });
  });

  test("clips rects that hang off the top-left edge", () => {
    expect(
      clampPreviewBounds({ x: -40, y: -10, width: 300, height: 200, visible: true }, VIEWPORT),
    ).toEqual({ x: 0, y: 0, width: 260, height: 190, visible: true });
  });

  test("clips rects that overflow the bottom-right edge", () => {
    expect(
      clampPreviewBounds({ x: 1200, y: 700, width: 200, height: 200, visible: true }, VIEWPORT),
    ).toEqual({ x: 1200, y: 700, width: 80, height: 100, visible: true });
  });

  test("collapses fully offscreen rects to an invisible zero rect", () => {
    expect(
      clampPreviewBounds({ x: 1300, y: 850, width: 100, height: 100, visible: true }, VIEWPORT),
    ).toEqual({ x: 1280, y: 800, width: 0, height: 0, visible: false });
  });

  test("floors origins and ceils sizes", () => {
    expect(
      clampPreviewBounds(
        { x: 10.7, y: 20.2, width: 300.4, height: 199.6, visible: true },
        VIEWPORT,
      ),
    ).toEqual({ x: 10, y: 20, width: 301, height: 200, visible: true });
  });

  test("turns non-finite input into an invisible zero rect", () => {
    expect(
      clampPreviewBounds(
        { x: Number.NaN, y: Number.POSITIVE_INFINITY, width: Number.NaN, height: Number.NEGATIVE_INFINITY, visible: true },
        VIEWPORT,
      ),
    ).toEqual({ x: 0, y: 0, width: 0, height: 0, visible: false });
  });

  test("a zero viewport collapses every rect", () => {
    expect(
      clampPreviewBounds(
        { x: 0, y: 0, width: 500, height: 500, visible: true },
        { width: 0, height: 0 },
      ),
    ).toEqual({ x: 0, y: 0, width: 0, height: 0, visible: false });
  });

  test("keeps an explicit invisible flag invisible", () => {
    expect(
      clampPreviewBounds({ x: 10, y: 20, width: 300, height: 200, visible: false }, VIEWPORT),
    ).toEqual({ x: 10, y: 20, width: 300, height: 200, visible: false });
  });
});

describe("isPreviewBoundsHost", () => {
  test("detects bridges that expose preview_set_bounds", () => {
    const withBounds = {
      preview: {
        setBounds: async () => undefined,
      },
    } as unknown as DesktopBridge;
    expect(isPreviewBoundsHost(withBounds)).toBe(true);

    const withoutBounds = { preview: {} } as unknown as DesktopBridge;
    expect(isPreviewBoundsHost(withoutBounds)).toBe(false);
  });
});
