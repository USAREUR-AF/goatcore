# ADR 1302 — Every hop is encrypted and authenticated on a FIPS 140-3 validated module, and WireGuard is not counted as validated encryption

| Field | Value |
|---|---|
| Status | Accepted (2026-12-07). Designed and being built: no hop or component this decision covers has changed yet; [`validated-encryption-every-hop.md`](../design/validated-encryption-every-hop.md) holds the build, one pull request per component, and each row's state. Validation and deployment follow goatbuilder 1.0, as the first rows of its fast-follow list |
| Date | 2026-12-07 |
| Repo scope | goat core: `ops/compose/`, `ops/ansible/roles/` (every role that starts a service), `ops/ansible/templates/traefik-acme/`, `ops/grant-crypto/`, `ops/simple-bn/`, `ops/zenoh/pqc-image/`, `ops/postgres/`; design [`validated-encryption-every-hop.md`](../design/validated-encryption-every-hop.md) |
| Supersedes | — |
| Superseded by | — |
| Amends | [ADR 0103](0103-crypto-boundary-discipline.md) (validated cryptography is no longer confined to named boundaries: its rejected alternative "FIPS-validate every component" and its reviewer rule keeping TLS termination at Traefik give way to decisions 1 and 2 here), [ADR 0607](0607-wireguard-fips-waiver.md) (WireGuard stays the mesh layer and is no longer a compensating control for confidentiality between services), [ADR 0407](0407-internal-x509-ca-for-service-tls.md) (service-to-service mutual TLS, out of scope there, is in scope here; decision 4 says which authority issues hop certificates), [ADR 0814](0814-traefik-caddy-two-layer-proxy.md) (the hop behind the front door carries TLS) |
| Related | [ADR 0411](0411-ory-idp-mvp.md) (Ory), [ADR 1263](1263-simple-boundary-node-partner-ipsec-gateway-fails-closed-and-real-data-needs-a-validated-module.md) decision 8 (validated IPsec on the boundary host), [ADR 1094](1094-grant-keyed-payload-encryption.md) and [ADR 1106](1106-grant-crypto-sdk-and-endpoint-forward-secrecy.md) (grant-crypto), [ADR 1079](1079-zenoh-pqc-hybrid-tls.md) and [ADR 1086](1086-pqc-adoption-pattern.md) (post-quantum key exchange on TLS), [ADR 1140](1140-tls-issuer-of-record-public-ca-vs-sovereign-ca.md) (issuer of record), [ADR 1163](1163-per-visit-attribution-for-fenced-surfaces.md) (the doors) |

## TL;DR (for a layperson)

Every time one goat service talks to another, the conversation will be encrypted, and each side will prove who it is with a certificate. This holds even when both services sit on the same machine, and the encryption will run in cryptographic code that the US government has tested and certified (FIPS 140-3). Today most of these conversations inside a goatnet are not encrypted at all: the front door decrypts a visitor's request and hands it on as plain text, and every database connection is unencrypted. The private network that links goat's machines (WireGuard) stays, but its algorithms are not on the certified list, so it no longer counts as the protection. Had we kept the old rule (certified cryptography only at the edges), any program that got onto a machine could read the passwords, sessions and data passing between the services on it.

## Context

[ADR 0103](0103-crypto-boundary-discipline.md) placed validated cryptography at named boundaries (the partner edge, data at rest, key custody) and treated the WireGuard mesh as the protection inside a goatnet, under the waiver of [ADR 0607](0607-wireguard-fips-waiver.md). Inside a machine, nothing was required: Traefik ends TLS and passes plain HTTP to each service, and services reach Postgres with `sslmode=disable`. A goatnet that will be authorized for sensitive data cannot rest on that. Traffic on a Docker bridge is readable by any container on that bridge that holds `NET_RAW`, and by root on the host. WireGuard's algorithms (ChaCha20-Poly1305, Curve25519) are not FIPS-approved. Zero-trust guidance (NIST SP 800-207; the DoD Zero Trust Reference Architecture) expects every hop to be encrypted and both ends authenticated, wherever the hop runs.

