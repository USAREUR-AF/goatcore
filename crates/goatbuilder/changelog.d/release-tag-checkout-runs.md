---
heading: For someone deploying
title: "Fixed: a checkout at goatbuilder's own release tag passes doctor and runs"
---

A checkout of goatcore exactly at the release tag of the goatbuilder that runs
it (`goatbuilder/v<its version>`, a shallow clone of the tag or a full clone
checked out at it) is the release that goatbuilder is. `goatbuilder doctor`
refused it as a detached HEAD, and a real run's fresh-source check refused it
as behind origin/main (GB-064), or, from a shallow clone, as having no main to
judge against (GB-065). Now doctor's checkout row passes on that tag, and the
fresh-source check judges the checkout against the tag on the trunk remote (the
local tag with `--offline`) in place of main. Any other detached HEAD or tag is
refused as before, and the GB-064 and GB-065 refusals name both checkouts a run
may go from: exactly at the release tag of this goatbuilder, or current with
main.
