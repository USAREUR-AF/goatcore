# X-DECOYTUNE-002: the tuning harness refused a target, or a range machine reached outside the range

Generated from `ops/errors/catalog.yaml` by `ops/ci/check-error-catalog.py --write`; do not edit here. `X-DECOYTUNE-002` is an error of `decoy_tune.py` that goat and goatbuilder carry and interpret. The same text offline: `goat explain X-DECOYTUNE-002` or `goatbuilder explain X-DECOYTUNE-002`.

## What it means

The harness attacks only the range it builds and removes (ADR 1342 decision 1). Either the campaign file names something to attack (a target, an address or a list of hosts), or a machine of the range connected to an address outside it during the route-out proof. No provider was called.

## Why it happens

- the campaign file has a target, address, addresses or hosts field
- the range's network forwards to the outside: the isolated network or the host's forward-drop rule is missing

## What to do

One line per step or alternative:

```text
remove the field the message names; the range is described by campaign.range alone
rebuild the range on an isolated network and check the host's forward-drop rule before the next campaign
```

## Read more

- [`docs/design/deception-tuning-harness.md`](../../../docs/design/deception-tuning-harness.md)
- [Every error code](../errors.md)
- [How errors are interpreted](../../design/error-interpretation.md)
