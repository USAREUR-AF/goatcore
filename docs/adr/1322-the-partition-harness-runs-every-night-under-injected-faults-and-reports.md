# ADR 1322 — The partition harness runs every night under injected faults, and reports

| Field | Value |
|---|---|
| Status | Proposed |
| Date | 2026-12-10 |
| Repo scope | goat core: a new `.github/workflows/chaos-nightly.yml`; `ops/postgres/spock/tests/partition-harness/run.sh`, a new `ops/postgres/spock/tests/lib/faults.sh`, `ops/postgres/spock/tests/lib/two-site.sh`; design [`island-mode-multi-writer.md`](../design/island-mode-multi-writer.md) §6 |
| Amends | ADR-1013 |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 1013](1013-continuous-architectural-chaos.md) (continuous architectural chaos, Proposed), [ADR 1165](1165-island-mode-multi-writer-every-site-admits.md) (every site writes; D5 the partition harness), [ADR 1193](1193-revocations-are-absorbing-on-replicated-mesh-and-identity-tables.md) (revocations are absorbing), [ADR 1205](1205-the-highest-echelon-site-overrides-and-can-sever-every-other-site.md) (the hub authorizes every join and platform admin), [ADR 1008](1008-soak-testing-discipline.md) (soak testing), [ADR 1312](1312-one-threat-model-with-a-row-for-every-component-and-hop-and-ci-refuses-one-without.md) (one threat model) |

## TL;DR (for a layperson)

goat's sites each keep a copy of the shared records (who may join, which keys are valid, who is an administrator) and copy each other's changes when they can reach each other. A test already cuts two sites apart, writes at both, reconnects them and checks that the records agree and nothing was handed out twice. That test only runs when someone changes the code it covers, and only on a clean network. Under this decision it also runs every night with three things that go wrong in the field: a link that drops and delays traffic, a site whose clock is wrong, and a site whose database dies and restarts. The results are reported, not used to block changes, until they have been steady long enough to trust.

## Context

The partition harness (`ops/postgres/spock/tests/partition-harness/run.sh`, [ADR 1165](1165-island-mode-multi-writer-every-site-admits.md) D5) starts two postgres-spock sites carrying the NetBird management, Kratos and Hydra schemas and the admin stores, cuts replication between them, runs each scenario of [`island-mode-write-inventory.md`](../design/island-mode-write-inventory.md) §10 on both sides, heals, and checks three common conditions: drift-watch reports every replicated table equal; every `spock.exception_log` and `spock.resolutions` row is one the scenario expects; no setup key, token, peer key or login identifier is issued to two subjects. `partition-harness.yml` runs it on pull requests and pushes to `main` that touch the paths it covers. A cut there is two disabled subscriptions over a clean Docker bridge, with every container on the host's clock, and no process is ever killed.

The threat model's replicated-state section ([`threat-model.md`](../security/threat-model.md), TM-state-1 to TM-state-5) states what must hold across a partition: a revocation is never undone by a later write elsewhere (TM-state-1), a site whose clock runs behind cannot order a reinstatement over a newer revocation (TM-state-2), and a platform-admin grant not made at the hub does not reach any site (TM-state-5). Each claim rests on triggers and ledgers whose tests run on that same clean network and clock. In the field a partition rarely ends cleanly: links come back lossy, site clocks drift, and a site's host loses power with writes in flight.

[ADR 1013](1013-continuous-architectural-chaos.md) (Proposed) designs invariant probes run continuously against a live goatnet. Nothing of it is built, and running faults against a standing goatnet is not acceptable before the same faults have been run in CI.

## Decision

