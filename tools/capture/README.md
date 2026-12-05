# tools/capture

Builds the `docs/reference/` capture set and captures Lantern's own screens for side-by-side
checks. Python 3 standard library only; needs `ansilove`, ImageMagick and `xdotool`.

| Tool | Purpose |
|---|---|
| `capture.py` | Play a `.keys` script over raw TCP, telnet or SSH; save the bytes between `<MARK>`s as `.ans` + `.png`. Used against Lantern. |
| `local.py` | Play the same scripts on a DOSBox window via xdotool; at each `<MARK>` screenshot the window and decode it to `.ans`. Used for the Searchlight reference. |
| `screen.py` | DOSBox text-mode screenshot ↔ characters/colours decoder (`calibrate`, `decode`, `text`, `fontdump`). |
| `palette.py` | List the SGR colours a screen uses, or `--summary` across all screens. |

```bash
# Searchlight reference (local console)
tools/searchlight/run.sh --headless &
tools/capture/local.py --pid <dosbox pid> --display :<n> tools/capture/scripts/searchlight/0*.keys

# Lantern
tools/capture/capture.py --transport telnet --port 2323 --out /tmp/ours tools/capture/scripts/lantern/*.keys
tools/capture/capture.py --transport ssh --port 2222 --user sysop --out /tmp/ours tools/capture/scripts/lantern/*.keys

# colours
tools/capture/palette.py --summary docs/reference/captures/*.ans
```

`capture.py --help` documents the `.keys` syntax: text, `<ENTER>`, `<ESC>`, arrows, `<F1>`…,
`<CTRL-X>`, `<ALT-X>` (console only), `<WAIT ms>`, `<EXPECT text>`, `<UNTIL text>`,
`<MARK name>`. Each mark becomes `name.ans` + `name.png`; `index.html` shows them all.

One-time font calibration for `local.py`:

```bash
tools/capture/screen.py fontdump /tmp/fd/FONTDUMP.COM   # run it in DOSBox, screenshot the window
tools/capture/screen.py calibrate shot.png docs/reference/font/dosbox-8x16.json
```
