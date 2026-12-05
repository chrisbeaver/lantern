#!/usr/bin/env python3
"""Decode a DOSBox text-mode screenshot into characters + colours, and write it as .ans.

DOSBox renders 80x25 text mode at 640x400 using an 8x16 font and the standard 16-colour
VGA palette. Given the exact glyph bitmaps (captured once with `calibrate`), every cell
of a screenshot can be decoded losslessly into (char, fg, bg).

    screen.py calibrate shot.png font.json   # shot = FONTDUMP.COM output, see fontdump_com()
    screen.py decode shot.png font.json out.ans [--rows 24]
    screen.py text shot.png font.json        # print the decoded text (for EXPECT / debugging)

Requires ImageMagick (`convert`) for pixel access; no Python packages.
"""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

COLS, ROWS, CW, CH = 80, 25, 8, 16
VGA = [
    (0x00, 0x00, 0x00), (0x00, 0x00, 0xAA), (0x00, 0xAA, 0x00), (0x00, 0xAA, 0xAA),
    (0xAA, 0x00, 0x00), (0xAA, 0x00, 0xAA), (0xAA, 0x55, 0x00), (0xAA, 0xAA, 0xAA),
    (0x55, 0x55, 0x55), (0x55, 0x55, 0xFF), (0x55, 0xFF, 0x55), (0x55, 0xFF, 0xFF),
    (0xFF, 0x55, 0x55), (0xFF, 0x55, 0xFF), (0xFF, 0xFF, 0x55), (0xFF, 0xFF, 0xFF),
]
# VGA index -> ANSI colour number (VGA order is BGR-ish: 1=blue, 4=red, 6=brown/yellow)
VGA_TO_ANSI = [0, 4, 2, 6, 1, 5, 3, 7]
UNKNOWN = (ord("?"), 15, 4)  # undecodable cell marker
CURSOR_FREE = 14 * 8  # pixels in the top 14 scanlines of a cell
UNSAFE = {0x07, 0x08, 0x09, 0x0A, 0x0D, 0x1A, 0x1B}


def fontdump_com() -> bytes:
    """A 41-byte DOS .COM that shows all 256 characters (attr 07h) on rows 0-3, then waits for a key.

        mov ax,0003h / int 10h        ; text mode 3, clears screen
        mov ax,0B800h / mov es,ax / xor di,di
        xor ax,ax / mov ah,07h / mov cx,256
    L:  stosw / inc al / loop L
        mov ah,01h / mov cx,2000h / int 10h   ; hide cursor
        xor ax,ax / int 16h           ; wait for key
        mov ax,4C00h / int 21h
    """
    return bytes([
        0xB8, 0x03, 0x00, 0xCD, 0x10,
        0xB8, 0x00, 0xB8, 0x8E, 0xC0, 0x31, 0xFF,
        0x31, 0xC0, 0xB4, 0x07, 0xB9, 0x00, 0x01,
        0xAB, 0xFE, 0xC0, 0xE2, 0xFB,
        0xB4, 0x01, 0xB9, 0x00, 0x20, 0xCD, 0x10,
        0x31, 0xC0, 0xCD, 0x16,
        0xB8, 0x00, 0x4C, 0xCD, 0x21,
    ])


def load_pixels(png: Path) -> tuple[int, int, bytes]:
    size = subprocess.run(["identify", "-format", "%w %h", str(png)], capture_output=True,
                          text=True, check=True).stdout.split()
    w, h = int(size[0]), int(size[1])
    raw = subprocess.run(["convert", str(png), "-depth", "8", "rgb:-"], capture_output=True,
                         check=True).stdout
    if (w, h) != (COLS * CW, ROWS * CH):
        raise SystemExit(f"{png}: expected 640x400 text-mode screenshot, got {w}x{h}")
    return w, h, raw


def nearest(rgb: tuple[int, int, int]) -> int:
    return min(range(16), key=lambda i: sum((a - b) ** 2 for a, b in zip(rgb, VGA[i])))


def cells(png: Path):
    """Yield (row, col, colour_indices[128]) for each cell, row-major."""
    w, _, raw = load_pixels(png)
    cache: dict[bytes, int] = {}
    for r in range(ROWS):
        for c in range(COLS):
            idx = []
            for y in range(CH):
                off = ((r * CH + y) * w + c * CW) * 3
                for x in range(CW):
                    px = raw[off + x * 3: off + x * 3 + 3]
                    v = cache.get(px)
                    if v is None:
                        v = cache[px] = nearest((px[0], px[1], px[2]))
                    idx.append(v)
            yield r, c, idx


def mask_key(bits: list[int]) -> str:
    return "".join("1" if b else "0" for b in bits)


def calibrate(png: Path, out: Path) -> None:
    font: dict[str, int] = {}
    for r, c, idx in cells(png):
        n = r * COLS + c
        if n > 255:
            break
        key = mask_key([1 if v != 0 else 0 for v in idx])
        font.setdefault(key, n)  # first char wins for duplicate glyphs (0x00/0x20/0xFF)
    out.write_text(json.dumps({"glyphs": font}, indent=0))
    print(f"{len(font)} distinct glyphs -> {out}")


