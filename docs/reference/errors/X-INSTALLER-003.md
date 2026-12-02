# X-INSTALLER-003: the Ubuntu release did not verify

Generated from `ops/errors/catalog.yaml` by `ops/ci/check-error-catalog.py --write`; do not edit here. `X-INSTALLER-003` is an error of `site-installer` that goat and goatbuilder carry and interpret. The same text offline: `goat explain X-INSTALLER-003` or `goatbuilder explain X-INSTALLER-003`.

## What it means

fetch checks the release's SHA256SUMS against its signature with the Ubuntu archive keyring, then the ISO against SHA256SUMS; one of the two did not hold, or the release lists no 24.04 live-server ISO.

## Why it happens

- the download was cut short or altered on the way
- --base-url points at a mirror that serves another release, or no signature

## What to do

One line per step or alternative:

```text
run fetch again; if it fails again, fetch from https://releases.ubuntu.com/24.04/
```

## Read more

- [`ops/bootstrap/site-installer/README.md`](../../../ops/bootstrap/site-installer/README.md)
- [Every error code](../errors.md)
- [How errors are interpreted](../../design/error-interpretation.md)
