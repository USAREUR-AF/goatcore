# X-ADVANCE-001: a GitHub access action lacks deployment configuration

Generated from `ops/errors/catalog.yaml` by `ops/ci/check-error-catalog.py --write`; do not edit here. `X-ADVANCE-001` is an error of `goat-id-console` that goat and goatbuilder carry and interpret. The same text offline: `goat explain X-ADVANCE-001` or `goatbuilder explain X-ADVANCE-001`.

## What it means

Grants require one configured advance-notice repository and its restricted token. Private repository cleanup uses a separate organization and token. The console leaves cleanup open if its configuration is incomplete.

## Why it happens

- SECURITY_ADVANCE_REPO is not one owner/repository
- only one of SECURITY_ADVANCE_REPO and GITHUB_SECURITY_ADVANCE_TOKEN is set
- the notice repository belongs to an organization different from GITHUB_OFFBOARD_ORG
- GITHUB_OFFBOARD_ORG or GITHUB_OFFBOARD_TOKEN is missing or malformed

## What to do

One line per step or alternative:

```text
set both values through the deployment configuration, using a credential restricted to that repository
leave both values empty to disable optional security-notice grants
configure the organization and dedicated cleanup token, then retry from Departures
```

## Read more

- [`docs/design/identity-lifecycle-github-boundary.md`](../../../docs/design/identity-lifecycle-github-boundary.md)
- [Every error code](../errors.md)
- [How errors are interpreted](../../design/error-interpretation.md)

## Exit code

`goat-id-console` exits with 1.
