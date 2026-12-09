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

## Front door, sign-in and admin consoles
Key: `front`

The front door takes requests from browsers and goat components. The sign-in services issue sessions and tokens, and the admin consoles change who may do what.

| ID | Threat | Control | Test |
|---|---|---|---|
| TM-front-1 | On the hop from an admit door's sign-in (oauth2-proxy) to door-admit, a workload that is not that sign-in sends requests to door-admit, or a false door-admit receives the signed-in user's token. | Mutual TLS 1.3 with SPIFFE SVIDs from the site's SPIRE: door-admit admits only the sign-in's SPIFFE ID and the sign-in verifies door-admit's ID (`ops/ansible/roles/oauth2-proxy-surface/templates/oauth2-proxy-surface.env.j2`, switch `oauth2_proxy_surface_upstream_mtls`); the sign-in runs the FIPS build pinned by digest (`ops/pins/fleet-pins.yaml`, component `oauth2-proxy-surface-upstream-mtls`). | `ops/ansible/roles/oauth2-proxy-surface/tests/upstream-mtls-e2e-probe.sh` (no client certificate, a wrong SPIFFE ID either way, TLS 1.3 and group; record `docs/measurements/admit-door-upstream-mtls-2026-12/probe-record.txt`); `ops/ansible/tests/oauth2-proxy-upstream-mtls/test_upstream_mtls_render.py` |
| TM-front-3 | A client or a party on the path negotiates an older TLS version or a weaker cipher with the front door, and reads or alters the browser's traffic. | The front door's TLS options accept TLS 1.3 only, on both Traefik configuration paths (`ops/ansible/roles/traefik/templates/dynamic.yml.j2:17`, `ops/ansible/templates/traefik-acme/mgmt-dynamic.yml.j2:158`; [ADR 1302](../adr/1302-every-hop-is-encrypted-and-authenticated-on-a-fips-140-3-validated-module.md) decision 1). The deployed image is upstream `traefik:v3.7.16` (`ops/ansible/roles/traefik/defaults/main.yml:12`, `ops/compose/mgmt-host/docker-compose.yml:406`), which also serves TLS 1.3 ChaCha20-Poly1305: Go takes no TLS 1.3 suite list (`mgmt-dynamic.yml.j2:153-156`). AES-GCM only on TLS 1.3 is the validated Traefik build's (`ops/traefik-fips`, `GODEBUG=fips140=only`), which is built and not deployed. | `ops/ansible/roles/traefik/tests/frontdoor-tls13-probe.sh` serves the rendered option sets from the Traefik image under test; record `docs/measurements/frontdoor-tls13-2026-12/probe-record.txt`: run A, upstream image, 10 passed, 0 failed, TLS 1.3 ChaCha20 accepted (front-4); run B, validated build (`--fips`), 10 passed, 0 failed, TLS 1.3 ChaCha20 refused |
| TM-front-4 | A signed-in user sends their own group header to a goat-built surface and is treated as a member of a group they are not in. | Behind its oauth2-proxy in reverse-proxy mode, a surface reads groups only from `X-Forwarded-Groups`, which oauth2-proxy replaces with the groups of the validated session (`ops/goat-id-console/internal/handlers/handlers.go:809`). `ops/ci/check-no-forgeable-authz-header.sh` fails the build when surface code reads `X-Auth-Request-Groups`, which oauth2-proxy passes through from the client. | `ops/goat-id-console/internal/handlers/selfservice_identity_test.go` (`TestSelfService_IgnoresForgeableIdentityHeaders`); the check runs in CI (`.github/workflows/group-permissions-parity.yml`) |
| TM-front-5 | A caller that is not the admin console's sign-in sidecar reaches the console and sends identity headers of its own. | The console takes identity headers only from a peer whose address resolves from `TRUSTED_PROXY_HOSTS`, which defaults to its sidecar `oauth2-proxy-id-console` (`ops/goat-id-console/internal/config/config.go:599`); a name that resolves outside the container's own networks, and the network gateways, are never trusted (`ops/goat-id-console/internal/handlers/trusted_proxy.go:162`). The console's port is published on the host's loopback only (`ops/ansible/roles/id-admin-console/templates/docker-compose.id-admin-console.yml.j2:105`). | `ops/goat-id-console/internal/handlers/trusted_proxy_test.go` (`TestActorFromHeaders_onlyFromTrustedProxy`, `TestActorFromHeaders_trustNoProxyFailsClosed`, `TestTrustedProxy_refusesAddressOutsideLocalNets`); CI `.github/workflows/goat-id-console-image.yml` (`go test -race`) |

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
