#!/usr/bin/env python3
"""Play a keystroke script against a BBS and record what it sends back.

Usage:
    capture.py [--transport tcp|telnet|ssh] [--host H] [--port P] [--user U]
               [--out DIR] [--no-render] script.keys [script.keys ...]

Transports:
    tcp     raw byte stream (DOSBox-X softmodem with telnet:0)
    telnet  minimal telnet client: answers DO/WILL, reports TTYPE=ANSI and NAWS 80x24
    ssh     runs the system `ssh -tt` client, so key auth/agent/known_hosts work as usual

Script syntax (one file per call flow, see scripts/*.keys):
    plain text           sent as typed (newlines in the file are ignored)
    <ENTER> <ESC> <TAB> <BS> <DEL> <SPACE>
    <UP> <DOWN> <LEFT> <RIGHT> <HOME> <END> <PGUP> <PGDN>
    <F1> .. <F12>
    <CTRL-X>             control character (any letter)
    <ALT-X>              Alt+key (local console only, see local.py; ignored over the wire)
    <WAIT ms>            sleep while still receiving
    <EXPECT text>        wait (up to --expect-timeout) until text appears in output
    <UNTIL text>         press ENTER (up to 8 times, 1.5s apart) until text appears; for
                         optional steps such as "new bulletins" at logon
    <MARK name>          start a new capture segment; bytes received from here until the
                         next MARK (or end of script) are written to OUT/name.ans
    # comment            whole-line comments

Every segment is rendered to OUT/name.png with `ansilove -c 80` and listed in OUT/index.html.
The full byte stream of each run is also kept as OUT/_session-<script>.ans.

With --screen, each MARK instead saves the whole 80x24 screen as it looks at that moment
(the session so far, replayed through tools/capture/vt.py) — the same form as the
reference captures, so the two can be compared side by side.
"""
from __future__ import annotations

import argparse
import html
import os
import re
import select
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path

KEYS = {
    "ENTER": b"\r", "ESC": b"\x1b", "TAB": b"\t", "BS": b"\x08", "DEL": b"\x7f",
    "SPACE": b" ", "UP": b"\x1b[A", "DOWN": b"\x1b[B", "RIGHT": b"\x1b[C",
    "LEFT": b"\x1b[D", "HOME": b"\x1b[H", "END": b"\x1b[K", "PGUP": b"\x1b[V",
    "PGDN": b"\x1b[U",
    "F1": b"\x1bOP", "F2": b"\x1bOQ", "F3": b"\x1bOR", "F4": b"\x1bOS",
    "F5": b"\x1b[15~", "F6": b"\x1b[17~", "F7": b"\x1b[18~", "F8": b"\x1b[19~",
    "F9": b"\x1b[20~", "F10": b"\x1b[21~", "F11": b"\x1b[23~", "F12": b"\x1b[24~",
}
TOKEN = re.compile(r"<([A-Z][A-Z0-9]*(?:-[A-Z0-9])?)(?:\s+([^>]*))?>")

IAC, DONT, DO, WONT, WILL, SB, SE = 255, 254, 253, 252, 251, 250, 240
OPT_ECHO, OPT_SGA, OPT_TTYPE, OPT_NAWS, OPT_BINARY = 1, 3, 24, 31, 0


def parse_script(text: str) -> list[tuple[str, str]]:
    """Return a list of (op, arg) steps."""
    steps: list[tuple[str, str]] = []
    for line in text.splitlines():
        if line.lstrip().startswith("#"):
            continue
        pos = 0
        for m in TOKEN.finditer(line):
            if m.start() > pos:
                steps.append(("send", line[pos:m.start()]))
            name, arg = m.group(1), (m.group(2) or "").strip()
            if name in KEYS:
                steps.append(("key", name))
            elif name.startswith("CTRL-"):
                steps.append(("ctrl", name[5]))
            elif name.startswith("ALT-"):
                steps.append(("alt", name[4]))
            elif name in ("WAIT", "EXPECT", "MARK", "UNTIL"):
                steps.append((name.lower(), arg))
            else:
                raise ValueError(f"unknown token <{name}>")
            pos = m.end()
        if pos < len(line):
            steps.append(("send", line[pos:]))
    return steps


class Conn:
    def send(self, data: bytes) -> None: raise NotImplementedError
    def recv(self, timeout: float) -> bytes | None: raise NotImplementedError
    def close(self) -> None: pass


class TcpConn(Conn):
    def __init__(self, host: str, port: int):
        self.sock = socket.create_connection((host, port), timeout=10)
        self.sock.setblocking(False)

    def send(self, data: bytes) -> None:
        self.sock.sendall(data)

    def recv(self, timeout: float) -> bytes | None:
        r, _, _ = select.select([self.sock], [], [], timeout)
        if not r:
            return b""
        data = self.sock.recv(65536)
        return data if data else None

    def close(self) -> None:
        self.sock.close()


