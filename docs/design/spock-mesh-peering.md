# Spock mesh peering: subscriptions with forward_origins empty

| Field | Value |
|---|---|
| Status | **Built** (the install refusal, the metric and the alert); **measured** by a three-site Docker test and a promtool test; not yet measured on a deployment |
| Roles | [`spock-mesh-peering`](../../ops/ansible/roles/spock-mesh-peering/README.md), [`ory-narrow-repset`](../../ops/ansible/roles/ory-narrow-repset/README.md), [`spock-forward-origins-check`](../../ops/ansible/roles/spock-forward-origins-check/README.md) |
| Error | GB-351, GB-441 |
| Alert | `SpockSubscriptionForwardOriginsSet` |

## The rule

`spock-mesh-peering` wires every pair of sites in a goatnet with two Spock subscriptions, one
each way. `ory-narrow-repset` does the same for the Ory databases. Every subscription is created
with `forward_origins` empty: a site applies the changes its provider made, and does not pass on
changes that the provider received from a third site.

A subscription with forward_origins set in a mesh replicates in a loop. With `forward_origins`
set to `'{all}'` on three or more sites, site A applies B's change and passes it to C, C passes it
back to B, and so on, without end. Every subscription still reads `replicating`, and
`spock.exception_log` stays empty. `SpockSubscriptionNotReplicating` and
`SpockApplyExceptionLogged` therefore stay silent while the loop runs. A full mesh needs no
forwarding, because every site already subscribes to every other site directly.

So the install refuses it, and an alert fires if a subscription has it set.

## The install refuses it

The playbooks that run the two roles (`ops/ansible/site-bootstrap.yml` Phase 7B and 7D, and
`ops/ansible/spock-mesh-wire.yml`) first run `spock-forward-origins-check`, under the same
conditions. It stops the run with GB-351:

1. when `spock_mesh_forward_origins` or `ory_spock_forward_origins` is anything other than `[]`
   or `['none']`;
2. when any subscription, in any database, on this host's Postgres or on a peer's, has
   `spock.subscription.sub_forward_origins` set (anything but empty or `none`). The message
   names each one as `<host> <database>.<subscription>`.

The second check catches a subscription made by hand, or one made before this check existed. The
roles create subscriptions only `IF NOT EXISTS`, so they would otherwise leave it as it is. The
fix is to drop the subscription and run the playbook again; the role then creates it with
`forward_origins` empty.

A peer that does not answer over SSH is not read, and the run goes on: a site can be added
while another site is down. The role prints one `goatbuilder-owed:` line for each such peer,
naming it and the play that reads it once it is back (`spock-mesh-wire.yml --limit <this host>`);
goatbuilder keeps that line in the run record and prints it when the run ends. When this host
itself does not answer, the check still stops the run with GB-351.

The wiring itself goes on the same way. `spock-mesh-peering` and `ory-narrow-repset` reach every
peer they wire, so the playbooks that apply them (`site-bootstrap.yml` Phase 7B and
`spock-mesh-wire.yml`) first ask each peer of the role's own inventory walk over SSH
([`tasks/spock-peers-owed.yml`](../../ops/ansible/tasks/spock-peers-owed.yml)). When one does not
answer, the rest of that run wires only the peers that did: `spock_mesh_topology` and
`ory_spock_topology` become `explicit`, and their peer lists lose each peer that did not answer.
Each such peer is named on a `goatbuilder-owed:` line with the three runs that wire it once it is
back: the peer-side mirror on it, this site's `spock-mesh-wire.yml`, and `spock-drift-watch.yml` on
both. When every peer answers, nothing changes. A joiner none of whose peers answers is refused, as
it would wire nothing.

goatbuilder's joiner steps also run `spock-mesh-wire.yml` and `spock-drift-watch.yml` on each peer
the joiner names besides its founder. Those steps pass `spock_peer_owed_if_down`, so on a peer that
does not answer they print a `goatbuilder-owed:` line and end for that host
([`tasks/spock-peer-owed-if-down.yml`](../../ops/ansible/tasks/spock-peer-owed-if-down.yml)). The
founder's steps and the joining site's own steps do not pass it, and still fail when their host
does not answer.

