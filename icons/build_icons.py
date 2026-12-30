"""Master SVG & raster icon generator for the `mono` suite (Neutral Studio).

Generates:
  1. Master 64x64 rounded-square module SVGs (`mono-core/icons/svg/<app>.svg`)
  2. Dedicated pixel-snapped 16x16 tray SVGs without outer frame (`mono-core/icons/svg_16/<app>.svg`)
  3. Multi-size Windows `.ico` (16px pixel-snapped + 32/48/256px module)
  4. Raw RGBA buffers (`icon_16.rgba`, `icon_32.rgba`, `icon_64.rgba`) for tray & eframe
  5. Web assets (`favicon.ico`, `favicon-32.png`, `apple-touch-icon.png`, `og-image.png`)
  6. Visual contact sheet (`mono-core/icons/dist/contact_sheet.png`) for inspection

Usage:
  python mono-core/icons/build_icons.py
  python mono-core/icons/build_icons.py --install monohub
"""
from __future__ import annotations

import argparse
import io
import math
import shutil
import struct
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ICONS_DIR = ROOT / "icons"
SVG_DIR = ICONS_DIR / "svg"
SVG16_DIR = ICONS_DIR / "svg_16"
DIST_DIR = ICONS_DIR / "dist"
SCRATCH_ROOT = ROOT.parent

# Neutral Studio icon palette
BG_PLATE = (20, 20, 20, 255)        # #141414
BORDER_PLATE = (46, 46, 46, 255)    # #2E2E2E
BORDER_TRAY_16 = (63, 63, 63, 255)  # #3F3F3F (higher contrast for 16px dark tile)
FG_MAIN = (237, 237, 237, 255)      # #EDEDED
FG_DIM = (128, 128, 128, 255)       # #808080
OK_GREEN = (59, 165, 108, 255)      # #3BA56C (Neutral Studio Dark ok)

# Shared B3 "m." path segments in 64x64 space (even 5.9px stems, optically centered)
MONO_M_PATH_64 = (
    "M12 44V21.5H17.7V25"
    "C19.2 22.5 21.5 21 24.4 21"
    "C27.4 21 29.6 22.6 30.7 25.3"
    "C32.2 22.5 34.7 21 37.9 21"
    "C42.5 21 45.3 24.2 45.3 29.5"
    "V44H39.4V30.4"
    "C39.4 27.4 37.9 25.9 35.6 25.9"
    "C33.2 25.9 31.6 27.6 31.6 30.7"
    "V44H25.7V30.4"
    "C25.7 27.4 24.2 25.9 21.9 25.9"
    "C19.5 25.9 17.9 27.6 17.9 30.7"
    "V44H12Z"
)

APPS = [
    ("mono", "monohub", "monohub.ico"),
    ("bar", "monobar", "monobar.ico"),
    ("mix", "monomix", "monomix.ico"),
    ("track", "monotrack", "monotrack.ico"),
    ("led", "monoled", "monoled.ico"),
    ("vpn", "monovpn", "monovpn.ico"),
    ("cap", "monocap", "monocap.ico"),
    ("press", "monopress", "monopress.ico"),
    ("drop", "monodrop", "monodrop.ico"),
]


# ─────────────────────────────────────────────────────────────────────────────
# 1. Master 64x64 SVGs (rounded-square module, integer rx=14)
# ─────────────────────────────────────────────────────────────────────────────

def svg_wrapper_64(inner: str) -> str:
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64">\n'
        '  <rect x="2" y="2" width="60" height="60" rx="14" fill="#141414" stroke="#2E2E2E" stroke-width="2"/>\n'
        f"{inner}"
        "</svg>\n"
    )


