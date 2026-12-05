#!/usr/bin/env python3
"""Build the Lantern BBS GitHub Pages site.

The documentation pages are rendered straight from the Markdown in the source tree, so the
site never drifts from the repo. Needs `markdown` and `pygments` (`pip install -r site/requirements.txt`).

    python3 site/build.py            # writes _site/
    python3 site/build.py --out DIR
"""

from __future__ import annotations

import argparse
import html
import re
import shutil
import tomllib
from pathlib import Path

import markdown

SITE = Path(__file__).resolve().parent
ROOT = SITE.parent
REPO_URL = "https://github.com/chrisbeaver/lantern"
BRANCH = "main"

# slug, nav title, source file (relative to repo root), one-line blurb, icon
DOCS = [
    ("install", "Install & configure", "site/pages/install.md",
     "Run Lantern locally, install it as a systemd service, and tune lantern.toml.", "flame"),
    ("roadmap", "Roadmap", "PLAN.md",
     "Every phase from capturing the original to FidoNet, with acceptance checks.", "map"),
    ("doors", "Doors", "docs/doors.md",
     "Install door games in one command: the catalog, automatic setup, your own .zip.", "door"),
    ("design", "Design & architecture", "CLAUDE.md",
     "Look-and-feel rules, workspace layout, crates and architecture.", "layers"),
    ("capture", "Capture tools", "tools/capture/README.md",
     "Keystroke scripts, screen captures and side-by-side comparison.", "camera"),
    ("open-questions", "Open questions", "docs/open-questions.md",
     "What the reference install couldn't show us, and what's unresolved.", "help"),
]

# Line icons (24x24, stroked with currentColor).
ICONS = {
    "terminal": '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="m7 9 3 3-3 3M13 15h4"/>',
    "menu": '<path d="M4 6h16M4 18h16"/><rect x="3" y="10" width="18" height="4" rx="1" fill="currentColor" fill-opacity=".25"/>',
    "mail": '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="m3 7 9 6 9-6"/>',
    "edit": '<path d="M4 20h4L19 9l-4-4L4 16v4zM13.5 6.5l4 4"/>',
    "files": '<path d="M12 3v12m0 0-4-4m4 4 4-4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/>',
    "door": '<path d="M6 21V4a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v17M3 21h18"/><circle cx="14.5" cy="12" r="1" fill="currentColor"/>',
    "chat": '<path d="M4 5h11a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1H9l-4 3v-3H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z"/><path d="M16 9h4a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-1v3l-4-3h-4a1 1 0 0 1-1-1v-1"/>',
    "monitor": '<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4M7 8h6M7 11h4"/>',
    "server": '<rect x="4" y="4" width="16" height="7" rx="1.5"/><rect x="4" y="13" width="16" height="7" rx="1.5"/><path d="M8 7.5h.01M8 16.5h.01"/>',
    "flame": '<path d="M12 3c3 4 6 6.5 6 11a6 6 0 0 1-12 0c0-3 1.5-4.5 3-6 0 2 1 3 2 3 0-3-1-5 1-8z"/>',
    "map": '<path d="M9 4 3 6v14l6-2 6 2 6-2V4l-6 2-6-2zM9 4v14M15 6v14"/>',
    "layers": '<path d="m12 3 9 5-9 5-9-5 9-5z"/><path d="m3 13 9 5 9-5"/>',
    "camera": '<path d="M4 8h3l2-3h6l2 3h3a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1z"/><circle cx="12" cy="13.5" r="3.5"/>',
    "help": '<circle cx="12" cy="12" r="9"/><path d="M9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.6.3-1 .9-1 1.6V14M12 17h.01"/>',
}


def icon(name: str) -> str:
    return (
        '<span class="glyph" aria-hidden="true"><svg viewBox="0 0 24 24" fill="none" '
        'stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">'
        f"{ICONS[name]}</svg></span>"
    )


# Paths mentioned in the docs that have a page of their own on the site.
PATH_LINKS = {src: f"{slug}.html" for slug, _, src, _, _ in DOCS if not src.startswith("site/")}


def md_to_html(text: str) -> tuple[str, str]:
    md = markdown.Markdown(
        extensions=["fenced_code", "codehilite", "tables", "toc", "sane_lists", "attr_list"],
        extension_configs={
            "toc": {"permalink": "#", "toc_depth": "2-3"},
            "codehilite": {"guess_lang": False, "css_class": "hl"},
        },
    )
    body = md.convert(text)
    return body, md.toc


