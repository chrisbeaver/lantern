#!/usr/bin/env bash
# Install Solar Realms Elite (Joe Shaw's reconstruction of Amit Patel's 1995 door game)
# as a native Lantern door.
#
#   tools/doors/sre-setup.sh DIR [--bbs "BBS Name"] [--sysop "Sysop Name"]
#                                [--galaxy "Galaxy Name"] [--reset]
#
# DIR/src   the reconstruction's source, pinned to SRE_COMMIT, built into DIR/src/sre
# DIR/game  the game directory (the original release's data files, then the galaxy)
#
# The first run resets (creates) the galaxy; later runs only rebuild the program and
# leave the game alone unless --reset is given. Then copy the door config this prints
# into the doors directory (doors_dir in lantern.toml).
#
# The reconstruction's source is MIT-licensed by Joe Shaw and distributed with Amit
# Patel's permission; the original data files in its game/ folder are Amit Patel's
# shareware release (see DIR/src/README.md, "License").
# Needs: git, make, a C++ compiler (build-essential).
set -euo pipefail

SRE_REPO=https://github.com/joeshaw/sre-reconstructed
SRE_COMMIT=5c80652f7c7ce9e8d532f05abbcd5d2a2be92f21

DIR=""
BBS="Lantern BBS"
SYSOP="Sysop"
GALAXY="Lantern Galaxy"
RESET=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --bbs) BBS="$2"; shift 2 ;;
    --sysop) SYSOP="$2"; shift 2 ;;
    --galaxy) GALAXY="$2"; shift 2 ;;
    --reset) RESET=1; shift ;;
    -h|--help) sed -n '2,18p' "$0"; exit 0 ;;
    -*) echo "unknown option: $1" >&2; exit 2 ;;
    *) [[ -z $DIR ]] || { echo "only one DIR" >&2; exit 2; }; DIR="$1"; shift ;;
  esac
done
[[ -n $DIR ]] || { echo "usage: $0 DIR [--bbs NAME] [--sysop NAME] [--galaxy NAME] [--reset]" >&2; exit 2; }
mkdir -p "$DIR"
DIR=$(cd "$DIR" && pwd)
SRC=$DIR/src
GAME=$DIR/game

# Source, pinned: git checks the content against the commit hash.
if [[ ! -d $SRC/.git ]]; then
  git clone --quiet "$SRE_REPO" "$SRC"
fi
git -C "$SRC" fetch --quiet origin
git -C "$SRC" -c advice.detachedHead=false checkout --quiet "$SRE_COMMIT"
make -C "$SRC" --quiet sre
SRE=$SRC/sre

# Game directory: the release's data files (help, screens, flavors, research table).
if [[ ! -f $GAME/DATA/RESEARCH.DAT ]]; then
  mkdir -p "$GAME"
  cp -R "$SRC/game/." "$GAME/"
  rm -f "$GAME/.gitattributes"
  mkdir -p "$GAME/DATA" "$GAME/NEWS" "$GAME/BACKUP"
fi

# Reset the galaxy: the sysop menu's prompts answered in order, defaults for every
# setting, then Q to leave. Answers are characters, as typed at a terminal.
if [[ $RESET == 1 || ! -s $GAME/DATA/SYSTEM.II ]]; then
  rm -f "$GAME/InUse.SR" "$GAME/DOORFILE.SR"
  {
    printf '%s\r%s\r' "$SYSOP" "$BBS"
    printf '2%s\rYY' "$GALAXY"
    for _ in $(seq 1 30); do printf '\r'; done
    printf 'Q'
  } | SRE_DIR="$GAME" "$SRE" reset > "$DIR/reset.log" 2>&1
  if [[ ! -s $GAME/DATA/SYSTEM.II ]]; then
    echo "reset failed; the game's output is in $DIR/reset.log" >&2
    exit 1
  fi
  echo "Galaxy \"$GALAXY\" created (log: $DIR/reset.log)."
fi

cat <<EOF

Door config, for <doors_dir>/sre.toml:

name = "Solar Realms Elite"
key = "S"
description = "Galactic empires"
working_dir = "$GAME"
drop_files = ["doorfile.sr"]
# One player at a time: the game's own InUse.SR lock is cleared before each run,
# which is safe because Lantern's lock (multi_node = false) is held.
multi_node = false
command = ["/bin/sh", "-c", "rm -f InUse.SR && cp \"\$LANTERN_DROPFILE\" DOORFILE.SR && exec \"$SRE\""]
env = { SRE_CHARSET = "{charset}" }
EOF
