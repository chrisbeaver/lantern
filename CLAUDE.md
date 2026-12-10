# Lantern BBS

A multi-node, telnet/SSH bulletin board system written in Rust, inspired by the look and feel of
Searchlight BBS (Frank LaRosa, 1987–1999). This is a clean-room reimplementation: we recreate the
*experience* (menus, full-screen editor, lightbar prompts, node chat), not the original code, text,
or artwork.

"Lantern" is a working name. Do not use the "Searchlight" name in binaries, UI strings, or package
metadata — "Searchlight-inspired" in docs is fine.

## Look and feel (the most important section)

The goal is that a caller who used Searchlight in 1995 feels at home within ten seconds. Generic
"BBS-style" output is a failure even if it works.

**Source of truth is `docs/reference/`, not memory.** It is built in Phase 0 and contains:

- `captures/<screen>.ans` — raw byte captures of the original Searchlight screens
- `captures/<screen>.png` — renders of those captures (via `ansilove`) for side-by-side viewing
- `manual/` — the original sysop manual text (SLBBS.DOC / DOCS450 contents)
- `behavior.md` — written notes on navigation: hotkeys, lightbar movement, prompt order,
  what Enter/Esc/arrow keys do on each screen, editor key bindings, pause/more prompts
- `palette.md` — the color assignments observed for each UI element (headers, menu items,
  highlighted bar, prompts, input fields, status line), as ANSI SGR codes

Rules:

1. **Before building any screen, open its capture and `behavior.md` entry.** If there is no
   capture for it, stop and add one (or log it in `docs/open-questions.md`) rather than inventing.
2. **Match** layout (column positions, line placement, box/border style, status line location),
   color palette, hotkeys, lightbar behavior, prompt flow, and editor keys.
3. **Do not copy** the original `.ans` files, help text, prompts, or manual wording into
   `assets/`. Draw our own screens that occupy the same layout with the same colors, and write
   our own wording. The captures are reference material only.
4. Each phase's acceptance includes a **side-by-side check**: capture our screen the same way
   (`tools/capture`), render both to PNG, and compare. Note any intentional differences in
   `docs/reference/deviations.md`.
5. `docs/reference/` is gitignored (it contains copyrighted material). Keep it local; the
   capture tooling in `tools/` is what gets committed so anyone can rebuild the reference.

## Target platform

- **Linux only** (Debian/Ubuntu x86_64 and arm64 are the reference targets).
- Runs as an unprivileged `lantern` user under systemd. Never require root.
- Default listen ports: telnet `2323`, SSH `2222`. Binding to 23/22 is done with
  `AmbientCapabilities=CAP_NET_BIND_SERVICE` in the unit file, or by nginx's stream module in
  front (`packaging/nginx-stream.conf`, with `proxy_protocol = true`), not by running as root.
- All paths come from config; default layout follows FHS:
  - config: `/etc/lantern/lantern.toml`
  - data (SQLite, uploads, message attachments): `/var/lib/lantern/`
  - logs: journald (stdout/stderr via `tracing`), no custom log files
  - door drop files / per-node temp: `/run/lantern/node<N>/`

## Toolchain

- Rust stable, edition 2021, pinned in `rust-toolchain.toml`.
- `cargo fmt` and `cargo clippy --all-targets -- -D warnings` must pass before any commit.
- `cargo test --workspace` must pass. Prefer unit tests for protocol/parsing code and integration
  tests that open a real TCP connection to a spawned server for session flows.

## Workspace layout

