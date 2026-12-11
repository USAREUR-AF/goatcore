---
heading: For someone deploying
title: "Added: goatbuilder import combs a rebuilt site's extract and writes a signed validation record (report-only)"
---

`goatbuilder import <env> --site <site> --extract <file> --signer <handle> --key <path>`
verifies an extract (signed by a person on `goatnet_rebuild_approvers`, this
goatnet's and site's, read at the hub; GB-675 otherwise), sorts each person,
machine and process into a privileged or routine tier, runs the checks the
extract alone can answer, lists its indicators of concern, and writes
`<site>-<UTC time>.validation.json`, signed. It is report-only: the checks that
read the hub are reported as not run, so no element is released, and nothing
is held or released in the stores (docs/design/phoenix-import.md).
