#!/usr/bin/env python3
"""Play a .keys script on a DOSBox window and capture screens from its local console.

Used for the Searchlight reference: its local console shows the same screens an ANSI
colour caller sees (plus the sysop status line on row 25), so we drive it with xdotool,
screenshot at each <MARK>, and decode the screenshot into an equivalent .ans file with
screen.py. Same script syntax as capture.py (see `capture.py --help`).

Usage:
    local.py --pid <dosbox pid> | --window <X window id>
             [--display :99] [--out DIR] [--rows 24] script.keys [...]

Outputs per <MARK name>: name.ans (decoded), name.png (ansilove render of the .ans),
name.shot.png (raw screenshot). Also rebuilds index.html.

One-time setup: calibrate the font from DOSBox itself:
    screen.py fontdump FONTDUMP.COM        # run it in DOSBox, screenshot the window
    screen.py calibrate shot.png docs/reference/font/dosbox-8x16.json
"""
from __future__ import annotations

import argparse
import os
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture  # noqa: E402
import screen  # noqa: E402

XKEYS = {
    "ENTER": "Return", "ESC": "Escape", "TAB": "Tab", "BS": "BackSpace", "DEL": "Delete",
    "SPACE": "space", "UP": "Up", "DOWN": "Down", "LEFT": "Left", "RIGHT": "Right",
    "HOME": "Home", "END": "End", "PGUP": "Prior", "PGDN": "Next",
    **{f"F{n}": f"F{n}" for n in range(1, 13)},
}


class Window:
    def __init__(self, wid: str, delay: float):
        self.wid = wid
        self.delay = delay

    def key(self, name: str) -> None:
        subprocess.run(["xdotool", "key", "--window", self.wid, name], check=True, timeout=10)
        time.sleep(self.delay)

    def type(self, text: str) -> None:
        subprocess.run(["xdotool", "type", "--window", self.wid, "--delay",
                        str(int(self.delay * 1000)), text], check=True, timeout=60)
        time.sleep(self.delay)

    def shot(self, path: Path) -> None:
        subprocess.run(["import", "-window", self.wid, str(path)], check=True, timeout=20)


def find_window(pid: int) -> str:
    out = subprocess.run(["xdotool", "search", "--pid", str(pid)], capture_output=True,
                         text=True, timeout=10).stdout.split()
    if not out:
        raise SystemExit(f"no X window for pid {pid}")
    return out[-1]


def grab(win: Window, font: Path, path: Path, shots: int = 3):
    """Screenshot the window a few times ~0.3s apart and merge, so cells hidden by the
    blinking cursor in one shot are decoded from another. Keeps the first shot at `path`."""
    grids = []
    for i in range(shots):
        p = path if i == 0 else path.with_name(f".blink{i}.png")
        win.shot(p)
        grids.append(screen.decode(p, font))
        if i:
            p.unlink(missing_ok=True)
        if shots > 1:
            time.sleep(0.17)  # spread shots across the cursor's blink cycle
    return screen.merge(grids)


def screen_text(win: Window, font: Path, tmp: Path) -> str:
    return "\n".join(screen.grid_text(grab(win, font, tmp, shots=1)))


def run(win: Window, steps, args) -> None:
    tmp = args.out / ".probe.png"
    for op, arg in steps:
        if op == "send":
            win.type(arg)
        elif op == "key":
            win.key(XKEYS[arg])
        elif op == "ctrl":
            win.key(f"ctrl+{arg.lower()}")
        elif op == "alt":
            win.key(f"alt+{arg.lower()}")
        elif op == "wait":
            time.sleep(int(arg) / 1000)
        elif op == "expect":
            deadline = time.monotonic() + args.expect_timeout
            while arg not in screen_text(win, args.font, tmp):
                if time.monotonic() > deadline:
                    print(f"  EXPECT timed out: {arg!r}")
                    break
                time.sleep(0.5)
        elif op == "until":
            for _ in range(8):
                time.sleep(1.5)
                if arg in screen_text(win, args.font, tmp):
                    break
                win.key("Return")
            else:
                print(f"  UNTIL gave up: {arg!r}")
        elif op == "mark":
            time.sleep(args.settle)
            shot = args.out / f"{arg}.shot.png"
            grid = grab(win, args.font, shot)
            ans = args.out / f"{arg}.ans"
            ans.write_bytes(screen.to_ans(grid, args.rows))
            png = None if args.no_render else capture.render(ans)
            print(f"  {arg}: {ans.stat().st_size} bytes{' -> ' + png.name if png else ''}")
    tmp.unlink(missing_ok=True)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("scripts", nargs="+", type=Path)
    g = ap.add_mutually_exclusive_group(required=True)
    g.add_argument("--pid", type=int)
    g.add_argument("--window")
    ap.add_argument("--display", default=os.environ.get("DISPLAY", ":99"))
    ap.add_argument("--out", type=Path, default=Path("docs/reference/captures"))
    ap.add_argument("--font", type=Path, default=Path("docs/reference/font/dosbox-8x16.json"))
    ap.add_argument("--rows", type=int, default=24,
                    help="rows to keep in .ans (24 drops the sysop status line)")
    ap.add_argument("--key-delay", type=float, default=0.12)
    ap.add_argument("--settle", type=float, default=1.0)
    ap.add_argument("--expect-timeout", type=float, default=20.0)
    ap.add_argument("--no-render", action="store_true")
    args = ap.parse_args()

    os.environ["DISPLAY"] = args.display
    if not args.font.exists():
        raise SystemExit(f"font table {args.font} missing; see --help for calibration")
    args.out.mkdir(parents=True, exist_ok=True)
    win = Window(args.window or find_window(args.pid), args.key_delay)
    for script in args.scripts:
        print(f"{script}:")
        run(win, capture.parse_script(script.read_text()), args)
    if not args.no_render:
        capture.write_index(args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
