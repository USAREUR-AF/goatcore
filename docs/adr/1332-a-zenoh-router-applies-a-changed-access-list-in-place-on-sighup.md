# ADR 1332 — A Zenoh router applies a changed access list in place on SIGHUP; a second router per site is the fallback

| Field | Value |
|---|---|
| Status | Proposed |
| Date | 2026-12-11 |
| Repo scope | goat core (`ops/zenoh/pqc-image/`, `ops/ansible/roles/goat-zenoh/`) |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 1025](1025-zenoh-dynamic-tenant-authz-slot-pool.md) (slot pool), [ADR 1031](1031-credential-revocation-mesh-first-offboarding.md) (mesh-first revocation), [ADR 1079](1079-zenoh-pqc-hybrid-tls.md) (zenoh-pqc image), [ADR 1138](1138-pre-cut-partner-slot-blocks.md) (pre-cut partner slots) |

## TL;DR (for a layperson)

When an operator withdraws someone's right to publish or read on the data
fabric, the site's data router has to start enforcing the new rule. There are
two ways to do that without cutting everyone else off: teach the router to load
the new rule while it keeps running, or run two routers per site and restart
them one at a time. We measured both. Loading the rule in place keeps every
connection up and takes effect on the next message; restarting one of two
routers still moves every client to the other router and loses a moment of
messages. goat's router build loads a changed access list when it is sent a
reload signal, and two routers per site stays a documented fallback.

## Context

Each site's Zenoh router (`zenohd`) enforces the fabric's access list: which
certificate identity may publish or read which keys. The portal rewrites the
site's list when a grant is added or withdrawn, and a host watcher
(`slot-fragment-reload`, `roles/goat-zenoh`) brings the router onto the new
list. A withdrawn grant has to take effect promptly, and the step that applies
it must not interrupt the sessions of everyone else on that router.