class TelnetConn(TcpConn):
    """Strips IAC sequences from the stream and answers negotiation like a simple ANSI client."""

    def __init__(self, host: str, port: int):
        super().__init__(host, port)
        self.pending = b""

    def send(self, data: bytes) -> None:
        super().send(data.replace(b"\xff", b"\xff\xff"))

    def _reply(self, cmd: int, opt: int) -> None:
        ok = {OPT_ECHO, OPT_SGA, OPT_TTYPE, OPT_NAWS, OPT_BINARY}
        if cmd == DO:
            super().send(bytes([IAC, WILL if opt in ok else WONT, opt]))
            if opt == OPT_NAWS:
                super().send(bytes([IAC, SB, OPT_NAWS, 0, 80, 0, 24, IAC, SE]))
        elif cmd == WILL:
            super().send(bytes([IAC, DO if opt in ok else DONT, opt]))

    def recv(self, timeout: float) -> bytes | None:
        raw = super().recv(timeout)
        if raw is None:
            return None
        buf, out, i = self.pending + raw, bytearray(), 0
        self.pending = b""
        while i < len(buf):
            b = buf[i]
            if b != IAC:
                out.append(b); i += 1; continue
            if i + 1 >= len(buf):
                self.pending = buf[i:]; break
            cmd = buf[i + 1]
            if cmd == IAC:
                out.append(IAC); i += 2
            elif cmd in (DO, DONT, WILL, WONT):
                if i + 2 >= len(buf):
                    self.pending = buf[i:]; break
                self._reply(cmd, buf[i + 2]); i += 3
            elif cmd == SB:
                end = buf.find(bytes([IAC, SE]), i)
                if end < 0:
                    self.pending = buf[i:]; break
                if buf[i + 2] == OPT_TTYPE:
                    super().send(bytes([IAC, SB, OPT_TTYPE, 0]) + b"ANSI" + bytes([IAC, SE]))
                i = end + 2
            else:
                i += 2
        return bytes(out)


class SshConn(Conn):
    def __init__(self, host: str, port: int, user: str | None):
        target = f"{user}@{host}" if user else host
        cmd = ["ssh", "-tt", "-p", str(port), "-o", "LogLevel=ERROR", target]
        env = dict(os.environ, TERM="ansi", COLUMNS="80", LINES="24")
        self.proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL, env=env, bufsize=0)
        assert self.proc.stdin and self.proc.stdout
        self.fd = self.proc.stdout.fileno()

    def send(self, data: bytes) -> None:
        assert self.proc.stdin
        self.proc.stdin.write(data)

    def recv(self, timeout: float) -> bytes | None:
        r, _, _ = select.select([self.fd], [], [], timeout)
        if not r:
            return b""
        data = os.read(self.fd, 65536)
        return data if data else None

    def close(self) -> None:
        self.proc.kill()
        self.proc.wait()


def connect(args: argparse.Namespace) -> Conn:
    if args.transport == "tcp":
        return TcpConn(args.host, args.port)
    if args.transport == "telnet":
        return TelnetConn(args.host, args.port)
    return SshConn(args.host, args.port, args.user)


