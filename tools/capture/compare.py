#!/usr/bin/env python3
"""Side-by-side check: reference captures vs Lantern captures with the same names.

    compare.py REF_DIR OURS_DIR OUT_DIR

For each name.ans present in both directories, renders both with ansilove (same font,
same palette, so differences are real), writes OUT_DIR/name.png (reference left,
Lantern right) and OUT_DIR/index.html listing every pair. Names present on only one
side are listed at the end of the page.
"""
from __future__ import annotations

import html
import shutil
import subprocess
import sys
from pathlib import Path


def render(ans: Path, png: Path) -> None:
    subprocess.run(["ansilove", "-c", "80", "-o", str(png), str(ans)],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)


def main() -> int:
    if len(sys.argv) != 4:
        print(__doc__)
        return 2
    ref, ours, out = (Path(a) for a in sys.argv[1:])
    if not shutil.which("ansilove") or not shutil.which("convert"):
        print("needs ansilove and ImageMagick", file=sys.stderr)
        return 1
    out.mkdir(parents=True, exist_ok=True)
    tmp = out / ".tmp"
    tmp.mkdir(exist_ok=True)
    ref_names = {p.stem for p in ref.glob("*.ans")}
    our_names = {p.stem for p in ours.glob("*.ans") if not p.stem.startswith("_")}
    both = sorted(ref_names & our_names)
    rows = []
    for name in both:
        a, b = tmp / f"{name}.ref.png", tmp / f"{name}.ours.png"
        render(ref / f"{name}.ans", a)
        render(ours / f"{name}.ans", b)
        pair = out / f"{name}.png"
        # Pad both to a full 80x24 screen so rows line up, then put them side by side.
        subprocess.run(["convert", "(", str(a), "-background", "black", "-extent", "640x384", ")",
                        "(", str(b), "-background", "black", "-extent", "640x384", ")",
                        "-bordercolor", "#555", "-border", "2", "+append", str(pair)], check=True)
        rows.append(f'<figure><figcaption>{html.escape(name)}</figcaption>'
                    f'<img src="{html.escape(pair.name)}"></figure>')
        print(f"  {name}")
    shutil.rmtree(tmp)
    only = lambda s: ", ".join(sorted(s)) or "none"
    (out / "index.html").write_text(f"""<!doctype html>
<meta charset="utf-8"><title>Side-by-side</title>
<style>
body{{background:#111;color:#ddd;font:14px system-ui,sans-serif;margin:1.5rem}}
figure{{margin:0 0 1.5rem}} img{{max-width:100%;image-rendering:pixelated}}
figcaption{{font-family:monospace;padding:.3rem 0}}
</style>
<h1>Reference (left) vs Lantern (right): {len(both)} screens</h1>
{''.join(rows)}
<h2>Only in reference</h2><p>{html.escape(only(ref_names - our_names))}</p>
<h2>Only in Lantern</h2><p>{html.escape(only(our_names - ref_names))}</p>
""")
    return 0


if __name__ == "__main__":
    sys.exit(main())
