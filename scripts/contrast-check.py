#!/usr/bin/env python3
"""Contrast check for the zeshicast UI (review 2026-12-15, R0.1 / R6.1).

Measures the actual surfaces from the visual-check screenshots and the text
alphas from resources/style.css, then computes WCAG 2.1 contrast for every
text token on the base, selected and card surfaces in both themes.

    scripts/visual-check.sh OUT && scripts/contrast-check.py --shots OUT

DIR is the output of scripts/visual-check.sh (dark/, light/). Exits 1 when any
pair falls below the minimum and 2 when something to measure is not where it
should be on the screenshots: a check that measured nothing has not passed.
Uses only the standard library (no Pillow needed).

The app raises its colours for themes that need it (src/ui/theme_colors.rs, with
its own tests); this measures what the stock theme ends up painting.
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
    candidate = shots / theme
    return candidate if (candidate / "view-dashboard.png").exists() else None


def measure_surfaces(theme_dir: Path, theme: str):
    dashboard = read_png(theme_dir / "view-dashboard.png")
    search = read_png(theme_dir / "search-firefox.png")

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
    # The accent comes from the GTK theme, so it is measured where it is
    # guaranteed to be painted: the selected row's "Open ↵" keycap is the
    # accent fill
    # (@accent_fill) with @on_accent text on it, and the focused
    # dashboard card's label is the accent as text (@accent_text).
    accent, on_accent = keycap_accent(search)
    accent_text, focused_card = label_accent(dashboard, bg)
    # Text on a tint of its own colour, as painted.
    tinted = {
        "Terminate on the selected row": text_on_tint(
            read_png(theme_dir / "view-system.png"), range(1140, 1240), range(490, 545),
            "the selected process's Terminate (view-system.png)"),
        "Window grid caption": text_on_tint(
            read_png(theme_dir / "grid.png"), range(420, 640), range(380, 465),
            "the target region's caption (grid.png)"),
    }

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
    return {"bg": bg, "selected": selected, "accent": accent, "on_accent": on_accent,
            "accent_text": accent_text, "focused_card": focused_card, "tinted": tinted, "fg": fg, "measured_fg": measured_fg}


def saturated(c, floor=40):
    return max(c) - min(c) > floor


def keycap_accent(img):
    """The accent fill and the text on it, from the Enter keycap of the
    selected row's "Open ↵" (frame x 1100-1240, y 230-282, right of the app
    icon).

    The fill is the most common saturated colour there; the text is the pixel
    inside the keycap that differs most from that fill.
    """
    width, height, bpp, rows = img
    counts = Counter()
    where = []
    for y in range(230, min(282, height)):
        for x in range(1100, min(1240, width)):
            c = pixel(img, x, y)
            if saturated(c):
                counts[c] += 1
                where.append((x, y, c))
    if not counts:
        not_found("the accent keycap of the selected row (search-firefox.png)")
    fill = counts.most_common(1)[0][0]
    xs = [x for x, _, c in where if c == fill]
    ys = [y for _, y, c in where if c == fill]
    inside = [pixel(img, x, y) for y in range(min(ys), max(ys) + 1) for x in range(min(xs), max(xs) + 1)]
    text = max(inside, key=lambda c: contrast(c, fill))
    # The glyph is thin: its best pixel is a few levels short of full ink.
    return fill, tuple(255 if v >= 250 else 0 if v <= 5 else v for v in text)


def not_found(what: str):
    print(f"contrast-check: {what} is not on the screenshot", file=sys.stderr)
    raise SystemExit(2)


def label_accent(img, bg):
    """The accent as text, on the fill it is painted on: the label of the
    focused dashboard card, the only saturated pixels in the card's top band
    (its graph is at the bottom). Returns (text, card fill)."""
    width, height, _, _ = img
    area = [pixel(img, x, y) for y in range(325, min(375, height)) for x in range(370, min(580, width))]
    accent = [c for c in area if saturated(c)]
    if not accent:
        not_found("the focused card's accent label (view-dashboard.png)")
    fill = Counter(area).most_common(1)[0][0]
    return max(accent, key=lambda c: contrast(c, fill)), fill


def text_on_tint(img, xs, ys, what):
    """Text on its own tinted fill inside a box: the fill is the most common
    tinted colour, the text the pixel furthest from it among the fill's rows
    and columns. Returns (text, fill)."""
    width, height, _, _ = img
    where = [(x, y, pixel(img, x, y)) for y in ys for x in xs if x < width and y < height]
    counts = Counter(c for _, _, c in where if saturated(c, 10))
    if not counts:
        not_found(what)
    fill, count = counts.most_common(1)[0]
    if count < 200:
        not_found(what)
    left = min(x for x, _, c in where if c == fill)
    right = max(x for x, _, c in where if c == fill)
    top = min(y for _, y, c in where if c == fill)
    bottom = max(y for _, y, c in where if c == fill)
    # Inset by the corner radius: the surface shows at the rounded corners.
    inside = [c for x, y, c in where if left + 8 <= x <= right - 8 and top + 6 <= y <= bottom - 6]
    return max(inside, key=lambda c: contrast(c, fill)), fill


def parse_style_rs(style_rs: Path):
    """Theme-dependent constants from src/ui/style.rs.

    Returns (accents, alphas), each keyed by theme. Alphas hold the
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
        m = re.search(r'\b' + name + r':\s*\[&str;\s*2\]\s*=\s*\[\s*"([^"]+)",\s*"([^"]+)"', text)
        return (m.group(1), m.group(2)) if m else default

    sec = pair("FG_SECONDARY_ALPHA", ("0.62", "0.62"))
    ter = pair("FG_TERTIARY_ALPHA", ("0.50", "0.50"))
    tro = pair("TROUGH_ALPHA", ("0.40", "0.58"))
    fil = pair("FILL_ALPHA", ("0.045", "0.055"))
    alphas = {
        "dark": {"fg_secondary": float(sec[0]), "fg_tertiary": float(ter[0]),
                 "slider_trough": float(tro[0]), "surface_fill": float(fil[0])},
        "light": {"fg_secondary": float(sec[1]), "fg_tertiary": float(ter[1]),
                  "slider_trough": float(tro[1]), "surface_fill": float(fil[1])},
    }
    return accents, alphas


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

    def add_alpha(a, source):
        alphas.setdefault(round(a, 3), []).append(source)

    for number, line in enumerate(lines, 1):
        m = re.search(r'^@define-color\s+fg_secondary\s+alpha\(@window_fg,\s*(__\w+__|[0-9.]+)\)', line)
        if m:
            value = theme_alphas["fg_secondary"] if m.group(1).startswith("__") else float(m.group(1))
            add_alpha(value, f"@define-color fg_secondary (css:{number})")
        m = re.search(r'^@define-color\s+fg_tertiary\s+alpha\(@window_fg,\s*(__\w+__|[0-9.]+)\)', line)
        if m:
            value = theme_alphas["fg_tertiary"] if m.group(1).startswith("__") else float(m.group(1))
            add_alpha(value, f"@define-color fg_tertiary (css:{number})")
        m = re.search(r'(?<![-\w])color:\s*alpha\(@window_fg,\s*([0-9.]+)\)', line)
        if m and float(m.group(1)) < 0.95:
            add_alpha(float(m.group(1)), f"color alpha {m.group(1)} (css:{number})")
        if re.search(r'(?<![-\w])color:\s*@accent_text', line):
            accent_text.append(f"css:{number}")
        for token, name in (("@ac_amber", "amber"), ("@ac_green", "green"), ("@ac_red", "red")):
            if re.search(r'(?<![-\w])color:\s*' + re.escape(token), line):
                semantic.add(name)
        if re.search(r'(?<![-\w])color:\s*white\b', line):
            white_lines.append(f"css:{number}")
    return alphas, accent_text, semantic, white_lines