MASTER_SVG_64 = {
    "mono": svg_wrapper_64(
        f'  <path d="{MONO_M_PATH_64}" fill="#EDEDED"/>\n'
        '  <rect x="47.5" y="38.2" width="5.8" height="5.8" rx="1.5" fill="#EDEDED"/>\n'
    ),
    "bar": svg_wrapper_64(
        '  <rect x="15" y="18" width="34" height="5" rx="2.5" fill="#EDEDED"/>\n'
        '  <rect x="15" y="29.5" width="24" height="5" rx="2.5" fill="#808080"/>\n'
        '  <rect x="15" y="41" width="16" height="5" rx="2.5" fill="#808080"/>\n'
        '  <rect x="41" y="41" width="8" height="5" rx="2.5" fill="#EDEDED"/>\n'
    ),
    "mix": svg_wrapper_64(
        '  <rect x="17" y="16" width="6" height="32" rx="3" fill="#2E2E2E"/>\n'
        '  <rect x="17" y="28" width="6" height="20" rx="3" fill="#808080"/>\n'
        '  <rect x="29" y="16" width="6" height="32" rx="3" fill="#2E2E2E"/>\n'
        '  <rect x="29" y="20" width="6" height="28" rx="3" fill="#EDEDED"/>\n'
        '  <rect x="41" y="16" width="6" height="32" rx="3" fill="#2E2E2E"/>\n'
        '  <rect x="41" y="34" width="6" height="14" rx="3" fill="#808080"/>\n'
    ),
    "track": svg_wrapper_64(
        '  <circle cx="32" cy="32" r="16" fill="none" stroke="#808080" stroke-width="4"/>\n'
        '  <path d="M32 22V32L40 37" fill="none" stroke="#EDEDED" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>\n'
    ),
    "led": svg_wrapper_64(
        '  <circle cx="32" cy="32" r="7" fill="#EDEDED"/>\n'
        '  <path d="M32 14V20M32 44V50M14 32H20M44 32H50" stroke="#808080" stroke-width="4" stroke-linecap="round"/>\n'
    ),
    "vpn": svg_wrapper_64(
        '  <path d="M32 14L47 20V32C47 41.5 40.5 47.5 32 50C23.5 47.5 17 41.5 17 32V20L32 14Z" fill="none" stroke="#808080" stroke-width="4" stroke-linejoin="round"/>\n'
        '  <circle cx="32" cy="32" r="5" fill="#EDEDED"/>\n'
    ),
    "cap": svg_wrapper_64(
        '  <path d="M16 25V16H25M39 16H48V25M48 39V48H39M25 48H16V39" fill="none" stroke="#808080" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>\n'
        '  <circle cx="32" cy="32" r="6" fill="#EDEDED"/>\n'
    ),
    "press": svg_wrapper_64(
        '  <rect x="30" y="16" width="4" height="32" rx="2" fill="#EDEDED"/>\n'
        '  <path d="M14 32H24M19.5 26.5L25 32L19.5 37.5M50 32H40M44.5 26.5L39 32L44.5 37.5" fill="none" stroke="#808080" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>\n'
    ),
    "drop": svg_wrapper_64(
        '  <path d="M23 45V19M16.5 25.5L23 19L29.5 25.5" fill="none" stroke="#808080" stroke-width="4.2" stroke-linecap="round" stroke-linejoin="round"/>\n'
        '  <path d="M41 19V45M34.5 38.5L41 45L47.5 38.5" fill="none" stroke="#EDEDED" stroke-width="4.2" stroke-linecap="round" stroke-linejoin="round"/>\n'
    ),
}


# ─────────────────────────────────────────────────────────────────────────────
# 2. Dedicated 16x16 pixel-snapped tray SVGs (NO outer frame, crisp 1px strokes)
# ─────────────────────────────────────────────────────────────────────────────

def svg_wrapper_16(inner: str) -> str:
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" width="16" height="16" shape-rendering="crispEdges">\n'
        f"{inner}"
        "</svg>\n"
    )


