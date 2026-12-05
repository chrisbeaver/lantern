#!/usr/bin/env python3
"""Build Lantern's door catalog (assets/doors/catalog.toml) from public door archives.

The catalog lists facts and links only: title, author, version, year, what the archive
contains (DOS, Win32, OS/2, Linux, source), where to download it, its size and SHA-256,
and any registration keys or key generators published alongside it. No game files are
stored in the repository; `lantern-server door install` downloads them on the sysop's
machine and checks them against the recorded hash.

Sources:
  - The Fool's Quarter BBS file library (bbs.foolsquarter.com/files.html)
  - Break Into Chat's door game pages (breakintochat.com/wiki/Category:Door_games)

    tools/doors/catalog.py                 # fetch pages, download new archives, write catalog
    tools/doors/catalog.py --offline       # rebuild from the download cache only
    tools/doors/catalog.py --cache DIR --out FILE

Downloads are cached (default ~/.cache/lantern/doors) and made one at a time with a pause
between requests. Python 3 standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import html
import io
import json
import re
import sys
import tomllib
import time
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
UA = "Mozilla/5.0 (compatible; lantern-door-catalog)"
FQ_PAGE = "http://bbs.foolsquarter.com/files.html"
BIC_CATEGORY = "https://breakintochat.com/wiki/Category:Door_games"
PAUSE = 1.0

KEY_WORDS = re.compile(
    r"\b(registration|regist(er|ered)|reg ?keys?|reg ?codes?|reg ?gen(erator)?|keygen|key ?gen(erator)?|key ?file|keyfile|"
    r"code generator|reg(istration)? codes?|unlock|keys?)\b",
    re.I,
)


# ---------------------------------------------------------------- fetching


def fetch(url: str, *, cache: Path, offline: bool, binary: bool = False) -> bytes | None:
    """GET url, cached under cache/<sha1 of url>. Returns None when unavailable."""
    key = hashlib.sha1(url.encode()).hexdigest()
    path = cache / ("files" if binary else "pages") / key
    if path.exists():
        return path.read_bytes()
    if offline:
        return None
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            data = r.read()
    except Exception as e:  # noqa: BLE001 - any network failure just skips the file
        print(f"  ! {url}: {e}", file=sys.stderr)
        return None
    finally:
        time.sleep(PAUSE)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return data


def text(data: bytes | None) -> str:
    if not data:
        return ""
    for enc in ("utf-8", "cp1252", "latin-1"):
        try:
            return data.decode(enc)
        except UnicodeDecodeError:
            continue
    return data.decode("latin-1")


def clean(fragment: str) -> str:
    s = re.sub(r"<[^>]+>", " ", fragment)
    s = html.unescape(s)
    return re.sub(r"\s+", " ", s).strip()


# ---------------------------------------------------------------- archive inspection


def exe_kind(head: bytes) -> str | None:
    if head[:4] == b"\x7fELF":
        return "linux"
    if head[:2] != b"MZ":
        return None
    if len(head) >= 0x40:
        off = int.from_bytes(head[0x3C:0x40], "little")
        if 0x40 <= off < len(head) - 4:
            sig = head[off : off + 4]
            if sig == b"PE\0\0":
                return "win32"
            if sig[:2] == b"LX":
                return "os2"
            if sig[:2] == b"NE":
                return "win16/os2"
            # LE: DOS extenders (DOS4GW) and VxDs; treat as DOS
    return "dos"


def inspect(data: bytes, depth: int = 0) -> dict:
    """What an archive holds: platforms, program names, whether it ships source."""
    out = {"platforms": set(), "programs": [], "source": False, "files": 0}
    try:
        z = zipfile.ZipFile(io.BytesIO(data))
    except (zipfile.BadZipFile, ValueError, OSError):
        return out
    names = z.namelist()
    out["files"] = len(names)
    src = 0
    for n in names:
        base = n.rsplit("/", 1)[-1]
        low = base.lower()
        if not base:
            continue
        if low.endswith((".c", ".cpp", ".cc", ".h", ".rs", ".go")) or low in ("makefile", "configure", "cmakelists.txt"):
            src += 1
        try:
            if low.endswith((".exe", ".com")) or "." not in base:
                head = z.open(n).read(4096)
                kind = exe_kind(head) if not low.endswith(".com") else "dos"
                if kind:
                    out["platforms"].add(kind)
                    if kind != "dos" or low.endswith((".exe", ".com")):
                        out["programs"].append(base)
            elif low.endswith((".zip",)) and depth == 0:
                inner = inspect(z.read(n), depth + 1)
                out["platforms"] |= inner["platforms"]
                out["programs"] += inner["programs"]
                out["source"] |= inner["source"]
            elif low.endswith((".sh",)) or (low.endswith(".pl") or low.endswith(".py")):
                out["platforms"].add("linux")
        except (zipfile.BadZipFile, RuntimeError, OSError, NotImplementedError, EOFError):
            continue
    out["source"] = out["source"] or src >= 3
    if out["source"]:
        out["platforms"].add("source")
    return out


# ---------------------------------------------------------------- sources


def fools_quarter(cache: Path, offline: bool) -> list[dict]:
    page = text(fetch(FQ_PAGE, cache=cache, offline=offline))
    rows = re.findall(
        r'<h4>\s*<a href="([^"]+)">(.*?)</a>\s*</h4>\s*</td>\s*<td>\s*<h5>(.*?)</h5>',
        page,
        re.S | re.I,
    )
    entries = []
    for href, title, desc in rows:
        entries.append(
            {
                "url": urllib.parse.urljoin(FQ_PAGE, href.strip()),
                "title": clean_title(clean(title)),
                # Key detection looks at the whole listing title, before it's shortened.
                "raw_title": clean(title),
                "desc": clean(desc),
            }
        )
    print(f"Fool's Quarter: {len(entries)} files", file=sys.stderr)
    return entries


def break_into_chat(cache: Path, offline: bool) -> list[dict]:
    games = []
    url = BIC_CATEGORY
    seen_pages = set()
    while url and url not in seen_pages:
        seen_pages.add(url)
        page = text(fetch(url, cache=cache, offline=offline))
        body = page.split('id="mw-pages"', 1)[-1]
        for href, title in re.findall(r'<a href="(/wiki/[^"#:]+)" title="([^"]+)"', body):
            games.append({"page": urllib.parse.urljoin(BIC_CATEGORY, href), "title": html.unescape(title)})
        nxt = re.search(r'<a href="([^"]+pagefrom=[^"]+)"[^>]*>next page', page)
        url = urllib.parse.urljoin(BIC_CATEGORY, html.unescape(nxt.group(1))) if nxt else None
    out = []
    for g in games:
        page = text(fetch(g["page"], cache=cache, offline=offline))
        if not page:
            continue
        dev = re.search(r"Developer\(s\)\s*</th>\s*<td[^>]*>(.*?)</td>", page, re.S)
        pub = re.search(r"Publisher\(s\)\s*</th>\s*<td[^>]*>(.*?)</td>", page, re.S)
        rel = re.search(r"Release\s*</th>\s*<td[^>]*>(.*?)</td>", page, re.S)
        para = re.search(r'<div class="mw-parser-output">.*?<p>(.*?)</p>', page, re.S)
        zips = [u for u in re.findall(r'href="([^"]+\.zip)"', page, re.I) if "/files/" in u]
        out.append(
            {
                "title": g["title"],
                "page": g["page"],
                "author": clean(dev.group(1)) if dev else (clean(pub.group(1)) if pub else ""),
                "year": year_of(clean(rel.group(1))) if rel else None,
                "summary": re.sub(r"\[\s*\d+\s*\]", "", clean(para.group(1))) if para else "",
                "zips": [urllib.parse.urljoin(g["page"], z) for z in zips],
            }
        )
    print(f"Break Into Chat: {len(out)} game pages", file=sys.stderr)
    return out


# ---------------------------------------------------------------- building


def clean_title(title: str) -> str:
    """A title, not a paragraph: some listings put the whole description in the link."""
    t = re.sub(r"^[^0-9A-Za-z]+", "", title).strip()
    if len(t) > 50:
        t = re.split(r" - |! | \u2013 ", t, maxsplit=1)[0].strip()
    if len(t) > 50:
        t = t[:50].rsplit(" ", 1)[0]
    return t.rstrip(" -!:") or title


def slug(title: str, limit: int = 36) -> str:
    s = re.sub(r"\(.*?\)", "", title.lower())
    s = re.sub(r"[^a-z0-9]+", "-", s).strip("-")
    if len(s) > limit:
        s = s[:limit].rsplit("-", 1)[0] if "-" in s[:limit] else s[:limit]
    return s or "door"


def norm(title: str) -> str:
    return re.sub(r"[^a-z0-9]", "", re.sub(r"\(.*?\)", "", title.lower()))


def year_of(s: str) -> int | None:
    m = re.search(r"\b(19[789]\d|20[0-2]\d)\b", s)
    return int(m.group(1)) if m else None


def version_of(s: str) -> str | None:
    m = re.search(r"\b(?:v|ver\.?|version)\s*(\d+(?:\.\d+)+[a-z]?)\b", s, re.I)
    return m.group(1) if m else None


def author_of(s: str) -> str | None:
    m = re.search(r"\b[Bb]y ((?:[A-Z][\w.'&-]*\.?)(?: (?:[A-Z][\w.'&-]*|of|de|van)\.?){0,3})", s)
    if not m:
        return None
    a = m.group(1).strip(" .")
    return None if a.lower() in ("the", "a", "an") else a


def is_key(title: str) -> bool:
    return bool(KEY_WORDS.search(title))


def key_kind(title: str, desc: str) -> str:
    t = f"{title} {desc}".lower()
    if "keygen" in t or "generator" in t or "creator" in t:
        return "keygen"
    if "generic" in t:
        return "generic"
    return "key"


def summarize(desc: str, limit: int = 360) -> str:
    if len(desc) <= limit:
        return desc
    cut = desc[:limit]
    end = max(cut.rfind(". "), cut.rfind("! "))
    return cut[: end + 1] if end > 120 else cut.rsplit(" ", 1)[0] + "…"


def file_record(url: str, cache: Path, offline: bool) -> dict | None:
    data = fetch(url, cache=cache, offline=offline, binary=True)
    if not data:
        return None
    info = inspect(data)
    return {
        "url": url,
        "name": urllib.parse.unquote(url.rsplit("/", 1)[-1]),
        "size": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
        "info": info,
    }


def build(cache: Path, offline: bool, recipes: dict[str, set[str]]) -> list[dict]:
    fq = fools_quarter(cache, offline)
    bic = break_into_chat(cache, offline)
    doors: dict[str, dict] = {}
    order: list[str] = []
    last_game: str | None = None

    def game(title: str) -> dict:
        nonlocal last_game
        key = norm(title)
        if key not in doors:
            doors[key] = {"title": title, "files": [], "keys": [], "sources": [], "platforms": set()}
            order.append(key)
        last_game = key
        return doors[key]

    total = len(fq)
    for i, e in enumerate(fq, 1):
        print(f"[{i}/{total}] {e['title']}", file=sys.stderr)
        rec = file_record(e["url"], cache, offline)
        if is_key(e["raw_title"]):
            base = norm(KEY_WORDS.sub("", re.sub(r"\(.*?\)", "", e["title"])))
            target = next((k for k in doors if base and (k == base or k.startswith(base) or base.startswith(k))), last_game)
            if target is None:
                continue
            doors[target]["keys"].append(
                {
                    "kind": key_kind(e["title"], e["desc"]),
                    "title": e["title"],
                    "note": summarize(e["desc"], 200),
                    "file": rec,
                }
            )
            continue
        d = game(e["title"])
        d.setdefault("summary", summarize(e["desc"]))
        d.setdefault("version", version_of(e["desc"]) or version_of(e["title"]))
        d.setdefault("author", author_of(e["desc"]))
        d.setdefault("year", year_of(e["desc"]))
        d["sources"].append("fools-quarter")
        if "free bbsfiles" in e["desc"].lower() or "free copy" in e["desc"].lower() or "bbsfiles.com key" in e["desc"].lower():
            d["free_key"] = True
        if rec:
            d["files"].append(rec)
            d["platforms"] |= rec["info"]["platforms"]

    for g in bic:
        k = norm(g["title"])
        match = k if k in doors else next((x for x in doors if x.startswith(k) or k.startswith(x)), None)
        d = doors[match] if match else game(g["title"])
        last = None
        d["page"] = g["page"]
        if g["author"]:
            d["author"] = g["author"]
        if g["year"]:
            d["year"] = d.get("year") or g["year"]
        if g["summary"] and (not d.get("summary") or len(d["summary"]) < 60):
            d["summary"] = summarize(g["summary"])
        d["sources"].append("break-into-chat")
        if not d["files"] and g["zips"]:
            last = file_record(g["zips"][-1], cache, offline)
            if last:
                d["files"].append(last)
                d["platforms"] |= last["info"]["platforms"]
                d.setdefault("version", version_of(last["name"]))

    result = []
    used = set()
    for k in order:
        d = doors[k]
        s = slug(d["title"])
        n, base = 2, s
        while s in used:
            s, n = f"{base}-{n}", n + 1
        used.add(s)
        d["id"] = s
        d["recipe"] = s if s in recipes else None
        if d["recipe"]:
            # A recipe's builds are ways to run the door too (e.g. a Linux build from
            # source for a door whose archive is DOS-only).
            d["platforms"] |= recipes[s]
        result.append(d)
    return sorted(result, key=lambda d: d["title"].lower())


# ---------------------------------------------------------------- TOML output


def q(s: str) -> str:
    return json.dumps(s, ensure_ascii=False)


PLATFORM_ORDER = ["linux", "source", "dos", "win32", "win16/os2", "os2"]


def write_toml(doors: list[dict], out: Path) -> None:
    lines = [
        "# Lantern door catalog: GENERATED by tools/doors/catalog.py. Do not edit by hand;",
        "# hand-written install recipes live in assets/doors/recipes/ and are linked by `recipe`.",
        "#",
        "# Facts and links only. Game archives are downloaded at install time and checked",
        "# against sha256. Sources: The Fool's Quarter BBS (bbs.foolsquarter.com) and",
        "# Break Into Chat (breakintochat.com).",
        "",
    ]
    for d in doors:
        plats = sorted(d["platforms"], key=lambda p: PLATFORM_ORDER.index(p) if p in PLATFORM_ORDER else 99)
        lines.append("[[door]]")
        lines.append(f"id = {q(d['id'])}")
        lines.append(f"title = {q(d['title'])}")
        for field in ("author", "version"):
            if d.get(field):
                lines.append(f"{field} = {q(d[field])}")
        if d.get("year"):
            lines.append(f"year = {d['year']}")
        lines.append(f"platforms = [{', '.join(q(p) for p in plats)}]")
        if d.get("summary"):
            lines.append(f"summary = {q(d['summary'])}")
        if d.get("page"):
            lines.append(f"page = {q(d['page'])}")
        lines.append(f"sources = [{', '.join(q(s) for s in dict.fromkeys(d['sources']))}]")
        if d.get("free_key"):
            lines.append("free_key = true")
        if d.get("recipe"):
            lines.append(f"recipe = {q(d['recipe'])}")
        for f in d["files"]:
            lines.append("[[door.file]]")
            lines.append(f"name = {q(f['name'])}")
            lines.append(f"urls = [{q(f['url'])}]")
            lines.append(f"size = {f['size']}")
            lines.append(f"sha256 = {q(f['sha256'])}")
            if f["info"]["programs"]:
                lines.append(f"programs = [{', '.join(q(p) for p in f['info']['programs'][:12])}]")
        for k in d["keys"]:
            lines.append("[[door.key]]")
            lines.append(f"kind = {q(k['kind'])}")
            lines.append(f"title = {q(k['title'])}")
            if k["note"]:
                lines.append(f"note = {q(k['note'])}")
            if k["file"]:
                lines.append(f"urls = [{q(k['file']['url'])}]")
                lines.append(f"sha256 = {q(k['file']['sha256'])}")
        lines.append("")
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(lines), encoding="utf-8")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--cache", type=Path, default=Path.home() / ".cache" / "lantern" / "doors")
    ap.add_argument("--out", type=Path, default=ROOT / "assets" / "doors" / "catalog.toml")
    ap.add_argument("--offline", action="store_true", help="use only cached pages and files")
    a = ap.parse_args()
    recipes = {}
    for p in (ROOT / "assets" / "doors" / "recipes").glob("*.toml"):
        r = tomllib.loads(p.read_text(encoding="utf-8"))
        recipes[r.get("id", p.stem)] = {b.get("platform") for b in r.get("build", []) if b.get("platform")}
    doors = build(a.cache, a.offline, recipes)
    write_toml(doors, a.out)
    with_files = sum(1 for d in doors if d["files"])
    print(f"wrote {len(doors)} doors ({with_files} downloadable) to {a.out}", file=sys.stderr)


if __name__ == "__main__":
    main()
