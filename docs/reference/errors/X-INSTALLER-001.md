# X-INSTALLER-001: the site installer's box file is missing or wrong

Generated from `ops/errors/catalog.yaml` by `ops/ci/check-error-catalog.py --write`; do not edit here. `X-INSTALLER-001` is an error of `site-installer` that goat and goatbuilder carry and interpret. The same text offline: `goat explain X-INSTALLER-001` or `goatbuilder explain X-INSTALLER-001`.

## What it means

the site installer reads every value about a site (the LAN interface, its address, the operators' public keys, each machine's MAC and hostname) from a box file mounted at run time; that file is absent, or a field in it is missing or malformed, and the message names each one.

## Why it happens

- the container was started without the box file mounted at /config/site-installer.yaml
- a field is missing or malformed (each is named in the message)
- the authorized keys file is not mounted, is empty, or holds a private key

## What to do

One line per step or alternative:

```text
docker run ... -v <box file>:/config/site-installer.yaml:ro -v <keys>:/config/authorized_keys:ro ...
start from ops/bootstrap/site-installer/site-installer.example.yaml
```

## Read more

- [`ops/bootstrap/site-installer/README.md`](../../../ops/bootstrap/site-installer/README.md)
- [Every error code](../errors.md)
- [How errors are interpreted](../../design/error-interpretation.md)
