# pg-change-journal

A compacted change journal for PostgreSQL logical replication: a site that was
disconnected for longer than its replication slot could hold catches up from
the latest version of each changed row, with its original commit time and
origin, instead of being copied again from scratch.

This repository is a mirror. The component is developed in the goatcore
repository, under `ops/postgres/change-journal/`, and its decision record is
goatcore's ADR 1290.

## Branches

| Branch | Holds | Updated by |
|---|---|---|
| `goatcore-history` | The component's code and its full history, split from goatcore's `ops/postgres/change-journal/` | `.github/workflows/mirror-from-goatcore.yml`, hourly and on demand |
| `main` | This file and the workflow that keeps `goatcore-history` current | A person, through a pull request |

`main` does not carry the code. The organisation's rules admit a change to a
default branch only through a pull request whose required checks have passed,
and a workflow cannot open such a pull request with its own token. The code
therefore lives on `goatcore-history`, which no rule covers.

## Changing the workflow

The workflow that runs is the copy on this repository's `main`. Its source is
`ops/postgres/change-journal/.github/workflows/mirror-from-goatcore.yml` in
goatcore. To change it, change it in goatcore first, then open a pull request
here that copies the new file onto `main`.

## Publishing

Publishing replaces `main`'s content with `goatcore-history`'s through a pull
request, then makes the repository public. Keeping `main` current after that
needs an identity that can open pull requests here, such as a GitHub App
installed on this repository only (ADR 1290).
