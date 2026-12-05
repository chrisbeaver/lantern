# Searchlight reference scripts

Scripts for capturing the reference Searchlight 5.1 install. Unless named `remote-*`, they
drive the **local console** with `tools/capture/local.py`. (Remote callers go silent after
the connect banner; see docs/open-questions.md.)

Every local script starts and ends at the waiting-for-call screen.

```bash
tools/searchlight/run.sh --headless &          # or windowed
tools/capture/local.py --pid <dosbox pid> tools/capture/scripts/searchlight/*.keys
```
