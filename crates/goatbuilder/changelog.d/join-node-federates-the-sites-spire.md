---
heading: For someone deploying
title: "Added: a joining site's SPIRE server and its founder's federate, and the spire role takes a sibling's bundle from its own server (GB-467)"
---

The sites of one goatnet recognise each other's SPIRE trust domains by federation (ADR 1164 D2). After a joining site's own SPIRE server, `join-node` phase 13 checks that the host the joining site names runs the founder's server (`spire-server-check.yml`, read-only), deploys the founder's server again there so each server federates with the other, and checks that each holds the other's bundle. The plan is refused (GB-467) unless both sites' group_vars declare it with each other: `spire_federation_enabled: true`, `spire_federation_publish_bundle_endpoint: true`, `spire_federation_bundle_host_bind: "{{ mesh_ip_a }}"`, and a `spire_federates_with` entry for the other site with its `bootstrap_from` host; the message names each line.

The spire role takes a sibling's bundle from the sibling's own server, an inventory host whose `server.conf` names that trust domain, only while it holds none, and sets only the CA certificates whose URI SANs are exactly that trust domain. A site that publishes its bundle endpoint does so on its own mesh address, port 8444 by default (8443 is Traefik's on loopback); a site that does not publishes nothing and its spire-server is not recreated. The role now restarts spire-server when its `server.conf` changes, so a newly declared sibling is loaded.