Upstream open-source `zenohd` 1.10.2 and current main read `access_control`
once, at start. The admin space accepts runtime configuration writes only under
`plugins/` (`zenoh/src/api/config.rs`), there is no signal handler or file
watch, and the function that rebuilds every connection's interceptors from a
new configuration, `TablesLock::update_config`
(`zenoh/src/net/routing/dispatcher/tables.rs`), has no caller outside tests.
Upstream answered the request for runtime access-control changes
([eclipse-zenoh/zenoh#2169](https://github.com/eclipse-zenoh/zenoh/issues/2169))
by pointing to its commercial edition. goat already builds its own router image
from the upstream tag with a small patch set (ADR 1079,
`ops/zenoh/pqc-image/patches/`).

Two designs meet the requirement: reload the list in place (C), or run two
routers per site and restart them in turn (A). A third, cutting the holder off
at the mesh (B), acts per device rather than per grant and is decided
separately. A was measured on a running site; C by the patched router's tests.

### Measured before this decision

Both were measured on a test site of a development goatnet: the site's router
(zenoh-pqc-fips 1.10.2) plus a second router of the same image and access list
on the same host, peered with the first and with the founder router. Twelve
clients in client mode, 8 publishers at 25 messages per second and 4
subscribers, ran from a machine at another site, over the mesh. Every restart
used the watcher's command (`docker compose up -d --force-recreate`).

| | One router, restarted (5 times) | Two routers, rolling restart (5 cycles, 10 restarts) | Reload in place (C), patched router's tests |
|---|---|---|---|
| Clients that lost their router, per restart | 12 of 12, until the same router returned | 12 of 12, until they reached the other router | 0 |
| Time with no router, per client (median per restart) | 1.19 to 1.25 s (first restart 7.3 s) | 0.16 to 0.26 s | 0 |
| Messages lost per publisher-subscriber pair, per restart (median, at 25 msg/s) | 31 to 33 (first restart 183) | 5 to 8 | 0 |
| Messages lost over the whole run | 9,921 of 544,000 (1.8 %) | 1,940 of 904,000 (0.21 %) | 0 |
| Duplicates | 0 | 0 | 0 |
| Recreate to healthy, per router | 11.6 to 13.9 s, of which about 10 s is the container stop timeout, during which the old router still serves | 11.4 to 12.0 s | no recreate |

The C column is the patched router's test suite: a withdrawn grant refuses the
next message while both sessions stay open, and restoring the grant delivers
again (`ops/zenoh/pqc-image/patches/zenohd-acl-reload-sighup.patch`).

Two notes on the trial:

- Routers of one goatnet accept from each other only the keys the federation
  rule names (`router-peer-w-federated`: `ops/**`, `attest/schema/**`). Two
  routers serving one site's clients must also accept from each other every
  key those clients write; otherwise a publisher on one router never reaches a
  subscriber on the other. The trial therefore started every client on the
  same router, and A's loss figures include the moments when a publisher and a
  subscriber sat on different routers during a switch.
- The trial used `session.put` ([goatcore#3413](https://github.com/USAREUR-AF/goatcore/issues/3413)).

## Decision

1. **goat's router image reloads `access_control` in place on SIGHUP.** The
   zenoh-pqc and zenoh-pqc-fips images carry a patch
   (`ops/zenoh/pqc-image/patches/zenohd-acl-reload-sighup.patch`) that, on
   SIGHUP, reads the `access_control` section of the file named by
   `GOAT_ZENOH_ACL_RELOAD_FILE` (else `--config`), builds its interceptors and
   installs them on every live connection, then records the new list. A file
   that fails to parse, or a list the access-control builder rejects, leaves
   the running list in place and is logged. The images carry the label
   `org.goat.zenohd.acl-reload=sighup`.
2. **The admin space cannot change `access_control`.** The reload path is the
   signal only; an admin-space PUT on `access_control` is refused whatever
   `adminspace.permissions.write` says.
3. **The host watcher signals instead of recreating.** On a labelled image,
   `slot-fragment-reload` sends `docker kill -s HUP` to the router container and
   records the load when the router logs the reload; a refusal, or no answer
   in time, falls back to recreating the container under the same batching
   and burst rules as an unlabelled image, which is recreated. The router mounts its configuration directory read-only, so a
   file the portal replaces by rename is the file the router reads.
4. **What a reload changes.** Per-message rules (`put`, `delete`, `query`,
   `reply`, both flows) apply from the next message. Declarations made before
   the reload are not re-checked; goat's read rules also govern egress `put`,
   `delete` and `reply`, so a reader whose grant is withdrawn stops receiving.
5. **Two routers per site is the fallback.** If the patch cannot be carried
   across an upstream upgrade, a site runs two routers that peer with each
   other, accept each other's client keys (the router-peer write rule widened
   to the site's client namespaces), and restart one at a time, with clients
   listing both.
6. **Upstream.** goat offers the reload to the Zenoh project; when an upstream
   release carries an equivalent, the patch is dropped.

## Alternatives considered

**Two routers per site, rolling restart (A).** Keeps a site serving through a
restart, and also covers a router crash or upgrade. Measured, it cut the time
without a router per restart from about 1.2 s to about 0.2 s and the messages
lost by a factor of eight. Every client of the restarted router still dropped
and moved, and messages were still lost during the switch (table above). It
doubles the routers to run, configure and watch, and requires routers to
accept each other's client keys. It stays as the fallback in decision 5.

**Admin-space PUT on `access_control`.** The smallest patch: let the existing
admin-space configuration write through for `access_control`. Rejected because
the admin space is reachable by any session the access list lets write `@/**`,
and with writes enabled the same path loads and unloads plugins. A signal can
only come from the router's host.

**Wait for upstream.** Upstream places runtime access-control changes in its
commercial edition (#2169) and has no open proposal for the open-source
router.

**Restart on every change, as one router.** Measured above: every client drops,
about 1.2 s with no router after a 10 s stop, and a burst limit on recreates is
needed to keep repeated changes from becoming an outage.

## Consequences

**Positive.** A withdrawn grant is enforced on the next message with no
dropped session. The watcher's burst limit on recreates stops mattering for
list changes. Shorter certificate lifetimes no longer cost router restarts.

**Negative.** goat carries one more patch on `zenohd`: about 85 added lines
of code in four files, most of it the SIGHUP handler in `zenohd/src/main.rs`,
and 240 lines of tests. It is re-applied on every upstream bump, and
`git apply` fails loudly when the touched code moves. A reload rebuilds the
interceptors of every connection, a short pause that grows with the number of
connections. The role change adds an environment variable and a mount to the
router's compose file, so each router is recreated once at its next deploy.

## Assessor view (SCA-R)

Access enforcement (AC-3) and account removal (AC-2(3), revoke on withdrawal)
take effect on the router without a service interruption, which also serves
availability (CP/SC-5 family). The change path is a host-local signal from the
watcher that already owns the router's configuration file; no network surface
can alter the access list (CM-5, AC-6). The patch is source-controlled and
reproducibly applied to the pinned upstream tag (SA-10, SI-7). Residual risk: a
patch carried on an upstream component; compensating control: the patch-apply
check in the image build and the reload tests on every bump.

## Trigger conditions for revisit

- An upstream Zenoh release provides runtime `access_control` changes in the
  open-source router.
- The patch fails to apply to a new upstream tag and cannot be rebased within
  one upgrade cycle (decision 5 applies).
- A reload measurably stalls routing on a router with more than a few thousand
  connections.
