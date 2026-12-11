---
heading: For someone deploying
title: "Changed: goatbuilder import reads the hub's copy of each element"
---

`goatbuilder import` now reads, at the hub, whether each person, mesh peer
and portal slot of the extract is still enrolled there (with the same WireGuard
key or fabric certificate serial) and whether any revocation other than the
import's own hold stands for it, and records the two checks as passed or
failed instead of not run. `--offline` skips the read, for the case where no
hub runs (docs/design/phoenix-import.md §9). The import stays report-only.
