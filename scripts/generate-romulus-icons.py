#!/usr/bin/env python3
"""Generate all Romulus desktop, web, and mobile icons from assets/logos/romulus-mark.png."""

from pathlib import Path
import shutil
import numpy as np
from PIL import Image

REPO_ROOT = Path(__file__).resolve().parent.parent
MASTER_MARK = REPO_ROOT / "assets" / "logos" / "romulus-mark.png"
MASTER_LOGO = REPO_ROOT / "assets" / "logos" / "romulus-logo.png"

VARIANTS = {
    "prod": {
        "prefix": "romulus",
        "top_rgb": (28, 30, 36),
        "bot_rgb": (10, 11, 14),
        "opaque_bg": (14, 15, 19, 255),
    },
    "nightly": {
        "prefix": "romulus-nightly",
        "top_rgb": (42, 34, 68),
        "bot_rgb": (20, 16, 36),
        "opaque_bg": (27, 22, 44, 255),
    },
    "dev": {
        "prefix": "romulus-dev",
        "top_rgb": (36, 54, 76),
        "bot_rgb": (18, 28, 42),
        "opaque_bg": (27, 40, 56, 255),
    },
}

WINDOWS_ICO_SIZES = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
FAVICON_ICO_SIZES = [(16, 16), (32, 32), (48, 48)]


def resize_rgba(img: Image.Image, size: int) -> Image.Image:
    return img.resize((size, size), Image.Resampling.LANCZOS)


def centered_transparent(img: Image.Image, size: int, content_fraction: float) -> Image.Image:
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    inner_size = max(1, round(size * content_fraction))
    fg = resize_rgba(img, inner_size)
    offset = (size - inner_size) // 2
    canvas.alpha_composite(fg, (offset, offset))
    return canvas


def build_squircle_badge(
    mark: Image.Image,
    size: int,
    top_rgb: tuple[int, int, int],
    bot_rgb: tuple[int, int, int],
    margin_ratio: float = 0.035,
    mark_scale: float = 0.84,
) -> Image.Image:
    """Render a transparent-background superellipse emblem with subtle vertical sheen and hairline rim."""
    ss = size * 2
    m = round(ss * margin_ratio)
    inner = ss - 2 * m
    yy, xx = np.mgrid[0:ss, 0:ss].astype(np.float32)
    cx = (ss - 1) / 2.0
    cy = (ss - 1) / 2.0
    half = inner / 2.0
    nx = np.abs(xx - cx) / half
    ny = np.abs(yy - cy) / half
    n = 4.8
    dist = np.power(np.power(nx, n) + np.power(ny, n), 1.0 / n)
    edge_px = 1.5 / half
    mask = np.clip((1.0 + edge_px * 0.5 - dist) / edge_px, 0.0, 1.0)
    mask = mask * mask * (3.0 - 2.0 * mask)

    t = np.clip((yy - m) / max(1.0, inner), 0.0, 1.0)
    badge = np.zeros((ss, ss, 4), dtype=np.float32)
    for c in range(3):
        badge[:, :, c] = top_rgb[c] * (1.0 - t) + bot_rgb[c] * t

    rad = np.sqrt(((xx - cx) / half) ** 2 + ((yy - (m + half * 0.35)) / half) ** 2)
    glow = np.clip(1.0 - rad, 0.0, 1.0) ** 2.2 * 14.0
    for c in range(3):
        badge[:, :, c] = np.clip(badge[:, :, c] + glow, 0.0, 255.0)

    rim_width = 5.0 / half
    rim = np.clip(1.0 - np.abs(dist - (1.0 - rim_width * 0.5)) / (rim_width * 0.6), 0.0, 1.0)
    rim = rim * mask
    for c in range(3):
        badge[:, :, c] = np.clip(badge[:, :, c] * (1.0 - 0.14 * rim) + 255.0 * (0.14 * rim), 0.0, 255.0)

    badge[:, :, 3] = mask * 255.0
    badge_img = Image.fromarray(np.round(badge).astype(np.uint8), mode="RGBA").resize(
        (size, size), Image.Resampling.LANCZOS
    )
    badge_img.alpha_composite(centered_transparent(mark, size, mark_scale))
    return badge_img


