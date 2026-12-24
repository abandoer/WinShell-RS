"""Generate the original WinShell-RS installer icon (no third-party assets).

The mark is an original composition: three staggered, translucent "shell panes"
(fanned like a layered workspace) with a warm four-point spark. It deliberately
avoids four-pane grids, window flags, swirls, letter marks or any existing brand
silhouettes.
"""
from __future__ import annotations

import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = ROOT / "apps" / "win-installer" / "assets"
S = 1024


def lerp(a: tuple[int, int, int], b: tuple[int, int, int], t: float) -> tuple[int, int, int]:
    t = max(0.0, min(1.0, t))
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


def rounded_mask(size: int, box: tuple[int, int, int, int], radius: int) -> Image.Image:
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).rounded_rectangle(box, radius=radius, fill=255)
    return mask


def draw_tile() -> Image.Image:
    # Diagonal deep-azure gradient with soft cyan / violet ambient glows.
    pixels = []
    for y in range(S):
        for x in range(S):
            t = (x + y) / (2.0 * (S - 1))
            if t < 0.55:
                c = lerp((30, 111, 226), (15, 82, 190), t / 0.55)
            else:
                c = lerp((15, 82, 190), (9, 43, 128), (t - 0.55) / 0.45)
            # Cyan glow at upper-left.
            d1 = math.hypot(x - 270.0, y - 205.0) / 620.0
            if d1 < 1.0:
                k = (1.0 - d1) ** 2.1 * 0.42
                c = (min(255, round(c[0] + 56 * k)), min(255, round(c[1] + 150 * k)), min(255, round(c[2] + 215 * k)))
            # Subtle indigo lift at lower-right.
            d2 = math.hypot(x - 820.0, y - 840.0) / 520.0
            if d2 < 1.0:
                k = (1.0 - d2) ** 2.0 * 0.22
                c = (min(255, round(c[0] + 105 * k)), min(255, round(c[1] + 62 * k)), min(255, round(c[2] + 195 * k)))
            pixels.append((c[0], c[1], c[2], 255))
    tile = Image.new("RGBA", (S, S))
    tile.putdata(pixels)
    mask = rounded_mask(S, (64, 64, 960, 960), 224)
    out = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    out.paste(tile, (0, 0), mask)

    # Crisp inner rim for a Fluent-style glass edge.
    d = ImageDraw.Draw(out)
    d.rounded_rectangle((67, 67, 957, 957), radius=222, outline=(255, 255, 255, 46), width=5)
    d.rounded_rectangle((78, 78, 946, 946), radius=212, outline=(255, 255, 255, 20), width=2)
    return out


def rounded_pane(size: int, fill: tuple[int, int, int, int], outline: tuple[int, int, int, int]) -> Image.Image:
    pane = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(pane)
    d.rounded_rectangle((6, 6, size - 6, size - 6), radius=82, fill=fill, outline=outline, width=5)
    return pane


def rotated_pane(
    base: Image.Image,
    center: tuple[int, int],
    size: tuple[int, int],
    angle: float,
    pane: Image.Image,
) -> None:
    work = pane.resize((size[0], size[1]), Image.Resampling.LANCZOS)
    rotated = work.rotate(angle, resample=Image.Resampling.BICUBIC, expand=True)
    px = round(center[0] - rotated.width / 2)
    py = round(center[1] - rotated.height / 2)
    base.alpha_composite(rotated, (px, py))


