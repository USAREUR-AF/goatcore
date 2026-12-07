---
heading: For someone deploying
title: "Added: rustfs is an opt-in component, deployed by rustfs-bootstrap.yml beside MinIO"
---

RustFS, the object store a goatnet moves to from MinIO (ADR 1222), has a row in
`ops/pins/fleet-pins.yaml`. A goatnet that lists `rustfs` under `opt_in:` and
whose site sets `rustfs_enabled: true` deploys it with
`ops/scripts/deploy-component.sh rustfs`, at the pinned digest, with a `rustfs`
ledger row. It is `restore-required`: RustFS holds data, and an
image re-pin restores no object. The release ladder holds it like every pin: a
rung gets a RustFS digest only after the rung below pins and runs it.

A goatnet that does not list it resolves, deploys and verifies nothing new, and
MinIO stays the store a new site is built with. The end-state catalog knows the
service, so `join-node --dry-run` now shows one more row for a joining site's
core node: `rustfs` not run, because the site does not set `rustfs_enabled`.
The recorded plans (`tests/fixtures/target-type-plans.golden.json`) gain that
row and lose nothing.

The move itself is three steps for an operator, in
`docs/operations/object-store-migration.md` (#2603).