def build_full_bleed_square(
    mark: Image.Image,
    size: int,
    top_rgb: tuple[int, int, int],
    bot_rgb: tuple[int, int, int],
    mark_scale: float = 0.84,
) -> Image.Image:
    """Render an opaque full-bleed square icon for iOS and apple-touch-icon."""
    yy, xx = np.mgrid[0:size, 0:size].astype(np.float32)
    cx = (size - 1) / 2.0
    half = size / 2.0
    t = np.clip(yy / max(1.0, float(size - 1)), 0.0, 1.0)
    bg = np.zeros((size, size, 4), dtype=np.float32)
    for c in range(3):
        bg[:, :, c] = top_rgb[c] * (1.0 - t) + bot_rgb[c] * t

    rad = np.sqrt(((xx - cx) / half) ** 2 + ((yy - half * 0.35) / half) ** 2)
    glow = np.clip(1.0 - rad, 0.0, 1.0) ** 2.2 * 14.0
    for c in range(3):
        bg[:, :, c] = np.clip(bg[:, :, c] + glow, 0.0, 255.0)
    bg[:, :, 3] = 255.0

    canvas = Image.fromarray(np.round(bg).astype(np.uint8), mode="RGBA")
    canvas.alpha_composite(centered_transparent(mark, size, mark_scale))
    return canvas.convert("RGB")


def monochrome_white(img: Image.Image, size: int, content_fraction: float) -> Image.Image:
    base = centered_transparent(img, size, content_fraction)
    arr = np.asarray(base).copy()
    alpha = arr[:, :, 3]
    arr[:, :, 0] = 255
    arr[:, :, 1] = 255
    arr[:, :, 2] = 255
    arr[:, :, 3] = alpha
    return Image.fromarray(arr, mode="RGBA")


