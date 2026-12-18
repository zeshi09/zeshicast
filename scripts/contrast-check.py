#!/usr/bin/env python3
"""Contrast check for the zeshicast UI (review 2026-12-15, R0.1 / R6.1).

Measures the actual surfaces from the visual-check screenshots and the text
alphas from resources/style.css, then computes WCAG 2.1 contrast for every
text token on the base, selected and card surfaces in both themes.

    scripts/contrast-check.py [--shots DIR] [--css FILE] [--min 4.5]

DIR is either the review/ folder (shots2-dark, shots2-light) or the output of
scripts/visual-check.sh (dark/, light/). Exits non-zero when any token falls
below the minimum. Uses only the standard library (no Pillow needed).
"""
from __future__ import annotations

import argparse
import re
import struct
import sys
import zlib
from collections import Counter
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
SURFACES = ("base", "selected", "card")


def read_png(path: Path):
    """Decode an 8-bit RGB/RGBA PNG into (width, height, bpp, rows)."""
    data = path.read_bytes()
    pos = 8
    idat = b""
    width = height = 0
    color_type = 0
    seen_header = False
    while pos < len(data):
        length = struct.unpack(">I", data[pos:pos + 4])[0]
        kind = data[pos + 4:pos + 8]
        chunk = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            width, height, depth, color_type, _, _, interlace = struct.unpack(">IIBBBBB", chunk)
            seen_header = True
            if depth != 8 or interlace != 0 or color_type not in (2, 6):
                raise ValueError(f"{path}: unsupported PNG (depth={depth}, color={color_type}, interlace={interlace})")
        elif kind == b"IDAT":
            idat += chunk
        elif kind == b"IEND":
            break
    if not seen_header or width == 0 or height == 0:
        raise ValueError(f"{path}: not a PNG file")
    bpp = 3 if color_type == 2 else 4
    stride = width * bpp
    raw = zlib.decompress(idat)
    rows = []
    prev = bytearray(stride)
    p = 0
    for _ in range(height):
        filt = raw[p]
        p += 1
        line = bytearray(raw[p:p + stride])
        p += stride
        if filt == 1:
            for i in range(bpp, stride):
                line[i] = (line[i] + line[i - bpp]) & 255
        elif filt == 2:
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 255
        elif filt == 3:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + ((a + prev[i]) >> 1)) & 255
        elif filt == 4:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                pa, pb, pc = abs(b - c), abs(a - c), abs(a + b - 2 * c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                line[i] = (line[i] + pr) & 255
        rows.append(line)
        prev = line
    return width, height, bpp, rows


def pixel(img, x, y):
    _, _, bpp, rows = img
    i = x * bpp
    return (rows[y][i], rows[y][i + 1], rows[y][i + 2])


def channel_lum(v: float) -> float:
    v /= 255.0
    return v / 12.92 if v <= 0.03928 else ((v + 0.055) / 1.055) ** 2.4


def luminance(c):
    return 0.2126 * channel_lum(c[0]) + 0.7152 * channel_lum(c[1]) + 0.0722 * channel_lum(c[2])


def contrast(a, b):
    la, lb = luminance(a), luminance(b)
    if la < lb:
        la, lb = lb, la
    return (la + 0.05) / (lb + 0.05)


def over(fg, bg, alpha):
    return tuple(round(fg[i] * alpha + bg[i] * (1 - alpha)) for i in range(3))


def hex_rgb(value: str) -> tuple[int, int, int]:
    value = value.lstrip("#")
    return (int(value[0:2], 16), int(value[2:4], 16), int(value[4:6], 16))


def find_theme_dir(shots: Path, theme: str) -> Path | None:
    for name in (f"shots2-{theme}", theme, f"shots-{theme}"):
        candidate = shots / name
        if (candidate / "view-dashboard.png").exists():
            return candidate
    return None


def measure_surfaces(theme_dir: Path, theme: str):
    dashboard = read_png(theme_dir / "view-dashboard.png")
    search = read_png(theme_dir / "search-firefox.png")
    clipboard = read_png(theme_dir / "view-clipboard.png")

    def common(img, exclude=()):
        _, _, bpp, rows = img
        counts = Counter()
        for y in range(160, 840, 2):
            row = rows[y]
            for x in range(400, 1200, 2):
                i = x * bpp
                c = (row[i], row[i + 1], row[i + 2])
                if c not in exclude:
                    counts[c] += 1
        return counts.most_common(1)[0][0]

    bg = common(dashboard)
    selected = common(search, exclude={bg})
    accent = common(clipboard, exclude={bg, selected})

    # The clock is painted alpha 0.95 over the window foreground; undo the
    # alpha to recover the theme foreground (what every text alpha is based on).
    w, h, _, _ = dashboard
    region_x = range(366, min(520, w))
    region_y = range(215, min(265, h))
    candidates = [pixel(dashboard, x, y) for y in region_y for x in region_x]
    pick = max if theme == "dark" else min
    measured_fg = pick(candidates, key=luminance)
    fg = tuple(min(255, max(0, round((measured_fg[i] - 0.05 * bg[i]) / 0.95))) for i in range(3))
    if contrast(fg, bg) < contrast(measured_fg, bg) + 0.5:
        fg = measured_fg  # no clock found; fall back to the measured extreme
    return {"bg": bg, "selected": selected, "accent": accent, "fg": fg, "measured_fg": measured_fg}


def parse_style_rs(style_rs: Path):
    """Theme-dependent constants from src/ui/style.rs.

    Returns (accents, alphas, on_accent), each keyed by theme. Alphas hold the
    fg_secondary / fg_tertiary values; the constants are [dark, light] arrays.
    """
    text = style_rs.read_text() if style_rs.exists() else ""
    accents: dict[str, dict[str, tuple[int, int, int]]] = {
        "dark": {"amber": (0xF5, 0xA6, 0x23), "green": (0x4B, 0xD9, 0x8A), "red": (0xFF, 0x6B, 0x5F)},
        "light": {"amber": (0xB4, 0x53, 0x09), "green": (0x15, 0x80, 0x3D), "red": (0xDC, 0x26, 0x26)},
    }
    found = re.findall(r'\("#([0-9A-Fa-f]{6})",\s*"#([0-9A-Fa-f]{6})",\s*"#([0-9A-Fa-f]{6})"\)', text)
    if len(found) >= 2:
        dark, light = found[0], found[1]
        for theme, triple in (("dark", dark), ("light", light)):
            accents[theme] = {"amber": hex_rgb(triple[0]), "green": hex_rgb(triple[1]), "red": hex_rgb(triple[2])}

    def pair(name, default):
        m = re.search(name + r'\S*:\s*\[&str;\s*2\]\s*=\s*\[\s*"([^"]+)",\s*"([^"]+)"', text)
        return (m.group(1), m.group(2)) if m else default

    sec = pair("FG_SECONDARY_ALPHA", ("0.62", "0.62"))
    ter = pair("FG_TERTIARY_ALPHA", ("0.50", "0.50"))
    acc = pair("ON_ACCENT", ("#FFFFFF", "#FFFFFF"))
    alphas = {
        "dark": {"fg_secondary": float(sec[0]), "fg_tertiary": float(ter[0])},
        "light": {"fg_secondary": float(sec[1]), "fg_tertiary": float(ter[1])},
    }
    on_accent = {"dark": hex_rgb(acc[0]), "light": hex_rgb(acc[1])}
    return accents, alphas, on_accent


def parse_css(css: Path, theme_alphas: dict[str, float]):
    """Text tokens from style.css: (name, alpha_or_none, source).

    absolute colours are returned separately: accent_text, semantic text,
    white-on-accent rules.
    """
    lines = css.read_text().splitlines()
    alphas: dict[float, list[str]] = {}
    accent_text: list[str] = []
    semantic: set[str] = set()
    white_lines: list[str] = []
    in_white = False

    def add_alpha(a, source):
        alphas.setdefault(round(a, 3), []).append(source)

    for number, line in enumerate(lines, 1):
        m = re.search(r'^@define-color\s+fg_secondary\s+alpha\(@window_fg_color,\s*(__\w+__|[0-9.]+)\)', line)
        if m:
            value = theme_alphas["fg_secondary"] if m.group(1).startswith("__") else float(m.group(1))
            add_alpha(value, f"@define-color fg_secondary (css:{number})")
        m = re.search(r'^@define-color\s+fg_tertiary\s+alpha\(@window_fg_color,\s*(__\w+__|[0-9.]+)\)', line)
        if m:
            value = theme_alphas["fg_tertiary"] if m.group(1).startswith("__") else float(m.group(1))
            add_alpha(value, f"@define-color fg_tertiary (css:{number})")
        m = re.search(r'(?<![-\w])color:\s*alpha\(@window_fg_color,\s*([0-9.]+)\)', line)
        if m and float(m.group(1)) < 0.95:
            add_alpha(float(m.group(1)), f"color alpha {m.group(1)} (css:{number})")
        if re.search(r'(?<![-\w])color:\s*@accent_color', line):
            accent_text.append(f"css:{number}")
        for token, name in (("@ac_amber", "amber"), ("@ac_green", "green"), ("@ac_red", "red")):
            if re.search(r'(?<![-\w])color:\s*' + re.escape(token), line):
                semantic.add(name)
        if re.search(r'(?<![-\w])color:\s*white\b', line):
            white_lines.append(f"css:{number}")
        if re.search(r'background(?:-color)?:\s*@accent_color', line):
            in_white = True
        if in_white and "}" in line:
            in_white = False
    return alphas, accent_text, semantic, white_lines


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shots", default=str(REPO / "review"), help="screenshots folder (default: review/)")
    parser.add_argument("--css", default=str(REPO / "resources/style.css"))
    parser.add_argument("--style-rs", default=str(REPO / "src/ui/style.rs"))
    parser.add_argument("--min", type=float, default=4.5, help="minimum WCAG contrast (default 4.5)")
    parser.add_argument("--verbose", action="store_true")
    args = parser.parse_args()

    shots = Path(args.shots)
    css = Path(args.css)
    if not css.exists():
        print(f"contrast-check: CSS not found: {css}", file=sys.stderr)
        return 2
    accents_by_theme, theme_alphas, on_accent = parse_style_rs(Path(args.style_rs))
    accents = accents_by_theme

    failures = 0
    checked_themes = 0
    for theme in ("dark", "light"):
        theme_dir = find_theme_dir(shots, theme)
        if theme_dir is None:
            print(f"{theme}: no screenshots in {shots} (looked for shots2-{theme}, {theme}, shots-{theme})", file=sys.stderr)
            continue
        checked_themes += 1
        alphas, accent_text, semantic, white_lines = parse_css(css, theme_alphas[theme])
        s = measure_surfaces(theme_dir, theme)
        bg, selected, accent, fg = s["bg"], s["selected"], s["accent"], s["fg"]
        card = over(fg, bg, 0.038)
        surfaces = {"base": bg, "selected": selected, "card": card}
        print(f"\n{theme}: bg={bg} selected={selected} accent={accent} fg={fg}  ({theme_dir})")
        print(f"{'token':<44} {'base':>7} {'selected':>9} {'card':>7}  status")

        rows = []
        for alpha in sorted(alphas):
            sources = alphas[alpha]
            name = sources[0]
            if len(sources) > 1:
                name += f" (+{len(sources) - 1})"
            rows.append((name, lambda surf, a=alpha, f=fg: over(f, surf, a), sources))
        for source in accent_text:
            rows.append((f"accent text ({source})", lambda surf, c=accent: c, [source]))
        for token in sorted(semantic):
            colour = accents[theme][token]
            rows.append((f"ac_{token} text", lambda surf, c=colour: c, [f"css semantic ac_{token}"]))
        for name, color_fn, sources in rows:
            values = {}
            for surface_name in SURFACES:
                surface = surfaces[surface_name]
                values[surface_name] = contrast(color_fn(surface), surface)
            worst = min(values.values())
            ok = worst >= args.min
            if not ok:
                failures += 1
            status = "ok" if ok else "FAIL"
            print(f"{name:<44} {values['base']:>7.2f} {values['selected']:>9.2f} {values['card']:>7.2f}  {status}")
            if not ok and args.verbose:
                for source in sources:
                    print(f"    <- {source}")

        # Text on an accent fill (@on_accent) is measured against the accent itself.
        value = contrast(on_accent[theme], accent)
        ok = value >= args.min
        if not ok:
            failures += 1
        print(f"{'on_accent text on accent':<44} {'':>7} {value:>9.2f} {'':>7}  {'ok' if ok else 'FAIL'}")

        # Literal white text sits on an @accent_color fill (media play, AI send, buttons),
        # so it is measured against the accent surface itself.
        for source in white_lines:
            value = contrast((255, 255, 255), accent)
            ok = value >= args.min
            if not ok:
                failures += 1
            print(f"{'white on accent (' + source + ')':<44} {'':>7} {value:>9.2f} {'':>7}  {'ok' if ok else 'FAIL'}")

    if checked_themes == 0:
        print("contrast-check: no themes checked", file=sys.stderr)
        return 2
    print(f"\n{checked_themes} theme(s), {failures} failing token/surface checks (min {args.min}:1)")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
