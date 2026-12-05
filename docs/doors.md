# Doors

A door is an outside program a caller plays through the board: a game, a utility, an
online-only tool. Callers reach them with **Doors** on the main menu.

## Configuring a door

Each door is one TOML file in `paths.doors_dir` (default `/etc/lantern/doors/`), named
`<id>.toml`. The id is used for logs and locks. The server reads the directory at
startup; restart it after adding or changing a door.

```toml
name = "Trivia"                    # shown on the doors menu
key = "T"                          # menu hotkey (not Q, which leaves the menu)
description = "Test your wits"     # shown beside the name
access = 0                         # minimum BBS access level
kind = "native"                    # "native" (Linux program) or "dos" (DOSEMU2, see below)
command = ["/var/lib/lantern/doors/trivia/trivia", "{dropfile}"]
working_dir = "/var/lib/lantern/doors/trivia"   # default: the node directory
drop_files = ["door.sys"]          # any of "door.sys", "dorinfo", "chain.txt"
max_minutes = 30                   # optional cap per visit
multi_node = true                  # false: one node at a time ("in use on another node")
pause_after = true                 # "Press any key" before returning to the menu
charset = "cp437"                  # what the door writes: "cp437" (default) or "utf8"
```

Placeholders in `command` and `node_file`: `{node}`, `{node_dir}`, `{drop_dir}` (where the
drop files are, as the door sees it), `{dropfile}` (path of the first drop file),
`{user}`, `{minutes}`, `{seconds}` (time the caller has left).

## What a run looks like

1. The node's scratch directory (`paths.run_dir`/`node<N>/`, default
   `/run/lantern/node<N>/`) is emptied and the drop files are written there.
2. The program starts with a clean environment: `PATH`, `HOME` (the node directory),
   `TERM` (`ansi` or `dumb`), `COLUMNS`, `LINES`, and `LANTERN_NODE`,
   `LANTERN_NODE_DIR`, `LANTERN_USER`, `LANTERN_SECONDS_LEFT`, `LANTERN_DROPFILE`.
3. **Native doors** talk to the caller on stdin/stdout. There is no terminal (no PTY):
   the door gets the caller's keys as raw bytes (Enter is CR) and must send CRLF line
   ends and ANSI itself. CP437 terminals get the door's output unchanged; on UTF-8
   terminals (e.g. a Linux `telnet` reporting xterm) a `cp437` door's characters are
   translated to UTF-8 on the way out, escape sequences untouched.
4. The door ends when it exits, when the caller's time runs out (or `max_minutes`),
   after the board's idle timeout with no input or output, or when the caller hangs up.
   Lantern then kills the door's whole process group (SIGTERM, then SIGKILL after a
   second) and empties the node directory.

Every run is logged (door, node, user, how it ended, duration).

## Drop files

| Setting      | File                                   | Lines |
|--------------|----------------------------------------|-------|
| `door.sys`   | `DOOR.SYS`                             | 52    |
| `dorinfo`    | `DORINFOn.DEF` (node 1-9), else `DORINFO1.DEF` | 13 |
| `chain.txt`  | `CHAIN.TXT` (WWIV)                     | 31    |

They are CP437 text with CRLF line ends. The COM port is reported as 0 (local) and the
speed as 38400. Passwords are never written: the board stores only hashes.

## DOS doors

DOS doors run under DOSEMU2, one emulator per caller. Install it (Debian/Ubuntu: the
dosemu2 PPA, packages `dosemu2`, `fdpp`, `comcom64`), then set `kind = "dos"`.

For each run Lantern writes into the node directory a DOSEMU rc file that puts COM1 on
a pseudo-terminal there, and a `RUN.BAT` that loads DOSEMU's FOSSIL driver, changes to
the door's directory and runs the door's `command` lines. Inside DOS:

