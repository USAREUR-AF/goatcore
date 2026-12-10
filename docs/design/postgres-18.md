# PostgreSQL 18 for postgres-spock

| Field | Value |
|---|---|
| Status | **Image and its CI built; the upgrade designed, not built.** The Dockerfile builds the 18 image (`PG_MAJOR=18`), measured on one local amd64 build (section 6, B1). The workflow builds, tests and publishes it beside 16 (B2). The paths in the roles and the per-site upgrade are designed, not built. Every goatnet runs PostgreSQL 16.15 with Spock 5 today. |
| Decided by | [ADR 1325](../adr/INDEX.md) decision 4: the server end of the database hop's hybrid key exchange needs PostgreSQL 18, and the move is its own change with its own migration across every Spock member |
| Companions | [`postgres-os-refresh.md`](postgres-os-refresh.md) (how the image's packages are pinned), [`pgbackrest.md`](pgbackrest.md), [`spock-mesh-peering.md`](spock-mesh-peering.md), [`island-mode-multi-writer.md`](island-mode-multi-writer.md) |
| Audience | Whoever builds the image or the upgrade step, and whoever runs the upgrade on a goatnet |

## 1. What changes, and why

PostgreSQL 16 sets the server's TLS key exchange from `ssl_ecdh_curve`, one classical curve, so a
client that offers the hybrid group SecP256r1MLKEM768 ends on P-256. PostgreSQL 18 replaces that
setting with `ssl_groups`, a list, and the server then negotiates the hybrid group. Every site's
`postgres-a` moves to PostgreSQL 18, one site at a time, while the Spock mesh keeps replicating.

The move keeps everything else: Spock 5 (5.0.15, the same release the PostgreSQL 16 image carries),
the same extensions, pgEdge's minimal image as the base, the same signed-package pinning, and the
same data model.

## 2. The image

**Plain:** a second image, `postgres-spock` on PostgreSQL 18, is built from the same Dockerfile and
published beside the 16 image; a goatnet switches by its pin, site by site.

**Detail.**

| Part | PostgreSQL 16 today | PostgreSQL 18 |
|---|---|---|
| Base | `ghcr.io/pgedge/pgedge-postgres:16-spock5-minimal` by digest | `ghcr.io/pgedge/pgedge-postgres:18.7-spock5.0.15-minimal-1`, index `sha256:0084071c1be4617dc07df3080ea25e4a9b9c89b665ceb81a1bcbe17ca4238713` (linux/amd64, linux/arm64) |
| OpenSSL | system `libssl.so.3`, 3.5.5 | system `libssl.so.3`, 3.5.9 (measured in the base's layers): the default provider has ML-KEM and the hybrid groups |
| Contrib (`pg_trgm`, `btree_gin`) | `pgedge-postgresql16-contrib` from the `contrib-cache` stage (`ops/postgres/spock/Dockerfile`): the signed RPM taken from a pinned image, its header signature checked against pgEdge's key, `rpm -V`, rebuilt reproducibly | `pgedge-postgresql18-contrib`, by the same stage, taken from pgEdge's own `18.7-spock5.0.15-standard-1` image (index `sha256:5f9247a8016b7bb618a4602483ce9f8a50229af9583693efcb235fc53b8c4b25`), which has it installed. The minimal base does not ship it, and `dnf.pgedge.com` does not answer |
| pgBackRest | 2.60.1 | 2.60.1 (pgBackRest added PostgreSQL 18 in 2.55.0). Measured on the 18 image: `stanza-create`, a full backup with WAL archiving, and a restore that started and returned the backed-up rows |
| OS fixes | Rocky Linux 9.8's, by exact version ([`postgres-os-refresh.md`](postgres-os-refresh.md)) | Rocky Linux 9.9's, by exact version: the 18 base is on 9.9 |
| Binaries and data | `/usr/pgsql-16`, `/var/lib/pgsql/16/data` | `/usr/pgsql-18`, `/var/lib/pgsql/18/data` |

The Dockerfile takes the major version as one build argument (`PG_MAJOR`, 16 or 18) that selects
the base digest, the contrib package name and its header pins, and the paths. The 16 image keeps
building unchanged until no goatnet pins it.

## 3. Configuration

**Plain:** two settings differ between the majors; every other setting carries over.

**Detail.**

- `ssl_groups = 'SecP256r1MLKEM768:prime256v1:secp384r1'` on PostgreSQL 18, written with the
  server's other TLS settings (`ssl = on`, the certificate and key from `/svid`) when the site's
  `postgres_tls` switch (`ops/ansible/tasks/postgres-a-tls.yml`) is on or required. PostgreSQL 18
  renamed `ssl_ecdh_curve` to `ssl_groups` and still reads the old name; the 18 image writes only
  `ssl_groups`.
- `output_plugin_libraries = 'spock_output'` stays: PostgreSQL 18.6 and later, like 16.15, require
  every logical decoding output plugin to be named there (`ops/postgres/spock/conf/postgresql.conf:80`).
- `shared_preload_libraries = 'spock'` and the replication settings are unchanged.

## 4. What names the major version

**Plain:** every path and image that names PostgreSQL 16 takes the major from one variable, so a
site on 18 and a site on 16 run from the same roles.

**Detail.** One group variable, `postgres_major` (16 or 18), feeds:

| Place | Today |
|---|---|
| `postgres_container_data_path` | `ops/ansible/roles/postgres-streaming-replication/defaults/main.yml:157` |
| `pgbackrest_pg1_path` | `ops/ansible/roles/pgbackrest/defaults/main.yml:31` |
| `postgres_encoding_migrate_pgdata` | `ops/ansible/roles/postgres-encoding-migrate/defaults/main.yml:59` |
| the promote command in the failover script | `ops/ansible/roles/keepalived-mgmt/templates/keepalived-mgmt-notify-master.sh.j2:21` |
| `postgres_basebackup_client_image` (its major must match the server's) | `ops/ansible/roles/postgres-streaming-replication/defaults/main.yml:28`, a digest-pinned `postgres:18-alpine` beside the 16 one |
| the image's own tests | `ops/postgres/spock/tests/local-ident/run.sh`, `tests/contrib-provenance/run.sh`, `ops/ansible/roles/postgres-spock-image/tests/run.sh` |

The pin a site deploys stays `postgres_spock_image` in `ops/pins/fleet-pins.yaml`; a site on 18
pins the 18 image and sets `postgres_major: 18` in the same reviewed change.

## 5. The per-site upgrade

**Plain:** each site's database is upgraded in place with `pg_upgrade`, one site at a time, while
the other sites keep running and replicating; pgEdge documents this procedure for Spock, and goat's
upgrade step runs it.

**Detail.** The procedure follows pgEdge's rolling upgrade
([`docs/modify/pg_upgrade_rolling_tutorial.md`](https://github.com/pgEdge/spock/blob/main/docs/modify/pg_upgrade_rolling_tutorial.md)
in `pgEdge/spock`), applied to a goat site, which has one `postgres-a` primary, at most one
streaming standby behind keepalived, and pgBackRest. For a site `S`:

1. **Preconditions.** DDL replication is off for the window. Every other site has applied
   everything `S` committed (each logical slot on `S` confirmed past `S`'s current LSN). A
   pgBackRest backup of `S` completes. `max_slot_wal_keep_size` on the other sites covers the
   window, since their slots for `S` hold WAL while `S` is down.
2. **Record `S`'s replication origins** (`spock.subscription` joined with
   `pg_replication_origin_status`): `pg_upgrade` does not carry them over.
3. **Stop applying at `S`.** Disable `S`'s own subscriptions, and drop every other site's
   subscription to `S` (its slot on `S` goes with it).
4. **Upgrade.** Stop `postgres-a`. `initdb` a PostgreSQL 18 data directory with the old cluster's
   encoding, locale and checksum setting; `pg_upgrade --check`, then `pg_upgrade --link` from the
   16 to the 18 directory in the same volume. Start `postgres-a` from the 18 image.
5. **Standby.** A standby cannot follow a major-version change: rebuild it from the upgraded
   primary with `pg_basebackup` (the 18 client image), then confirm it streams.
6. **Rejoin.** Restore `S`'s replication origins from step 2, recreate every other site's
   subscription to `S` from the recorded position, and re-enable `S`'s own subscriptions. Confirm
   every subscription replicates and the sites agree (`spock-drift-watch`).
7. **Backups.** pgBackRest's stanza is upgraded (`stanza-upgrade`) and a full backup taken on 18.

Mixed majors are a supported state during the rollout: pgEdge's procedure runs one node at a time
while the others stay on the old major, and Spock replicates between them. A goatnet is done when
every site pins the 18 image.

The step is a goatbuilder verb in the shape of `goatbuilder migrate admin-stores` (one site at a
time, stopping at the first site that fails with its rollback printed): `goatbuilder migrate
postgres-18 <env> [--site <site>] [--dry-run]`. Its rollback depends on how far the site got.
Until step 4 starts the PostgreSQL 18 server, the old cluster is intact: `pg_upgrade --link`
renames its `global/pg_control` to `pg_control.old`, and renaming it back lets the 16 image start on
it. Once the 18 server has started, the hard-linked old directory is no longer safe to start, and the
rollback is a restore of the step-1 backup.

## 6. Order of work

| Step | What | Status |
|---|---|---|
| A | This design | written |
| B1 | The Dockerfile builds 18 beside 16 (`PG_MAJOR`): the base, contrib from pgEdge's standard image by the signed-RPM stage, Rocky 9.9's OS fixes; the image tests read the major | built. Measured on one local amd64 build: 16's RUN layers have the same digests as main's; 18 builds reproducibly (two builds without cache, every layer equal); on 18 the smoke checks, `local-ident`, `spire-peer`, `contrib-provenance`, two-instance Spock replication, pgBackRest backup and restore, and SecP256r1MLKEM768 negotiated with `ssl_groups` set pass. The arm64 contrib RPM pin is the digest CI's first arm64 build of 18 printed; that run's amd64 build matched the local x86_64 pin |
| B2 | `.github/workflows/postgres-spock.yml` builds, tests and publishes the 18 image beside 16 on both architectures: `smoke-test` runs once per major, `reproducible` builds 18 twice, `revocation-rollout` checks 18's contrib provenance, `build` publishes 18 under the same tags with the suffix `-pg18` and `attest` signs its provenance. `tests/ssl-groups/run.sh` checks the hybrid group on 18 (it fails on 16, which has no `ssl_groups`). `.github/workflows/partition-harness.yml` runs every scenario on 18 when dispatched with `pg_major: 18` | built |
| C | `postgres_major` through the roles, `goatbuilder migrate postgres-18`, measured on the VM tier across two sites | designed, not built |
