#!/usr/bin/env python3
"""Builds the three wallpaper tiles (own drawings, no third-party art). Usage: tiles.py <out dir>
Every shape near an edge is repeated one tile away, so the tile repeats without seams."""
import math, pathlib, random, sys

# Glyphs: line art in a 32x32 box, centre (16,16). (paths, circles[(cx, cy, r)])
G = {
    "gnome": (["M7 15 C11 14 21 14 25 15", "M9 14.6 C11 8 14 4 19 2 C18 6 20 10 23 14.6",
               "M9 16 C8 24 12 30 16 30 C20 30 24 24 23 16",
               "M13.8 19 C12 21 10.5 20.5 10 19.5", "M18.2 19 C20 21 21.5 20.5 22 19.5"], [(16, 18, 2.2)]),
    "hat": (["M5 25 C9 24 23 24 27 25", "M8 24.5 C10 15 14 8 22 4 C20 10 21 17 24 24.5", "M9.6 20 C14 19 19 19 22.6 20"], []),
    "mushroom": (["M4 17 C4 9 10 5 16 5 C22 5 28 9 28 17 Z", "M12.5 17 C12.5 21 12 24 11 27 H21 C20 24 19.5 21 19.5 17"],
                 [(10, 12, 1.6), (17, 9.5, 1.4), (22, 13, 1.8)]),
    "leaf": (["M6 27 C5 15 12 6 27 5 C27 19 19 27 6 27 Z", "M6 27 L20 12", "M11.5 21.5 L11 15", "M11.5 21.5 L18 21"], []),
    "acorn": (["M7 13 C7 8 11 6 16 6 C21 6 25 8 25 13 Z", "M16 6 C16 4 17 3 18.5 2.5", "M9 13 C9 21 12 26 16 28 C20 26 23 21 23 13"], []),
    "bubble": (["M7 6 H25 A4 4 0 0 1 29 10 V19 A4 4 0 0 1 25 23 H15 L9 28 V23 H7 A4 4 0 0 1 3 19 V10 A4 4 0 0 1 7 6 Z"],
               [(11, 14.5, 1.1), (16, 14.5, 1.1), (21, 14.5, 1.1)]),
    "sparkle": (["M16 4 C16.8 12 20 15.2 28 16 C20 16.8 16.8 20 16 28 C15.2 20 12 16.8 4 16 C12 15.2 15.2 12 16 4 Z"], []),
    "house": (["M4 16 L16 5 L28 16", "M7.5 14 V27 H24.5 V14", "M13 27 V21 A3 3 0 0 1 19 21 V27", "M21 9.5 V6 H24 V12.2"], []),
    "heart": (["M16 27 C6 20 3 15 3 11 C3 7 6 5 9 5 C12 5 14.5 7 16 9.5 C17.5 7 20 5 23 5 C26 5 29 7 29 11 C29 15 26 20 16 27 Z"], []),
    "clover": (["M16 16 C12 12 12 6 16 6 C20 6 20 12 16 16 C20 12 26 12 26 16 C26 20 20 20 16 16 C20 20 20 26 16 26 C12 26 12 20 16 16 C12 20 6 20 6 16 C6 12 12 12 16 16",
                "M18.5 18.5 C21 22 23 25 27 27.5"], []),
    "key": (["M14 16 H29", "M24 16 V20.5", "M28 16 V19.5"], [(9, 16, 5), (9, 16, 1.5)]),
    "moon": (["M21 4 C14 5 9 10 9 16.5 C9 23 14 28 21 28 C17 25 15 21 15 16.5 C15 11.5 17 7 21 4 Z"], []),
    "flower": (["M16 19.5 V29", "M16 25 C13 25 11 23.5 10.5 21"],
               [(16, 12, 2.3)] + [(16 + 5.2 * math.cos(math.radians(a)), 12 + 5.2 * math.sin(math.radians(a)), 2.6) for a in range(-90, 270, 72)]),
    "pine": (["M16 3 L9 12 H12.5 L6 20 H11 L5 27 H27 L21 20 H26 L19.5 12 H23 Z", "M16 27 V30"], []),
    "sprig": (["M5 28 C12 22 20 14 27 4", "M11 22.5 C7.5 21 6.5 17 7.5 14.5 C11 15.5 12.5 19 11 22.5 Z",
               "M17 16.5 C13.5 15 12.5 11 13.5 8.5 C17 9.5 18.5 13 17 16.5 Z",
               "M13.5 20.5 C16 23.5 20 24 22.5 22.5 C21 19.5 17 18.5 13.5 20.5 Z",
               "M19.5 14 C22 17 26 17.5 28.5 16 C27 13 23 12 19.5 14 Z"], []),
    "dot": ([], [(16, 16, 1.3)]),
    "ring": ([], [(16, 16, 3)]),
    "plus": (["M12.5 16 H19.5", "M16 12.5 V19.5"], []),
}