TRAY_SVG_16 = {
    # B3 Dark Tile m.: self-contained dark rounded badge with crisp border + smooth m.
    "mono": (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" width="16" height="16">\n'
        '  <rect x="1" y="1" width="14" height="14" rx="3.5" fill="#141414" stroke="#3F3F3F" stroke-width="1"/>\n'
        '  <g transform="scale(0.25)">\n'
        f'    <path d="{MONO_M_PATH_64}" fill="#EDEDED"/>\n'
        '    <rect x="47.5" y="38.2" width="5.8" height="5.8" rx="1.5" fill="#EDEDED"/>\n'
        '  </g>\n'
        '</svg>\n'
    ),
    # 3 pixel-snapped horizontal lines + anchor dot
    "bar": svg_wrapper_16(
        '  <rect x="2" y="3" width="12" height="2" fill="#EDEDED"/>\n'
        '  <rect x="2" y="7" width="8" height="2" fill="#A8A8A8"/>\n'
        '  <rect x="2" y="11" width="5" height="2" fill="#A8A8A8"/>\n'
        '  <rect x="11" y="11" width="3" height="2" fill="#EDEDED"/>\n'
    ),
    # 3 vertical equalizer columns (2px wide, integer heights)
    "mix": svg_wrapper_16(
        '  <rect x="3" y="7" width="2" height="7" fill="#A8A8A8"/>\n'
        '  <rect x="7" y="3" width="2" height="11" fill="#EDEDED"/>\n'
        '  <rect x="11" y="9" width="2" height="5" fill="#A8A8A8"/>\n'
    ),
    # Pixel-snapped 1px clock frame + 1px hands
    "track": svg_wrapper_16(
        '  <rect x="5" y="2" width="6" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="5" y="13" width="6" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="2" y="5" width="1" height="6" fill="#A8A8A8"/>\n'
        '  <rect x="13" y="5" width="1" height="6" fill="#A8A8A8"/>\n'
        '  <rect x="3" y="3" width="2" height="1" fill="#A8A8A8"/><rect x="3" y="4" width="1" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="11" y="3" width="2" height="1" fill="#A8A8A8"/><rect x="12" y="4" width="1" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="3" y="12" width="2" height="1" fill="#A8A8A8"/><rect x="3" y="11" width="1" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="11" y="12" width="2" height="1" fill="#A8A8A8"/><rect x="12" y="11" width="1" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="7" y="4" width="1" height="5" fill="#EDEDED"/>\n'
        '  <rect x="7" y="8" width="4" height="1" fill="#EDEDED"/>\n'
    ),
    # Crisp 4x4 core + 4 cardinal 1px rays
    "led": svg_wrapper_16(
        '  <rect x="6" y="6" width="4" height="4" fill="#EDEDED"/>\n'
        '  <rect x="7" y="2" width="2" height="2" fill="#A8A8A8"/>\n'
        '  <rect x="7" y="12" width="2" height="2" fill="#A8A8A8"/>\n'
        '  <rect x="2" y="7" width="2" height="2" fill="#A8A8A8"/>\n'
        '  <rect x="12" y="7" width="2" height="2" fill="#A8A8A8"/>\n'
    ),
    # Pixel-snapped 1px shield + 2x2 center dot
    "vpn": svg_wrapper_16(
        '  <rect x="4" y="2" width="8" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="3" y="3" width="1" height="6" fill="#A8A8A8"/>\n'
        '  <rect x="12" y="3" width="1" height="6" fill="#A8A8A8"/>\n'
        '  <rect x="4" y="9" width="1" height="2" fill="#A8A8A8"/>\n'
        '  <rect x="11" y="9" width="1" height="2" fill="#A8A8A8"/>\n'
        '  <rect x="5" y="11" width="2" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="9" y="11" width="2" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="7" y="12" width="2" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="7" y="6" width="2" height="2" fill="#EDEDED"/>\n'
    ),
    # 4 crisp 1px viewfinder brackets + 4x4 center dot
    "cap": svg_wrapper_16(
        '  <rect x="2" y="2" width="4" height="1" fill="#A8A8A8"/><rect x="2" y="2" width="1" height="4" fill="#A8A8A8"/>\n'
        '  <rect x="10" y="2" width="4" height="1" fill="#A8A8A8"/><rect x="13" y="2" width="1" height="4" fill="#A8A8A8"/>\n'
        '  <rect x="2" y="13" width="4" height="1" fill="#A8A8A8"/><rect x="2" y="10" width="1" height="4" fill="#A8A8A8"/>\n'
        '  <rect x="10" y="13" width="4" height="1" fill="#A8A8A8"/><rect x="13" y="10" width="1" height="4" fill="#A8A8A8"/>\n'
        '  <rect x="6" y="6" width="4" height="4" fill="#EDEDED"/>\n'
    ),
    # 2px center bar + crisp 1px inward arrows
    "press": svg_wrapper_16(
        '  <rect x="7" y="2" width="2" height="12" fill="#EDEDED"/>\n'
        '  <rect x="2" y="7" width="4" height="2" fill="#A8A8A8"/>\n'
        '  <rect x="4" y="6" width="1" height="4" fill="#A8A8A8"/>\n'
        '  <rect x="10" y="7" width="4" height="2" fill="#A8A8A8"/>\n'
        '  <rect x="11" y="6" width="1" height="4" fill="#A8A8A8"/>\n'
    ),
    # Crisp bidirectional up/down drop arrows
    "drop": svg_wrapper_16(
        '  <rect x="4" y="3" width="2" height="10" fill="#A8A8A8"/>\n'
        '  <rect x="3" y="4" width="4" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="2" y="5" width="6" height="1" fill="#A8A8A8"/>\n'
        '  <rect x="10" y="3" width="2" height="10" fill="#EDEDED"/>\n'
        '  <rect x="9" y="11" width="4" height="1" fill="#EDEDED"/>\n'
        '  <rect x="8" y="10" width="6" height="1" fill="#EDEDED"/>\n'
    ),
}


