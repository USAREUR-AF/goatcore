---
heading: For someone deploying
title: "Added: join-node runs a joining site's key service (grant-keyd) in standby"
---

A joining site's core node now gets its own key service in phase 13, after its data router and its own SPIRE server: `grant-keyd-deploy.yml` with `grant_keyd_standby=true`, when its pinned image knows standby. In standby the daemon has its SVID, its connection to the site's router, and its health and metrics, and publishes nothing, while the founder's key service answers for the goatnet's release-sets (ADR 1164: one writer of `keys/**` at a time). It needs no portal. To have it take over, set `grant_keyd_standby: false` for the site and deploy grant-keyd again. Standby needs a grant-keyd image built with it (config `standby`), which an older image refuses, so join-node deploys it only when the site pins an image that `ops/goatbuilder/image-features.yaml` lists; otherwise it prints "grant-keyd standby: skipped, needs grant_keyd_image >= <the minimum>; pin it to add the standby" and the join continues.
