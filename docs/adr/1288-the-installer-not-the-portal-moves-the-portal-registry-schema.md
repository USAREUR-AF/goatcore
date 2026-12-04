# ADR 1288 — The installer, not the running portal, moves the portal registry's schema

| Field | Value |
|---|---|
| Status | Proposed. Built in the pull request that adds this record: `goat-zenoh-portal install-sql`, `registry.Open` and `registry.MigrateAndOpen` in `ops/goat-zenoh-portal`, and `tasks/schema.yml` with `files/registry-schema.sh` in the `goat-zenoh-portal-store` role |
| Date | 2026-12-04 |
| Repo scope | goat core |
| Amends | [ADR 1165](1165-island-mode-multi-writer-every-site-admits.md) D2 (who applies step B's versioned migrations) |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 1285](1285-a-sites-name-for-the-hub-is-kept-in-a-table-only-the-installer-writes.md); [`island-mode-multi-writer.md`](../design/island-mode-multi-writer.md) §5.2; [`portal-postgres-cutover.md`](../operations/portal-postgres-cutover.md) |

## TL;DR (for a layperson)

The portal keeps its records in a Postgres database. Until now the portal changed the shape of that database itself each time it started, so the account it logs in with could also change tables and functions. From now on the deployment tool sets up and changes the database's shape, under a role that cannot log in, and the portal's own account can only read and write rows. A portal that finds the database older than it expects stops and says which deployment step to run. If the rules were the other way round, anything able to use the portal's account could change how the registry behaves for every later reader.

## Context

ADR 1165 D2 moves the portal registry to Postgres (step A) and then reshapes it under a versioned migration table (step B). As built, the running portal applied those migrations at start, so its database login owned the database, the `public` schema and every table and function the migrations made. A login that owns a table can add triggers, rules, policies and column defaults to it and replace the bodies of the functions it owns; the next migration, and every reader of those objects, then runs what the login left there.

The portal role already runs `goat-zenoh-portal-store` before it renders or starts the portal, on every deploy, and that role reaches the database container over its local socket with no stored password.

## Decision

- **The schema belongs to a role that cannot log in.** `portal_db_owner` (default `portal_registry_owner`) is created `NOLOGIN` with no members, owns the registry database, its `public` schema and every object the migrations make. The portal's login (`portal_db_user`) holds `CONNECT`, `USAGE` on `public`, `SELECT`, `INSERT`, `UPDATE` and `DELETE` on the tables (`SELECT` only on `schema_migrations`), `USAGE` on the sequences and `EXECUTE` on the functions that are not trigger functions. It holds no `CREATE` on the database or any schema.
- **The installer applies the migrations.** `goat-zenoh-portal install-sql --owner <role> --login <login>` prints the build's install script: every migration not yet recorded, each in its own transaction under the migration lock, run as the owner role, then the grants above. It reads no database and holds no secret. `tasks/schema.yml` runs it on every Postgres deploy through `docker exec ... psql` over the local socket, with `search_path` fixed to `pg_catalog, pg_temp` for the session, and records the hub (ADR 1285's table). A second run changes nothing.
- **The running portal changes no schema.** `registry.Open` reads the schema version and refuses a database older than the build with `X-PORTAL-001`, naming both versions and the `goat-zenoh-portal-store` role. `registry.MigrateAndOpen` keeps the old behaviour for tests, the partition harness and nothing else.
- **A database the login owns is copied, not handed over.** When the registry database is owned by anyone but the owner role, `registry-schema.sh` makes `<db>_next` owned by the owner role, installs the build's schema there, checks every table of the old database against it by name, column position and type, stops the portal, copies the rows with `pg_dump --data-only`, compares row counts table by table, and renames: the old database becomes `<db>_before_installer_<UTC time>` with connections off, and `<db>_next` becomes `<db>`. Nothing the login made other than rows is carried. A table the build's schema does not have, a column whose type differs, or an old database whose schema is older than the build's fails the deploy before the portal is stopped, naming it. A failure after the stop leaves the old database serving and no `<db>_next`, and starts the portal again. The kept database is removed only when `portal_registry_remove_kept` names it exactly.
- **The store role runs before the portal.** Every play that names both roles runs `goat-zenoh-portal-store` first; `ops/ci/check-portal-store-before-portal.py` refuses one that does not.

## Alternatives considered

**Keep migrating at portal start.** Simplest, and every existing deploy works unchanged. Rejected: the login must then own the objects it migrates, which is the problem.

**Hand the old database's objects to the owner role in place** (`REASSIGN OWNED`, then `ALTER DATABASE ... OWNER`). One statement and no copy. Rejected: it hands the owner role everything the login made, triggers, rules, policies, defaults, extra functions and changed function bodies included, and later migrations run as that role.

**Bring an older login-owned database to the build's schema during the copy.** Saves the operator one deploy of the previous portal. Rejected: the migrations would run either as the login in a session that began as the bootstrap role, which a function the login made can leave, or in a session of the login's own that needs its password stored for the installer. The deploy refuses instead and says which portal version to run once.

## Consequences

**Positive.** The portal's login cannot change the registry's tables or functions, and a deploy states the schema the database is at. A registry database the login owned is replaced by a clean install carrying only its rows.

**Negative.** A portal upgrade now needs the store role to run first; a portal started by hand against an older database stops with `X-PORTAL-001`. Moving a login-owned database stops the portal for the time the copy takes (the registry is small) and leaves a kept database for the operator to remove. A login-owned database older than the build cannot move until the previous portal has run once against it.

## Assessor view (SCA-R)

Least privilege (AC-6) and configuration change control (CM-3, CM-5): the account a running service uses holds data rights only, and schema change is a deployment action by a role that cannot authenticate. The change to existing databases is a copy with row-count verification (SI-7) and the previous database is kept until the operator removes it by name (CP-9). No waiver.

## Trigger conditions for revisit

- The registry database is replicated before every site has been moved, so a copy-and-rename would have to run under Spock.
- A later schema change cannot be written as SQL run by the owner role (for example a change that needs the running portal's code).
