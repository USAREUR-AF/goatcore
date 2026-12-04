---
heading: For someone deploying
title: "Added: goatbuilder bundle carries the binaries the roles download"
---

`goatbuilder bundle <env> --site <site>` now adds to the site bundle each file
the roles download for the bundle's architecture, as
`ops/scripts/bundle-binaries.py` lists them: every download with a URL and a
declared sha256 is fetched, checked against that digest and stored as
`bin/<sha256>`, one file per distinct digest. `manifest.json` names each with
its digest, URL and destination, and lists as not in the bundle each download
whose URL is learnt at run time or that has no declared digest. A download
that cannot be fetched stops the build with GB-541, and a file whose bytes do
not have the declared digest with GB-542, keeping nothing of it.
