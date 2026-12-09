# Threat model

One section per trust boundary: where one party stops trusting another. Each threat row names the control that stops it and the test that proves the control, by repository path. A cell that starts with `designed` or `not built` says that control or test does not exist yet. The Coverage tables at the end place every pinned component (`ops/pins/fleet-pins.yaml`) and every hop group of [validated-encryption-every-hop.md](../design/validated-encryption-every-hop.md) §8.2 in its sections. `ops/ci/check-threat-model.py` keeps both in step with the code ([ADR 1312](../adr/1312-one-threat-model-with-a-row-for-every-component-and-hop-and-ci-refuses-one-without.md)). A vulnerability enters this document only after its advisory is published ([SECURITY.md](../../SECURITY.md)).

## Offline CA and PIV ceremony
Key: `ca`

The offline certificate authority, the ceremony that operates it, and the PIV cards it issues. Every certificate a goatnet trusts chains to it, so anyone who can make it sign can impersonate any machine or person.

| ID | Threat | Control | Test |
|---|---|---|---|

## Relay or edge node under partition
Key: `edge`

Relays and edge nodes sit on networks goat does not control and keep serving while cut off from the rest of their goatnet. A node that is captured, or that is cut off, must not be able to speak for the goatnet.

| ID | Threat | Control | Test |
|---|---|---|---|

## Active-active Postgres state
Key: `state`

Every site writes its own copy of the replicated databases, and Spock applies each site's writes at every other site. A site that is broken into can write rows that every other site applies.

| ID | Threat | Control | Test |
|---|---|---|---|

## Build, CI and dependency supply chain
Key: `supply`

Every binary, image and release archive a goatnet runs is built in CI from this repository and its dependencies, then pinned by digest and verified before use. A change to any of these inputs reaches every goatnet that takes the release.

