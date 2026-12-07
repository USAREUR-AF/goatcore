# `object-store-compare` role -- the comparison timer for ADR 1222

Closes the "the daily comparison report was made by hand" gap in the
declarative cutover from MinIO to RustFS. Installs one systemd timer that
runs every hour (`object_store_compare_oncalendar`) and, from the cutover
record `rustfs-cutover.yml` writes, does one of two things. Most runs find
nothing new and exit at once.

## What it does

Before the handover (the record shows the mirror has proven itself and the
first writer has not stopped): compares every full 24 hour window of the
current overlap that has closed and is not yet compared, oldest first, MinIO
against RustFS, with `roles/rustfs-cutover/files/audit_store_diff.py`
(installed here, reused, not copied), and appends one row per window to
`/var/lib/goat/object-store-compare/days.jsonl`. A missed run catches up in
the next one, and a run stops at the first window that is not clean:

```json
{"since": "...", "until": "...", "status": "PASS", "missing_in_target": 0, "source_events": 1234, "target_events": 1234}
```

After the handover (the record shows `stages.consolidate.completed_at`):
once per UTC day, performs the same clean-day checks `rustfs-cutover.yml --tags soak` does
(RustFS health over TLS, the writer running with no new error or drop since
the row before, a fresh RustFS object, the disk line, RustFS memory under its
limit), and appends one row to `/var/lib/goat/rustfs-cutover/soak.jsonl` in
the exact shape that task writes, because `minio-retire.yml`'s retirement
gate (`object_store_soak_verdict`) reads that one file. A site must see no
gap in it whichever role wrote today's row. A run that finds today's row for
the writer already written does nothing: the verdict keeps the last row of a
day, so an hourly row would let a clean hour hide a failed one.

Before the mirror has proven itself, or in the few minutes between the first
writer stopping and the site consolidating on RustFS, there is nothing yet to
compare: the run prints why and exits 0.

## What it does not do

It writes nothing to either store, and never deletes or overwrites an object
(`audit_store_diff.py`'s own rule). It carries no credential: every store
read goes through the store's own `docker compose run --rm --entrypoint mc
mc-init` service, the same way `rustfs-cutover.yml` reads the stores.

## When it runs, and when it does not

Installed only when the site is in a move: `audit_subscriber_mirror_store` is
defined (round 1's declaration, before the first cutover record exists), or a
cutover record already exists on the host. A site that has never opted in,
and a site that has finished retiring MinIO, both get the timer removed
(`tasks/absent.yml`) instead of a timer with nothing to compare.
`days.jsonl` and `soak.jsonl` are never deleted by this role: they are the
evidence other gates read.

## Exit codes

`0` on a clean row, or when there was nothing yet to do. `1` when a row was
written and it is not clean, or the run could not complete. The systemd unit
treats only `0` as success, so a day that is not clean fails the unit and
shows as a failed service on the host, the same convention
`rustfs-cutover.yml --tags soak` uses; the row in the ledger carries the
detail.

## Usage

This role is wired into `ops/ansible/object-store.yml`, between the
`object-store-probe` role and the writer deploy, and converges with the rest
of the storage surface on every round:

```
cd ops/ansible
ansible-playbook object-store.yml -e target=<site>_hosts
```

It is not meant to be run as a playbook of its own; there is no standalone
`object-store-compare.yml` because the timer's presence follows the same
round as every other consumer in the move.
