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
drop_files = ["door.sys"]          # any of "door.sys", "dorinfo", "chain.txt", "doorfile.sr"
max_minutes = 30                   # optional cap per visit
multi_node = true                  # false: one node at a time ("in use on another node")
pause_after = true                 # "Press any key" before returning to the menu
env = { TRIVIA_CHARSET = "{charset}" }   # extra environment variables (optional)
```

Placeholders in `command` and `env` values: `{node}`, `{node_dir}`, `{dropfile}` (path of
the first drop file), `{user}`, `{minutes}`, `{seconds}` (time the caller has left),
`{charset}` (`cp437` or `utf8`: what the caller's terminal expects).

Keep `description` short (about 15 characters): the doors menu has two columns.

## What a run looks like

1. The node's scratch directory (`paths.run_dir`/`node<N>/`, default
   `/run/lantern/node<N>/`) is emptied and the drop files are written there.
2. The program starts with a clean environment: `PATH`, `HOME` (the node directory),
   `TERM` (`ansi` or `dumb`), `COLUMNS`, `LINES`, and `LANTERN_NODE`,
   `LANTERN_NODE_DIR`, `LANTERN_USER`, `LANTERN_SECONDS_LEFT`, `LANTERN_DROPFILE`,
   `LANTERN_CHARSET`, plus the door's own `env`.
3. **Native doors** talk to the caller on stdin/stdout. There is no terminal (no PTY):
   the door gets the caller's keys as raw bytes (Enter is CR) and must send CRLF line
   ends and ANSI itself. Output goes to the caller unchanged, so CP437 art reaches
   CP437 terminals as-is.
4. The door ends when it exits, when the caller's time runs out (or `max_minutes`),
   after the board's idle timeout with no input or output, or when the caller hangs up.
   Lantern then stops the door's whole process group and empties the node directory.
   It sends SIGHUP first, which is what a dropped carrier looks like to a door (games
   save and exit on it), then SIGTERM after two seconds, then SIGKILL after one more.

Every run is logged (door, node, user, how it ended, duration).

## Drop files

| Setting      | File                                   | Lines |
|--------------|----------------------------------------|-------|
| `door.sys`   | `DOOR.SYS`                             | 52    |
| `dorinfo`    | `DORINFOn.DEF` (node 1-9), else `DORINFO1.DEF` | 13 |
| `chain.txt`  | `CHAIN.TXT` (WWIV)                     | 31    |
| `doorfile.sr`| `DOORFILE.SR` (the Solar Realm games)  | 8     |

They are CP437 text with CRLF line ends. The COM port is reported as 0 (local) and the
speed as 38400; `DOORFILE.SR` reports port 1, because to those games port 0 means the
sysop playing locally. Passwords are never written: the board stores only hashes.

## Solar Realms Elite

Amit Patel's 1995 space-empire game, as Joe Shaw's reconstruction
(<https://github.com/joeshaw/sre-reconstructed>): a C++ rebuild of the original 0.994b,
checked byte for byte against `SRE.EXE`, that runs natively on Linux. Its source is MIT
licensed and distributed with Amit Patel's permission; the original data files it ships
are Patel's shareware release. It is always registered (bank, bonds, every weapon), and
it handles the original's Y2K limit by running its clock 44 years behind
(`SRE_DATE_SHIFT`).

```bash
tools/doors/sre-setup.sh /var/lib/lantern/doors/sre --bbs "My BBS" --sysop "My Name"
```

This builds the program from a pinned commit (needs `git`, `make`, `build-essential`),
sets up the game directory, creates the galaxy, and prints the door config to save as
`sre.toml` in the doors directory. Run it as the `lantern` user so the game files belong
to it. Running it again rebuilds the program and leaves the galaxy alone; `--reset`
starts a new galaxy.

One caller plays at a time (`multi_node = false`). The game keeps its own `InUse.SR`
lock; the door command clears a stale one before each run, which is safe because
Lantern's lock is held. The game runs its daily maintenance when the first player of
the day arrives.

## DOS doors

Not available yet. Findings so far, from trying the original `SRE.EXE` under DOSBox-X
2024.03:

- `serial1=nullmodem server:127.0.0.1 port:N transparent:1` connects COM1 to a TCP port
  Lantern could listen on, so the bridge needs a socket mode beside stdin/stdout.
- Headless runs work with `SDL_VIDEODRIVER=dummy` and `-silent -nogui -nomenu`.
  `AUTOTYPE` in the autoexec can answer setup prompts; `DATE` sets the DOS date (classic
  DOSBox 0.74 ignores it).
- DOSBox-X ignored SIGTERM, and once segfaulted on exit, so stopping it relies on SIGKILL.
- A door killed mid-session can leave its in-use file behind (`INUSE.SR` for SRE),
  which locks everyone out; DOS door configs need a list of such files to clear.
- DOSBox-X's window rendered black on Xvfb, so its screen couldn't be captured; that
  is what stopped the original SRE investigation (it would not start a session on a
  2026 clock even with the reset done under a 1999 date).
