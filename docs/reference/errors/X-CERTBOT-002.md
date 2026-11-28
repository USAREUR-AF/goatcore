# X-CERTBOT-002: a relay's renewal proof did not finish

Generated from `ops/errors/catalog.yaml` by `ops/ci/check-error-catalog.py --write`; do not edit here. `X-CERTBOT-002` is an error of `certbot` that goat and goatbuilder carry and interpret. The same text offline: `goat explain X-CERTBOT-002` or `goatbuilder explain X-CERTBOT-002`.

## What it means

the join of the renewal proof found no result on a relay: the unit goat-relay-renewal-proof.service was still running at the bound (relay_renewal_proof_wait_seconds, default 600), or it is not running and left no result. Whether the relay can renew its certificate is not known.

## Why it happens

- the dry run is slow (DNS propagation, a slow certificate authority) and outran the bound
- the unit was stopped, or the relay restarted, before the dry run wrote its result
- the relay play that starts the proof has not run on this relay

## What to do

One line per step or alternative:

```text
read /var/lib/goat-relay-renewal-proof/log on the relay, and `journalctl -u goat-relay-renewal-proof`
run relay-server.yml again to start a new proof (a stand-up: --from 7), or the join again once the unit has finished (a stand-up: --from 12)
-e relay_renewal_proof_wait_seconds=<seconds> (a longer bound, where the dry run is known to be slow)
```

## Read more

- [`ops/ansible/tasks/relay-renewal-proof-check.yml`](../../../ops/ansible/tasks/relay-renewal-proof-check.yml)
- [Every error code](../errors.md)
- [How errors are interpreted](../../design/error-interpretation.md)