During a run that leaves a peer out, the role writes `spock_mesh_expected_subscriptions` for the
peers it wired, so `SpockMeshSubscriptionsMissing` does not count the owed peer until the wiring
runs again.

The catalog is read by `files/spock-forward-origins.sh`, through
`docker exec -u postgres <container> psql` over the local socket, so no password is passed or
printed.

## Ory schema-readiness preflight

Before `ory-narrow-repset` changes either Ory database, its built preflight inspects both configured
Kratos and Hydra containers on every attempt. A container is ready only when Docker reports its
state as exactly `running` and its guarded health status as exactly `healthy`. An `exited`, `paused`,
`restarting`, or other non-running container, a healthcheck in `starting` or `unhealthy`, no
healthcheck, a missing container, or another inspection error keeps
the attempt failed. Exhaustion reports every failing container, its observed state, and, for an
inspection error, Docker's exit status and stderr. The inspection is read-only and retains the
role's existing retry count and five-second delay.

## An alert fires if a subscription has it set

The Phase 7B task also installs `spock-forward-origins.timer` on the host. Every minute it runs
the same script, which writes `spock_subscription_forward_origins{datname,subscription_name}`
to node-exporter's textfile directory: 1 when the subscription has forward_origins set, else 0. The
file is written to a temp file and then moved into place. The mgmt host's Prometheus scrapes the
local node-exporter and the peer's, and loads every file in `monitoring/rules/`.

| Alert | Severity | Fires when | Status |
|---|---|---|---|
| `SpockSubscriptionForwardOriginsSet` | critical | `spock_subscription_forward_origins == 1` for 2m, one series per database and subscription | built ([`rules/spock-forward-origins.yml`](../../ops/compose/mgmt-host/monitoring/rules/spock-forward-origins.yml)); measured by its promtool test ([`tests/spock-forward-origins.test.yml`](../../ops/compose/mgmt-host/monitoring/tests/spock-forward-origins.test.yml)) |

The alert reads only the subscription setting. It does not wait for the loop's symptoms, so it
fires while the subscription still reads `replicating`.

## A site's publisher host is its own

Each peer subscribes to a site at that site's publisher host: `spock_mesh_publisher_host`, or the host of its `signal_uri` when that is unset. A joining site whose `signal_uri` names its founder's enrolment name, and which sets no `spock_mesh_publisher_host`, advertised the founder's own host. The founder's subscription to it then pointed at the founder itself and failed, censored, after the joiner's own subscription was already made (measured in a VM founder run, join-node phase 13). `spock-mesh-peering` now refuses, with GB-441 and before it wires anything, a local publisher host that is also a peer's. The fix is to set `spock_mesh_publisher_host` to the address the other sites reach the site's Postgres at.

## The replicator password is read under the founder's name