1. **A nightly workflow, `chaos-nightly.yml`, runs the partition harness on `main` under each fault class.** It is scheduled once a day, can be dispatched by hand, and runs on a pull request that changes the workflow or the fault library. Each fault class runs the harness's three shards (`HARNESS_SHARD`), so every scenario runs once per class per night. It runs only in CI, against containers the job starts; never against a standing goatnet.
2. **The fault classes, with their numbers.** The harness takes `HARNESS_FAULT`, one of:
   - `none`: the harness as `partition-harness.yml` runs it; the night's baseline.
   - `loss`: during the whole scenario, traffic between the two site databases, both directions, loses 10% of packets and is delayed 50 ms ± 20 ms (`tc netem`, applied in each site container's network namespace and filtered to the other site's address, so the harness's own connections are not affected).
   - `skew`: site B's database runs 120 s behind site A's (libfaketime, preloaded into a postgres-spock image built for the run from the harness image with EPEL 9's `libfaketime`). The run checks the offset at start-up and stops if it is not within 5 s of the setting.
   - `kill`: after both sides' island writes and before the heal, site B's database container gets SIGKILL and is started again; the scenario continues when it accepts connections.
3. **The invariants checked are the harness's three common conditions and each scenario's own check, unchanged,** which carry TM-state-5 (`kratos-c2-platform-admin-grant-hub-only`) and the no-two-subjects rule of [ADR 1205](1205-the-highest-echelon-site-overrides-and-can-sever-every-other-site.md). Each run adds one number: **convergence time**, from the heal to both sites' slots confirming the other's WAL, recorded per scenario. The bound is 120 s on the GitHub-hosted `ubuntu-24.04` runner; a scenario over it is reported.
4. **Report-only.** The jobs are not part of any required check and do not feed `ci-result`. Each job writes its results table (scenario, pass or fail, first failure, convergence time) to the job summary and uploads it. A failed scenario marks the job failed, so the night's run shows red on `main`'s Actions page, and nothing waits on it. The exception is a failure listed as known for its fault in `ops/postgres/spock/tests/partition-harness/chaos-known.tsv`, with the reason, and only when it is that scenario's only failure: such a scenario is shown as known and does not mark the job failed, so a red night means a failure nobody has explained yet. A scenario the job was to run that reports no result marks it failed.
5. **Steps that follow, each in its own pull request,** in the order the raise-the-bar plan gives: asymmetric partition (one direction dropped with nftables) and long severance (hours); the partition-revoke suite (`ops/postgres/spock/tests/partition-revoke/run.sh`, TM-state-1 to TM-state-4) under the same faults; a planted defect (an admission that skips the hub check) the nightly run must catch; per-release publication of the results in `docs/measurements/chaos-<release>/`.
6. **The run becomes gating only by a later decision,** after 14 consecutive nightly runs pass with every fault class and the planted defect is caught. That decision names which classes block what.
7. **This amends ADR 1013 in part.** The CI-side nightly fault run is decided here. ADR 1013's probes against a live goatnet stay designed and Proposed, and do not start before this run has been steady for the 14 nights of decision 6.

## Alternatives considered

**Inject faults in the per-change `partition-harness.yml` run.** It would find a fault-dependent failure on the change that causes it. It would also triple that workflow's minutes on every pull request that touches Spock, and a fault class that is not yet steady would block unrelated changes. Nightly on `main` finds the same defects a day later at a fixed cost, and moves into the per-change run class by class once a class is steady (decision 6).

**Simulate clock skew in the scenarios** (write rows with timestamps set in the past). It tests only the code that reads those columns. Spock's conflict resolution, `now()` in triggers and commit timestamps all read the database's clock; only a process whose clock is wrong exercises them together. libfaketime does that for one container without changing the runner's clock, which every other container shares.

**Pause a container (`docker pause`) instead of killing it.** A pause keeps the database's memory and connections; it tests a slow site, which `loss` already covers. A kill loses everything not yet flushed and makes the database recover, which is what a site losing power does.

**Use a chaos framework (Pumba, Chaos Mesh, Toxiproxy).** Each adds an image or a proxy to trust and pin. Pumba and Chaos Mesh drive the same `tc netem` and signals this run uses; Toxiproxy proxies TCP, so it would change how the subscriptions connect. Three shell functions with `tc`, `nsenter` and `docker kill` are smaller than any of them.

## Consequences

**Positive.** The claims of TM-state-5 and the common conditions are shown to hold, or found not to, under the faults a field partition brings, every night, without slowing a single pull request. Convergence time becomes a number tracked per scenario, not an assumption. A regression that only shows under loss, skew or a crash is found within a day of landing.

**Negative.** Four fault classes times three shards is twelve jobs a night, about as many runner-minutes as four `partition-harness.yml` runs; the pull request that adds the workflow states the measured figure. The `skew` image installs `libfaketime` from EPEL at run time, so a night when EPEL is unreachable fails that class with the install named in the log. A failing nightly run blocks nothing; it depends on someone reading `main`'s Actions page until decision 6 makes it gating.

## Assessor view (SCA-R)

The run supports NIST SP 800-53 CA-8 (penetration testing, here fault injection), SI-6 (security and privacy function verification), CP-10 (system recovery and reconstitution: a site's database recovers from a kill and rejoins) and SC-24 (fail in known state). It tests the controls the threat model's TM-state rows name under loss, clock skew and crash, which the existing tests run only on a clean network and clock. Residual risk: two sites on one runner do not reproduce every field failure (a long severance, a disk filling, a partner's site); decision 5 lists the classes that follow. No waiver is needed.

## Trigger conditions for revisit

- 14 consecutive nightly runs pass with every fault class and the planted defect is caught: decide which classes become gating (decision 6).
- A fault class fails on more than three nights in fourteen for a reason that is the injection and not the system under test: change the injection or its numbers.
- The partition harness moves off Docker on one host (to VMs or real hosts): the fault library moves with it.
- ADR 1013's live-fabric probes are proposed for building: they start from this run's fault classes and results.