# ─────────────────────────────────────────────────────────────────────────────
# 3. Exact rasterizers (pixel-snapped 16x16 + 4x supersampled module 32/48/64/256)
# ─────────────────────────────────────────────────────────────────────────────

def _mono_m_polygon_64(steps: int = 16) -> list[tuple[float, float]]:
    """Sample the cubic Bezier curves of MONO_M_PATH_64 into a smooth polygon."""
    pts: list[tuple[float, float]] = [(12.0, 44.0), (12.0, 21.5), (17.7, 21.5), (17.7, 25.0)]

    def cubic(p1: tuple[float, float], p2: tuple[float, float], p3: tuple[float, float]) -> None:
        x0, y0 = pts[-1]
        x1, y1 = p1
        x2, y2 = p2
        x3, y3 = p3
        for i in range(1, steps + 1):
            t = i / steps
            mt = 1.0 - t
            x = mt**3 * x0 + 3 * mt**2 * t * x1 + 3 * mt * t**2 * x2 + t**3 * x3
            y = mt**3 * y0 + 3 * mt**2 * t * y1 + 3 * mt * t**2 * y2 + t**3 * y3
            pts.append((x, y))

    cubic((19.2, 22.5), (21.5, 21.0), (24.4, 21.0))
    cubic((27.4, 21.0), (29.6, 22.6), (30.7, 25.3))
    cubic((32.2, 22.5), (34.7, 21.0), (37.9, 21.0))
    cubic((42.5, 21.0), (45.3, 24.2), (45.3, 29.5))
    pts.extend([(45.3, 44.0), (39.4, 44.0), (39.4, 30.4)])
    cubic((39.4, 27.4), (37.9, 25.9), (35.6, 25.9))
    cubic((33.2, 25.9), (31.6, 27.6), (31.6, 30.7))
    pts.extend([(31.6, 44.0), (25.7, 44.0), (25.7, 30.4)])
    cubic((25.7, 27.4), (24.2, 25.9), (21.9, 25.9))
    cubic((19.5, 25.9), (17.9, 27.6), (17.9, 30.7))
    pts.extend([(17.9, 44.0), (12.0, 44.0)])
    return pts


def _draw_mono_m_glyph(d: ImageDraw.ImageDraw, s: float, fg=FG_MAIN) -> None:
    poly = [(x * s, y * s) for x, y in _mono_m_polygon_64()]
    d.polygon(poly, fill=fg)
    d.rounded_rectangle(
        [47.5 * s, 38.2 * s, 53.3 * s, 44.0 * s],
        radius=1.5 * s,
        fill=fg,
    )


