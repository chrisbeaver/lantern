#!/usr/bin/env python3
"""Generate assets/screens/welcome.ans: Lantern's own welcome art (CP437 ANSI).

Same footprint and colours as the reference welcome screen (framed blue panel on rows
2-12, yellow block letters, red label on row 13; the name prompt goes on row 19), but
the artwork is original: a lantern beside the board name.

    tools/art/welcome.py > assets/screens/welcome.ans
"""
import sys

W = 80
BLUE, BLACK, RED = 4, 0, 1  # ANSI colour numbers


def sgr(fg, bg, bold):
    return f"\x1b[0;{'1;' if bold else ''}{30 + fg};{40 + bg}m"


class Row:
    def __init__(self, bg):
        self.cells = [(" ", 7, bg, False)] * W

    def put(self, col, text, fg, bg, bold=True):
        for i, ch in enumerate(text):
            if 0 <= col + i < W:
                self.cells[col + i] = (ch, fg, bg, bold)

    def encode(self):
        out, cur = [], None
        # trim trailing default black blanks
        cells = list(self.cells)
        while cells and cells[-1][0] == " " and cells[-1][2] == BLACK:
            cells.pop()
        for ch, fg, bg, bold in cells:
            a = (fg, bg, bold)
            if a != cur:
                out.append(sgr(fg, bg, bold))
                cur = a
            out.append(ch)
        return "".join(out)


# 5-row block font, '#' = solid, built for this screen.
FONT = {
    "L": ["#    ", "#    ", "#    ", "#    ", "#####"],
    "A": [" ### ", "#   #", "#####", "#   #", "#   #"],
    "N": ["#   #", "##  #", "# # #", "#  ##", "#   #"],
    "T": ["#####", "  #  ", "  #  ", "  #  ", "  #  "],
    "E": ["#####", "#    ", "#### ", "#    ", "#####"],
    "R": ["#### ", "#   #", "#### ", "#  # ", "#   #"],
}

LANTERN = [
    "    ▄█▄    ",
    "   ▄▀ ▀▄   ",
    "  ███████  ",
    "  █░▒▓▒░█  ",
    "  █▒▓█▓▒█  ",
    "  █░▒▓▒░█  ",
    "  ███████  ",
    "   ▀▀▀▀▀   ",
]
# colour per glyph: frame brown/yellow, glow yellow/white
GLYPH_COLOURS = {"█": (3, True), "▄": (3, False), "▀": (3, False), "░": (3, True), "▒": (3, True), "▓": (7, True)}


def main():
    rows = [Row(BLACK) for _ in range(14)]  # rows 1..14 (index 0 = row 1)
    # Frame: rows 2..12, full width, white double line on blue.
    for r in range(1, 12):
        rows[r] = Row(BLUE)
    rows[1].put(0, "╔" + "═" * (W - 2) + "╗", 7, BLUE)
    for r in range(2, 11):
        rows[r].put(0, "║", 7, BLUE)
        rows[r].put(W - 1, "║", 7, BLUE)
    rows[11].put(0, "╚" + "═" * (W - 2) + "╝", 7, BLUE)

    # Lantern glyph on the left, rows 3..10.
    for i, line in enumerate(LANTERN):
        for j, ch in enumerate(line):
            if ch != " ":
                fg, bold = GLYPH_COLOURS.get(ch, (3, True))
                rows[2 + i].put(4 + j, ch, fg, BLUE, bold)

    # Board name in block letters with a dark shadow, rows 4..8.
    word, col0 = "LANTERN", 21
    for k, letter in enumerate(word):
        glyph = FONT[letter]
        for r, line in enumerate(glyph):
            for c, px in enumerate(line):
                if px == "#":
                    col = col0 + k * 8 + c
                    rows[3 + r].put(col, "█", 3, BLUE, True)   # yellow
                    shadow = rows[4 + r].cells[col + 1]
                    if shadow[0] == " ":
                        rows[4 + r].put(col + 1, "▒", 0, BLUE, False)

    # Tagline inside the frame.
    tag = "Messages  *  Files  *  Doors  *  Chat"
    rows[9].put((W - len(tag)) // 2 + 3, tag, 6, BLUE, True)  # light cyan

    # Red label under the frame, centred.
    label = "  ONLINE SINCE THE MODEM DAYS  "
    start = (W - len(label)) // 2
    rows[12].put(start, label, 7, RED, True)

    # Position each row explicitly: a full 80-column row followed by CR LF would wrap
    # twice on most terminals.
    out = "\x1b[0m\x1b[2J" + "".join(f"\x1b[{i + 1};1H" + r.encode() for i, r in enumerate(rows)) + "\x1b[0m"
    sys.stdout.buffer.write(out.encode("cp437"))


if __name__ == "__main__":
    main()
