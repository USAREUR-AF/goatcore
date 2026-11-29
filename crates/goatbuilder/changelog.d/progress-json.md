---
heading: For someone deploying
title: "Added: --progress json, one event per line, for a program following a run"
---

`--progress json` replaces the human lines on stderr with one JSON object per
line, each with `"schema": "goatbuilder.progress/v1"`: `run-start` (the run's id
and log), `step-start` (the step and its usual time), `step-running` every 30
seconds (elapsed time and the current task), `step-finish` (seconds, result,
exit, the step's log, and on a failure why, the matched codes and the fix) and
`run-finish` (exit, seconds, the step that stopped the run, or the error). The
tools' output goes to the run's log only, and the result stays on stdout, so
`-o json --progress json` gives a program both.
