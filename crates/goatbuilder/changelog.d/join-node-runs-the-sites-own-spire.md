---
heading: For someone deploying
title: "Added: join-node runs a joining site's own SPIRE server and agent, before its data router (GB-465, GB-466)"
---

Every site runs its own SPIRE server under its own trust domain (ADR 1164), so a site cut off from the others still issues its workloads' identities. At a joining site's core node, phase 13 now runs `spire-deploy.yml`, limited to the node, after the site's service leaves and before its data router, with the site's own Postgres password and its own SPIRE datastore password, `<SITE>_SPIRE_DB_PASS`, which phase 3 mints. A gate before it refuses that password unset or unresolved (GB-466). The plan is refused (GB-465) unless the site's group_vars wire the server's CA into the site's own router, as goatlite does for a founder: the CA (`/opt/spire/data/server/spire-ca.pem`) among `goat_zenoh_extra_ca_paths`, and the site's own router trust file and container as `spire_trust_sync_router_trust_file` and `spire_trust_sync_restart_containers`. The message gives each line to add. The end-state model no longer names `spire` and `spire-agent` as a gap at a joining site.