def css_rules(css_text: str) -> dict[str, dict[str, str]]:
    """Declarations per selector (comma lists split, later rules win)."""
    text = re.sub(r"/\*.*?\*/", "", css_text, flags=re.S)
    rules: dict[str, dict[str, str]] = {}
    for selectors, body in re.findall(r"([^{}@]+)\{([^{}]*)\}", text):
        decls = {}
        for decl in body.split(";"):
            if ":" in decl:
                prop, value = decl.split(":", 1)
                decls[prop.strip()] = value.strip()
        for selector in selectors.split(","):
            key = " ".join(selector.split())
            if key:
                rules.setdefault(key, {}).update(decls)
    return rules


def fg_alpha(value: str, alphas: dict[str, float]) -> float:
    """Opacity over the window foreground for a colour value from style.css."""
    value = value.strip()
    if value == "@window_fg":
        return 1.0
    if value in ("@fg_secondary", "@fg_tertiary", "@slider_trough", "@surface_fill"):
        return alphas[value[1:]]
    m = re.fullmatch(r"alpha\(@window_fg,\s*([0-9.]+)\)", value)
    if m:
        return float(m.group(1))
    raise ValueError(f"not a foreground tint: {value}")


def declaration(rules, selector: str, *props: str) -> str:
    decls = rules.get(selector)
    if decls is None:
        raise KeyError(f"style.css has no rule for `{selector}`")
    for prop in props:
        if prop in decls:
            return decls[prop]
    raise KeyError(f"`{selector}` sets none of {props}")