def include_files(text: str) -> str:
    """Replace `{{include path}}` with that file's contents (path relative to repo root)."""

    def repl(m: re.Match[str]) -> str:
        return (ROOT / m.group(1).strip()).read_text(encoding="utf-8").rstrip()

    return re.sub(r"\{\{include ([^}]+)\}\}", repl, text)


def polish(body: str) -> str:
    # Task lists: [x] done, [~] partial, [ ] to do.
    marks = {"x": ("done", "✓"), "~": ("partial", "≈"), " ": ("todo", "·")}

    def task(m: re.Match[str]) -> str:
        cls, glyph = marks[m.group(2).lower()]
        return f'<li class="task {cls}">{m.group(1) or ""}<span class="check">{glyph}</span>'

    body = re.sub(r"<li>(<p>)?\[([xX~ ])\]\s*", task, body)

    # Link code-span mentions of other documented files.
    for path, target in PATH_LINKS.items():
        body = body.replace(f"<code>{path}</code>", f'<a href="{target}"><code>{path}</code></a>')
    # Wrap tables so wide ones scroll on small screens.
    body = body.replace("<table>", '<div class="table-wrap"><table>').replace(
        "</table>", "</table></div>"
    )
    return body


def page(title: str, content: str, *, active: str = "", description: str = "") -> str:
    nav = "\n".join(
        f'<a href="{slug}.html"{" class=\"active\"" if slug == active else ""}>{html.escape(name)}</a>'
        for slug, name, *_ in DOCS
    )
    tpl = (SITE / "templates" / "page.html").read_text(encoding="utf-8")
    return (
        tpl.replace("{{title}}", html.escape(title))
        .replace("{{description}}", html.escape(description))
        .replace("{{nav}}", nav)
        .replace("{{repo}}", REPO_URL)
        .replace("{{content}}", content)
    )


def doc_page(slug: str, name: str, src: str, blurb: str) -> str:
    text = include_files((ROOT / src).read_text(encoding="utf-8"))
    body, toc = md_to_html(text)
    body = polish(body)
    edit = f"{REPO_URL}/blob/{BRANCH}/{src}"
    content = f"""
<div class="doc-layout">
  <aside class="doc-toc">
    <p class="toc-label">On this page</p>
    {toc}
  </aside>
  <article class="prose">
    {body}
    <p class="source-note">Rendered from <a href="{edit}"><code>{html.escape(src)}</code></a>
    in the Lantern source tree.</p>
  </article>
</div>"""
    return page(f"{name} · Lantern BBS", content, active=slug, description=blurb)


def roadmap_items() -> str:
    """Phase cards for the landing page, taken from PLAN.md's headings and status lines."""
    plan = (ROOT / "PLAN.md").read_text(encoding="utf-8")
    parts = re.split(r"^## (Phase \d+) — (.+)$", plan, flags=re.M)
    items = []
    for i in range(1, len(parts), 3):
        phase, title, body = parts[i], parts[i + 1].strip(), parts[i + 2]
        m = re.search(r"\*\*Status: ([^.*]+)\.?\*\*", body)
        status = (m.group(1).strip().lower() if m else "planned")
        cls = {"done": "done", "in progress": "active"}.get(status, "planned")
        goal = re.search(r"^Goal: (.+?)(?:\n\n|\Z)", body, flags=re.M | re.S)
        accept = re.search(r"^\*\*Acceptance:\*\* (.+?)(?:\n\n|\Z)", body, flags=re.M | re.S)
        summary = (goal or accept)
        text = re.sub(r"\s+", " ", summary.group(1)) if summary else ""
        text = re.sub(r"`([^`]+)`", r"<code>\1</code>", html.escape(text, quote=False))
        text = text[:1].upper() + text[1:]
        if len(text) > 230:
            text = text[:230].rsplit(" ", 1)[0] + "…"
        anchor = re.sub(r"[^a-z0-9]+", "-", f"{phase} {title}".lower()).strip("-")
        items.append(
            f"""<li class="phase {cls}">
  <span class="phase-dot" aria-hidden="true"></span>
  <div>
    <p class="phase-num">{phase} <span class="chip {cls}">{html.escape(status)}</span></p>
    <h3><a href="roadmap.html#{anchor}">{html.escape(title)}</a></h3>
    <p>{text}</p>
  </div>
</li>"""
        )
    return "\n".join(items)


