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

## Federation partner
Key: `fed`

A partner's goatnet exchanges data with this one through the federation edge. The partner is trusted only for what it is admitted to send and receive.

| ID | Threat | Control | Test |
|---|---|---|---|
| TM-fed-1 | A party outside a release set's audience reads that set's data off the fabric, where the routers carry it to everyone subscribed. | Each message is sealed with AES-256-GCM under one data key per release set and generation, and that key is wrapped only to the public key of each audience member; the routers carry ciphertext ([ADR 1094](../adr/1094-grant-keyed-payload-encryption.md) decisions 1 and 2; `ops/grant-crypto/sdk/core/src/service.rs:241`, `:305`). | `ops/grant-crypto/keyd/tests/data_path.rs` (`data_stream_is_readable_by_a_member_and_denied_to_an_outsider_over_the_wire`); `ops/grant-crypto/envelope/envelope_test.go` (`TestBundleMembersUnwrapOnlyTheirOwn`); CI `.github/workflows/grant-crypto.yml` |
| TM-fed-2 | A partner removed from a release set keeps reading what is published to it afterwards. | Removal is rotation: the key service publishes a new generation, wrapped to the remaining members only, when a release set's resolved audience changes (`ops/grant-crypto/keyd/src/daemon.rs`; ADR 1094 decision 4). Each message carries its generation, and the generation is authenticated with the ciphertext. | `ops/grant-crypto/sdk/core/src/service.rs` (`generation_increments_and_revocation_readmission_track`: the removed member cannot unwrap the next generation); `ops/grant-crypto/keyd/src/daemon.rs` (`rotates_only_when_the_audience_changes`); `ops/grant-crypto/envelope/envelope_test.go` (`TestGenerationIsAuthenticated`) |
| TM-fed-3 | Someone publishes a key bundle of their own on a release set's key topic, so publishers seal under a data key they chose. | `goat pub --sealed` and `goat sub --open` use only bundles whose signer chains to the trust root and names the key service, and drop every other bundle (`crates/goat-cli/src/cmd/sealed.rs:210-252`); the key service adopts no stored bundle from another root or another set (`ops/grant-crypto/keyd/src/signer.rs`); a bundle whose signature does not verify is refused (`ops/grant-crypto/envelope/sign.go:96`). | `ops/grant-crypto/keyd/src/signer.rs` (`a_bundle_from_another_root_another_set_or_garbage_is_refused`); `ops/grant-crypto/envelope/sign_test.go` (`TestBundleVerifyRejectsTampering`) |
| TM-fed-4 | A message or a wrapped key is altered in transit and the receiver accepts it. | The payload and each wrapped key are authenticated encryption; opening fails on any change (`ops/grant-crypto/envelope/envelope.go:189`). | `ops/grant-crypto/envelope/envelope_test.go` (`TestTamperCiphertextFails`, `TestUnwrapTamperedWrapFails`, `TestOpenWrongDEKFails`); `ops/grant-crypto/sdk/core/tests/pqc_roundtrip.rs` (`xwing_tampered_wrap_rejected`) |
| TM-fed-5 | Data released to one set of partners is forwarded to a partner outside it. | A producer marks data for a release set by publishing under that set's name in the key path, and federation forwarding is rendered per release set: the republisher carries the offered release sets under this goatnet's wire name and nothing wider than its release entries name; an empty release list, or an entry with nothing below its root, yields the whole wire name ([ADR 1027](../adr/1027-partner-release-set-governance.md); `crates/goat-federation/src/render.rs:1044`). | `crates/goat-federation/src/render.rs` (`the_release_set_reaches_the_republisher_unaltered`) |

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
