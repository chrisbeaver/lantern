# Lantern BBS — Project Plan

Each phase ends with something you can telnet into and use. Do not start a phase until the
previous one's acceptance checks pass.

## Phase 0 — Capture the original

**Status: done.** Classic DOSBox 0.74 replaced DOSBox-X. Remote dial-in stalls after the
connect banner, so screens are captured from the sysop console with `tools/capture/local.py`
(see `docs/open-questions.md`).

Goal: a local, running copy of real Searchlight BBS and a complete reference set of captures,
so every later phase builds against what Searchlight actually looked like.

### 0.1 Fetch the shareware

Known archive copies (verify each URL resolves before relying on it; directory listings are
dynamic and paths may differ):

- Searchlight 4.5 demo + manual — synchro.net BBS archives, `BBS.Archives/Searchlight-Utils/`:
  `demo450.zip` (working demo), `docs450.zip` (user manual)
  — listing: https://web.synchro.net/files/BBS.Archives/Searchlight-Utils
- Searchlight 5.1 demo — `DEMO510.ZIP` in the ftp.wwiv.com mirror on discmaster.textfiles.com
  (`/view/7505/ftp.wwiv.com.zip/ftp.wwiv.com/pub/MISC/DEMO510.ZIP`)
- Searchlight 3.x — `SLINFO.DOC` and related files on the BBS Toolkit CD
  (discmaster.textfiles.com) for 3.0-era RIP feature notes

Handling rules:

- Download into `vendor/searchlight/download/` (gitignored), one fresh directory per archive.
- Record URL, size, and `sha256sum` of every archive in `docs/reference/SOURCES.md`.
- Extract with `unzip -n` into `vendor/searchlight/<version>/`. These are untrusted DOS binaries:
  run them **only inside DOSBox-X**, never via Wine or directly on the host.
- Prefer 5.1 as the primary reference (final version); use 4.5 where 5.1 is unavailable or
  limited. Note which version each capture came from.
- These were freely distributed demos; we use them only as local reference. Do not redistribute
  them or commit them.

### 0.2 Run it in DOSBox-X

```bash
sudo apt install dosbox-x ansilove xvfb xdotool python3
```

- `tools/searchlight/dosbox-x.conf`: mount `vendor/searchlight/<version>/` as `C:`, cycles high
  enough for responsive local use, and a virtual modem on COM1 listening on TCP:
  `serial1=nullmodem server:127.0.0.1 port:5023 transparent:1` (adjust `telnet:1` if Searchlight's
  output shows IAC garbage).
- Run Searchlight's CONFIG to create data files; set COM1, a fixed baud rate, ANSI enabled,
  a sysop account, at least 2 message subboards with a few seeded messages, 1 file area with a
  few files, and 1 test door if the demo includes one.
- Record every CONFIG choice in `docs/reference/setup.md` so the setup can be reproduced.
- Run headless under `xvfb-run` for scripted captures; run it windowed when exploring by hand.

### 0.3 Capture tooling (commit this)

`tools/capture/` — a small Python script (or Rust bin) that:

- connects to a TCP host:port (works against both DOSBox-X's COM1 port and our own server),
- plays a keystroke script (`scripts/*.keys`: text, `<ENTER>`, `<ESC>`, `<UP>`, `<WAIT 500>`,
  `<MARK name>`),
- writes the raw bytes received between `<MARK>`s to `captures/<name>.ans`,
- renders each `.ans` to PNG with `ansilove -c 80`,
- writes `captures/index.html` showing every PNG with its name, for quick review.

Also capture the sysop's local console with `xdotool` + DOSBox-X's screenshot key into
`captures/local-*.png`, since local screens are not sent over COM1.

### 0.4 Screens to capture (checklist)

`[x]` captured, `[~]` partly captured with the reason in `docs/open-questions.md`.
Capture-to-file map: `docs/reference/CHECKLIST.md`.

Login and account
- [x] Connect banner / welcome screen
- [x] Login prompt, password prompt, bad password
- [~] New-user application, every prompt in order — new-user menu only; registration hangs on the demo (open-questions)
- [x] Logon sequence after login (bulletins, new mail notice, last callers, etc.)

Main and navigation
- [x] Main menu (lightbar idle, each item highlighted, hotkey use)
- [x] Help screen for the main menu
- [x] Status line / time remaining display
- [x] "More" / pause prompts
- [x] Logoff confirmation and goodbye

Messages
- [x] Subboard list / selection
- [x] Message index / thread list
- [x] Reading a message (header layout, body, end-of-message prompt)
- [x] New-message scan
- [x] Full-screen editor: empty, with text, quoting, help, save/abort prompts
- [x] Private mail: inbox, send

Files
- [x] File area list
- [x] File listing (with descriptions, tagging)
- [x] File search
- [~] Download/upload prompts and protocol selection — remote transfer start not observable (console shows a local dialog)
- [x] Archive (ZIP) contents viewer

Multi-node and misc
- [x] Who's online
- [~] Page sysop / page another node, incoming page notice — sysop paging and notice captured; node-to-node needs two nodes
- [~] Node-to-node chat — sysop↔caller split screen captured; node↔node needs two nodes
- [x] User list / user profile display
- [x] Door menu and door launch/return
- [x] User settings (terminal, colors, editor choice, password change)
- [x] Sysop console screens (local)

### 0.5 Write the reference notes

- `behavior.md`: for each captured screen, the keys that work and what they do, in order.
- `palette.md`: the SGR color for each UI role, extracted from the captures (write a small
  parser in `tools/capture` to list the colors used per screen; don't eyeball it).
- `open-questions.md`: anything the demo wouldn't show (registered-only features, multi-line
  behavior beyond the demo's node limit).

**Acceptance:** Searchlight runs reproducibly from `tools/searchlight/run.sh`; every checklist
item has a capture or a logged reason why not; `captures/index.html` opens and shows them all;
`behavior.md` and `palette.md` cover every captured screen.

## Phase 1 — Answer the call

**Status: done.** All acceptance points are covered by integration tests in
`crates/lantern-server/tests/` (telnet and SSH); side-by-side pages are built with
`tools/capture/compare.py`. The systemd unit stays in Phase 3.

Goal: a caller can connect, sign up, log in, see a main menu, and log off.

- [x] Cargo workspace, `rust-toolchain.toml`, CI-style `make check` (fmt, clippy, test)
- [x] `lantern-telnet`: IAC parsing/escaping, negotiate ECHO, SGA, BINARY, NAWS, TTYPE
- [x] `lantern-term`: ANSI color/cursor helpers, CP437 output, `.ans` file display, lightbar menu widget
- [x] `lantern-store`: initial migration (users, nodes, call log), argon2 password hashing
- [x] `lantern-server`: TOML config, telnet listener, SSH listener (`russh`, host keys generated on
  first run under the data dir; password auth checked against the user table, and an optional
  "login at the BBS prompt" mode for anonymous `ssh new@host`), node allocation (max nodes
  from config),
  inactivity timeout, graceful shutdown on SIGTERM
- [x] Screens: welcome/login, new-user application, main menu, goodbye
- [x] `dev/` config and sample data

**Acceptance:** welcome, login, new-user, main menu, and goodbye screens pass a side-by-side
check against their Phase 0 captures (`tools/capture` against our server, compared with the
reference PNGs); two SyncTERM sessions connected at once get node 1 and node 2; an SSH caller (SyncTERM
or OpenSSH `ssh -p 2222`) gets the same screens as a telnet caller and shows up as another
node; new user can
register, log off, log back in; idle caller is disconnected after the configured timeout;
`systemctl stop` shuts down cleanly with callers notified.

## Phase 2 — Messages and files

**Status: done.** Acceptance covered by `crates/lantern-server/tests/messages.rs`
(post/reply/read across two nodes, new-scan after relogin, unmark, mail, access, files).
Side-by-side scripts: `tools/capture/scripts/lantern/02-messages.keys`, `05-files.keys`.

- [x] Message bases (subboards) with access levels, read/scan new, reply, private mail
- [x] `lantern-editor`: full-screen editor (insert/overwrite, word wrap, quote, save/abort),
  line editor fallback for non-ANSI terminals
- [x] File areas: list, search, description display; uploads/downloads stubbed until Phase 4
- [x] Per-user "last read" pointers and new-message scan at login

**Acceptance:** post, reply, and read across two nodes; new-message scan is correct after relogin.

## Phase 3 — It's alive (multi-node)

**Status: done.** Covered by `crates/lantern-server/tests/chat.rs`
and `tests/console.rs` (node-to-node chat, sysop watch/notice/chat/page/kick/user edit)
plus the Phase 1 SSH tests (SSH and telnet callers in one node table). Packaging is in
`packaging/` (`install.sh`, `lantern.service`, example `lantern.toml`).

- [x] Who's online, node status line
- [x] Page sysop / page another node, node-to-node chat (split-screen)
- [x] `lantern-sysop` TUI over a Unix socket: watch nodes, kick/chat, edit users
- [x] systemd unit file and install script (`/etc/lantern`, `/var/lib/lantern`, `lantern` user)

**Acceptance:** sysop can watch and chat into a live node; SSH and telnet callers see each other
online; service survives a reboot.

- [x] Sysop can watch and chat into a live node (`tests/console.rs`, checked by hand)
- [x] SSH and telnet callers see each other online (`tests/ssh.rs`)
- [x] Service survives a reboot (checked by hand 2026-12-05: real install via
      `packaging/install.sh`, WSL restart, unit came up at boot and answered on 2323)

## Phase 4 — Transfers and doors

**Status: done.** Transfers done (`crates/lantern-xfer`, `session/transfer.rs`,
tests in `lantern-xfer/tests/roundtrip.rs` and `lantern-server/tests/transfers.rs`).
Native doors done (`crates/lantern-doors`, `session/doors.rs`, `tests/doors.rs`, sysop
docs in `docs/doors.md`). DOS door launcher written (DOSEMU2, COM1 on a pseudo-terminal,
FOSSIL; tested with a stand-in emulator); LORD 4.06 and Trade Wars 2002 run end to end
through Lantern, LORD with two nodes at once on shared data, and hang-up kills the
emulator. SyncTERM ZMODEM upload and download checked by hand.

- [x] ZMODEM upload/download through `lrzsz` (`sz`/`rz`) bridged to the session socket
      (also Xmodem, Xmodem/CRC, Xmodem/1K; telnet BINARY now passes CR/NUL through untouched)
- [x] File area upload processing (size limits, duplicate check, description prompt)
- [x] Door menu config, time-limit handoff, cleanup on carrier loss
- [x] Native Linux doors via stdio (simple case, build first to prove the door plumbing)
- [x] Door catalog and installer (`crates/lantern-catalog`, `lantern-server door ...`): a
      catalog of ~300 doors generated from public archives (`tools/doors/catalog.py`),
      recipes that install and set up LORD and Trade Wars 2002 with no questions (scripted
      LORDCFG / BIGBANG / TEDIT under `dosemu -t`), `door add` for any .zip or URL, and
      `door verify`, which plays each door as a caller through the real bridge and checks
      hang-up frees the node within 5 s. Weekly CI: `.github/workflows/doors.yml`.
- [x] `door triage` (catalog doors sorted in scratch boards: works / needs setup / no
      answer; whole catalog via `.github/workflows/door-triage.yml`) and `door record`
      (record a hand-run setup into a recipe; proven with Ant Raid: recorded, then installed
      from scratch and verified). Website door catalog: `catalog.html`, filterable.

### DOS doors (required feature)

Classic DOS doors are a first-class feature, not optional. DOSEMU2 is the primary runtime;
DOSBox-X is a fallback only if a specific door won't run under DOSEMU2.

Runtime layout:

- `/var/lib/lantern/doors/<door>/` — the door's own files and config (shared by all nodes)
- `/var/lib/lantern/dos/` — shared DOS environment (FreeDOS from DOSEMU2, SHARE, utilities)
- `/run/lantern/node<N>/` — per-node drop file and scratch, mounted as a drive inside DOS

Launch sequence for each door run (implement in `lantern-doors`):

1. Write the drop file(s) the door expects (DOOR.SYS, DORINFO1.DEF, CHAIN.TXT; per-door config
   says which) into `/run/lantern/node<N>/`, with node number, user name, ANSI flag, time left,
   and COM port/baud as the door expects.
2. Start DOSEMU2 headless with COM1 bridged to the caller's session. Use DOSEMU2's built-in
   FOSSIL emulation; bridge the virtual COM port to a PTY or socket that `lantern-doors` pumps
   to and from the session (handling telnet IAC escaping on the Lantern side, not in DOS).
3. Run a generated batch file: change to the door's directory, run the door with the drop-file
   path, exit DOS when it returns.
4. Enforce the user's remaining time with a wall-clock timeout; on timeout or carrier loss,
   kill the DOSEMU2 process group and clean up `/run/lantern/node<N>/`.
5. Return the caller to the door menu and log the session (door, node, duration, exit status).

Multi-node correctness:

- Doors that share data files across nodes (LORD, TradeWars, BRE) need DOS file locking:
  load SHARE (or DOSEMU2's equivalent) and verify locking works with two nodes playing at once.
- Each node gets its own DOSEMU2 instance; never share an emulator between callers.

Configuration (`/etc/lantern/doors/<door>.toml`): display name, menu hotkey, access level,
drop-file type, command line, working directory, max time, multi-node yes/no, emulator
override (`dosemu2` | `dosbox-x`).

Investigate first and write findings to `docs/doors.md` before coding the launcher:
exact DOSEMU2 install on the target distro, how to run it headless, how to point its COM1 at a
PTY/socket, how to enable FOSSIL, and how to mount per-node directories. Test by hand with one
door before automating.

**Acceptance:** download and upload a file with SyncTERM's ZMODEM; a native Linux door works;
at least two classic DOS doors (one single-player, one multi-player with shared data) run
end-to-end, with two nodes in the multi-player door at the same time without data corruption;
dropping carrier mid-door kills the emulator and frees the node within 5 seconds.

- [x] Download and upload with SyncTERM's ZMODEM (SyncTERM 1.9 on Windows, by hand; the
      automated tests use lrzsz on the caller's side over a BINARY telnet connection).
      Downloaded files keep their date on the board: ZMODEM sends the modification time.
- [x] A native Linux door works (`tests/doors.rs`)
- [x] Two classic DOS doors end to end; two nodes in the multi-player one at once
      (Trade Wars 2002 single-player: menu, new character, exit back to the board; LORD:
      two callers on nodes 1 and 2 created characters at the same time, each saw the
      other in "Warriors in the Realm now", and the rankings list both afterwards)
- [x] Dropping carrier mid-door kills it and frees the node within 5 s (native door,
      `tests/doors.rs`; LORD under DOSEMU2 checked by hand: no dosemu left afterwards)

## Phase 5 — Heritage and networks

**Status: in progress.** Searchlight import done (`crates/lantern-import`,
`lantern-server import searchlight`, sysop guide in `docs/import.md`); QWK and FidoNet
not started.

- [x] `lantern-import`: read original Searchlight user and message data files (layouts from the
  Searchlight Programmer's Library reference, documented in `docs/sl-formats.md`) into SQLite.
  Users, message areas, messages and mail; compressed message text (per-line flags);
  Searchlight's embedded colour codes now render in the message reader. Passwords can't be
  carried over (3-byte hash, function unknown): imported accounts are locked until
  `lantern-server passwd` sets one; the old hash is kept.
- QWK offline mail packets (download/upload)
- FidoNet echomail via an external mailer (binkd) with JAM or Squish packet import/export

**Acceptance:** an archived Searchlight board's users and messages import and are browsable.

- [x] The 4.5 demo board (8 subboards, 103 messages, users) imports, re-imports with
      nothing duplicated, and reads over telnet: area list with counts, messages with
      their 1991 dates, read counts and colour codes, imported mail at login. The 5.1
      reference board reads with its seeded messages (`lantern-import` tests).

## Later / maybe

- Web front end (read-only message archive)
- Scripting layer (Lua via `mlua`) for native doors and custom menus
- RIPscrip support
- Native Rust ZMODEM to remove the `lrzsz` dependency

## Linux runtime dependencies

```bash
sudo apt install lrzsz           # ZMODEM
# DOSEMU2 for DOS doors: on Ubuntu it usually comes from the project's PPA, not the main repos.
# Check https://github.com/dosemu2/dosemu2 for current install steps before Phase 4.
# dosbox-x (below) is the fallback door runtime.
sudo apt install dosbox-x ansilove xvfb xdotool python3   # Phase 0 reference capture
```

`.gitignore` must include `vendor/` and `docs/reference/` from the first commit.