def terminal_screen() -> str:
    """An 80-column picture of the main menu, built from assets/menus/main.toml."""
    menu = tomllib.loads((ROOT / "assets/menus/main.toml").read_text(encoding="utf-8"))
    cmds = menu["command"]
    area = menu.get("area", "MAIN")
    width = 80
    rows: list[str] = []

    def span(text: str, cls: str, extra: str = "") -> str:
        return f'<span class="{cls}"{extra}>{html.escape(text)}</span>'

    def row(*parts: str) -> None:
        rows.append(f'<span class="row">{"".join(parts)}</span>')

    left = " Lantern BBS"
    right = f"Node 1   {area} "
    row(span(left + " " * (width - len(left) - len(right)) + right, "b1 c15"))
    row("")
    title = f" {menu.get('title', 'Main Menu')} "
    inner = width - 6
    pad = inner - len(title)
    row(span("  ╔" + "═" * (pad // 2), "c3"), span(title, "c14"),
        span("═" * (pad - pad // 2) + "╗", "c3"))

    half = (len(cmds) + 1) // 2
    for r in range(half):
        cells = []
        for i in (r, r + half):
            if i < len(cmds):
                c = cmds[i]
                attrs = (f' data-i="{i}" data-label="{html.escape(c["label"])}"'
                         f' data-desc="{html.escape(c["desc"])}" data-key="{html.escape(c["key"])}"')
                cells.append(
                    f'<span class="item"{attrs}>'
                    + span(c["key"], "c15")
                    + " "
                    + span(c["label"].ljust(9), "c14 lbl")
                    + " "
                    + span(c["desc"].ljust(23), "c7")
                    + "</span>"
                )
            else:
                cells.append(" " * 35)
        row(span("  ║ ", "c3"), cells[0], "  ", cells[1], span(" ║", "c3"))
    row(span("  ╚" + "═" * inner + "╝", "c3"))
    row("")
    first = cmds[0]
    row(span(f" [{area}] ", "c11"), span("Command: ", "c15"),
        span(f" {first['label']} ", "lightbar", ' id="lb"'),
        span(f"  {first['desc']}", "c8", ' id="lbdesc"'),
        span("_", "c7 cursor"))
    row("")
    status = " SYSOP        Time left: 58 min        Node 1 of 4        ANSI  CP437"
    row(span(status.ljust(width), "b7 c0"))
    return (
        '<div class="screen" tabindex="0" role="img" '
        'aria-label="Lantern main menu on an 80-column ANSI terminal">' + "".join(rows) + "</div>"
    )


def lantern_svg() -> str:
    svg = (SITE / "assets" / "lantern.svg").read_text(encoding="utf-8")
    return svg.replace("<svg ", '<svg class="lantern" ', 1)


def doc_cards() -> str:
    return "\n".join(
        f"""<a class="doc-card" href="{slug}.html">
  {icon(glyph)}
  <h3>{html.escape(name)}</h3>
  <p>{html.escape(blurb)}</p>
</a>"""
        for slug, name, _, blurb, glyph in DOCS
    )


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--out", type=Path, default=ROOT / "_site")
    out = ap.parse_args().out

    if out.exists():
        shutil.rmtree(out)
    shutil.copytree(SITE / "assets", out / "assets")

    index = (SITE / "templates" / "index.html").read_text(encoding="utf-8")
    index = (
        index.replace("{{roadmap}}", roadmap_items())
        .replace("{{docs}}", doc_cards())
        .replace("{{screen}}", terminal_screen())
        .replace("{{lantern}}", lantern_svg())
        .replace("{{repo}}", REPO_URL)
    )
    index = re.sub(r"\{\{icon:(\w+)\}\}", lambda m: icon(m.group(1)), index)
    (out / "index.html").write_text(index, encoding="utf-8")

    for slug, name, src, blurb, _ in DOCS:
        (out / f"{slug}.html").write_text(doc_page(slug, name, src, blurb), encoding="utf-8")

    (out / "404.html").write_text(
        page(
            "Lost in the dark · Lantern BBS",
            '<div class="lost"><p class="lost-code">NO CARRIER</p><h1>This page went dark.</h1>'
            '<p>The line dropped before we found it. <a href="index.html">Head back to the main menu</a>.</p></div>',
        ),
        encoding="utf-8",
    )
    (out / ".nojekyll").write_text("", encoding="utf-8")
    print(f"built {len(DOCS) + 2} pages into {out}")


if __name__ == "__main__":
    main()