def glyph(name, x, y, rot, scale, tile, stroke):
    """One glyph centred at (x, y), repeated across any edge it can touch."""
    paths, circles = G[name]
    body = "".join(f'<path d="{d}"/>' for d in paths) + "".join(f'<circle cx="{cx:.2f}" cy="{cy:.2f}" r="{r}"/>' for cx, cy, r in circles)
    reach = 23 * scale  # half diagonal of the 32 box
    out = []
    for dx in (-tile, 0, tile):
        for dy in (-tile, 0, tile):
            cx, cy = x + dx, y + dy
            if -reach < cx < tile + reach and -reach < cy < tile + reach:
                # stroke-width is divided by the scale so every line is `stroke` thick in tile units
                out.append(f'<g transform="translate({cx:.1f} {cy:.1f}) rotate({rot}) scale({scale}) translate(-16 -16)" stroke-width="{stroke / scale:.3f}">{body}</g>')
    return out


def scatter(seed, tile, cells, names, fillers, scale, turn, stroke):
    rnd = random.Random(seed)
    cell = tile / cells
    out = []
    for row in range(cells):
        for col in range(cells):
            # Odd rows shifted half a cell; the index walk keeps equal glyphs apart.
            name = names[(col * 3 + row * 5) % len(names)]
            x = (col + 0.5 + (0.5 if row % 2 else 0)) * cell + rnd.uniform(-0.14, 0.14) * cell
            y = (row + 0.5) * cell + rnd.uniform(-0.2, 0.2) * cell
            out += glyph(name, x % tile, y % tile, rnd.randrange(-turn, turn + 1), round(scale * rnd.uniform(0.82, 1.18), 2), tile, stroke)
            f = fillers[(col + row * 2) % len(fillers)]
            fx = (col + (0.5 if row % 2 else 0)) * cell + rnd.uniform(-0.08, 0.08) * cell
            fy = (row + 0.5) * cell + rnd.uniform(-0.42, 0.42) * cell
            out += glyph(f, fx % tile, fy % tile, rnd.randrange(0, 90), 0.4 if f == "sparkle" else 1, tile, stroke)
    return out


def waves(tile, lines, stroke):
    out = []
    for i in range(lines):
        y0 = (i + 0.5) * tile / lines
        amp, k, ph = (7, 2, i * 1.3) if i % 2 == 0 else (4, 3, i * 0.7)
        pts = " ".join(f"{x},{y0 + amp * math.sin(2 * math.pi * k * x / tile + ph):.2f}" for x in range(-4, tile + 5, 4))
        out.append(f'<polyline points="{pts}" stroke-width="{stroke}"/>')
    return out


def svg(tile, body):
    # No colour attribute on purpose: `currentColor` is only a coverage mask, the app tints it with the theme token.
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{tile}" height="{tile}" viewBox="0 0 {tile} {tile}" '
            f'fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round">\n' + "\n".join(body) + "\n</svg>\n")


out = pathlib.Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
STROKE = 1.5
(out / "gnomes.svg").write_text(svg(420, scatter(7, 420, 6, ["gnome", "mushroom", "bubble", "hat", "heart", "house", "leaf", "key", "moon", "acorn", "clover", "flower", "sparkle"],
                                                 ["dot", "sparkle", "ring", "plus"], 1.4, 24, STROKE)))
(out / "woods.svg").write_text(svg(320, scatter(11, 320, 4, ["leaf", "pine", "sprig", "acorn", "mushroom", "clover", "flower"], ["dot", "ring", "dot"], 1.45, 40, STROKE)))
(out / "waves.svg").write_text(svg(240, waves(240, 6, STROKE)))