def run_script(conn: Conn, steps: list[tuple[str, str]], args: argparse.Namespace,
               log) -> tuple[list[tuple[str, bytes]], bytes]:
    segments: list[tuple[str, bytearray]] = []
    snapshots: list[tuple[str, bytes]] = []
    session = bytearray()
    closed = False

    def pump(seconds: float) -> None:
        nonlocal closed
        end = time.monotonic() + seconds
        while not closed:
            left = end - time.monotonic()
            if left <= 0:
                break
            data = conn.recv(min(left, 0.05))
            if data is None:
                closed = True
                break
            if data:
                before = session.count(b"\x1b[6n")
                session.extend(data)
                if segments:
                    segments[-1][1].extend(data)
                if args.answer_cpr:
                    # Answer ANSI cursor-position queries like a real terminal would;
                    # BBSes use this to auto-detect ANSI.
                    for _ in range(session.count(b"\x1b[6n") - before):
                        conn.send(b"\x1b[24;80R")

    for op, arg in steps:
        if closed and op != "mark":
            # The final screen after a hang-up is still worth a MARK; nothing else is.
            log(f"  connection closed; skipping {op} {arg!r}")
            continue
        if op == "send":
            for ch in arg.encode("cp437", errors="replace"):
                conn.send(bytes([ch]))
                pump(args.key_delay)
        elif op == "key":
            conn.send(KEYS[arg]); pump(args.key_delay)
        elif op == "ctrl":
            conn.send(bytes([ord(arg.upper()) - 64])); pump(args.key_delay)
        elif op == "alt":
            log(f"  <ALT-{arg}> has no wire encoding; skipped")
        elif op == "wait":
            pump(int(arg) / 1000)
        elif op == "expect":
            needle = arg.encode("cp437", errors="replace")
            start = len(session)
            deadline = time.monotonic() + args.expect_timeout
            # look a little behind `start` in case the text already arrived
            while needle not in session[max(0, start - 4096):] and time.monotonic() < deadline:
                pump(0.1)
                if closed:
                    break
            if needle not in session[max(0, start - 4096):]:
                log(f"  EXPECT timed out: {arg!r}")
        elif op == "until":
            needle = arg.encode("cp437", errors="replace")
            start = max(0, len(session) - 4096)
            for _ in range(8):
                pump(1.5)
                if needle in session[start:] or closed:
                    break
                conn.send(b"\r")
            else:
                log(f"  UNTIL gave up: {arg!r}")
        elif op == "mark":
            pump(args.settle)
            segments.append((arg, bytearray()))
            if args.screen:
                snapshots.append((arg, bytes(session)))
    pump(args.settle)
    if args.screen:
        return [(n, screen_ans(data, args.utf8)) for n, data in snapshots], bytes(session)
    return [(n, bytes(b)) for n, b in segments], bytes(session)


def screen_ans(data: bytes, utf8: bool) -> bytes:
    """The screen after `data`, as an .ans file (24 rows)."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import screen as screen_mod
    import vt
    s = vt.Screen(utf8=utf8)
    s.feed(data)
    return screen_mod.to_ans(s.grid25(), 24)


def render(ans: Path) -> Path | None:
    png = ans.with_suffix(".png")
    if not shutil.which("ansilove"):
        return None
    subprocess.run(["ansilove", "-c", "80", "-o", str(png), str(ans)],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    return png if png.exists() else None


def write_index(out: Path) -> None:
    pngs = sorted(p for p in out.glob("*.png")
                  if not p.name.endswith(".shot.png") and not p.name.startswith("."))
    cards = "\n".join(
        f'<figure><img src="{html.escape(p.name)}" alt="{html.escape(p.stem)}">'
        f"<figcaption>{html.escape(p.stem)}</figcaption></figure>" for p in pngs)
    (out / "index.html").write_text(f"""<!doctype html>
<meta charset="utf-8"><title>Captures</title>
<style>
body{{background:#111;color:#ddd;font:14px system-ui,sans-serif;margin:1.5rem}}
main{{display:grid;grid-template-columns:repeat(auto-fill,minmax(420px,1fr));gap:1.25rem}}
figure{{margin:0}} img{{width:100%;image-rendering:pixelated;border:1px solid #333}}
figcaption{{font-family:monospace;padding:.3rem 0}}
</style>
<h1>Captures ({len(pngs)})</h1>
<main>
{cards}
</main>
""")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("scripts", nargs="+", type=Path)
    ap.add_argument("--transport", choices=["tcp", "telnet", "ssh"], default="tcp")
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=5023)
    ap.add_argument("--user", help="ssh user name")
    ap.add_argument("--out", type=Path, default=Path("docs/reference/captures"))
    ap.add_argument("--key-delay", type=float, default=0.15, help="seconds between keystrokes")
    ap.add_argument("--settle", type=float, default=1.5, help="seconds to drain before a MARK")
    ap.add_argument("--expect-timeout", type=float, default=20.0)
    ap.add_argument("--no-answer-cpr", dest="answer_cpr", action="store_false",
                    help="don't reply to ESC[6n cursor-position queries")
    ap.add_argument("--no-render", action="store_true")
    ap.add_argument("--screen", action="store_true",
                    help="save the full screen at each MARK instead of the bytes since it")
    ap.add_argument("--utf8", action="store_true", help="the server sends UTF-8 (for --screen)")
    args = ap.parse_args()

    args.out.mkdir(parents=True, exist_ok=True)
    for script in args.scripts:
        print(f"{script}:")
        steps = parse_script(script.read_text())
        conn = connect(args)
        try:
            segments, session = run_script(conn, steps, args, print)
        finally:
            conn.close()
        (args.out / f"_session-{script.stem}.ans").write_bytes(session)
        for name, data in segments:
            ans = args.out / f"{name}.ans"
            ans.write_bytes(data)
            png = None if args.no_render else render(ans)
            print(f"  {name}: {len(data)} bytes{' -> ' + png.name if png else ''}")
    if not args.no_render:
        write_index(args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