def render_16_tray(app: str, fg=FG_MAIN, dim=(168, 168, 168, 255)) -> Image.Image:
    """16x16 tray icon: B3 Dark Tile m. for mono, pixel-snapped glyphs for child apps."""
    if app == "mono":
        # 8x supersampled Dark Tile m. (self-contained dark badge visible on Dark & Light taskbars)
        ss = 8
        canvas = 16 * ss
        s = canvas / 64.0
        img = Image.new("RGBA", (canvas, canvas), (0, 0, 0, 0))
        d = ImageDraw.Draw(img)
        pad = round(0.5 * ss)
        d.rounded_rectangle(
            [pad, pad, canvas - pad - 1, canvas - pad - 1],
            radius=round(3.5 * ss),
            fill=BG_PLATE,
            outline=BORDER_TRAY_16,
            width=ss,
        )
        _draw_mono_m_glyph(d, s, FG_MAIN)
        return img.resize((16, 16), Image.Resampling.LANCZOS)

    img = Image.new("RGBA", (16, 16), (0, 0, 0, 0))
    px = img.load()

    def rect(x: int, y: int, w: int, h: int, col):
        for yy in range(y, y + h):
            for xx in range(x, x + w):
                if 0 <= xx < 16 and 0 <= yy < 16:
                    px[xx, yy] = col

    if app == "bar":
        rect(2, 3, 12, 2, fg)
        rect(2, 7, 8, 2, dim)
        rect(2, 11, 5, 2, dim)
        rect(11, 11, 3, 2, fg)
    elif app == "mix":
        rect(3, 7, 2, 7, dim)
        rect(7, 3, 2, 11, fg)
        rect(11, 9, 2, 5, dim)
    elif app == "track":
        rect(5, 2, 6, 1, dim)
        rect(5, 13, 6, 1, dim)
        rect(2, 5, 1, 6, dim)
        rect(13, 5, 1, 6, dim)
        for x, y in [(3, 3), (4, 3), (3, 4), (11, 3), (12, 3), (12, 4),
                     (3, 12), (4, 12), (3, 11), (11, 12), (12, 12), (12, 11)]:
            px[x, y] = dim
        rect(7, 4, 1, 5, fg)
        rect(7, 8, 4, 1, fg)
    elif app == "led":
        rect(6, 6, 4, 4, fg)
        rect(7, 2, 2, 2, dim)
        rect(7, 12, 2, 2, dim)
        rect(2, 7, 2, 2, dim)
        rect(12, 7, 2, 2, dim)
    elif app == "vpn":
        rect(4, 2, 8, 1, dim)
        rect(3, 3, 1, 6, dim)
        rect(12, 3, 1, 6, dim)
        rect(4, 9, 1, 2, dim)
        rect(11, 9, 1, 2, dim)
        rect(5, 11, 2, 1, dim)
        rect(9, 11, 2, 1, dim)
        rect(7, 12, 2, 1, dim)
        rect(7, 6, 2, 2, fg)
    elif app == "cap":
        rect(2, 2, 4, 1, dim); rect(2, 2, 1, 4, dim)
        rect(10, 2, 4, 1, dim); rect(13, 2, 1, 4, dim)
        rect(2, 13, 4, 1, dim); rect(2, 10, 1, 4, dim)
        rect(10, 13, 4, 1, dim); rect(13, 10, 1, 4, dim)
        rect(6, 6, 4, 4, fg)
    elif app == "press":
        rect(7, 2, 2, 12, fg)
        rect(2, 7, 4, 2, dim); rect(4, 6, 1, 4, dim)
        rect(10, 7, 4, 2, dim); rect(11, 6, 1, 4, dim)
    elif app == "drop":
        rect(4, 3, 2, 10, dim); rect(3, 4, 4, 1, dim); rect(2, 5, 6, 1, dim)
        rect(10, 3, 2, 10, fg); rect(9, 11, 4, 1, fg); rect(8, 10, 6, 1, fg)

    return img