def main() -> None:
    if not MASTER_MARK.exists():
        raise FileNotFoundError(f"Missing master Romulus mark: {MASTER_MARK}")

    mark = Image.open(MASTER_MARK).convert("RGBA")

    # Ensure assets/logos/romulus-logo.png stays strictly synced with prod squircle badge
    prod_cfg = VARIANTS["prod"]
    prod_logo = build_squircle_badge(
        mark, 1024, prod_cfg["top_rgb"], prod_cfg["bot_rgb"], margin_ratio=0.035, mark_scale=0.84
    )
    prod_logo.save(MASTER_LOGO, format="PNG", optimize=True)

    # 1. Regenerate Romulus brand assets for prod, nightly, and dev
    for variant, cfg in VARIANTS.items():
        out_dir = REPO_ROOT / "assets" / variant
        if out_dir.exists():
            shutil.rmtree(out_dir)
        out_dir.mkdir(parents=True, exist_ok=True)
        prefix = cfg["prefix"]
        top_rgb = cfg["top_rgb"]
        bot_rgb = cfg["bot_rgb"]

        badge_full = build_squircle_badge(
            mark, 1024, top_rgb, bot_rgb, margin_ratio=0.035, mark_scale=0.84
        )
        # macOS HIG squircle sits at ~83% of the 1024px canvas so Dock sizing matches native apps
        badge_macos = build_squircle_badge(
            mark, 1024, top_rgb, bot_rgb, margin_ratio=0.085, mark_scale=0.76
        )

        build_full_bleed_square(mark, 1024, top_rgb, bot_rgb, mark_scale=0.84).save(
            out_dir / f"{prefix}-ios-1024.png", format="PNG", optimize=True
        )
        badge_macos.save(out_dir / f"{prefix}-macos-1024.png", format="PNG", optimize=True)
        badge_full.save(out_dir / f"{prefix}-universal-1024.png", format="PNG", optimize=True)

        badge_full.save(out_dir / f"{prefix}-windows.ico", format="ICO", sizes=WINDOWS_ICO_SIZES)
        badge_full.save(out_dir / f"{prefix}-web-favicon.ico", format="ICO", sizes=FAVICON_ICO_SIZES)
        resize_rgba(badge_full, 16).save(out_dir / f"{prefix}-web-favicon-16x16.png", format="PNG", optimize=True)
        resize_rgba(badge_full, 32).save(out_dir / f"{prefix}-web-favicon-32x32.png", format="PNG", optimize=True)
        build_full_bleed_square(mark, 180, top_rgb, bot_rgb, mark_scale=0.84).save(
            out_dir / f"{prefix}-web-apple-touch-180.png", format="PNG", optimize=True
        )
        resize_rgba(badge_full, 192).save(out_dir / f"{prefix}-web-icon-192x192.png", format="PNG", optimize=True)
        resize_rgba(badge_full, 512).save(out_dir / f"{prefix}-web-icon-512x512.png", format="PNG", optimize=True)

    # 2. Populate apps/web/public/ from production Romulus icons
    web_public = REPO_ROOT / "apps" / "web" / "public"
    prod_dir = REPO_ROOT / "assets" / "prod"
    web_copies = {
        "romulus-web-favicon.ico": "favicon.ico",
        "romulus-web-favicon-16x16.png": "favicon-16x16.png",
        "romulus-web-favicon-32x32.png": "favicon-32x32.png",
        "romulus-web-apple-touch-180.png": "apple-touch-icon.png",
        "romulus-web-icon-192x192.png": "icon-192x192.png",
        "romulus-web-icon-512x512.png": "icon-512x512.png",
    }
    for src_name, dst_name in web_copies.items():
        shutil.copy2(prod_dir / src_name, web_public / dst_name)
    shutil.copy2(MASTER_LOGO, web_public / "romulus-logo.png")

    # 3. Regenerate apps/mobile/assets/ Android adaptive, monochrome, notification & splash icons
    mobile_assets = REPO_ROOT / "apps" / "mobile" / "assets"
    if mobile_assets.exists():
        centered_transparent(mark, 432, 0.62).save(
            mobile_assets / "android-icon-foreground.png", format="PNG", optimize=True
        )
        monochrome_white(mark, 432, 0.62).save(
            mobile_assets / "android-icon-mark.png", format="PNG", optimize=True
        )
        monochrome_white(mark, 96, 0.80).save(
            mobile_assets / "android-notification-icon.png", format="PNG", optimize=True
        )
        Image.new("RGBA", (432, 432), VARIANTS["dev"]["opaque_bg"]).save(
            mobile_assets / "android-icon-background-dev.png", format="PNG", optimize=True
        )
        Image.new("RGBA", (432, 432), VARIANTS["nightly"]["opaque_bg"]).save(
            mobile_assets / "android-icon-background-nightly.png", format="PNG", optimize=True
        )
        for suffix in ("prod", "dev", "nightly"):
            centered_transparent(mark, 1152, 0.54).save(
                mobile_assets / f"android-splash-icon-{suffix}.png", format="PNG", optimize=True
            )

    # 4. Update assets/README.md
    (REPO_ROOT / "assets" / "README.md").write_text(
        "# Romulus Brand Assets\n\n"
        "All platform icons in `assets/{prod,dev,nightly}/`, `apps/web/public/`, and `apps/mobile/assets/`\n"
        "are generated deterministically from `assets/logos/romulus-mark.png` (and saved to `assets/logos/romulus-logo.png`) via:\n\n"
        "```sh\n"
        "python scripts/generate-romulus-icons.py\n"
        "```\n",
        encoding="utf-8",
    )

    print("Generated all Romulus icons cleanly from", MASTER_MARK)


if __name__ == "__main__":
    main()