The replicator password is one value for the whole goatnet (class `cluster` in [`newsite-secrets.sh`](../../ops/scripts/newsite-secrets.sh)). `spock-mesh-peering` and `ory-narrow-repset` read it as `<FOUNDER>_REPLICATOR_PASS` first, the founder being `join_founder_site` (the site's own id at the founder), and as the site's own `<SITE>_REPLICATOR_PASS` second. A machine that never ran a site's join holds the value only under the founder's name, and the founder-side mirror row of every later join runs from such a machine. Each role refuses, before it wires anything, when both names are empty, and names both.

## The replicator may connect to every database it wires

Each peer's subscriptions dial in as the replicator, a REPLICATION LOGIN with no database grants. A database open to PUBLIC lets it connect; `goat_admin` is closed to PUBLIC from its creation ([`01-databases.sql`](../../ops/postgres/spock/init/01-databases.sql), ADR 1296), so `spock-mesh-peering` grants the replicator CONNECT on each database it wires, at this site and at each peer, before the first subscription ([`tasks/replicator-connect.yml`](../../ops/ansible/roles/spock-mesh-peering/tasks/replicator-connect.yml)). It grants only where the login exists and lacks it, so a database open to PUBLIC is left as it is, and CONNECT is all it grants.

## How the replicator signs in to a peer

Every Spock DSN that `spock-mesh-peering` and `ory-narrow-repset` write has this form, with no password in it:

```
host=<peer> port=5432 dbname=<db> user=replicator passfile=/etc/goat/spock/replicator.pgpass require_auth=scram-sha-256
```

libpq runs inside the subscriber's Postgres container (the apply and sync workers, and `pg_dump` during an initial data sync) and reads the password from the file named by `passfile=`. `require_auth=scram-sha-256` makes it refuse a server that asks for a cleartext or MD5 password, so a listener that stands in for a peer never receives the password. Spock stores each DSN in `spock.node_interface` and prints it in its `dsn was:` log line when a connection fails. With no password in the DSN, the password is in neither place.

| Part | What |
|---|---|
| The file | host path `/etc/goat/spock/replicator.pgpass`, one line `*:*:*:replicator:<password>`, owned by the container's `postgres` uid, mode 0600. Written by [`ops/ansible/tasks/spock-replicator-passfile.yml`](../../ops/ansible/tasks/spock-replicator-passfile.yml) on this site and, for `spock-mesh-peering`, on every peer it creates subscriptions on |
| The mount | `/etc/goat/spock` is bind-mounted read-only into `postgres-a` at the same path ([`docker-compose.yml`](../../ops/compose/mgmt-host/docker-compose.yml)). It survives a container recreate and is outside PGDATA, so it is not in pgBackRest backups. A `postgres-a` created before the mount must be recreated once from the current compose file |
| Proof before change | the same task file signs in as `replicator` from the file over TCP with `require_auth=scram-sha-256`. When that fails (file missing, mount absent, password wrong), the play stops before any DSN is created or rewritten |
| DSNs already stored | [`ops/ansible/tasks/spock-dsn-passfile-heal.yml`](../../ops/ansible/tasks/spock-dsn-passfile-heal.yml) runs [`spock-dsn-passfile-heal.sql`](../../ops/ansible/files/spock-dsn-passfile-heal.sql) in each database: every `spock.node_interface` row loses `password=` and gains `passfile=` and `require_auth=`. When it changed a row, it disables and re-enables that database's subscriptions once, so the role's wait for `replicating` proves the file. Each site rewrites its own rows when the role runs there |
| Changing the password | the role writes the new value to the file on its next run; DSNs do not change |
| Drift-watch | [`spock-drift-watch`](../../ops/ansible/roles/spock-drift-watch/README.md) runs psql on the host and adds `require_auth=scram-sha-256` to every connection; the peers it derives from the Spock wiring, and any set peer that signs in as `replicator`, name the same file (`passfile`), and the play refuses a replicator peer that names a password variable. libpq 16 or later knows `require_auth`; Ubuntu 22.04's libpq 14 rejects it and ignores `PGREQUIREAUTH`, so on such a host the script runs psql in this site's Postgres container (libpq 16), which reads the file at the same path, and stops before it connects to any peer only when that psql does not answer either |
| Proof on a site | [`ops/scripts/spock-dsn-verify.sh`](../../ops/scripts/spock-dsn-verify.sh), run on the host: in every database where Spock is wired, no `spock.node_interface` DSN holds `password=` and every enabled subscription is `replicating`; the file is readable in `postgres-a` |

Not covered by this, each not built: one replicator login per site instead of one per goatnet; removing the wide `host ... replicator 0.0.0.0/0` pair from `pg_hba.conf`.

## TLS on the replicator's connections

With `spock_dsn_tls` on, every replicator connection is TLS with `sslmode=verify-full`. Within one site the replicator signs in with its SPIRE certificate and no password crosses the hop; from another site it keeps SCRAM, with channel binding, to a server it verifies against that one peer site's bundle. The switch is off by default, and with it off every DSN and `pg_hba.conf` line is as the section above describes.

A site's certificates chain to its own SPIRE CA, and `postgres-a`'s `ssl_ca_file` holds only that CA's bundle. So a certificate can authenticate only a client on the same site; a client on another site proves itself with the password, over a channel bound to a server it has verified.

| Connection | Server line, in a marked block of `postgres-a`'s `pg_hba.conf` | DSN |
|---|---|---|
| Within one site: the streaming standby's `primary_conninfo`, `ory-narrow-repset`'s own-node subscription | `hostssl replication replicator <standby>/32 cert map=spiffe`; `hostssl all replicator <compose network> cert map=spiffe` | `host=<server name> hostaddr=<ip> sslmode=verify-full sslrootcert=<svid dir>/spire-bundle.pem sslcert=<svid dir>/replicator-cert.pem sslkey=<svid dir>/replicator-key.pem passfile=... require_auth=scram-sha-256,none`; with `spock_dsn_tls_cert_only`, no `passfile` and `require_auth=none` |
| From another site: `spock-mesh-peering`'s subscriptions | `hostssl all replicator <peer>/32 scram-sha-256` and the `replication` line | `host=<peer's spock_mesh_publisher_name> hostaddr=<ip> sslmode=verify-full sslrootcert=<spock_mesh_peer_bundle_dir>/<peer site>.pem channel_binding=require passfile=... require_auth=scram-sha-256` |
| `spock-drift-watch` to each peer | a `hostssl ... scram-sha-256` line from drift-watch's host (`spock_mesh_hba_scram_lines`) | the cross-site form, from each peer's `tls_name` and `bundle_site` (`spock_drift_watch_tls`, default `spock_dsn_tls`) |

`require_auth=scram-sha-256,none` accepts the certificate login and, until the server has the certificate line, the password; it still refuses a server that asks for a cleartext password. `spock_dsn_tls_cert_only` is the client side of step 4.

| Part | What |
|---|---|
| `pg_hba.conf` and `pg_ident.conf` | kept by the shared writer ([`ops/ansible/tasks/postgres-a-hba.yml`](../../ops/ansible/tasks/postgres-a-hba.yml)) as marked blocks in the files the server reads (`SHOW hba_file`, `SHOW ident_file`); every line outside them, the image's and other roles', stays. [`tasks/pg-hba.yml`](../../ops/ansible/roles/spock-mesh-peering/tasks/pg-hba.yml) keeps the `spock-replicator` block above the first wide replicator line (`spock_mesh_hba_anchor`): the cross-site SCRAM lines, `spock_mesh_hba_scram_lines` and the compose network's `cert map=spiffe` line, with its `spiffe` ident line. `postgres-streaming-replication` keeps the standby's line in its own `streaming-standby` block. A rerun replaces each block in place; with `spock_dsn_tls` off the role takes its block out, which is the rollback. The writer checks after each reload that every block line is a loaded rule above its anchor. A `postgres-a` recreate puts back the image's `pg_hba.conf` until the next run; before step 4 the image's wide pair then still admits the replicator, and every DSN still verifies the server |
| The mapped CN | `pg_ident.conf` maps `spock_replicator_spiffe_cn` to `replicator`. The play refuses, before writing, a CN that is the first DNS name of no registration entry or of two with the same parent, of an entry whose `parent_node` is not the SPIRE server host or one of this site's `postgres-a` hosts, of any platform entry, that begins `door-admit-` or `oauth2-proxy-`, or that is `postgres-a` or any host's `postgres_tls_name` (the names on `postgres-a`'s server certificates). `roles/spire` refuses the same prefixes and names before it folds the replicator's entries in |
| The server names | a TLS DSN accepts any certificate from the server's site carrying the `host=` name, so the name must be on `postgres-a`'s certificate alone. [`ops/ansible/tasks/spock-server-name-check.yml`](../../ops/ansible/tasks/spock-server-name-check.yml) refuses, before any file or DSN changes, a name that is not `postgres-a` or a `postgres_tls_name` of that site's postgres-a hosts (its mgmt hosts with `router_role` A or B), that is a DNS name of any other registration entry or platform entry of that site, or of a `postgres-a` entry whose `parent_node` is not the SPIRE server host or one of that site's postgres-a hosts, that begins `door-admit-` or `oauth2-proxy-`, or that is `spock_replicator_spiffe_cn`, and a site with no SPIRE server. It checks each `spock_mesh_publisher_name` (`spock-mesh-peering`), `postgres-a` and each peer's name (`ory-narrow-repset`), `postgres_primary_tls_name` (`postgres-streaming-replication`, on the standby) and each drift-watch `tls_name` |
| The replicator's certificate | [`ops/ansible/vars/spock-replicator-spire-entries.yml`](../../ops/ansible/vars/spock-replicator-spire-entries.yml): one entry on the SPIRE server host and one per streaming standby, which `roles/spire` folds into `spire_registration_entries`. [`tasks/spock-replicator-svid.yml`](../../ops/ansible/tasks/spock-replicator-svid.yml) runs a spiffe-helper (`postgres-a-replicator-helper`, no network, federated bundles off) that writes the certificate, key and this site's bundle to `spock_replicator_svid_dir` (`/etc/goat/spock/svid`), the key mode 0600 for uid 26, the `postgres` user that reads it as libpq client files |
| Peer bundles | [`ops/ansible/tasks/spock-peer-bundles.yml`](../../ops/ansible/tasks/spock-peer-bundles.yml) reads each site's bundle from its SPIRE server and writes one `<site>.pem` per site under `spock_mesh_peer_bundle_dir` on every host that dials it, this site's own included for drift-watch |
| DSNs already stored | with the switch on, each known node's `spock.node_interface` row is rewritten to the canonical form and the subscriptions restarted once; with it off, only rows holding `sslmode=` are rewritten back, which is the rollback |
| Step 4 | refused by the play before any change (`spock_pg_hba_step4`, `spock_dsn_tls_cert_only`, `ory_spock_dsn_tls_cert_only`, `postgres_streaming_tls_cert_only`): after a recreate a step 4 server would accept connections without TLS until the next run, since a `postgres-a` with a SCRAM line stays on `GOAT_PG_TLS=on`. Step 4 unlocks when the postgres-spock image's entrypoint writes the mounted block into `pg_hba.conf` at every start and refuses to start without it. The play refuses `GOAT_PG_TLS=required` on a `postgres-a` with a SCRAM line, because `required` would add `clientcert` to it |
| The streaming standby's line | `postgres-streaming-replication`'s `streaming-standby` block on the primary: `host replication replicator <standby>/32 scram-sha-256` with `postgres_streaming_tls` off, `hostssl ... cert map=spiffe` with its `spiffe` ident line when on. After writing, the play checks that the running server's `pg_hba_file_rules` hold the line, without error, ahead of the first `0.0.0.0/0` replication rule ([`ops/ansible/tasks/postgres-standby-hba-live.yml`](../../ops/ansible/tasks/postgres-standby-hba-live.yml)); any change that removes the wide pair waits on the same check |
| Held peers | `spock_mesh_held_groups` (and `ory_spock_held_groups`) name inventory groups the play must not reach: it refuses, on the control node and before any change, a run that targets or delegates to one of their hosts. Such a peer keeps its present sign-in, since the play changes no line outside its own block |
| Proof on a site | `spock-dsn-verify.sh --tls`: every `node_interface` DSN has `verify-full`, a bundle, and channel binding or a client certificate; every replicator TCP session is on TLS; the server's rules hold a `hostssl` replicator rule ahead of the wide line and a `spiffe` map to the replicator, with no line in error (so it fails while the block is gone after a recreate); each streaming standby (every physical replication session, and `SPOCK_STANDBY_ADDRS`) has its live certificate line. `SPOCK_HELD_NODES` and `SPOCK_HELD_ADDRS` skip held peers |
| Peer bundle watch | the copied bundles go stale when a peer site's CA rotates. `spock-peer-tls-watch.sh` ([`roles/spock-drift-watch`](../../ops/ansible/roles/spock-drift-watch/README.md)) runs on a timer: a verify-full handshake to each peer against its bundle file, and the days left on each CA, as node_exporter metrics. `SpockPeerTLSUnverified`, `SpockPeerBundleCAExpiring` (newest CA under 30 days) and `SpockPeerTLSWatchStale` alert on them |

## Who may call Spock's functions

Spock's functions change replication itself: they create and drop nodes, subscriptions and
replication sets, and queue statements for every subscriber. So only the replicator calls them,
and only the few a subscriber needs on its provider.

| Login | Spock functions it may call | Spock tables it may read |
|---|---|---|
| PUBLIC (every login) | none | none |
| The replicator (`spock-mesh-peering`, `ory-narrow-repset`) | `spock.node_info()`, `spock.repset_show_table(regclass, text[])`, `spock.table_data_filtered(anyelement, regclass, text[])`, `spock.pause_apply_workers()`, `spock.resume_apply_workers()`; no `replicate_ddl` | all, in schema `spock` |
| The monitoring login (postgres-exporter) | none | `spock.subscription`, `spock.local_node`, `spock.local_sync_status`, `spock.resolutions`, `spock.exception_log` |

The list is `spock_mesh_replicator_routines` in `spock-mesh-peering`'s defaults and
`ory_spock_replicator_routines` in `ory-narrow-repset`'s; a test keeps the two equal. It is the set
a subscriber with no other EXECUTE needs to create its subscription and replicate, found in the
two-site Docker test. Both roles revoke EXECUTE on every Spock routine from PUBLIC and the
replicator and grant the list, in one transaction, on every pass: PostgreSQL gives PUBLIC EXECUTE
on every new function, so a routine a Spock upgrade adds loses it at the next converge. The image's
init script revokes PUBLIC's EXECUTE where it creates the extension. The exporter reads a
subscription's status from the tables above and `pg_stat_activity`, as `spock.sub_show_status()`
computes it, so it needs no EXECUTE.

The replicator also logs in from fewer places in the design: `pg_hba.conf` admits it from each
peer site's address, the site's own address, and its streaming standby's, in place of any
address. That is designed, not built.

## Status

| Part | Status |
|---|---|
| Subscriptions created with `forward_origins` empty by both roles | built |
| Ory containers are both running and exactly healthy before repset work | built; measured by the production-task fixture in [`test-container-health.py`](../../ops/ansible/roles/ory-narrow-repset/tests/test-container-health.py) against a stand-in Docker CLI and by a focused local Docker Engine 29.1.3 check with disposable synthetic containers; not measured on a deployment |
| Install refusal of a non-empty setting, and of an existing subscription with forward_origins set (GB-351) | built; measured by [`test_three_sites.py`](../../ops/postgres/spock/tests/forward-origins/test_three_sites.py) (three postgres-spock sites in a full mesh, CI `postgres-spock.yml` job `forward-origins`): with `'{all}'` the role refuses and names all six subscriptions, and with `forward_origins` empty it passes |
| A peer that does not answer is named as owed and the check goes on; this host not answering still stops it | built; measured by [`tests/unreachable-peer/run.sh`](../../ops/ansible/roles/spock-forward-origins-check/tests/unreachable-peer/run.sh), the role's own tasks with `ansible-playbook` against a peer at a documentation address and a stand-in Docker CLI (CI `ansible-syntax-check.yml`); not measured on a deployment |
| The wiring goes on while a peer is down: a peer that does not answer is left out of both roles for the run and named as owed; a peer's mirror and drift-watch steps end as owed; a joiner with no peer answering is refused | built; tested by [`test_spock_wiring_peer_down.py`](../../tests/test_spock_wiring_peer_down.py), which runs the tasks `spock-mesh-wire.yml`, `site-bootstrap.yml` Phase 7B and `spock-drift-watch.yml` run before their roles, then the role's own peer walk, with `ansible-playbook` against a peer at a documentation address; not measured on a deployment |
| `spock_mesh_expected_subscriptions` counting an owed peer, so the alert names it until it is wired | designed, not built |
| A warning before the Spock wiring naming listed peers that are down | built: join-node's phase 0, for a joining core, runs [`spock-peers-answer.yml`](../../ops/ansible/spock-peers-answer.yml), which pings each peer the forward-origins check would read (the role's own `tasks/peers.yml`) and prints a `goatbuilder-warning:` line for each that does not answer, shown at the normal output level; it never fails the run. Measured by [`tests/peers-answer/run.sh`](../../ops/ansible/roles/spock-forward-origins-check/tests/peers-answer/run.sh) against a peer at a documentation address (CI `ansible-syntax-check.yml`) and by `joinnode` and `runner` unit tests; not measured on a deployment |
| `spock_subscription_forward_origins` from the timer's script | built; measured against real Spock by the same test (1 for every subscription with `'{all}'`, 0 with it empty) |
| `SpockSubscriptionForwardOriginsSet` | built; measured by promtool |
| The timer running on a deployed mgmt host | built, not measured on a deployment |
| Refusal of a local publisher host that is also a peer's (GB-441) | built; tested by [`test_spock_mesh_publisher_host_not_shared.py`](../../tests/test_spock_mesh_publisher_host_not_shared.py), which runs the role's own tasks with `ansible-playbook`; not measured on a deployment |
| The replicator password read under the founder's name first, the site's own second, in both roles | built; tested by [`test_replicator_password_reads_the_founders_name.py`](../../tests/test_replicator_password_reads_the_founders_name.py), which runs each role's own resolve and refuse tasks with `ansible-playbook`; not measured on a deployment |
| The replicator may connect to each database it wires, at this site and each peer, before the first subscription (`goat_admin` is closed to PUBLIC) | built; tested by [`test_spock_mesh_replicator_connect.py`](../../tests/test_spock_mesh_replicator_connect.py), which runs the role's own task file with `ansible-playbook` against `postgres:16`; not measured on a deployment |
| Spock DSNs with no password: `passfile=` and `require_auth=scram-sha-256` in every DSN both roles write, and `require_auth` on every drift-watch connection; the password file written and proved before any DSN changes; stored DSNs rewritten and subscriptions restarted once | built; measured on two postgres-spock sites by [`dsn-passfile/run.sh`](../../ops/postgres/spock/tests/dsn-passfile/run.sh), which runs the shared tasks with `ansible-playbook` (stored DSNs rewritten, rows flow both ways after the restart, a new subscription with initial data sync works from the file, a cleartext-password provider is refused, the password is in no line of either site's or the cleartext provider's container log over the container's whole life (the fixture writes it without logging; each log is read to a file, searched for the password as written and as a DSN quotes it, and deleted; every line holding either is printed with the password masked and fails the run, as does a log that cannot be read; a control container whose log holds both forms proves the check finds each), the play stops before any change when the file does not sign in or the mount is absent, and `spock-dsn-verify.sh` passes on both sites and fails on a DSN that holds a password; drift-watch compares both sites signed in from the file, is refused by the cleartext provider before sending the password, compares through the Postgres container's psql when the host's libpq lacks `require_auth`, and stops when that container is absent too); the roles' DSNs by [`test_roles.py`](../../ops/postgres/spock/tests/dsn-passfile/test_roles.py); not measured on a deployment |
| An alert on the loop's apply rate, as a second signal | not built |
| Demonstrating the loop itself in CI | not built: the test writes no rows, so no loop runs in CI |
| `spock_mesh_expected_subscriptions{datname}` written to node-exporter's textfile directory by this role and `ory-narrow-repset`, one per declared peer site for each database each wires; `SpockMeshSubscriptionsMissing` fires when fewer replicate, including a subscription that never started | built; measured on a five-site Docker mesh and by promtool; the files by `roles/spock-mesh-peering/tests/test-expected-metrics.sh` |
| Room for the mesh's slots: 64 replication slots and 64 WAL senders per site in the postgres-spock image (#2292), one per other site for each replicated database and one for a streaming standby ([`ops/postgres/spock/README.md`](../../ops/postgres/spock/README.md), "Slot and sender capacity"); takes effect at a Postgres restart, a pair's standby first | built; not measured on a deployment |
| Room for the mesh's background workers: `max_worker_processes` 96 (#2292), for D × N + 3 Spock and replication workers at D replicated databases and N sites, and 8 parallel workers (same section) | built; measured in a Docker mesh of three, four and five sites (12, 15 and 18 workers; 16 held four sites), and with 48 at five and eleven sites (18 and 36 workers, all 60 and 330 subscriptions `replicating`); not measured on a deployment |
| PUBLIC holds no EXECUTE on Spock's functions; the replicator holds EXECUTE on the five routines in `spock_mesh_replicator_routines` only, and none on `replicate_ddl` | built; measured by the two-site Docker test [`exporter-every-database/run.sh`](../../ops/postgres/spock/tests/exporter-every-database/run.sh) (replication and every exporter metric work with a non-superuser replicator holding only the list; `replicate_ddl` refused to it in every database at both sites) and by [`test_spock_public_execute.py`](../../tests/test_spock_public_execute.py) (the two roles' lists equal; no grant on every Spock function anywhere in `ops/`); [`ops/scripts/spock-ddl-verify.sh`](../../ops/scripts/spock-ddl-verify.sh) checks it on a site host; not measured on a deployment |
| The monitoring login reads the five Spock tables above and no other, and executes no Spock routine; [`ops/scripts/spock-monitoring-grants.sh`](../../ops/scripts/spock-monitoring-grants.sh) brings a running host to the observability role's grants without a full converge, and `spock-ddl-verify.sh` fails while monitoring holds more. Before the revoke reaches a running site, the exporter's new queries go to the hosts [`ops/scripts/observability-role-hosts.py`](../../ops/scripts/observability-role-hosts.py) derives from the inventory (where `site-bootstrap.yml` applies the observability role), and [`ops/scripts/spock-exporter-queries-check.sh`](../../ops/scripts/spock-exporter-queries-check.sh) fails on any host whose running postgres-exporter still calls a Spock function | built; tested against the postgres-spock image (an older wide grant is taken back, a second run changes nothing) and against the pinned postgres-exporter image (the older queries fail the check, also when the new file is copied but the container not restarted; the new queries and goat-obs's pass); [`test_spock_public_execute.py`](../../tests/test_spock_public_execute.py) keeps both scripts' table lists equal to the role's, both exporters' queries free of Spock function calls, and the host condition equal to `site-bootstrap.yml`'s; not measured on a deployment |
| TLS on the replicator's connections behind `spock_dsn_tls`: the DSNs, the `spock-replicator` and `streaming-standby` blocks, the mapped-CN refusals, the replicator's SPIRE entries and spiffe-helper, the peer bundle files, the step 4 refusals, held peers, `spock-dsn-verify.sh --tls` | built; tested by [`dsn-tls/test_roles.py`](../../ops/postgres/spock/tests/dsn-tls/test_roles.py) (rendered DSNs, blocks through the writer's own rendering, refusals) and measured by [`dsn-tls/run.sh`](../../ops/postgres/spock/tests/dsn-tls/run.sh) on two postgres-spock containers; not measured on a deployment |
| Step 4 on a running site: the image entrypoint writing the mounted `pg_hba.conf` block at every start and refusing to start without it, a metric and alert for a missing block, and the play's step 4 refusal lifted | designed; not built |
| The peer bundle watch and its three alerts | built; tested by [`tests/peer-tls.sh`](../../ops/ansible/roles/spock-drift-watch/tests/peer-tls.sh) against a stub TLS server and by promtool; not measured on a deployment |
| `pg_hba.conf` admits the replicator only from peer sites, the site itself and its standby | per-peer and same-site lines built behind `spock_dsn_tls`; removing the wide pair not built |