- `G:` is the node directory: drop files (DOOR.SYS reports `COM1:` and `G:\`).
- `H:` is the door's `working_dir`, shared by every node (for doors with shared data).

The caller's bytes go to and from COM1 unchanged. Configure the door for a FOSSIL driver
on COM1 (or "read the port from the drop file") and a drop file in `G:\`. Doors that keep
per-node settings in their own files get them from `[[node_file]]` entries, written into
the door's directory before each run.

Settings in `lantern.toml`:

```toml
[dos]
dosemu = "/usr/bin/dosemu"   # relative paths are under paths.data_dir
port_wait_secs = 30          # how long DOSEMU gets to boot and open COM1
```

### Example: Legend of the Red Dragon

Use LORD **4.06**. 4.07 stops with "Internal error" under DOSEMU2 (both LORD.EXE and
LORDCFG.EXE fail their startup checks). Unpack `LORD.ZIP` from `lord406.zip` into
`/var/lib/lantern/doors/lord`, keeping the original upper-case names, and run LORDCFG once
to create `LORD.DAT` (`dosemu -t -K /var/lib/lantern/doors/lord`, then `LORDCFG`). The
node settings come from the door file, so LORDCFG's node editor isn't needed:

```toml
name = "Legend of the Red Dragon"
key = "L"
description = "Slay the dragon, woo the barmaid"
kind = "dos"
working_dir = "/var/lib/lantern/doors/lord"
command = ["CALL START.BAT {node}"]
drop_files = ["door.sys"]
multi_node = true

[[node_file]]
path = "NODE{node}.DAT"
text = """
**Seth Able's Node Data System, for node {node}
BBSNAME Lantern BBS
BBSTYPE DOORSYS
COMPORT 1
FOSSIL
LOCKBAUD 0
STATUS ON
STATFORE 15
STATBACK 1
;NODE{node}
NODIRECT
;UNUSED
BBSDROP {drop_dir}
NOOPEN
NORESET
;UNUSED
TASKER 0
XTRATASK 0
"""
```

### Notes from setting it up

**Running headless.** `dosemu -f <rc> --Flocal_dir <dir> -dumb -K <dir> -E <cmd>` boots
FreeDOS (fdpp) with no terminal, runs `<cmd>` and exits when it returns (exit status 0).
- `--Flocal_dir` takes a separate argument (`--Flocal_dir=x` is rejected). Give each node
  its own, under its node directory; DOSEMU puts `drive_c/` and logs there.
- stdin must stay open: at EOF DOSEMU quits ("kbd: EOF from stdin"). The launcher keeps a
  pipe open and never writes to it.
- `/dev/kvm` isn't usable by an ordinary user here, so DOSEMU falls back to CPU
  emulation (slower; fine for doors). The `lantern` user would need the `kvm` group, and
  the unit's `PrivateDevices=yes` hides `/dev/kvm` anyway.

**Drives** (fixed for a fixed command line): `C:` DOSEMU's per-user drive, `D:` DOSEMU's
tools (`D:\dosemu` is on the PATH, including `fossil.com`), `E:` the shell, `F:` batch
helpers, `G:` the `-K` directory, `H:` the first `-d` directory. Plan: `-K` = the node
directory (drop files, the generated batch file), `-d` = the door's own directory.

**COM1 to the caller.** A per-node rc file with `$_com1 = "pts <node_dir>/com1"` makes
DOSEMU create a pseudo-terminal and a symlink at that path, wired to the virtual COM1.
The host opens the path, puts it in raw mode, and reads/writes the caller's bytes. Tested
both ways with a batch file (`echo ... > COM1`, then `copy COM1 file`): the host got
DOS's line, DOS got the host's reply including byte 0xFF. (`-I '$_com1 = ...'` does not
work: `-I` takes low-level `serial { com 1 ... }` statements, not `$_` variables.)
The pts goes away when DOSEMU exits, and any unread output goes with it, so the launcher
must keep reading until DOSEMU's process exits.

**FOSSIL.** DOSEMU has a built-in FOSSIL emulation, switched on by running
`fossil.com` (on the PATH) before the door.

**LORD** (shareware; shows "UNREGISTERED (NOT WINNABLE)"). 4.07 fails under DOSEMU2:
LORDCFG says "This version of LordCfg is not meant for your version of Lord" and LORD
"Internal error #38019". 4.06 works: run by hand over COM1 (pseudo-terminal, FOSSIL,
our DOOR.SYS and NODE1.DAT) it plays in colour. Per-node settings are plain text in
`NODE<n>.DAT`. DOOR.SYS must report `COM1:` (a `COM0:` drop file means a local caller).
The caller must be on the line before LORD starts (it checks carrier); Lantern opens
COM1 as soon as DOSEMU creates it, before DOS has booted.

**TradeWars 2002 v3.09** (`2002V309.ZIP`, the door build, not TWGS). Unregistered copies
allow one node, so it is the single-player door (`multi_node = false`). Install runs
self-extracting archives and BIGBANG, then TEDIT for node settings (drop file path and
type, FOSSIL on port 1); launch with `TW2002 TWNODE=<n>`. Not yet installed.

**Through Lantern:** LORD 4.06 runs from the doors menu over telnet, in colour. On a
UTF-8 terminal the CP437 art is translated. Its ANSI screens assume exactly 80 columns
(some lines rely on wrapping at column 80); in a wider window the art tears. BBS
terminals (SyncTERM, NetRunner) are always 80 columns.

**Two nodes at once:** two LORD 4.06 callers (nodes 1 and 2, one DOSEMU each, both with
the LORD directory as `H:`) played at the same time; each saw the other in the player
list, with no sharing errors. DOSEMU's host-filesystem drives need no separate SHARE.

**Hang-up:** closing the caller's connection mid-LORD leaves no `dosemu` process behind.

**Still to do:** TradeWars installed and run.
