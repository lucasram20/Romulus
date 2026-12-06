import { converter, formatCss } from "culori";

/**
 * Static backdrop pipeline: everything here runs exactly once per user
 * action (image selection or control change). There is no polling, no
 * repaint loop, and no live CSS filter on the full-screen layer — the blur
 * is baked into the downscaled image at selection time.
 */

/** Longest edge of the baked backdrop image, in pixels. */
export const ROM_BACKDROP_THUMB_MAX_EDGE = 512;

/** Reference width the blur control is expressed against, in pixels. */
const ROM_BACKDROP_BLUR_REFERENCE_WIDTH = 1920;

/** Largest data URL persisted to localStorage, in characters. */
export const ROM_BACKDROP_MAX_DATA_URL_CHARS = 1_800_000;

export interface RomBackdropSample {
  /** OKLCH color string for the sampled tint. */
  readonly oklch: string;
  /** Lightness channel (0..1) of the sampled tint. */
  readonly lightness: number;
}

const toOklch = converter("oklch");

/**
 * Averages an RGBA pixel buffer and returns the average as OKLCH. The pixels
 * come from the one-shot 30x17 thumbnail read at selection time.
 */
export function backdropTintFromPixels(pixels: ArrayLike<number>): RomBackdropSample {
  let red = 0;
  let green = 0;
  let blue = 0;
  let count = 0;
  for (let index = 0; index + 3 < pixels.length; index += 4) {
    if ((pixels[index + 3] ?? 0) < 8) continue;
    red += pixels[index] ?? 0;
    green += pixels[index + 1] ?? 0;
    blue += pixels[index + 2] ?? 0;
    count += 1;
  }
  if (count === 0) return { oklch: "oklch(0.5 0 0)", lightness: 0.5 };
  const oklch = toOklch({
    mode: "rgb",
    r: red / count / 255,
    g: green / count / 255,
    b: blue / count / 255,
  });
  const lightness = oklch?.l ?? 0.5;
  return {
    oklch: formatCss({ mode: "oklch", l: lightness, c: oklch?.c ?? 0, h: oklch?.h ?? 0 }),
    lightness,
  };
}

/**
 * Blur radius to bake into the thumbnail so that, once upscaled to the
 * full-screen layer, it visually matches `blurPx` on a
 * reference-width source image. Pure math so tests cover it directly.
 */
export function backdropBakeBlurPx(blurPx: number, sourceMaxEdge: number): number {
  if (blurPx <= 0 || sourceMaxEdge <= 0) return 0;
  const scale = ROM_BACKDROP_THUMB_MAX_EDGE / Math.max(sourceMaxEdge, ROM_BACKDROP_THUMB_MAX_EDGE);
  const reference = Math.max(sourceMaxEdge, ROM_BACKDROP_BLUR_REFERENCE_WIDTH);
  const normalized = (ROM_BACKDROP_BLUR_REFERENCE_WIDTH / reference) * blurPx;
  return Math.min(24, normalized * scale);
}

/**
 * Downscales a user image to a small JPEG data URL with the requested blur
 * baked in. Runs once per selection or blur change; returns null when no
 * canvas pipeline is available (tests, SSR).
 */
export async function bakeBackdropImage(file: Blob, blurPx = 0): Promise<string | null> {
  if (typeof document === "undefined" || typeof createImageBitmap !== "function") return null;
  try {
    const bitmap = await createImageBitmap(file);
    const scale = Math.min(1, ROM_BACKDROP_THUMB_MAX_EDGE / Math.max(bitmap.width, bitmap.height));
    const width = Math.max(1, Math.round(bitmap.width * scale));
    const height = Math.max(1, Math.round(bitmap.height * scale));
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d");
    if (!context) {
      bitmap.close();
      return null;
    }
    const bakedBlur = backdropBakeBlurPx(blurPx, Math.max(bitmap.width, bitmap.height));
    if (bakedBlur > 0) context.filter = `blur(${bakedBlur}px)`;
    context.drawImage(bitmap, 0, 0, width, height);
    bitmap.close();
    const dataUrl = canvas.toDataURL("image/jpeg", 0.82);
    return dataUrl.length <= ROM_BACKDROP_MAX_DATA_URL_CHARS ? dataUrl : null;
  } catch {
    return null;
  }
}

/**
 * Reads the pixel buffer for the tint sampler off a downscaled canvas. The
 * canvas is drawn at 30x17 so the read is a few hundred bytes, once.
 */
export function readBackdropTintPixels(
  image: ImageBitmap | HTMLImageElement,
): Uint8ClampedArray | null {
  if (typeof document === "undefined") return null;
  try {
    const canvas = document.createElement("canvas");
    canvas.width = 30;
    canvas.height = 17;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return null;
    context.drawImage(image, 0, 0, 30, 17);
    return context.getImageData(0, 0, 30, 17).data;
  } catch {
    return null;
  }
}
