---
heading: For someone deploying
title: Added: join-node runs a joining site's read-only NetBird dashboard, its client written at the hub
---

At a joining site whose group_vars set `netbird_dashboard_read_only: true`,
phase 13 first writes the site's public OAuth2 client,
`netbird-dashboard-<site_id>`, at the hub's Hydra
(`dashboard-oidc-client-at-hub.yml`), then runs `dashboard-deploy.yml` on the
core node, read-only, with the client at the hub and the site's management
audience. No secret is read. Before any phase the run is refused with GB-476
when the goatnet names no hub that a group of the inventory is, the site is
the hub, or the site declares no `auth_audience`. The end-state model then
names no gap for the dashboard at that site; without the flag it stays a gap.
