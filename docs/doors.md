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
kind = "native"                    # "native" (Linux program) or "dos" (not available yet)
command = ["/var/lib/lantern/doors/trivia/trivia", "{dropfile}"]
working_dir = "/var/lib/lantern/doors/trivia"   # default: the node directory
drop_files = ["door.sys"]          # any of "door.sys", "dorinfo", "chain.txt"
max_minutes = 30                   # optional cap per visit
multi_node = true                  # false: one node at a time ("in use on another node")
pause_after = true                 # "Press any key" before returning to the menu
```

Placeholders in `command`: `{node}`, `{node_dir}`, `{dropfile}` (path of the first drop
file), `{user}`, `{minutes}`, `{seconds}` (time the caller has left).

## What a run looks like

1. The node's scratch directory (`paths.run_dir`/`node<N>/`, default
   `/run/lantern/node<N>/`) is emptied and the drop files are written there.
2. The program starts with a clean environment: `PATH`, `HOME` (the node directory),
   `TERM` (`ansi` or `dumb`), `COLUMNS`, `LINES`, and `LANTERN_NODE`,
   `LANTERN_NODE_DIR`, `LANTERN_USER`, `LANTERN_SECONDS_LEFT`, `LANTERN_DROPFILE`.
3. **Native doors** talk to the caller on stdin/stdout. There is no terminal (no PTY):
   the door gets the caller's keys as raw bytes (Enter is CR) and must send CRLF line
   ends and ANSI itself. Output goes to the caller unchanged, so CP437 art reaches
   CP437 terminals as-is.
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

Not available yet. The plan (see `PLAN.md`, Phase 4) is DOSEMU2 with the caller bridged
to a virtual COM1 with FOSSIL support; findings will be written here first.