def render_module(app: str, size: int, fg_main=FG_MAIN) -> Image.Image:
    """4x supersampled rounded-square module matching MASTER_SVG_64 geometry."""
    ss = 4
    canvas = size * ss
    s = canvas / 64.0
    img = Image.new("RGBA", (canvas, canvas), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)

    # Outer rounded-square plate (rx=14 in 64px space -> integer rx on 32/64/256)
    pad = round(2 * s)
    rx = round(14 * s)
    bw = max(1, round(2 * s))
    border_col = BORDER_TRAY_16 if (app == "mono" and size <= 32) else BORDER_PLATE
    d.rounded_rectangle(
        [pad, pad, canvas - pad - 1, canvas - pad - 1],
        radius=rx,
        fill=BG_PLATE,
        outline=border_col,
        width=bw,
    )

    def rrect(x, y, w, h, r, fill=None, outline=None, width=0):
        d.rounded_rectangle(
            [x * s, y * s, (x + w) * s, (y + h) * s],
            radius=r * s,
            fill=fill,
            outline=outline,
            width=max(1, round(width * s)) if width else 0,
        )

    def cap_line(pts, col, width):
        w_px = max(1, round(width * s))
        rad = w_px / 2.0
        scaled = [(x * s, y * s) for x, y in pts]
        for i in range(len(scaled) - 1):
            d.line([scaled[i], scaled[i + 1]], fill=col, width=w_px)
        for x, y in scaled:
            d.ellipse([x - rad, y - rad, x + rad, y + rad], fill=col)

    if app == "mono":
        _draw_mono_m_glyph(d, s, FG_MAIN)
    elif app == "bar":
        rrect(15, 18, 34, 5, 2.5, fill=FG_MAIN)
        rrect(15, 29.5, 24, 5, 2.5, fill=FG_DIM)
        rrect(15, 41, 16, 5, 2.5, fill=FG_DIM)
        rrect(41, 41, 8, 5, 2.5, fill=FG_MAIN)
    elif app == "mix":
        rrect(17, 16, 6, 32, 3, fill=BORDER_PLATE)
        rrect(17, 28, 6, 20, 3, fill=FG_DIM)
        rrect(29, 16, 6, 32, 3, fill=BORDER_PLATE)
        rrect(29, 20, 6, 28, 3, fill=FG_MAIN)
        rrect(41, 16, 6, 32, 3, fill=BORDER_PLATE)
        rrect(41, 34, 6, 14, 3, fill=FG_DIM)
    elif app == "track":
        w_px = max(1, round(4 * s))
        d.ellipse([16 * s, 16 * s, 48 * s, 48 * s], outline=FG_DIM, width=w_px)
        cap_line([(32, 22), (32, 32), (40, 37)], FG_MAIN, 4)
    elif app == "led":
        d.ellipse([25 * s, 25 * s, 39 * s, 39 * s], fill=FG_MAIN)
        cap_line([(32, 14), (32, 20)], FG_DIM, 4)
        cap_line([(32, 44), (32, 50)], FG_DIM, 4)
        cap_line([(14, 32), (20, 32)], FG_DIM, 4)
        cap_line([(44, 32), (50, 32)], FG_DIM, 4)
    elif app == "vpn":
        pts = [(32, 14), (47, 20), (47, 32), (43.5, 41.5), (38, 47), (32, 50), (26, 47), (20.5, 41.5), (17, 32), (17, 20), (32, 14)]
        cap_line(pts, FG_DIM, 4)
        d.ellipse([27 * s, 27 * s, 37 * s, 37 * s], fill=fg_main)
    elif app == "cap":
        cap_line([(16, 25), (16, 16), (25, 16)], FG_DIM, 4)
        cap_line([(39, 16), (48, 16), (48, 25)], FG_DIM, 4)
        cap_line([(48, 39), (48, 48), (39, 48)], FG_DIM, 4)
        cap_line([(25, 48), (16, 48), (16, 39)], FG_DIM, 4)
        d.ellipse([26 * s, 26 * s, 38 * s, 38 * s], fill=FG_MAIN)
    elif app == "press":
        rrect(30, 16, 4, 32, 2, fill=FG_MAIN)
        cap_line([(14, 32), (24, 32)], FG_DIM, 4)
        cap_line([(19.5, 26.5), (25, 32), (19.5, 37.5)], FG_DIM, 4)
        cap_line([(50, 32), (40, 32)], FG_DIM, 4)
        cap_line([(44.5, 26.5), (39, 32), (44.5, 37.5)], FG_DIM, 4)
    elif app == "drop":
        cap_line([(23, 45), (23, 19)], FG_DIM, 4.2)
        cap_line([(16.5, 25.5), (23, 19), (29.5, 25.5)], FG_DIM, 4.2)
        cap_line([(41, 19), (41, 45)], FG_MAIN, 4.2)
        cap_line([(34.5, 38.5), (41, 45), (47.5, 38.5)], FG_MAIN, 4.2)

    return img.resize((size, size), Image.Resampling.LANCZOS)


