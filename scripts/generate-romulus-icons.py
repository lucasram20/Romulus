#!/usr/bin/env python3
"""Generate all Romulus desktop, web, and mobile icons from assets/logos/romulus-logo.png."""

from pathlib import Path
import shutil
import numpy as np
from PIL import Image

REPO_ROOT = Path(__file__).resolve().parent.parent
MASTER_LOGO = REPO_ROOT / "assets" / "logos" / "romulus-logo.png"

VARIANTS = {
    "prod": {
        "prefix": "romulus",
        "opaque_bg": (18, 18, 20, 255),  # #121214 dark obsidian matching approved dark preview
    },
    "nightly": {
        "prefix": "romulus-nightly",
        "opaque_bg": (27, 22, 44, 255),  # #1B162C subtle deep violet-slate
    },
    "dev": {
        "prefix": "romulus-dev",
        "opaque_bg": (27, 40, 56, 255),  # #1B2838 subtle steel-slate
    },
}

WINDOWS_ICO_SIZES = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
FAVICON_ICO_SIZES = [(16, 16), (32, 32), (48, 48)]


def resize_rgba(img: Image.Image, size: int) -> Image.Image:
    return img.resize((size, size), Image.Resampling.LANCZOS)


def on_solid_bg(img: Image.Image, size: int, bg_rgba: tuple[int, int, int, int], pad_fraction: float = 0.0) -> Image.Image:
    canvas = Image.new("RGBA", (size, size), bg_rgba)
    inner_size = max(1, round(size * (1.0 - 2.0 * pad_fraction)))
    fg = resize_rgba(img, inner_size)
    offset = (size - inner_size) // 2
    canvas.alpha_composite(fg, (offset, offset))
    return canvas.convert("RGB")


def centered_transparent(img: Image.Image, size: int, content_fraction: float) -> Image.Image:
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    inner_size = max(1, round(size * content_fraction))
    fg = resize_rgba(img, inner_size)
    offset = (size - inner_size) // 2
    canvas.alpha_composite(fg, (offset, offset))
    return canvas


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
    if not MASTER_LOGO.exists():
        raise FileNotFoundError(f"Missing master Romulus logo: {MASTER_LOGO}")

    master = Image.open(MASTER_LOGO).convert("RGBA")

    # 1. Clean legacy T3 icon folders and regenerate Romulus brand assets
    for variant, cfg in VARIANTS.items():
        out_dir = REPO_ROOT / "assets" / variant
        if out_dir.exists():
            shutil.rmtree(out_dir)
        out_dir.mkdir(parents=True, exist_ok=True)
        prefix = cfg["prefix"]
        bg = cfg["opaque_bg"]

        # iOS requires opaque square icon; macOS/Linux/Windows/Web keep clean transparency
        on_solid_bg(master, 1024, bg).save(out_dir / f"{prefix}-ios-1024.png", format="PNG", optimize=True)
        resize_rgba(master, 1024).save(out_dir / f"{prefix}-macos-1024.png", format="PNG", optimize=True)
        resize_rgba(master, 1024).save(out_dir / f"{prefix}-universal-1024.png", format="PNG", optimize=True)

        master.save(out_dir / f"{prefix}-windows.ico", format="ICO", sizes=WINDOWS_ICO_SIZES)
        master.save(out_dir / f"{prefix}-web-favicon.ico", format="ICO", sizes=FAVICON_ICO_SIZES)
        resize_rgba(master, 16).save(out_dir / f"{prefix}-web-favicon-16x16.png", format="PNG", optimize=True)
        resize_rgba(master, 32).save(out_dir / f"{prefix}-web-favicon-32x32.png", format="PNG", optimize=True)
        on_solid_bg(master, 180, bg).save(out_dir / f"{prefix}-web-apple-touch-180.png", format="PNG", optimize=True)
        resize_rgba(master, 192).save(out_dir / f"{prefix}-web-icon-192x192.png", format="PNG", optimize=True)
        resize_rgba(master, 512).save(out_dir / f"{prefix}-web-icon-512x512.png", format="PNG", optimize=True)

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
        centered_transparent(master, 432, 0.62).save(
            mobile_assets / "android-icon-foreground.png", format="PNG", optimize=True
        )
        monochrome_white(master, 432, 0.62).save(
            mobile_assets / "android-icon-mark.png", format="PNG", optimize=True
        )
        monochrome_white(master, 96, 0.78).save(
            mobile_assets / "android-notification-icon.png", format="PNG", optimize=True
        )
        Image.new("RGBA", (432, 432), VARIANTS["dev"]["opaque_bg"]).save(
            mobile_assets / "android-icon-background-dev.png", format="PNG", optimize=True
        )
        Image.new("RGBA", (432, 432), VARIANTS["nightly"]["opaque_bg"]).save(
            mobile_assets / "android-icon-background-nightly.png", format="PNG", optimize=True
        )
        for suffix in ("prod", "dev", "nightly"):
            centered_transparent(master, 1152, 0.56).save(
                mobile_assets / f"android-splash-icon-{suffix}.png", format="PNG", optimize=True
            )

    # 4. Update assets/README.md
    (REPO_ROOT / "assets" / "README.md").write_text(
        "# Romulus Brand Assets\n\n"
        "All platform icons in `assets/{prod,dev,nightly}/`, `apps/web/public/`, and `apps/mobile/assets/`\n"
        "are generated deterministically from `assets/logos/romulus-logo.png` via:\n\n"
        "```sh\n"
        "python scripts/generate-romulus-icons.py\n"
        "```\n",
        encoding="utf-8",
    )

    print("Generated all Romulus icons cleanly from", MASTER_LOGO)


if __name__ == "__main__":
    main()
