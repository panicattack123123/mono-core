"""Download and subset Golos Text + IBM Plex Mono static TTF fonts for mono-core.

Subsets to Latin + Latin-1 Supplement + Cyrillic + UI punctuation/arrows/symbols
so portable Rust binaries stay lean while supporting crisp EN/RU rendering.
"""
from __future__ import annotations

import os
import tempfile
import urllib.request
from pathlib import Path

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = ROOT / "assets" / "fonts"

# Unicode ranges: Basic Latin, Latin-1, Cyrillic, Punctuation, Arrows, Math, Box/Geometric, Dingbats
UNICODE_RANGES = [
    (0x0020, 0x007E),  # Basic Latin
    (0x00A0, 0x00FF),  # Latin-1 Supplement (·, ×, °, ±, «, », ©, etc.)
    (0x0400, 0x04FF),  # Cyrillic (full, incl. Ё/ё)
    (0x2010, 0x2027),  # Hyphens, dashes (–, —), quotes, bullet (•), ellipsis (…)
    (0x2030, 0x203A),  # Per mille, guillemets (‹, ›)
    (0x20BD, 0x20BD),  # Ruble sign (₽)
    (0x2116, 0x2116),  # Numero sign (№)
    (0x2122, 0x2122),  # Trademark (™)
    (0x2190, 0x2199),  # Arrows (←, ↑, →, ↓, ↗, etc.)
    (0x21BA, 0x21BB),  # Anticlockwise / clockwise open circle arrow (↺, ↻)
    (0x2212, 0x2212),  # Minus sign (−)
    (0x2248, 0x2248),  # Almost equal (≈)
    (0x2260, 0x2260),  # Not equal (≠)
    (0x2264, 0x2265),  # Less/greater or equal (≤, ≥)
    (0x23F8, 0x23FA),  # Media pause/stop/record (⏸, ⏹, ⏺)
    (0x25A0, 0x25CF),  # Geometric shapes (■, ▲, ▶, ●, ○, etc.)
    (0x2713, 0x2713),  # Check mark (✓)
    (0x2715, 0x2717),  # Multiplication / ballot X (✕, ✗)
    (0x22EF, 0x22EF),  # Midline horizontal ellipsis (⋯)
]


def build_unicodes() -> set[int]:
    cps: set[int] = set()
    for lo, hi in UNICODE_RANGES:
        cps.update(range(lo, hi + 1))
    return cps


def download(url: str, dest: Path) -> bool:
    print(f"Downloading {url} ...")
    req = urllib.request.Request(url, headers={"User-Agent": "mono-font-builder/1.0"})
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            dest.write_bytes(resp.read())
        return True
    except Exception as exc:
        print(f"  failed ({exc})")
        return False


def subset_ttf(src: Path, dst: Path, unicodes: set[int]) -> int:
    font = TTFont(str(src))
    opts = Options()
    opts.hinting = True
    opts.layout_features = ["kern", "liga", "calt", "tnum", "locl", "ccmp"]
    opts.name_IDs = [0, 1, 2, 4, 6]
    opts.glyph_names = False
    opts.notdef_outline = True
    subsetter = Subsetter(options=opts)
    subsetter.populate(unicodes=unicodes)
    subsetter.subset(font)
    dst.parent.mkdir(parents=True, exist_ok=True)
    font.save(str(dst))
    font.close()
    return dst.stat().st_size


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    unicodes = build_unicodes()

    with tempfile.TemporaryDirectory() as tmp_str:
        tmp = Path(tmp_str)

        # 1. Golos Text (Regular 400 + SemiBold 600)
        golos_reg = tmp / "GolosText-Regular.ttf"
        golos_sb = tmp / "GolosText-SemiBold.ttf"
        got_static = download(
            "https://raw.githubusercontent.com/google/fonts/main/ofl/golostext/static/GolosText-Regular.ttf",
            golos_reg,
        ) and download(
            "https://raw.githubusercontent.com/google/fonts/main/ofl/golostext/static/GolosText-SemiBold.ttf",
            golos_sb,
        )
        if not got_static:
            golos_var = tmp / "GolosText-Var.ttf"
            ok = download(
                "https://raw.githubusercontent.com/google/fonts/main/ofl/golostext/GolosText%5Bwght%5D.ttf",
                golos_var,
            )
            if not ok:
                raise RuntimeError("Could not download Golos Text font")
            print("Instantiating Golos Text static weights (400, 600)...")
            vf = TTFont(str(golos_var))
            inst_400 = instancer.instantiateVariableFont(vf, {"wght": 400}, inplace=False)
            inst_400.save(str(golos_reg))
            inst_600 = instancer.instantiateVariableFont(vf, {"wght": 600}, inplace=False)
            inst_600.save(str(golos_sb))
            vf.close()

        # 2. IBM Plex Mono (Regular 400 + Medium 500)
        plex_reg = tmp / "IBMPlexMono-Regular.ttf"
        plex_med = tmp / "IBMPlexMono-Medium.ttf"
        if not (
            download(
                "https://raw.githubusercontent.com/google/fonts/main/ofl/ibmplexmono/IBMPlexMono-Regular.ttf",
                plex_reg,
            )
            and download(
                "https://raw.githubusercontent.com/google/fonts/main/ofl/ibmplexmono/IBMPlexMono-Medium.ttf",
                plex_med,
            )
        ):
            raise RuntimeError("Could not download IBM Plex Mono fonts")

        jobs = [
            (golos_reg, OUT_DIR / "GolosText-Regular.ttf"),
            (golos_sb, OUT_DIR / "GolosText-SemiBold.ttf"),
            (plex_reg, OUT_DIR / "IBMPlexMono-Regular.ttf"),
            (plex_med, OUT_DIR / "IBMPlexMono-Medium.ttf"),
        ]

        total_src = 0
        total_dst = 0
        for src, dst in jobs:
            s_sz = src.stat().st_size
            d_sz = subset_ttf(src, dst, unicodes)
            total_src += s_sz
            total_dst += d_sz
            print(f"  {dst.name:28s}: {s_sz/1024:6.1f} KB -> {d_sz/1024:5.1f} KB")

        print(f"TOTAL: {total_src/1024:.1f} KB -> {total_dst/1024:.1f} KB")


if __name__ == "__main__":
    main()