```
crates/
  lantern-server/   # binary: config, listeners, node manager, signal handling
  lantern-telnet/   # telnet option negotiation (NAWS, TTYPE, ECHO, SGA, BINARY), IAC escaping
  lantern-term/     # ANSI/CP437 output: screen buffer, colors, cursor, lightbar menus, .ANS display
  lantern-editor/   # full-screen message editor (line-based fallback for dumb terminals)
  lantern-core/     # domain types: User, Node, MessageBase, Message, FileArea, access levels
  lantern-store/    # SQLite persistence via sqlx, migrations in migrations/
  lantern-doors/    # drop-file writers (DOOR.SYS, DORINFO1.DEF) and DOSEMU2/DOSBox-X launcher
  lantern-catalog/  # door catalog, installer (recipes, scripted DOS setup), `door verify`
  lantern-xfer/     # file transfer (ZMODEM via lrzsz subprocess first; native later)
  lantern-import/   # reader for original Searchlight data files (see docs/sl-formats.md)
  lantern-sysop/    # local TUI sysop console (ratatui) over a Unix socket
assets/
  screens/          # our own original ANSI screens (CP437 .ans files)
  menus/            # menu definitions (TOML)
  doors/            # catalog.toml (generated: facts + links, no game files) and recipes/
packaging/          # install.sh, lantern.service (systemd unit), default lantern.toml,
                    # nginx-stream.conf (nginx in front on ports 23/22)
dev/                # local-run config (lantern.toml) and sample door configs
site/               # GitHub Pages site: build.py renders PLAN.md, docs/ and CLAUDE.md into pages
.github/workflows/  # ci.yml (fmt, clippy, tests), doors.yml + door-triage.yml, pages.yml
tools/
  art/              # welcome.py: generates our own welcome screen into assets/screens/
  capture/          # TCP keystroke-script capture -> .ans + PNG renders (committed)
  doors/            # catalog.py: rebuilds assets/doors/catalog.toml from public door archives;
                    # sre-setup.sh: builds and sets up the Solar Realms Elite native door
  searchlight/      # DOSBox-X config and run.sh for the reference install (committed)
vendor/searchlight/ # downloaded Searchlight demos + extracted installs (GITIGNORED)
docs/reference/     # captures, manual, behavior/palette notes (GITIGNORED)
```

## Key crates

- Async runtime: `tokio` (multi-threaded). One task per connected node.
- SSH: `russh`.
- Database: `sqlx` with the SQLite driver, compile-time checked queries, WAL mode.
- Password hashing: `argon2`. Never store or log plaintext passwords.
- Config: `serde` + `toml`.
- Logging: `tracing` + `tracing-subscriber` (journald-friendly output).
- Sysop console: `ratatui` + `crossterm`.
- Character set: CP437 <-> UTF-8 conversion lives in `lantern-term`; internally all text is UTF-8,
  conversion happens at the terminal boundary based on the negotiated terminal type.

## Architecture rules

- **Transport-agnostic sessions.** Telnet and SSH both produce a `Session` implementing
  `AsyncRead + AsyncWrite` plus terminal metadata (width, height, term type, CP437/UTF-8). Nothing
  above `lantern-telnet` knows which transport is in use.
- **Node manager** owns the node table (node number, user, activity, page/chat channels). It is the
  only shared mutable state; access it through message passing (`tokio::sync::mpsc`/`broadcast`),
  not `Arc<Mutex<_>>` scattered across crates.
- **Menus are data.** Menu layout, hotkeys, and access levels are defined in `assets/menus/*.toml`;
  Rust code implements the *commands* menus can invoke.
- **Inactivity and time limits** are enforced per node by the server, not by individual screens.
- **External processes** (doors, `lrzsz`) are spawned with a PTY or socket bridge, a per-node
  working dir under `/run/lantern/`, a wall-clock timeout, and are always killed on disconnect.
- **No `unwrap()`/`expect()`** outside tests and startup config loading. A misbehaving client must
  never crash the server; errors end that session only.

## Testing locally

```bash
cargo run -p lantern-server -- --config ./dev/lantern.toml
# in another terminal:
syncterm telnet://localhost:2323      # preferred: full ANSI/CP437
telnet localhost 2323                 # minimal sanity check
```

`dev/lantern.toml` points data at `./dev/data/` so local runs never touch `/var/lib/lantern`.

## Conventions

- Error handling: `thiserror` in library crates, `anyhow` only in `lantern-server` main.
- Keep screens 80x24-safe by default; use NAWS width/height when available.
- Every user-visible string goes through a single strings table (`assets/strings.toml`) so the
  sysop can customise wording.
- Database changes always go through a new sqlx migration; never edit an applied migration.
- When unsure about how Searchlight behaved, note the question in `docs/open-questions.md`
  instead of guessing silently.
