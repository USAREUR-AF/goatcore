# ADR 1331 — Logs reach the monitoring hosts over the site LAN, Vector to Vector, with mutual TLS on SPIFFE certificates

| Field | Value |
|---|---|
| Status | Proposed. Built in part: `roles/obs-log-receiver` and goat-logship's `templates/vector-obs-sink.yaml.j2`, off by default, measured by `tests/test_obs_log_receiver.py`; goat-logship reading the sink file with its own spiffe-helper: designed |
| Date | 2026-12-11 |
| Repo scope | goat core: `ops/ansible/roles/obs-log-receiver/`, `ops/ansible/obs-log-receiver.yml`, `ops/ansible/roles/goat-logship/` |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 1326](1326-every-connection-between-machines-rides-netbird-and-the-site-management-links-are-the-named-exception.md) (decision 2: logs shipped to obs run on the site management LAN), ADR 1078 (goat-logship, OCSF logging), [ADR 1302](1302-every-hop-is-encrypted-and-authenticated-on-a-fips-140-3-validated-module.md) (decision 4, SPIFFE certificates from the site's SPIRE) |

## TL;DR (for a layperson)

Every machine at a site already collects its own security logs. This record sends a copy of them to the site's two monitoring machines over the site's own network, so the monitoring machines can still see what is happening when the site's private network software is the thing that broke. Both ends prove who they are with certificates from the site's own certificate authority, and nothing else on the network can send logs in or read them on the way.

## Context

ADR 1326 decision 2 names the monitoring hosts' collection from the site's machines, scrapes and logs, as one of the three links that run on the site's management LAN without NetBird, each admitting only its named peers and carrying its own authentication and encryption. Each machine runs goat-logship, a Vector collector that normalises host and fabric security events to OCSF (ADR 1078) and ships them off the host. Obs A and Obs B run OpenObserve. No log path between the two exists yet.

## Decision

1. **Vector to Vector.** goat-logship sends to a Vector receiver on each obs host with Vector's own `vector` sink and source. The receiver writes to OpenObserve on the same host over its local HTTP ingest, through a disk buffer.
2. **Mutual TLS on SPIFFE certificates from the site's SPIRE.** The receiver admits any workload certificate the site's SPIRE issues, from the site's machines: it requires a client certificate that chains to the site's trust bundle (`verify_certificate`), and the host firewall row of decision 3 limits the senders to the site's machines. Vector's `vector` source checks no client name, so admission is the site's trust domain plus the firewall. The sender checks the receiver's certificate against the bundle and the receiver's DNS name, which it dials and resolves to the receiver's LAN address (`verify_hostname`). Each side's spiffe-helper writes and rotates its SVID; the obs host takes its SVID from the SPIRE agent it runs.
3. **On the site LAN only.** The receiver's port is published on the obs host's site LAN address alone. A host firewall row admits it from the site's machines (ADR 1326 decision 8).
4. **Each machine sends to both obs hosts,** one sink per receiver, each with its own disk buffer, so one obs host down does not stop the other's copy.

## Alternatives considered

- **Logs over NetBird to the obs hosts.** Rejected by ADR 1326: monitoring is most needed when the mesh is the fault.
- **OTLP to the OpenTelemetry Collector on obs.** goat-logship is Vector, and its events are OCSF records, not OpenTelemetry logs; a conversion step adds a component for no gain.
- **Syslog over TLS.** Vector supports it, but it carries lines, not the structured OCSF records, and gives no backpressure to the sender.

## Consequences

**Positive.** A site's logs reach both monitoring hosts with the mesh down. The link carries its own mutual TLS, and the certificates rotate with SPIRE's.

**Negative.** Vector's TLS is not on a validated module; the hop's module is recorded in `validated-encryption-every-hop.md` as for the other monitoring hops. Each machine holds a disk buffer per receiver.

## Assessor view (SCA-R)

SC-7: the receiver listens on the site LAN address only, admitted from the site's machines. SC-8: TLS 1.3 with mutual authentication. IA-3: each end authenticates with its SPIFFE certificate from the site's SPIRE. AU-9(2): the logs are copied to two separate hosts.

## Trigger conditions for revisit

- goat-logship moves off Vector.
- A validated module is available to Vector's TLS.
- The obs pair moves to a different site from the machines it monitors.