Today exactly one component runs on a validated module: the data router's FIPS image (`ops/zenoh/pqc-image/Dockerfile.fips`, AWS-LC FIPS, CMVP certificates 5298 and 5314), which refuses to start outside FIPS mode. The sign-in service (Ory Kratos and Hydra, upstream images pinned in `ops/ansible/roles/ory/defaults/main.yml:3-4`), Traefik, oauth2-proxy, NetBird and SPIRE are stock Go builds, with no `GOFIPS140` anywhere in the tree. grant-crypto uses RustCrypto (`ops/grant-crypto/sdk/core/Cargo.toml:18-31`) and `ring` (`ops/grant-crypto/keyd/Cargo.toml:58`). The boundary host serves no TLS and its strongSwan uses Ubuntu's OpenSSL, not a validated build. The inventory below lists all 96 hops a goatnet sets up and the protection each has today.

## Decision

1. **Every hop between two processes over a network socket is TLS, with both ends authenticated, on a FIPS 140-3 validated module.** "Every hop" includes hops on one machine and on one container network. A Unix socket inside one host (a SPIFFE helper to its SPIRE agent) is not a network hop. A hop counts as validated only when both ends run their TLS in a validated module in its approved mode, and the module's CMVP certificate number is recorded in the design doc. Only approved algorithms are offered: TLS 1.2 or 1.3, AES-GCM suites, ECDHE on P-256 or P-384 (or X25519MLKEM768 where the module's boundary covers it), and ECDSA P-256 or RSA signatures. ChaCha20-Poly1305 is removed from every TLS configuration, including Traefik's `default` options (`ops/ansible/templates/traefik-acme/mgmt-dynamic.yml.j2:136-139`).

2. **Traefik to each backend is TLS.** The backend presents a certificate, and Traefik verifies it against the issuing authority of decision 4 through a `serversTransport`. The hop is mutual (Traefik presents a client certificate and the backend verifies it) wherever the backend acts on identity it is handed. The same rule applies to every oauth2-proxy sidecar's upstream, to door-admit's upstream, and to every second-layer proxy.

3. **Every database connection is TLS with `sslmode=verify-full` and a client certificate, on the same machine or not.** The Postgres server enables TLS on a validated OpenSSL FIPS provider. `pg_hba.conf` accepts only `hostssl` with `clientcert=verify-full`, and rejects every `host` line that is not TLS. Logical (Spock) and streaming replication between servers follows the same rule. No client connects as the superuser from outside the server's own container.

4. **Certificates come from the site's SPIRE or the site CA, and every signature in a hop's chain uses an algorithm the verifying module approves.** Workload hops (service to service, service to database) use SPIFFE certificates from the site's SPIRE (ec-p256), so the identity on the hop is the workload's SPIFFE ID and rotation is automatic. The site CA ([ADR 0407](0407-internal-x509-ca-for-service-tls.md)) issues certificates only where SPIRE cannot run, and only once a probe has measured that each verifying module accepts its Ed25519 chain in approved mode. Until that probe passes, a hop that cannot take a SPIFFE certificate counts as not validated. SPIRE becomes a required service on every site that carries this line, deployed by the site playbooks rather than only by bring-up phases 9 and 13.

5. **A backend that acts on identity takes it from the TLS peer or a signed token, never from a header alone.** A backend that reads identity headers (`X-Forwarded-User`, `X-Auth-Request-*`, `X-Remote-User`, `X-User-Groups`, `X-Goat-Operator-Actor`) accepts them only on a mutual-TLS hop whose client certificate names the front door, or verifies a signed token itself. An empty trusted-proxy list trusts nobody. door-admit verifies the JWT's signature against Hydra's keys before using any claim.

