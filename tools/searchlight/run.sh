#!/usr/bin/env bash
# Run the local Searchlight reference install inside classic DOSBox 0.74.
#
#   tools/searchlight/run.sh [--headless] [--version 5.1] [-- extra dosbox args]
#
# C: = vendor/searchlight/<version>/   (installed BBS)
# D: = vendor/searchlight/<version>-dist/   (installer media)
# COM1 = DOSBox softmodem listening on TCP 5023. Remote sessions currently go silent after the
# connect banner (docs/open-questions.md), so captures use the local console via
# tools/capture/local.py.
#
# The DOS binaries are untrusted: they only ever run inside DOSBox.
set -euo pipefail
export SDL_AUDIODRIVER=dummy
cd "$(dirname "$0")/../.."
VERSION=5.1
HEADLESS=0
CMD="SLBBS"   # use --cmd CONFIG to run the configuration program instead
while [[ $# -gt 0 ]]; do
  case "$1" in
    --headless) HEADLESS=1; shift ;;
    --version) VERSION="$2"; shift 2 ;;
    --cmd) CMD="$2"; shift 2 ;;
    --) shift; break ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done
ROOT="vendor/searchlight/$VERSION"
DIST="vendor/searchlight/$VERSION-dist"
mkdir -p "$ROOT"
ARGS=(-conf tools/searchlight/dosbox.conf
      -c "MOUNT C \"$ROOT\"" -c "MOUNT D \"$DIST\""
      -c "C:" -c "CD \\SLBBS" -c "$CMD" "$@")
if [[ $HEADLESS == 1 ]]; then
  exec xvfb-run -a -s "-screen 0 1024x768x24" dosbox "${ARGS[@]}"
else
  exec dosbox "${ARGS[@]}"
fi
