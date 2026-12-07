---
heading: For someone contributing
title: Changed: gate row A6 reads built
---

The four command-line changes that must be on `main` before the promise's
tests (gate row A6 and its section in `docs/design/goatbuilder-v1-gate.md`)
read built, each with the pull requests that built it: the running lines of
steps that run at the same time (#2655), `teardown` on the run graph (#2657),
the site bundle's package mirror, binaries, item-by-item checks and optional
signature (#2654, and the earlier pull requests the table names), and the
secret store's write before phase 1 (#2658).