6. **Defense in depth: every container drops `NET_RAW`, and each service pair has its own network.** Every compose service and template sets `cap_drop: [NET_RAW]` at least, and `ALL` where the service needs no capability. The two that need raw sockets (the blackbox prober and snitch) are named exceptions with their own network. Each front-door-to-backend pair and each service-to-database pair has its own Docker network, so a compromised container reaches only its declared peers. The shared `mgmt` network, with 45 service entries joining it today (`ops/compose/mgmt-host/docker-compose.yml:628-629`), is divided into these per-pair networks. Neither measure replaces TLS.

7. **The remaining components move onto validated modules, each by the mechanism its language provides.**
   - Go (Ory Kratos and Hydra, Traefik, oauth2-proxy, NetBird signal and management, SPIRE, goat's own Go services): built with Go's FIPS 140-3 module (`GOFIPS140`), and run with `GODEBUG=fips140=on`. `fips140=only` is used wherever the component's probe shows it still works.
   - Rust (grant-crypto, grant-keyd, goat's Rust services): `aws-lc-rs` with its `fips` feature. All of them, and the data router image, share one `aws-lc-fips-sys` pin, recorded once and checked by the build.
   - C on OpenSSL (Postgres, nginx, strongSwan on the boundary host): OpenSSL 3 with a validated FIPS provider loaded and enforced (`default_properties = fips=yes`).
   - grant-crypto's ML-KEM (wire suite `v2-x25519-mlkem768`) comes from the validated module only if ML-KEM is inside that module's validated boundary. If it is not, the design doc says so, and the suite does not count as validated encryption.

8. **The boundary host serves every TLS endpoint on the same validated module as the data router, and states what cannot be.** WireGuard (the mesh and simple-bn stage 1) is not FIPS-approved and is named as such in the design doc. Real data across an organizational boundary uses stage 2 on validated IPsec ([ADR 1263](1263-simple-boundary-node-partner-ipsec-gateway-fails-closed-and-real-data-needs-a-validated-module.md) decision 8). The boundary monitor (`ops/simple-bn/bn_monitor.py`, plain HTTP on port 8740 today) serves TLS.

9. **WireGuard stays the mesh layer and is never counted as validated encryption.** It still carries reachability, peer identity at the network layer and a second layer of encryption. No document, panel or assessment cites it as the encryption of a hop.

10. **Each component is proved at runtime, not by what it links.** Each build pull request carries a probe with three parts. First, the component reports its module in FIPS mode from inside the running process: an in-process self-test result or a startup marker, as the data router's `goat FIPS: AWS-LC FIPS module active` does. Second, the hop accepts a handshake with approved algorithms and a valid client certificate. Third, the hop refuses a handshake offering only non-approved algorithms (ChaCha20-Poly1305) and, where it is mutual, one with no client certificate.

11. **Hops that carry no service data, or that TLS cannot carry, are listed by name as exceptions, never omitted.** These are STUN on coturn (address discovery), mesh DNS, the clevis-to-tang unlock exchange in the initramfs, the rathole carrier (it carries the client's own TLS through to Traefik untouched), and the operator's SSH. The design doc lists each with what protects it instead and whether that protection is validated.

12. **Sequencing.** Building starts now and runs in parallel with goatbuilder 1.0. It never takes a 1.0 critical-path slot and never blocks a 1.0 merge. Validation (every probe of decision 10 passing on the VM harness and on one standing goatnet) and deployment (every goatnet in the pin table running the validated builds and TLS hops) are the first rows of the fast-follow list after 1.0 in [`goatbuilder-v1-gate.md`](../design/goatbuilder-v1-gate.md). The goatdocs security page shows each hop's current protection plainly and this line's rows as designed, being built, until a probe moves them.

## Inventory of hops and their state today

Read from goatcore main at commit `3b3a898fb`. Placement: **same** = one machine (a Docker bridge or loopback); **cross** = between machines; **either** = depends on where a role lands. 96 hops in all. 11 are mutual TLS, 18 are TLS with only the server authenticated, and 49 are plain (14 of them protected only by WireGuard). 12 are Postgres connections without TLS. None uses `sslmode=verify-full`.

### Front door and its sidecars

| Hop | Placement | Today | Identity taken from | Evidence |
|---|---|---|---|---|
| Clients to Traefik `websecure` (443) | cross | TLS, server only; ChaCha20 offered | — | `ops/ansible/templates/traefik-acme/mgmt-dynamic.yml.j2:134-139` |
| Traefik to NetBird signal (10000) and management (80) | same | plain h2c | — | `ops/ansible/templates/traefik-acme/mgmt-dynamic.yml.j2:1112` |
| Traefik to Kratos (4433), the sign-in pages (3000), Hydra (4444) | same | plain HTTP | — | `ops/ansible/templates/traefik-acme/mgmt-dynamic.yml.j2:1119` |
| Traefik to each oauth2-proxy sidecar (4180): dashboard, id-console, relay-health, external services, compliance, isitup, consistency console | same | plain HTTP | — | `ops/ansible/templates/traefik-acme/mgmt-dynamic.yml.j2:1146` |
| Traefik to backends with no sidecar: relay-metrics ingest, Grafana, goat-docs, goat-get, the portal, intake, decoy | same or either | plain HTTP | — | `ops/ansible/roles/goat-zenoh-portal/templates/traefik-portal.yml.j2:160` |
| Traefik to external services at a mesh address (ADR 1178) | cross | plain HTTP, WireGuard only | — | `ops/ansible/templates/traefik-acme/mgmt-dynamic.yml.j2:1199-1215` |
| Traefik to the MinIO console (9001) | cross | plain; TLS server only when `minio_tls_enabled` | — | `ops/ansible/roles/minio/templates/traefik-minio.yml.j2:48-54` |
| Traefik forwardAuth to the id-console probation check | same | plain HTTP | not forwarded | `ops/ansible/templates/traefik-acme/mgmt-dynamic.yml.j2:375-378` |
| `roles/traefik` path to each `traefik_services` backend | same | plain HTTP | — | `ops/ansible/roles/traefik/templates/dynamic.yml.j2:176` |
| LAN Traefik overlay to signal, management, Kratos, Hydra, dashboard | same | plain | — | `ops/ansible/templates/lan-traefik/lan-mgmt-dynamic.yml.j2:232-264` |
| Observability Traefik to its backends, with forwardAuth | same | plain HTTP | **headers** `X-User-Email`, `X-User-Groups` | `ops/ansible/roles/obs-traefik/templates/route.yml.j2:30` |
| relay-health standalone Traefik to ntfy, oauth2-proxy, ingest | same | plain HTTP | — | `ops/ansible/roles/relay-health/templates/relay-health-traefik-dynamic.yml.j2:105-116` |
| Public clients to the mutual-TLS crutch Traefik | cross | mutual TLS | client certificate | `ops/ansible/roles/goat-public-mtls-crutch/templates/traefik-dynamic.yml.j2:19-20` |
| Crutch to management (TLS server only), signal and relay (plain) | cross | mixed | — | `ops/ansible/roles/goat-public-mtls-crutch/defaults/main.yml:63-65` |
| Smart card to the card-login nginx (8443) | cross | mutual TLS | client certificate | `ops/ansible/roles/icam-mtls-proxy/templates/nginx.conf.j2:24-31` |
| Card-login nginx to dex (5556) | same | plain HTTP | **headers** `X-Remote-User` | `ops/ansible/roles/icam-mtls-proxy/templates/nginx.conf.j2:32-40` |
| Traefik to caddy-proxy to upstreams (ADR 0814 hub) | same | plain HTTP | — | `ops/serve/docker-compose.yml:11-24` |
| Keycloak card variant (8480 published) | either | plain HTTP | **headers** `xforwarded` | `ops/ansible/roles/icam-keycloak-cac/templates/docker-compose.yml.j2:7` |
| Each oauth2-proxy sidecar to its upstream | same | plain HTTP | **headers** `PASS_USER_HEADERS`, `X-Auth-Request-*` | `ops/ansible/roles/oauth2-proxy-dashboard/templates/oauth2-proxy-dashboard.env.j2:19-21` |
| Sidecars to Hydra's issuer, through Traefik | same | TLS, server only | — | `ops/ansible/roles/oauth2-proxy-dashboard/templates/oauth2-proxy-dashboard.env.j2:91-93` |
| door-admit to its backend at a mesh address | cross | plain HTTP, WireGuard only | **JWT decoded without verifying its signature** | `ops/door-admit/door_admit.py:50-62` |

### Sign-in and databases

| Hop | Placement | Today | Evidence |
|---|---|---|---|
| Kratos, Hydra and their migrations to `postgres-a` | same | `sslmode=disable` | `ops/compose/mgmt-host/docker-compose.ory.yml:62` |
| Kratos to Hydra's admin API (4445, no authentication) | same | plain HTTP | `ops/ansible/roles/ory/templates/ory/kratos.yaml.j2:63-64` |
| Sign-in pages to Kratos (4433, 4434) and Hydra admin | same | plain HTTP | `ops/compose/mgmt-host/docker-compose.ory.yml:235-238` |
| id-console to Kratos admin and Hydra admin | same | plain HTTP | `ops/ansible/roles/id-admin-console/defaults/main.yml:142-143` |
| Other Kratos admin callers: onboard-runner, relay-health allowlist, portal, warrant | same | plain HTTP | `ops/ansible/roles/onboard-runner/defaults/main.yml:38` |
| Kratos to an external card-login provider | cross | TLS, server only | `ops/compose/mgmt-host/docker-compose.ory.yml:110-116` |
| Kratos to SMTP (587) | cross | STARTTLS | `ops/ansible/roles/ory/defaults/main.yml:167-168` |
| Operator-IdP Kratos and Hydra to their Postgres | same | `sslmode=disable` | `ops/ansible/roles/operator-idp-kratos/defaults/main.yml:36` |
| Kratos database replication to a peer Postgres | cross | no TLS, WireGuard only | `ops/ansible/roles/ory-narrow-repset/tasks/per_subscription.yml:87` |
| NetBird management and bootstrap to `postgres-a`, as superuser | same | `sslmode=disable` | `ops/compose/mgmt-host/docker-compose.yml:311` |
| id-console and portal stores to `postgres-a` | same | `sslmode=disable` | `ops/ansible/roles/id-admin-console-store/defaults/main.yml:98` |
| SPIRE server datastore to `postgres-a` | same | `sslmode=disable` | `ops/ansible/roles/spire/templates/server.conf.j2:52` |
| admit-audit and postgres-exporter to `postgres-a` | same | `sslmode=disable` | `ops/compose/mgmt-host/docker-compose.admit-audit.yml:61` |
| onboard-runner to the Kratos database | same | no TLS | `ops/ansible/roles/onboard-runner/templates/onboard-runner.env.j2:86` |
| Spock subscriber to publisher | cross | no TLS, WireGuard only | `ops/ansible/roles/spock-mesh-peering/tasks/per-database.yml:130` |
| Streaming standby to primary | cross | `sslmode=prefer` against a server with no TLS: plain, on the LAN | `ops/ansible/roles/postgres-streaming-replication/tasks/main.yml:371` |
| snitch to its database; TAK server to its database | same | no TLS | `ops/snitch/docker-compose.yml:40` |
| `postgres-a` itself: published on all addresses, every `pg_hba` line `host`, no `ssl` setting | — | no TLS offered | `ops/postgres/spock/conf/pg_hba.conf:10-63` |

### Mesh control, relay and boundary host

| Hop | Placement | Today | Evidence |
|---|---|---|---|
| NetBird peer to signal (10000) | cross | plain gRPC, WireGuard only | `ops/ansible/templates/management.json.j2:93` |
| Signal to the federation proxy, and the proxy to a peer signal | same, cross | plain; peer leg WireGuard only, bearer token | `ops/ansible/templates/federation-proxy-haproxy.cfg.j2:5-9` |
| Federation proxy backup path through the relay | cross | TLS, server verified | `ops/ansible/templates/federation-proxy-haproxy.cfg.j2:82` |
| NetBird management to Hydra's keys | same | TLS, server only | `ops/compose/mgmt-host/docker-compose.yml:327-341` |
| Peer to goat-relay (33073) and to the NetBird relay | cross | TLS, server only | `ops/ansible/roles/goat-relay/defaults/main.yml:20` |
| Peer to coturn STUN (3478) | cross | plain, no data carried | `ops/ansible/roles/coturn/templates/turnserver.conf.j2:14-15` |
| Internet to relay haproxy to tunnel | cross | client TLS passed through | `ops/ansible/templates/haproxy-ingress.cfg.j2:44-61` |
| haproxy health checks to tunnels | same | TLS, `verify none` | `ops/ansible/templates/haproxy-ingress.cfg.j2:79` |
| rathole client to relay server (2333) | cross | Noise, shared token | `ops/ansible/templates/server.toml.j2:13-17` |
| Relay to the management metrics ingest | cross | TLS, server only, bearer | `ops/ansible/roles/goat-relay/defaults/main.yml:165-167` |
| Peer to relay DNS (53) | cross | plain DNS | `ops/ansible/relay-server.yml:476-481` |
| simple-bn sender to its receiver | cross | stage 0 none, stage 1 WireGuard, stage 2 IPsec on Ubuntu's OpenSSL | `ops/ansible/roles/simple-bn/templates/swanctl-simple-bn.conf.j2:24-56` |
| simple-bn fabric sender to the router | either | mutual TLS | `ops/simple-bn/simple_bn_sender.py:1272-1281` |
| Operators to the boundary monitor (8740) | cross | plain HTTP inside WireGuard or IPsec | `ops/simple-bn/bn_monitor.py:312` |

### Data fabric, applications and SPIRE

| Hop | Placement | Today | Evidence |
|---|---|---|---|
| Every Zenoh client to the router (7447): health meters, audit-subscriber, grant-keyd, crypto-posture, consistency console, onboard-runner, warrant | same or cross | mutual TLS; the FIPS image is validated, the clients are not | `ops/ansible/roles/goat-zenoh/templates/config.json5.j2:246-253` |
| Router to router federation; partner to the edge router (7448) | cross | mutual TLS | `ops/ansible/roles/goat-zenoh-edge/templates/config.json5.j2:26-54` |
| Federation republisher and ingress gateway to routers | either | mutual TLS when the endpoint is `tls/`; no name check | `ops/federation/republisher/src/main.rs:544-558` |
| Portal, crypto-posture, peer-health to the router's REST (8000) | same | plain HTTP, no authentication | `ops/ansible/roles/goat-zenoh/templates/config.json5.j2:295-313` |
| grant-keyd to the portal (8090) | same | plain HTTP, bearer | `ops/ansible/roles/grant-keyd/defaults/main.yml:99` |
| id-console and onboard-runner to the portal | same | plain HTTP | **header** `X-Goat-Operator-Actor`, `ops/goat-zenoh-portal/internal/api/auth.go:94-96` |
| onboard-runner to id-console (9443) | same | mutual TLS with SPIFFE certificates, off by default | `ops/ansible/roles/onboard-runner/defaults/main.yml:131-137` |
| Portal to MinIO (9000) | cross | plain HTTP, WireGuard only | `ops/ansible/roles/goat-zenoh-portal/defaults/main.yml:476` |
| audit-subscriber to MinIO | either | TLS, server only | `ops/ansible/roles/audit-subscriber/tasks/main.yml:78` |
| oauth2-proxy (compliance) to aws-sigv4-proxy to the compliance function | same, cross | plain, then TLS server only | **headers** `X-Auth-Request-*`, `ops/ansible/roles/compliance-proxy/templates/oauth2-proxy-compliance.env.j2:54-61` |
| Alertmanager to the dead-man receiver (9099) | cross | plain HTTP, WireGuard only | `ops/ansible/roles/deadman-watch/defaults/main.yml:29-30` |
| clevis in the initramfs to tang (7500) | cross | plain HTTP inside WireGuard | `ops/ansible/roles/tang-server/defaults/main.yml:5-6` |
| dockerd to the registry mirror; apt to apt-cacher-ng | cross (LAN) | plain HTTP | `ops/ansible/roles/docker-engine/defaults/main.yml:62` |
| SPIRE agent to SPIRE server (8081) | same or cross | mutual TLS after join-token attestation | `ops/ansible/roles/spire/templates/agent.conf.j2:13-30` |

### Monitoring

| Hop | Placement | Today | Evidence |
|---|---|---|---|
| Prometheus to local exporters (signal, Traefik, grant-keyd and others) | same | plain HTTP, no authentication | `ops/compose/goat-obs/prometheus/prometheus.yml:30-161` |
| Prometheus to node-exporter and signal on other hosts | cross | plain HTTP; WireGuard only, or the LAN before the control-plane tunnel is up | `ops/ansible/roles/obs-host/templates/prometheus.yml.j2:50-84` |
| Grafana to Prometheus and Alertmanager | same | plain HTTP | `ops/compose/goat-obs/grafana/provisioning/datasources/prometheus.yml:29` |
| Operators to Prometheus, Alertmanager, Grafana on the mesh address | cross | plain HTTP, WireGuard only; Prometheus and Alertmanager unauthenticated | `ops/ansible/roles/obs-host/templates/docker-compose.yml.j2:8-20` |
| blackbox `tls_connect` probes | cross | TLS, `insecure_skip_verify` | `ops/compose/goat-obs/blackbox/blackbox.yml:44-135` |
| OpenTelemetry collector receivers and export | same | plain (`tls: insecure: true`) | `ops/ansible/roles/otel-collector/templates/otel-config.yaml.j2:15-21` |
| Vector log shipping to an external collector or S3 | cross | TLS, server only | `ops/ansible/roles/goat-logship/templates/vector.yaml.j2:597-652` |
| Alertmanager to paging and mail services | cross | TLS, server only | `ops/ansible/roles/obs-host/templates/alertmanager.yml.j2:48` |

### Capabilities and networks today

Of 154 compose services, 20 drop all capabilities, 41 drop `NET_RAW` only, and 93 drop nothing, among them the data router, MinIO, the observability stack and the operator-IdP stack. Two add `NET_RAW` back on purpose: blackbox (`ops/compose/goat-obs/docker-compose.yml:225`) and snitch. No compose file gives a service pair its own network. 45 service entries join the shared `mgmt` network, and about 15 health meters share the data router's default network.

## Alternatives considered

- **Keep ADR 0103's boundary-only rule, with WireGuard as the protection inside a goatnet.** This is the least work, and WireGuard is fast and simple. Rejected: its algorithms are not FIPS-approved, and it does nothing for hops on one machine, where any container with `NET_RAW` or host root reads the traffic.
- **Segment instead of encrypting: one network per service pair, `NET_RAW` dropped, plain HTTP behind it.** This removes most bridge sniffing at low cost. Rejected as the control, kept as defense in depth (decision 6): host root still reads every hop, the segments are configuration that drifts, and zero-trust guidance expects encryption and authentication on each hop, not a trusted network segment.
- **A service mesh with sidecar proxies (Envoy or Linkerd) that add mutual TLS to every hop.** This gives uniform TLS without changing each service. Rejected for now: a sidecar per container on single-board and small hosts is a large footprint, the sidecars would themselves need validated builds, and the plain hop from sidecar to service inside the shared network namespace remains. Revisited if the per-component work stalls (see the revisit triggers).
- **Encrypt every hop, but on stock crypto libraries, and seek validated modules later.** This is faster to build. Rejected: the authorization this line serves needs validated encryption in transit, and doing the TLS work twice costs more than choosing the module once per language.
- **Certificates from the site CA alone, without SPIRE.** One authority to run. Rejected as the default: the site CA signs by hand on the operator's laptop with one-year leaves and no revocation ([ADR 0407](0407-internal-x509-ca-for-service-tls.md)), and its Ed25519 chain is not yet measured as accepted in each module's approved mode. SPIRE issues short-lived ec-p256 workload certificates automatically.

## Consequences

**Positive.**
- Every hop is encrypted and both ends authenticated on certified cryptography. Reading a service's traffic then requires its private key, not a foothold on the same bridge.
- Identity headers stop being trusted on the strength of a network position.
- One mechanism per language (Go's module, `aws-lc-rs` FIPS, the OpenSSL FIPS provider) covers every component, and one `aws-lc-fips-sys` pin replaces the two versions in the tree today (0.13.11 in `ops/zenoh/pqc-image/Dockerfile.fips:50`, 0.13.13 in `ops/zenoh/pqc-image/fips-probe/Cargo.toml:34`).
- Each claim rests on a runtime probe, so the security page and an assessor read measured state.

**Negative.**
- Large build scope: about 60 hops change transport, 93 services gain a capability drop, the shared `mgmt` network is divided, and six upstream Go programs are rebuilt rather than pulled.
- Validated modules lag new algorithms. A component whose upstream needs an algorithm outside the approved set (ChaCha20 for mobile clients, Ed25519 chains) needs a configuration change or a named exception.
- SPIRE becomes a dependency of every service start. A SPIRE outage past certificate lifetime stops hops, so the design doc owns the lifetime and the agent's cache behaviour in island mode.
- `GODEBUG=fips140=only` may break upstream code paths that call non-approved algorithms. Each such component runs with `fips140=on` and says so.
- CPU cost of TLS on every same-machine hop, which is unmeasured on the small hosts.

## Assessor view (SCA-R)

This decision implements SC-8 and SC-8(1) (transmission confidentiality and integrity, by cryptographic protection) and SC-13 (cryptographic protection, FIPS-validated) for every internal hop, not only the system boundary, and IA-3 and IA-9 (device and service identification and authentication) through mutual TLS with SPIFFE identities. It also implements SC-23 (session authenticity), AC-4 (information flow, through per-pair networks) and SC-7(21) (isolation of system components). The WireGuard waiver ([ADR 0607](0607-wireguard-fips-waiver.md), `../compliance/waivers/wireguard-fips-validation.md`) narrows: WireGuard is no longer offered as a compensating control for confidentiality between services, only as a network-layer control. The pathway is consistent with a cATO that cites NIST SP 800-207 and the DoD Zero Trust Reference Architecture's data-in-transit and micro-segmentation capabilities. The residual risk until each component's probe passes is the current state in the inventory above, and the goatdocs security page states it hop by hop. The named exceptions of decision 11 carry no service data or are protected by validated TLS inside them.

## Trigger conditions for revisit

- A component cannot run with its validated module in approved mode after its probe has been attempted, and no configuration change fixes it. Its hop then needs a named exception or a replacement component.
- The per-component work cannot keep pace with goatbuilder's release cadence. A sidecar service mesh with validated proxies is then reconsidered.
- A validated module's certificate moves to the CMVP historical list, or the module that a pin names is no longer the validated version.
- ML-KEM enters, or leaves, the validated boundary of the module grant-crypto uses.
- The measured TLS cost on a small host exceeds what its workload can absorb.
