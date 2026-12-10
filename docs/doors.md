# Doors

A door is an outside program a caller plays through the board: a game, a utility, an
online-only tool. Callers reach them with **Doors** on the main menu.

Installing one takes a single command. Lantern finds the game, downloads it, checks it,
runs its setup programs for you, puts it on the doors menu, and then plays it like a
caller would to prove it works:

```bash
sudo -u lantern lantern-server door install lord
```

```
Installing Legend of the Red Dragon (DOS build, version 4.06)
Downloading lord406.zip ...
Unpacking LORD.ZIP from lord406.zip
Running LORDCFG (DOS)
Installed Legend of the Red Dragon as menu key L: /etc/lantern/doors/legend-of-the-red-dragon.toml
Checking Legend of the Red Dragon ...
  OK: answered as expected; sent 3570 bytes; stopped 0.2 s after hang-up
```

Restart Lantern (`sudo systemctl restart lantern`) and the door is on the menu. Door
commands run as the `lantern` user, the same user the BBS runs as; see below.

## Four ways to add a door

Pick whichever fits; they all end with the same kind of door config, and you can mix them.

| Method | Command | You need | Questions asked |
|---|---|---|---|
| 1. Automatic install | `door install <id>` (a door marked `auto`) | nothing | none |
| 2. From the catalog | `door install <id>` (any other runnable door) | nothing | a few, with answers suggested |
| 3. Your own archive | `door add <file.zip or URL>` | a .zip or a link to one | a few, with answers suggested |
| 4. By hand | write `<doors_dir>/<id>.toml` | the door unpacked somewhere | it's all yours |

All commands are `lantern-server door ...`. Run the ones that change the board (install,
add, dos, remove) **as the `lantern` user**, with `sudo -u lantern`:

```bash
sudo -u lantern lantern-server door install lord
```

That way downloaded archives and DOS setup programs never run as root, and every file
belongs to the user the BBS runs as (the install script gives `lantern` the doors
directory `/etc/lantern/doors/`). Browsing (`door browse`, `door info`) works as anyone;
`door verify` and `door list` need to read the board's files, so run them as `lantern`
too. Run as root instead and it still works (files are handed to `lantern`), but there's
no need. Add `--yes` to accept every suggested answer.

### 1. Automatic install

Doors with a recipe (`assets/doors/recipes/`) install with no questions at all. The recipe
knows where to download the game (several mirrors, each file checked against a pinned
SHA-256), how to unpack it, and which keys to press in its setup programs. For example,
it creates LORD's data file with `LORDCFG`, for Trade Wars 2002 it builds the universe
with `BIGBANG` and defines its node in `TEDIT`, and for Barren Realms Elite it unpacks the
game data and starts a game with `BRE RESET`.

```bash
lantern-server door browse --auto          # doors that install with no questions
sudo -u lantern lantern-server door install lord      # Legend of the Red Dragon
sudo -u lantern lantern-server door install tw2002    # Trade Wars 2002
sudo -u lantern lantern-server door install bre       # Barren Realms Elite
sudo -u lantern lantern-server door install sre       # Solar Realms Elite (native Linux)
```

Short names like `lord` and `tw2002` work as well as the full id.

### 2. From the catalog

