---
heading: For someone deploying
title: Added: goatbuilder restore-check --kind postgres, the data-only check on a pg_dump archive
---

`goatbuilder restore-check <archive> --kind postgres` checks a Postgres restore before an eviction rebuild loads it (ADR 1319 decision 9). The archive must be a `pg_dump` custom-format file or directory-format dump; a plain SQL dump is refused. It is listed with `pg_restore --list`, and every entry that is not a table, its rows or its shape is refused (functions, triggers, grants, extensions, views and the like), as is every row of an identity table (Kratos, NetBird, Hydra and the portal registry), with GB-674. Checking a pgBackRest backup is designed, not built. Design: `docs/design/phoenix-restore-check.md` §3.
