---
heading: For someone deploying
title: "Added: join-node builds a joining site's LAN DNS, docs, CLI download, log shipper and consistency aggregator"
---

When the end-state model marks one of `lan-coredns`, `goat-docs`, `goat-get`,
`goat-logship` or `consistency-aggregator` present on a joining site's core node,
`goatbuilder join-node` phase 13 now runs its play there, after the site's own
MinIO and audit subscriber, and no longer names it "not built yet (gate row I3)".
Each credential those plays read is required in phase 3, before the node changes
(GB-512). The LAN DNS play is now `ops/ansible/lan-coredns-deploy.yml`;
`site-services.yml` imports it where its play used to be, so a founder's
`standup` runs the same steps as before.