Lantern ships a catalog of about 300 classic doors, built from public door archives
(The Fool's Quarter BBS and Break Into Chat). Browse it on the
[website's door catalog](https://blog.chrisbeaver.net/lantern/catalog.html) (searchable,
filterable, with each door's install command), or from the command line:

```bash
lantern-server door browse                 # every door Lantern can run
lantern-server door browse dragon          # search titles, authors, descriptions
lantern-server door browse --linux         # native Linux versions only
lantern-server door browse --keys          # doors with a registration key available
lantern-server door info ant-raid          # details, downloads, registration
sudo -u lantern lantern-server door install ant-raid
```

For a door without a recipe, Lantern downloads and checks the archive, unpacks it, looks
inside to see what it is (DOS or Linux) and which program starts the game (it skips
setup, editor and key-generator programs), and suggests a menu name, hotkey, command and
drop file. Press Enter to accept each suggestion, or type your own.

Many DOS doors want their own setup program run once (look for `*CFG.EXE`, `SETUP.EXE`
or `INSTALL.BAT`; Lantern lists the sysop docs it finds). Run it on your terminal with:

```bash
sudo -u lantern lantern-server door dos ant-raid INSTALL
```

### 3. Your own archive

Have a door that isn't in the catalog? Point Lantern at the .zip, or a link to it:

```bash
sudo -u lantern lantern-server door add ~/Downloads/BRE095.ZIP
sudo -u lantern lantern-server door add https://example.org/doors/mygame.zip
```

It works like a catalog install: unpack, detect, suggest, ask, check. Anything it can't
guess can be given up front:

```bash
sudo -u lantern lantern-server door add mygame.zip --name "My Game" --key M --dos \
    --command 'MYGAME.EXE {drop_dir}DOOR.SYS' --drop-file door.sys --multi-node --yes
```

### 4. By hand

Unpack the door yourself and write its config: see [Configuring a door](#configuring-a-door)
below. Everything the commands above write is an ordinary door config you can edit later.

### Linux first, your choice

When a door comes in more than one form, Lantern installs the most native one: a Linux
version first, then a Linux build from source, then the original DOS game under DOSEMU2.
`door info` lists the choices and `--build dos` (or `linux`, `source`) picks one. Doors
that exist only for Windows or OS/2 are listed with `door browse --all` but can't be run.

A word on trust: DOS doors run inside DOSEMU2, but a Linux door is a program that runs
directly on your machine as the `lantern` user. Before installing a Linux program from
the catalog or a URL, Lantern tells you what it is and where it came from and asks first;
`--yes` doesn't skip that question. Answer it in advance with `--trust-native` once you've
decided you trust the source.

### Registration keys

Many classic doors are shareware. `door info` and `door browse` (the `key` note) show
when a registration key or key generator has been published for a door. Installing such
a door downloads it into the door's `KEYS/` folder; run a generator with `door dos`.
Doors whose owners still sell them (Legend of the Red Dragon, Trade Wars 2002) install
unregistered, with a pointer to where to buy a key.

### Making sure doors work

Every install ends with a check, and you can rerun it any time (for one door or all):

```bash
sudo -u lantern lantern-server door verify                 # every installed door
sudo -u lantern lantern-server door verify lord --transcripts /tmp/doors
```

The check starts the door exactly as it would for a caller (same launcher, same
connection to the caller), plays a short script (doors with a recipe must show specific
screens; others must draw a screen), then hangs up and requires the door and its
emulator to be gone within 5 seconds. A weekly GitHub workflow runs the automatic
installs and checks from scratch, so a dead download mirror is caught early.

### Which catalog doors work as they come: `door triage`

Many doors run as soon as they're unpacked; others need their own setup program run once,
or a particular command line. `door triage` finds out for you. It installs each catalog
door into a scratch board of its own (never your real board), starts it as a caller
would, and sorts the results:

| Result | Meaning | What to do |
|---|---|---|
| works | the door answered a caller with no setup | `door install <id>` |
| needs setup | it didn't answer, and ships a setup program | install it, then `door record` its setup (below) |
| no answer | it didn't answer and has no setup program | read its docs for the command line; fix it with `door add --command` |
| broken | the download or unpacking failed | |
| skipped | Windows/OS/2 only, or a Linux program (add `--trust-native` to try those) | |

```bash
sudo -u lantern lantern-server door triage                      # every door, 4 at a time
sudo -u lantern lantern-server door triage ant-raid lord --jobs 2
sudo -u lantern lantern-server door triage --shard 2/6          # one sixth of the catalog
```

DOS doors run inside DOSEMU2 during triage, as they would for a caller. The report goes
to `<data_dir>/triage.toml` (each run adds to it), and `door browse` and `door info` show
what it found. A report shipped as `assets/doors/triage.toml` does the same for everyone.

### Turn a door's setup into a recipe: `door record`

When a door needs its setup program, run that program once by hand while Lantern
records it, and you get a recipe: from then on the door installs with no questions,
for you and for anyone you share the recipe with.

```bash
sudo -u lantern lantern-server door install ant-raid           # triage said: needs setup
sudo -u lantern lantern-server door record ant-raid INSTALL     # set it up as usual
sudo -u lantern lantern-server door install ant-raid --force --recipe assets/doors/recipes/ant-raid.toml
```

`door record` opens the setup program on your terminal. Answer it the way you normally
would; Lantern notes each key you press and what the program was asking at that moment
(the prompt by the cursor, or the dialog that just appeared). When the program exits it
writes the recipe: the catalog download with its checksum, unpacking, your answers, and
the door's settings (so fix the door's command line first if it needed one). Ctrl-]
stops without saving. The last command reinstalls the door from scratch with the new
recipe and checks it, so you know the recipe works before you rely on it.

The recipe is plain TOML: check its `status` (set "sold" if someone still sells the door)
and that each `expect` is text the program always shows. Recipes in
`assets/doors/recipes/` are picked up automatically, and a pull request with one makes
that door install itself for every Lantern board.

### Other commands

```bash
sudo -u lantern lantern-server door list   # installed doors and their hotkeys
sudo -u lantern lantern-server door remove lord       # remove the door and its files
sudo -u lantern lantern-server door install lord --force   # reinstall from scratch (saved games are lost)
```

Installed doors live in `<data_dir>/doors/<id>/` (default `/var/lib/lantern/doors/`), their
configs in `paths.doors_dir` (default `/etc/lantern/doors/`), and downloads are cached in
`<data_dir>/cache/doors/` so reinstalling works offline. Installing needs `curl` and
`unzip`; DOS doors need DOSEMU2 (see [DOS doors](#dos-doors)).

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
drop_files = ["door.sys"]          # any of "door.sys", "dorinfo", "chain.txt", "doorfile.sr"
max_minutes = 30                   # optional cap per visit
multi_node = true                  # false: one node at a time ("in use on another node")
pause_after = true                 # "Press any key" before returning to the menu
charset = "cp437"                  # what the door writes: "cp437" (default) or "utf8"
dos_years_back = 36                # DOS doors only: run with DOS's clock this many years back
env = { TRIVIA_CHARSET = "{charset}" }   # extra environment variables (optional)
```

Placeholders in `command`, `env` values and `node_file`: `{node}`, `{node_dir}`,
`{drop_dir}` (where the drop files are, as the door sees it), `{dropfile}` (path of the
first drop file), `{user}`, `{minutes}`, `{seconds}` (time the caller has left),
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
   ends and ANSI itself. CP437 terminals get the door's output unchanged; on UTF-8
   terminals (e.g. a Linux `telnet` reporting xterm) a `cp437` door's characters are
   translated to UTF-8 on the way out, escape sequences untouched.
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
sudo -u lantern lantern-server door install sre
```

That builds the program from a pinned commit (needs `git`, `make` and a C++ compiler:
`build-essential`), sets up the game directory, creates the galaxy (with your board and
sysop names), adds the door to the menu, and checks it answers a caller. It is listed
under Linux in `door browse --linux` and the website's catalog. The original DOS release
isn't offered: it won't start on a clock past 1999 (see the notes below).

To set it up by hand instead, `tools/doors/sre-setup.sh` does the same steps and prints
the door config (`--reset` starts a new galaxy).

One caller plays at a time (`multi_node = false`). The game keeps its own `InUse.SR`
lock; the door command clears a stale one before each run, which is safe because
Lantern's lock is held. The game runs its daily maintenance when the first player of
the day arrives.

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

**Doors that stop at 1999.** Some games refuse to start, or won't let new players in,
on a clock past 1999. `dos_years_back = N` runs the door with DOS's date set N years
before today (a `DATE` line at the top of `RUN.BAT`), so days still change at midnight
and daily turns still come round. The same date is used for the recipe's setup steps and
for `door dos`. Pick N so today lands in a year the game accepts; a multiple of 4 keeps
leap years in step. Only DOS's clock moves: the host's clock and Lantern's own dates
don't.

### Barren Realms Elite

`door install bre` sets it up completely. Mehul Patel's 0.969b1 (1994) is a Solar Realms
game like SRE and has the same year 2000 problem, so it runs with `dos_years_back = 36`
(1990 for 2026). That works until the end of 2035: BRE's dates go no later than 1999,
and no earlier than 12/30/1989, so that's the most this offset can give. After that
the offset has to grow, and BRE needs a new `BRE RESET` (the game starts over).

What the recipe does, if you set it up by hand:

- `BREDATA -Y` (what `UNPACK.BAT` runs) unpacks the game texts, help files and docs.
  Without it BRE has nothing to show.
- `BRE RESET` creates the game. In its configuration editor, Enter on the first line
  edits the start date (today) and the last date new players can join (12/31/1999, which
  BRE shows as 01/00/2000); ESC saves.
- `INSTALL.EXE` isn't needed: it writes a `BRE.BAT` that runs `SRDOOR` to turn the BBS's
  drop file into `DOORFILE.SR`, and Lantern writes `DOORFILE.SR` itself. BRE reads it
  from its own directory, so the door's command copies it there from `G:\`.
- BRE allows one player at a time (`multi_node = false`). A caller who drops carrier
  leaves `INUSE.FLG` behind, after which BRE quietly exits for everyone, so the command
  deletes it first.

Settings in `lantern.toml`:

```toml
[dos]
dosemu = "/usr/bin/dosemu"   # relative paths are under paths.data_dir
port_wait_secs = 30          # how long DOSEMU gets to boot and open COM1
```

### Example: Legend of the Red Dragon by hand

`sudo -u lantern lantern-server door install lord` does all of this for you; this is what it does,
for setting up a door the same way by hand. Its recipe,
`assets/doors/recipes/legend-of-the-red-dragon.toml`, has the exact steps.

Use LORD **4.06**. 4.07 stops with "Internal error" under DOSEMU2 (both LORD.EXE and
LORDCFG.EXE fail their startup checks). Unpack `LORD.ZIP` from `lord406.zip` into
`/var/lib/lantern/doors/lord`, keeping the original upper-case names, and run LORDCFG once
to create `LORD.DAT` (`sudo -u lantern lantern-server door dos lord LORDCFG`: choose "Create a NEW
LORD.DAT file with defaults", then Esc and save). The node settings come from the door
file, so LORDCFG's node editor isn't needed:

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
type, FOSSIL on port 1). Unregistered TEDIT refuses any node but 1 ("Only registered
versions support more than one node"), so Lantern defines TW node 1 and always launches
`TW2002 TWNODE=1`: the caller's drop file is on `G:` whatever Lantern node they're on.
`door install tw2002` does all of this (see its recipe). Two quirks found while
automating it: the BigBang menu reads a whole line (Z needs Enter), and in DOSEMU's
terminal mode prompts must be matched on the rendered screen, since only changed
characters are redrawn.

**Through Lantern:** LORD 4.06 runs from the doors menu over telnet, in colour. On a
UTF-8 terminal the CP437 art is translated. Its ANSI screens assume exactly 80 columns
(some lines rely on wrapping at column 80); in a wider window the art tears. BBS
terminals (SyncTERM, NetRunner) are always 80 columns.

**Two nodes at once:** two LORD 4.06 callers (nodes 1 and 2, one DOSEMU each, both with
the LORD directory as `H:`) played at the same time; each saw the other in the player
list, with no sharing errors. DOSEMU's host-filesystem drives need no separate SHARE.

**Hang-up:** closing the caller's connection mid-LORD leaves no `dosemu` process behind.

**Trade Wars through Lantern:** `door install tw2002` and `door verify` pass; from the
doors menu it shows its title, takes the caller through character creation, and `X`
returns to the board with exit status 0. Its main menu wants the letter and then Enter.

**Two LORD callers, scripted:** nodes 1 and 2 entered LORD together, both created
characters, each saw the other under "Warriors in the Realm now", and the rankings
listed both afterwards. A caller who hangs up mid-game stays "On" in LORD's list until
LORD times them out; that is LORD's own behaviour.

**Type-ahead.** Keys a caller presses before a DOS door has written anything (an Enter
after the menu hotkey, impatient taps while DOSEMU boots) are dropped, not passed to
the door, where they would answer its first prompts.

**The original Solar Realms Elite under DOSBox-X** (before DOSEMU2 was used, and why
Lantern runs the native reconstruction instead). Findings from DOSBox-X 2024.03:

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
