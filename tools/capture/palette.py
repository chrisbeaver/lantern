#!/usr/bin/env python3
"""List the colors a captured ANSI screen uses, with sample text for each.

Usage:
    palette.py captures/main-menu.ans [more.ans ...]
    palette.py --summary captures/*.ans      # per colour: which screens use it, samples

For each file, prints one line per distinct text attribute (in order of first use):

    fg=yellow+bold bg=blue   SGR 1;33;44   47 chars   "Main Menu"

Use this output, not eyeballed PNGs, to fill in docs/reference/palette.md.
Only SGR state is tracked; cursor movement is ignored, so sample text is just the
characters printed while that attribute was active.
"""
from __future__ import annotations

import re
import sys
from dataclasses import dataclass
from pathlib import Path

NAMES = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"]
CSI = re.compile(rb"\x1b\[([0-9;?]*)([A-Za-z@`])")


@dataclass(frozen=True)
class Attr:
    fg: int = 7
    bg: int = 0
    bold: bool = False
    blink: bool = False
    reverse: bool = False

    def apply(self, params: list[int]) -> "Attr":
        fg, bg, bold, blink, rev = self.fg, self.bg, self.bold, self.blink, self.reverse
        for p in params or [0]:
            if p == 0:
                fg, bg, bold, blink, rev = 7, 0, False, False, False
            elif p == 1:
                bold = True
            elif p in (2, 22):
                bold = False
            elif p == 5:
                blink = True
            elif p == 25:
                blink = False
            elif p == 7:
                rev = True
            elif p == 27:
                rev = False
            elif 30 <= p <= 37:
                fg = p - 30
            elif p == 39:
                fg = 7
            elif 40 <= p <= 47:
                bg = p - 40
            elif p == 49:
                bg = 0
        return Attr(fg, bg, bold, blink, rev)

    def sgr(self) -> str:
        codes = ["0"]
        if self.bold:
            codes.append("1")
        if self.blink:
            codes.append("5")
        if self.reverse:
            codes.append("7")
        codes += [str(30 + self.fg), str(40 + self.bg)]
        return ";".join(codes)

    def describe(self) -> str:
        fg = NAMES[self.fg] + ("+bold" if self.bold else "")
        extra = (" blink" if self.blink else "") + (" reverse" if self.reverse else "")
        return f"fg={fg} bg={NAMES[self.bg]}{extra}"


def analyse(data: bytes) -> list[tuple[Attr, str]]:
    attr = Attr()
    order: list[Attr] = []
    text: dict[Attr, list[str]] = {}
    pos = 0
    for m in list(CSI.finditer(data)) + [None]:
        end = m.start() if m else len(data)
        chunk = data[pos:end].decode("cp437", errors="replace")
        visible = "".join(c for c in chunk if c >= " " and c != "\x7f")
        if visible.strip():
            if attr not in text:
                order.append(attr)
                text[attr] = []
            text[attr].append(visible)
        if m is None:
            break
        if m.group(2) == b"m":
            raw = m.group(1).decode()
            params = [int(p) for p in raw.split(";") if p.isdigit()]
            attr = attr.apply(params)
        pos = m.end()
    return [(a, "".join(text[a])) for a in order]


def summary(paths: list[Path]) -> None:
    """One block per attribute across all files: screens using it and sample text."""
    users: dict[Attr, list[tuple[str, str]]] = {}
    for path in paths:
        for attr, sample in analyse(path.read_bytes()):
            users.setdefault(attr, []).append((path.stem, " ".join(sample.split())))
    for attr, uses in sorted(users.items(), key=lambda kv: -len(kv[1])):
        print(f"== {attr.describe()}  (SGR {attr.sgr()})  used on {len(uses)} screen(s)")
        for stem, sample in uses[:12]:
            print(f"     {stem:<32} {sample[:60]!r}")
        if len(uses) > 12:
            print(f"     ... and {len(uses) - 12} more")


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    if sys.argv[1] == "--summary":
        summary([Path(p) for p in sys.argv[2:]])
        return 0
    for name in sys.argv[1:]:
        path = Path(name)
        print(f"== {path.name}")
        for attr, sample in analyse(path.read_bytes()):
            squashed = " ".join(sample.split())
            print(f"  {attr.describe():<34} SGR {attr.sgr():<12} {len(sample):>5} chars"
                  f"   {squashed[:50]!r}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