def save_multi_ico(images: list[Image.Image], path: Path) -> None:
    """Write a PNG-compressed multi-resolution Windows `.ico` preserving each exact frame."""
    entries = []
    payloads = []
    offset = 6 + 16 * len(images)
    for im in images:
        buf = io.BytesIO()
        im.save(buf, format="PNG")
        data = buf.getvalue()
        w = 0 if im.width >= 256 else im.width
        h = 0 if im.height >= 256 else im.height
        entries.append(struct.pack("<BBBBHHII", w, h, 0, 0, 1, 32, len(data), offset))
        payloads.append(data)
        offset += len(data)
    header = struct.pack("<HHH", 0, 1, len(images))
    path.write_bytes(header + b"".join(entries) + b"".join(payloads))


def build_og_image(web_dir: Path) -> None:
    """Generate a clean Neutral Studio 1200x630 Open Graph card template."""
    w, h = 1200, 630
    img = Image.new("RGBA", (w, h), (18, 18, 18, 255))
    d = ImageDraw.Draw(img)

    # Subtle outer frame
    d.rounded_rectangle([32, 32, w - 33, h - 33], radius=16, fill=(25, 25, 25, 255), outline=(43, 43, 43, 255), width=2)

    # Large mono. icon
    icon = render_module("mono", 120)
    img.alpha_composite(icon, (84, 96))

    # Load subsetted fonts if available, else default
    font_dir = ROOT / "assets" / "fonts"
    try:
        f_title = ImageFont.truetype(str(font_dir / "IBMPlexMono-Medium.ttf"), 68)
        f_sub = ImageFont.truetype(str(font_dir / "GolosText-Regular.ttf"), 30)
        f_meta = ImageFont.truetype(str(font_dir / "IBMPlexMono-Regular.ttf"), 22)
    except Exception:
        f_title = ImageFont.load_default()
        f_sub = ImageFont.load_default()
        f_meta = ImageFont.load_default()

    d.text((84, 248), "mono.", font=f_title, fill=(237, 237, 237, 255))
    d.text((84, 340), "Native Windows 11 utilities in Rust. One exe, one tray icon, zero bloat.", font=f_sub, fill=(138, 138, 138, 255))

    # Module row at bottom
    modules = [".bar", ".mix", ".track", ".led", ".vpn", ".cap", ".press", ".drop"]
    x = 84
    for m in modules:
        bbox = d.textbbox((0, 0), m, font=f_meta)
        tw = bbox[2] - bbox[0]
        pw = tw + 26
        d.rounded_rectangle([x, 468, x + pw, 514], radius=6, fill=(34, 34, 34, 255), outline=(58, 58, 58, 255), width=1)
        d.text((x + 13, 478), m, font=f_meta, fill=(237, 237, 237, 255))
        x += pw + 12

    img.convert("RGB").save(web_dir / "og-image.png", "PNG", optimize=True)


