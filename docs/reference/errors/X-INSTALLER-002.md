# X-INSTALLER-002: the site installer has no fetched release to serve

Generated from `ops/errors/catalog.yaml` by `ops/ci/check-error-catalog.py --write`; do not edit here. `X-INSTALLER-002` is an error of `site-installer` that goat and goatbuilder carry and interpret. The same text offline: `goat explain X-INSTALLER-002` or `goatbuilder explain X-INSTALLER-002`.

## What it means

serve and make-usb need the Ubuntu ISO with its kernel and initrd in the cache, and the image's signed boot loaders; the cache holds no verified release, or a file it names is gone.

## Why it happens

- fetch has not been run with this cache mounted
- the cache was mounted at another path, or files were removed from it

## What to do

One line per step or alternative:

```text
docker run ... -v <cache>:/cache site-installer fetch
```

## Read more

- [`ops/bootstrap/site-installer/README.md`](../../../ops/bootstrap/site-installer/README.md)
- [Every error code](../errors.md)
- [How errors are interpreted](../../design/error-interpretation.md)