def decode(png: Path, font_path: Path) -> list[list[tuple[int, int, int]]]:
    """Return ROWS x COLS of (cp437 code, fg 0-15, bg 0-15)."""
    glyphs: dict[str, int] = json.loads(font_path.read_text())["glyphs"]
    # The text cursor draws over the bottom two scanlines; cells under it are matched on
    # the top 14 scanlines only (first glyph wins where that is ambiguous).
    top: dict[str, int] = {}
    for key, code in glyphs.items():
        top.setdefault(key[:CURSOR_FREE], code)
    grid = [[(32, 7, 0)] * COLS for _ in range(ROWS)]
    for r, c, idx in cells(png):
        colours = sorted(set(idx))
        if len(colours) == 1:
            # A solid cell is a space on that background, or a full block (0xDB) when the
            # colour is bright, since ANSI backgrounds can't be high-intensity.
            col = colours[0]
            grid[r][c] = (0xDB, col, 0) if col >= 8 else (32, 7, col)
            continue
        if len(colours) > 2:
            # anti-aliasing never happens in DOSBox surface output; treat as unknown glyph
            grid[r][c] = UNKNOWN
            continue
        if len(set(idx[:CURSOR_FREE])) == 1 and len(colours) == 2:
            # Only the bottom scanlines differ: an empty cell with the cursor on it.
            bg = idx[0]
            grid[r][c] = (0xDB, bg, 0) if bg >= 8 else (32, 7, bg)
            continue
        found = None
        for fg, bg in ((colours[0], colours[1]), (colours[1], colours[0])):
            key = mask_key([1 if v == fg else 0 for v in idx])
            if key in glyphs:
                cand = (glyphs[key], fg, bg)
                # Inverse glyph pairs (e.g. 0x07/0x08, 0xDC/0xDF) match both ways round:
                # prefer the reading with the darker (lower-index) background.
                if found is None or bg < found[2]:
                    found = cand
        if found is None:
            for fg, bg in ((colours[0], colours[1]), (colours[1], colours[0])):
                key = mask_key([1 if v == fg else 0 for v in idx[:CURSOR_FREE]])
                if key in top and (found is None or bg < found[2]):
                    found = (top[key], fg, bg)
        grid[r][c] = found or UNKNOWN
    return grid


def merge(grids):
    """Combine decodes of several shots of the same screen, taken while the cursor blinks.
    The cursor can make a cell undecodable, or look like '_' (underline cursor); per cell,
    prefer a reading from a shot where neither happened."""
    def score(cell):
        return 2 if cell == UNKNOWN else 1 if cell[0] == ord("_") else 0
    out = [row[:] for row in grids[0]]
    for g in grids[1:]:
        for r in range(ROWS):
            for c in range(COLS):
                if score(g[r][c]) < score(out[r][c]):
                    out[r][c] = g[r][c]
    return out


def grid_text(grid) -> list[str]:
    """Rows as text; control codes become spaces so rows never split."""
    return [bytes(ch if ch >= 32 else 32 for ch, _, _ in row).decode("cp437") for row in grid]


def to_ans(grid, rows: int = 24) -> bytes:
    out = bytearray(b"\x1b[0m\x1b[2J")
    cur = None
    for r in range(min(rows, len(grid))):
        out += f"\x1b[{r + 1};1H".encode()
        row = grid[r]
        # trim trailing default-coloured blanks so the file stays small
        end = COLS
        while end > 0 and row[end - 1][0] == 32 and row[end - 1][2] == 0:
            end -= 1
        for ch, fg, bg in row[:end]:
            attr = (fg, bg)
            if attr != cur:
                codes = ["0"]
                if fg >= 8:
                    codes.append("1")
                codes.append(str(30 + VGA_TO_ANSI[fg & 7]))
                codes.append(str(40 + VGA_TO_ANSI[bg & 7]))
                out += f"\x1b[{';'.join(codes)}m".encode()
                cur = attr
            # These codes are interpreted by ANSI renderers rather than drawn as glyphs.
            out.append(ord("?") if ch in UNSAFE else ch)
    out += b"\x1b[0m"
    return bytes(out)


def main() -> int:
    a = sys.argv[1:]
    if len(a) >= 3 and a[0] == "calibrate":
        calibrate(Path(a[1]), Path(a[2]))
    elif len(a) >= 4 and a[0] == "decode":
        rows = int(a[a.index("--rows") + 1]) if "--rows" in a else 24
        Path(a[3]).write_bytes(to_ans(decode(Path(a[1]), Path(a[2])), rows))
    elif len(a) >= 3 and a[0] == "text":
        print("\n".join(line.rstrip() for line in grid_text(decode(Path(a[1]), Path(a[2])))))
    elif len(a) >= 2 and a[0] == "fontdump":
        Path(a[1]).write_bytes(fontdump_com())
    else:
        print(__doc__)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
