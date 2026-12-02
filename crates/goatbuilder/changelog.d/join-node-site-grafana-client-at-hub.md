---
heading: For someone deploying
title: Added: join-node runs Grafana at a single-host joining site, its OAuth2 client written at the hub
---

At a joining site with no obs host of its own, once the goatnet names its hub
(`goatnet_hub_site`) and a site group of the inventory is that hub, phase 13
first writes the site's Grafana OAuth2 client, `grafana-<site_id>`, at the
hub's Hydra (`grafana-oidc-client-at-hub.yml`), then runs `obs.yml` on the core
node with Grafana on and no client write at the site's Hydra. Grafana's admin
password and client secret are required in phase 3 (GB-472). With no hub a
group is, Grafana stays off and is named as not built, as before. `obs.yml`
takes the client id from `obs_grafana_oidc_client_id` (default `grafana`).