def draw_spark(base: Image.Image, cx: float, cy: float, r: float, color_top: tuple[int, int, int], color_bottom: tuple[int, int, int]) -> None:
    layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    k = r * 0.20
    pts = [
        (cx, cy - r),
        (cx + k, cy - k),
        (cx + r, cy),
        (cx + k, cy + k),
        (cx, cy + r),
        (cx - k, cy + k),
        (cx - r, cy),
        (cx - k, cy - k),
    ]
    d.polygon(pts, fill=color_bottom + (255,))
    # Vertical warm highlight gradient clipped to the sparkle mask.
    grad = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    gp = []
    for y in range(S):
        t = (y - (cy - r)) / (2 * r)
        c = lerp(color_top, color_bottom, t)
        gp.append(c + (255,))
    grad.putdata([c for c in gp for _ in range(S)])
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).polygon(pts, fill=255)
    # Soft halo for lift.
    halo = layer.filter(ImageFilter.GaussianBlur(16))
    base.alpha_composite(halo)
    base.paste(grad, (0, 0), mask)


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    icon = draw_tile()

    # Three fanned shell panes: translucent back / mid layers, solid front pane.
    back = rounded_pane(440, (255, 255, 255, 30), (255, 255, 255, 74))
    rotated_pane(icon, (432, 548), (372, 448), 14.0, back)

    mid = rounded_pane(440, (255, 255, 255, 78), (255, 255, 255, 132))
    rotated_pane(icon, (494, 536), (392, 460), 4.5, mid)

    # Soft shadow under the front pane.
    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    sd = ImageDraw.Draw(shadow)
    sd.rounded_rectangle((392, 356, 790, 790), radius=86, fill=(2, 22, 72, 110))
    shadow = shadow.rotate(-7.0, resample=Image.Resampling.BICUBIC, center=(591, 573))
    shadow = shadow.filter(ImageFilter.GaussianBlur(26))
    icon.alpha_composite(shadow)

    front = Image.new("RGBA", (400, 460), (0, 0, 0, 0))
    fd = ImageDraw.Draw(front)
    fd.rounded_rectangle((4, 4, 396, 456), radius=84, fill=(250, 253, 255, 255), outline=(255, 255, 255, 220), width=5)
    # Subtle cool tint at the bottom of the front pane.
    tint = Image.new("RGBA", (400, 460), (0, 0, 0, 0))
    td = ImageDraw.Draw(tint)
    td.rounded_rectangle((4, 4, 396, 456), radius=84, fill=(206, 228, 255, 70))
    mask = rounded_mask(460, (4, 4, 396, 456), 84).resize((400, 460))
    front.alpha_composite(Image.composite(tint, Image.new("RGBA", (400, 460), (0, 0, 0, 0)), mask))
    fd = ImageDraw.Draw(front)
    # Minimal window glyph: an accent pill and two quiet content bars.
    fd.rounded_rectangle((84, 98, 246, 140), radius=21, fill=(26, 108, 222, 255))
    fd.rounded_rectangle((84, 178, 292, 200), radius=11, fill=(201, 219, 242, 255))
    fd.rounded_rectangle((84, 222, 238, 244), radius=11, fill=(218, 231, 247, 255))
    front = front.rotate(-7.0, resample=Image.Resampling.BICUBIC, expand=True)
    icon.alpha_composite(front, (round(565 - front.width / 2), round(566 - front.height / 2)))

    # Warm original four-point spark (top-right), with a tiny companion glint.
    draw_spark(icon, 728.0, 302.0, 78.0, (255, 214, 112), (252, 139, 44))
    glint = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glint)
    gd.ellipse((676, 232, 700, 256), fill=(255, 255, 255, 210))
    icon.alpha_composite(glint)

    # Output preview, 256px PNG and multi-resolution ICO.
    preview = OUT_DIR / "winshell-installer-preview.png"
    icon.save(preview)
    icon.resize((256, 256), Image.Resampling.LANCZOS).save(OUT_DIR / "winshell-installer-256.png")
    ico_path = OUT_DIR / "winshell-installer.ico"
    icon.save(
        ico_path,
        format="ICO",
        sizes=[(16, 16), (20, 20), (24, 24), (32, 32), (40, 40), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    print(f"wrote {ico_path} ({ico_path.stat().st_size} bytes)")
    print(f"wrote {preview}")


if __name__ == "__main__":
    main()