| ID | Threat | Control | Test |
|---|---|---|---|
| TM-supply-1 | A workflow references an action by a tag or branch that its publisher later moves, so a reviewed workflow runs code nobody reviewed. | Every external action is referenced by its full commit SHA with the version in a trailing comment; `.github/dependabot.yml` moves the SHA and the comment together ([ADR 1246](../adr/1246-workflows-pin-actions-and-start-read-only-releases-carry-signatures-and-provenance.md) decision 1; rule W1 in [ci-discipline.md](../design/ci-discipline.md#rules-for-writing-a-workflow)). | not built: no check refuses an action referenced by a tag ([ci-discipline.md](../design/ci-discipline.md#rules-for-writing-a-workflow)); a Scorecard run in CI is not built ([openssf-scorecard.md](../design/openssf-scorecard.md)) |
| TM-supply-2 | A step in a workflow uses a write scope of the workflow's token that its job does not need, and writes to the repository, its packages or its releases. | Every workflow declares top-level `permissions` defaulting to `contents: read`, and a write scope is declared only on the job that needs it (ADR 1246 decision 2; rules W2 and W3). A job that calls a reusable workflow must grant every scope the called workflow asks for (`ops/ci/check-reusable-workflow-permissions.py`). | `ops/ci/check-reusable-workflow-permissions.py --self-test` and the check itself run in CI (`.github/workflows/coupled-fact-guards.yml`); W2 and W3 themselves: not built, no check refuses a workflow that breaks them |
| TM-supply-3 | A pull request's author gets their code run by a `pull_request_target` workflow, which holds the base repository's token and secrets. | Under `pull_request_target` a checkout never takes the pull request's head, and the pull request's code is never built or run ([ADR 1246](../adr/1246-workflows-pin-actions-and-start-read-only-releases-carry-signatures-and-provenance.md) decision 3; rule W4). `.github/workflows/leak-gate.yml`, `.github/workflows/agent-references.yml` and `.github/workflows/contributor-trust.yml` check out the base and read the head only as data. | not built: no check refuses a `pull_request_target` checkout of an event `ref` ([ci-discipline.md](../design/ci-discipline.md#rules-for-writing-a-workflow)) |
| TM-supply-4 | A commit that its named author did not sign reaches `main`. | An organization ruleset, `signed-and-verified-commits`, requires signatures on the default branch of every repository, with no bypass actors, and requires the organization's `verified-commits.yml` workflow to pass on every pull request; that workflow fails when any commit is not verified by GitHub ([ADR 1226](../adr/1226-every-commit-in-a-pull-request-is-signed-and-verified.md)). | not built: no test of `verified-commits.yml` in this repository or in the organization's `.github` repository |
| TM-supply-5 | A release asset is replaced on the release page or on a download surface, and `goat update` or `goatbuilder update` installs it. | The release job signs `SHA256SUMS` and each asset keylessly, writes SLSA provenance, and verifies every signature and attestation before the release is published (`.github/workflows/_release-binary.yml:485-576`). `goat update` checks the signature over `SHA256SUMS` against the one identity the release workflow carries on that version's tag, and refuses when cosign is absent unless `--allow-unsigned` is given (`crates/goat-cli/src/cmd/update.rs:574`; the refusal at `:357-370`). `goatbuilder update` refuses a binary whose digest `SHA256SUMS` does not list, and always checks the signature (`crates/goatbuilder/src/update.rs:300-320`). | `crates/goat-cli/src/cmd/update.rs` (`the_identity_is_the_release_workflow_on_the_versions_tag`, `a_release_version_is_three_numbers_and_nothing_else`); `crates/goatbuilder/tests/update.rs` (`a_checksum_mismatch_is_refused_and_the_binary_is_intact`, `a_sha256_that_sha256sums_contradicts_is_refused`, `a_verified_signature_installs_and_a_refused_one_does_not`) |
| TM-supply-6 | A release signed by another repository's workflow is accepted as goatbuilder's own, or a goatbuilder binary built from an unreleased branch vouches for itself. | `goatbuilder update` trusts the signers declared in `RELEASE_SIGNERS`, then the checkout's configured release source as an addition, and never its own build provenance (`crates/goatbuilder/src/update.rs:456`, `:485`; [ADR 1252](../adr/1252-goatbuilder-trusts-a-declared-list-of-release-signers-and-a-signer-change-overlaps.md)). | `crates/goatbuilder/tests/update.rs` (`a_release_by_a_declared_signer_installs_outside_any_checkout`, `a_release_by_no_trusted_signer_names_each_signer_it_was_checked_against`) |
| TM-supply-7 | An upstream image tag is moved to a different build after review, so a deploy or a rebuild runs an image nobody reviewed. | Images are pinned by digest ([ADR 0703](../adr/0703-pinned-digests-and-pin-regression-ci.md)): `ops/ci/check-no-floating-image-pins.sh` refuses a hand-authored group_vars pin without a digest, and `ops/ci/check-image-refs-pinned.py` refuses one in role defaults, compose files and `FROM` lines; `ops/ci/floating-image-pins.allow` lists the references that floated when the check landed and only shrinks. | `ops/ci/check-no-floating-image-pins.sh --self-test` and `ops/ci/test_image_refs_assembled.py`, run in CI (`.github/workflows/coupled-fact-guards.yml`) |
| TM-supply-8 | A dependency with a published advisory ships in a release. | Six of the fifteen Rust lock files are audited on each pull request that changes a Rust manifest and weekly: `Cargo.lock`, `crates/Cargo.lock`, `ops/grant-crypto/sdk/Cargo.lock`, `ops/grant-crypto/keyd/Cargo.lock`, `ops/federation/republisher/Cargo.lock` and `ops/provenance/Cargo.lock` (`.github/workflows/rust-audit.yml`). An advisory that has no fix or does not apply is recorded with its reason in the `osv-scanner.toml` beside that lock file (ADR 1246 decision 4). Not built for the other nine: `crates/goatbuilder/fuzz`, `goat-relay-protocol/fuzz`, `ops/consistency/rust`, `ops/consistency/rust/goat-consistency/fuzz`, `ops/relay-auth-probe`, `ops/zenoh-ingress-gateway`, `ops/zenoh/pqc-image/bench`, `ops/zenoh/pqc-image/fips-probe` and `ops/zenoh/prov-bench` have no audit row. | `.github/workflows/rust-audit.yml` runs `cargo audit` on each of the six; the check has no test of its own |

## Federation partner
Key: `fed`

A partner's goatnet exchanges data with this one through the federation edge. The partner is trusted only for what it is admitted to send and receive.

| ID | Threat | Control | Test |
|---|---|---|---|

## Front door, sign-in and admin consoles
Key: `front`

The front door takes requests from browsers and goat components. The sign-in services issue sessions and tokens, and the admin consoles change who may do what.

| ID | Threat | Control | Test |
|---|---|---|---|
| TM-front-1 | On the hop from an admit door's sign-in (oauth2-proxy) to door-admit, a workload that is not that sign-in sends requests to door-admit, or a false door-admit receives the signed-in user's token. | Mutual TLS 1.3 with SPIFFE SVIDs from the site's SPIRE: door-admit admits only the sign-in's SPIFFE ID and the sign-in verifies door-admit's ID (`ops/ansible/roles/oauth2-proxy-surface/templates/oauth2-proxy-surface.env.j2`, switch `oauth2_proxy_surface_upstream_mtls`); the sign-in runs the FIPS build pinned by digest (`ops/pins/fleet-pins.yaml`, component `oauth2-proxy-surface-upstream-mtls`). | `ops/ansible/roles/oauth2-proxy-surface/tests/upstream-mtls-e2e-probe.sh` (no client certificate, a wrong SPIFFE ID either way, TLS 1.3 and group; record `docs/measurements/admit-door-upstream-mtls-2026-12/probe-record.txt`); `ops/ansible/tests/oauth2-proxy-upstream-mtls/test_upstream_mtls_render.py` |

## Mesh control plane
Key: `mesh`

NetBird management and the signal service decide which machine may reach which. A false entry here opens a network path.

| ID | Threat | Control | Test |
|---|---|---|---|

## Data fabric and the programs on it
Key: `fabric`

The data router carries every program's publications and queries, and workload identities (SPIRE) admit the programs to it.

| ID | Threat | Control | Test |
|---|---|---|---|

## Monitoring, logs and object storage
Key: `obs`

Metrics, alerts, logs and the audit archive leave each service for collectors inside the goatnet, and some leave the goatnet for outside paging and log services.

| ID | Threat | Control | Test |
|---|---|---|---|

## Coverage

### Components

| Component | Sections | Threats |
|---|---|---|
| `netbird-mgmt` | `mesh`, `state` | — |
| `postgres-spock` | `state` | — |
| `change-journal` | `state` | — |
| `hub-authority` | `state`, `front` | — |
| `signal-server` | `mesh`, `fed` | — |
| `admit-audit` | `front` | — |
| `mgmt-host-bootstrap` | `front` | — |
| `goat-fed-republisher` | `fed`, `fabric` | — |
| `ory-kratos` | `front` | — |
| `ory-hydra` | `front` | — |
| `spire` | `fabric` | — |
| `spire-agent` | `fabric` | — |
| `zenoh-router` | `fabric`, `fed` | — |
| `portal` | `front` | — |
| `consistency-health` | `fabric` | — |
| `consistency-console` | `fabric` | — |
| `id-admin-console` | `front` | — |
| `onboard-runner` | `front` | — |
| `audit-subscriber` | `fabric`, `obs` | — |
| `microscope` | `fabric` | — |
| `netvis` | `fabric` | — |
| `consistency-aggregator` | `fabric` | — |
| `crypto-posture` | `fabric` | — |
| `fabric-crawler` | `fabric` | — |
| `fabric-health` | `fabric` | — |
| `goat-topology` | `fabric` | — |
| `flashlight` | `fabric` | — |
| `grant-keyd` | `fabric`, `fed` | — |
| `herd` | `fabric` | — |
| `herd-connector` | `fabric` | — |
| `mesh-health` | `fabric` | — |
| `node-net-health` | `fabric` | — |
| `ntp-health-pub` | `fabric` | — |
| `kratos-selfservice-ui` | `front` | — |
| `panoscope` | `fabric` | — |
| `presence-health` | `fabric` | — |
| `stethoscope` | `fabric` | — |
| `time-health` | `fabric` | — |
| `peer-health` | `fabric` | — |
| `e2e-canary` | `supply` | — |
| `goat-get` | `front`, `supply` | — |
| `goat-docs` | `front` | — |
| `isitup` | `obs` | — |
| `goat-logship` | `obs` | — |
| `surface-visit` | `front`, `obs` | — |
| `node-exporter` | `obs` | — |
| `relay-health` | `edge` | — |
| `relay-health-cloud` | `edge` | — |
| `oauth2-proxy-surface-upstream-mtls` | `front` | TM-front-1 |
| `dataflows` | `fabric` | — |
| `gym` | `front` | — |
| `minio-console` | `obs` | — |
| `goat-map` | `fabric` | — |
| `goat-relay` | `edge` | — |
| `crutch-tier` | `edge`, `front` | — |
| `goat-processors-runner` | `fabric`, `supply` | — |
| `goat-xf-pipe-zenoh` | `fabric`, `supply` | — |
| `goat-feeds` | `fabric`, `supply` | — |
| `goatrope` | `fabric`, `supply` | — |
| `scapegoat` | `fabric`, `supply` | — |
| `first-bite` | `fabric`, `supply` | — |
| `billie-platform` | `fabric`, `supply` | — |
| `billie-kid-weather-station-bite` | `fabric`, `supply` | — |
| `vendor-bridge-picogrid-ecn` | `fed`, `supply` | — |
| `compliance-proxy` | `front` | — |

### Hops

| Hop group | Sections | Threats |
|---|---|---|
| Browser to the front door | `front` | — |
| Front door to web services, sidecars and second-layer proxies | `front` | — |
| Sign-in sidecars and other callers to the sign-in issuer | `front` | — |
| Sign-in services to each other and to their admin ports | `front` | — |
| Every service to the database; replication | `state` | — |
| Mesh control | `mesh` | — |
| Peers to the relays | `edge`, `mesh` | — |
| Programs to the data router; router to router; partner to edge router | `fabric`, `fed` | — |
| The router's management interface | `fabric` | — |
| Application services to each other | `front`, `fabric` | — |
| Services to object storage | `obs` | — |
| SPIRE agent to server | `fabric` | — |
| Monitoring inside the goatnet | `obs` | — |
| Monitoring to outside paging, mail and log services | `obs` | — |
| Boundary host to its receiver and to the data router | `fed` | — |