def component_pairs(css: Path, alphas: dict[str, float]):
    """Pairs that are not a plain token on a surface: text on its own tinted
    fill, and the non-text parts of a control (WCAG 1.4.11, 3:1).

    Yields (name, text_or_part, fill_over, surface_name, minimum) where
    text_or_part/fill_over are callables of (fg, surface) -> colour.
    """
    rules = css_rules(css.read_text())

    # Placeholders: the colour token at full opacity (GTK dims them again otherwise).
    placeholder = rules.get("entry placeholder", {})
    if placeholder.get("opacity") != "1":
        raise KeyError("`entry placeholder` must set opacity: 1")
    text = fg_alpha(placeholder["color"], alphas)
    yield ("placeholder text", text, 0.0, "base", 4.5)

    # Text on a tinted fill of its own: (name, text selector, fill selector, surface).
    for name, text_sel, fill_sel, surface in (
        ("keycap text", ".keycap", ".keycap", "base"),
        ("keycap text on a selected row", ".keycap", ".result-row:selected .keycap:not(.primary)", "selected"),
        ("stat chip key", ".stat-chip .metric-label", ".stat-chip", "base"),
        ("stat chip value", ".stat-chip label.stat-chip-value", ".stat-chip", "base"),
        ("OSD +N badge", ".osd-notification-badge", ".osd-notification-badge", "base"),
    ):
        text = fg_alpha(declaration(rules, text_sel, "color"), alphas)
        fill = fg_alpha(declaration(rules, fill_sel, "background", "background-color"), alphas)
        yield (name, text, fill, surface, 4.5)

    # Slider: the thumb must stand out from the surface (3:1, non-text).
    thumb = fg_alpha(declaration(rules, "scale slider", "background"), alphas)
    yield ("slider thumb (non-text)", thumb, 0.0, "base", 3.0)
    # The trough frames the control and shows the unfilled part: 3:1 as well.
    trough = fg_alpha(declaration(rules, "scale trough", "background-color"), alphas)
    yield ("slider trough (non-text)", trough, 0.0, "base", 3.0)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shots", required=True, help="output folder of scripts/visual-check.sh")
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
    accents_by_theme, theme_alphas = parse_style_rs(Path(args.style_rs))
    accents = accents_by_theme

    failures = 0
    checked_themes = 0
    for theme in ("dark", "light"):
        theme_dir = find_theme_dir(shots, theme)
        if theme_dir is None:
            print(f"{theme}: no screenshots in {shots} (looked for {theme}/)", file=sys.stderr)
            continue
        checked_themes += 1
        alphas, accent_text, semantic, white_lines = parse_css(css, theme_alphas[theme])
        s = measure_surfaces(theme_dir, theme)
        bg, selected, fg = s["bg"], s["selected"], s["fg"]
        accent, on_accent = s["accent"], s["on_accent"]
        card = over(fg, bg, theme_alphas[theme]["surface_fill"])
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
        if accent_text:
            colour = s["accent_text"]
            name = f"accent text ({accent_text[0]}) (+{len(accent_text) - 1})"
            rows.append((name, lambda surf, c=colour: c, accent_text))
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

        # Component pairs: text on its own fill, and non-text control parts.
        for name, text_alpha, fill_alpha, surface_name, minimum in component_pairs(css, theme_alphas[theme]):
            surface = surfaces[surface_name]
            fill = over(fg, surface, fill_alpha) if fill_alpha else surface
            value = contrast(over(fg, fill, text_alpha), fill)
            ok = value >= minimum
            if not ok:
                failures += 1
            print(f"{name:<44} {value:>7.2f} {'':>9} {'':>7}  {'ok' if ok else 'FAIL'} (min {minimum})")

        painted = {"accent label on the focused card": (s["accent_text"], s["focused_card"]), **s["tinted"]}
        for name, (text, fill) in painted.items():
            value = contrast(text, fill)
            ok = value >= args.min
            if not ok:
                failures += 1
            print(f"{name:<44} {value:>7.2f} {'':>9} {'':>7}  {'ok' if ok else 'FAIL'} (painted)")

        # Text on an accent fill (@on_accent) is measured against the accent itself.
        value = contrast(on_accent, accent)
        ok = value >= args.min
        if not ok:
            failures += 1
        print(f"{'on_accent text on accent':<44} {'':>7} {value:>9.2f} {'':>7}  {'ok' if ok else 'FAIL'}")

        # Literal white text sits on an @accent_fill (media play, AI send, buttons),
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