def build_contact_sheet() -> None:
    """Visual contact sheet: 64px modules + 16px tray on dark & light taskbars."""
    w, h = 760, 260
    sheet = Image.new("RGBA", (w, h), (18, 18, 18, 255))
    d = ImageDraw.Draw(sheet)
    d.text((20, 14), "64x64 rounded-square modules (32/48/64/256)", fill=(138, 138, 138, 255))

    for i, (app, _, _) in enumerate(APPS):
        x = 20 + i * 90
        m64 = render_module(app, 64)
        sheet.alpha_composite(m64, (x, 38))
        label = "mono." if app == "mono" else f".{app}"
        d.text((x + 8, 108), label, fill=(237, 237, 237, 255))

    # Dark taskbar strip (16x16 native + 32x32 2x zoomed)
    d.text((20, 136), "16x16 pixel-snapped tray (1:1 on dark taskbar | 2x zoom | 1:1 on light taskbar)", fill=(138, 138, 138, 255))
    d.rounded_rectangle([20, 158, 250, 200], radius=6, fill=(28, 28, 28, 255), outline=(48, 48, 48, 255))
    d.rounded_rectangle([264, 158, 550, 200], radius=6, fill=(28, 28, 28, 255), outline=(48, 48, 48, 255))
    d.rounded_rectangle([564, 158, 740, 200], radius=6, fill=(236, 236, 236, 255), outline=(210, 210, 210, 255))

    for i, (app, _, _) in enumerate(APPS):
        t16_dark = render_16_tray(app)
        sheet.alpha_composite(t16_dark, (34 + i * 26, 171))
        t16_zoom = t16_dark.resize((32, 32), Image.Resampling.NEAREST)
        sheet.alpha_composite(t16_zoom, (272 + i * 34, 163))
        t16_light = render_16_tray(app, fg=(23, 23, 23, 255), dim=(107, 107, 107, 255))
        sheet.alpha_composite(t16_light, (574 + i * 20, 171))

    sheet.save(DIST_DIR / "contact_sheet.png")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--install", nargs="*", default=[], help="Repo names (e.g. monohub) to copy generated assets into")
    args = parser.parse_args()

    SVG_DIR.mkdir(parents=True, exist_ok=True)
    SVG16_DIR.mkdir(parents=True, exist_ok=True)
    DIST_DIR.mkdir(parents=True, exist_ok=True)

    for app, repo, ico_name in APPS:
        (SVG_DIR / f"{app}.svg").write_text(MASTER_SVG_64[app], encoding="utf-8")
        (SVG16_DIR / f"{app}.svg").write_text(TRAY_SVG_16[app], encoding="utf-8")

        app_dir = DIST_DIR / app
        app_dir.mkdir(parents=True, exist_ok=True)

        im16 = render_16_tray(app)
        im32 = render_module(app, 32)
        im48 = render_module(app, 48)
        im64 = render_module(app, 64)
        im256 = render_module(app, 256)

        save_multi_ico([im16, im32, im48, im256], app_dir / ico_name)
        (app_dir / "icon_16.rgba").write_bytes(im16.tobytes())
        (app_dir / "icon_32.rgba").write_bytes(im32.tobytes())
        (app_dir / "icon_64.rgba").write_bytes(im64.tobytes())
        im64.save(app_dir / "icon_64.png")

        if app == "vpn":
            im16_conn = render_16_tray("vpn", fg=OK_GREEN)
            im32_conn = render_module("vpn", 32, fg_main=OK_GREEN)
            (app_dir / "icon_connected_16.rgba").write_bytes(im16_conn.tobytes())
            (app_dir / "icon_connected_32.rgba").write_bytes(im32_conn.tobytes())

        if repo in args.install or "all" in args.install:
            target = SCRATCH_ROOT / repo / "assets"
            target.mkdir(parents=True, exist_ok=True)
            shutil.copy2(app_dir / ico_name, target / ico_name)
            shutil.copy2(app_dir / "icon_16.rgba", target / "icon_16.rgba")
            shutil.copy2(app_dir / "icon_32.rgba", target / "icon_32.rgba")
            shutil.copy2(app_dir / "icon_64.rgba", target / "icon_64.rgba")
            if app == "vpn":
                shutil.copy2(app_dir / "icon_connected_16.rgba", target / "icon_connected_16.rgba")
                shutil.copy2(app_dir / "icon_connected_32.rgba", target / "icon_connected_32.rgba")
            print(f"Installed icons -> {target}")

    # Web assets (favicon + apple-touch + og-image)
    web_dir = DIST_DIR / "web"
    web_dir.mkdir(parents=True, exist_ok=True)
    save_multi_ico(
        [render_16_tray("mono"), render_module("mono", 32), render_module("mono", 48)],
        web_dir / "favicon.ico",
    )
    render_module("mono", 32).save(web_dir / "favicon-32.png")
    render_module("mono", 180).save(web_dir / "apple-touch-icon.png")
    build_og_image(web_dir)
    build_contact_sheet()
    print(f"All {len(APPS)} master SVGs, 16px tray SVGs, ICOs, RGBAs, and web assets generated in {DIST_DIR}")


if __name__ == "__main__":
    main()
