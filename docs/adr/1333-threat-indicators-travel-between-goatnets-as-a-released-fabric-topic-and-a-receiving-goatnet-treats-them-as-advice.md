# ADR 1333 — Threat indicators travel between goatnets as a released fabric topic, and a receiving goatnet treats them as advice

| Field | Value |
|---|---|
| Status | Proposed |
| Date | 2026-12-11 |
| Repo scope | goat core |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 1020](1020-zenoh-federated-peering-trust-model.md), [ADR 1027](1027-partner-release-set-governance.md), [ADR 1090](1090-microscope-per-entity-behavior-lens.md), [ADR 1091](1091-quarantine-isolation-lane.md), [ADR 1157](1157-cross-sovereign-federation-edge-terminated.md), [ADR 1224](1224-transit-is-one-hop-unless-the-owner-marks-a-general-release.md) |

## TL;DR (for a layperson)

When one goatnet sees an attack, the goatnets it is federated with should hear about it quickly: which addresses, files or behaviour to watch for. Today fixes reach every goatnet through the shared build, but a sighting does not. This decision carries those sightings, called threat indicators, over the same data fabric and the same release rules every other shared data set uses, so no new service is needed. A goatnet that receives an indicator shows it to its own administrators and acts on it only when one of them decides to: another goatnet's report never changes access rules by itself.

## Context

Goatnets that federate already share data one-to-many: a producer publishes under `release/<release-set>/<topic>`, and the release gateway forwards each path to the current members of that release set ([ADR 1027](1027-partner-release-set-governance.md)). Inbound partner data arrives origin-attributed and quarantined ([ADR 1020](1020-zenoh-federated-peering-trust-model.md)). Released data goes one hop unless its owner marks it for general release ([ADR 1224](1224-transit-is-one-hop-unless-the-owner-marks-a-general-release.md), proposed).

A goatnet's administrators already find suspect behaviour (microscope, [ADR 1090](1090-microscope-per-entity-behavior-lens.md)) and move a peer to quarantine ([ADR 1091](1091-quarantine-isolation-lane.md)). What they learn stays inside that goatnet. A neighbouring goatnet facing the same attacker finds out separately, or not at all.

An indicator shared between organizations is also an attack surface: a forged or mistaken one that triggers automatic blocking lets one party switch off another's access. Any sharing design has to keep the receiving goatnet in charge of its own access rules.

## Decision

1. **Indicators are a released fabric topic.** A goatnet publishes threat indicators under `release/<release-set>/security/indicators/<id>`, where `<release-set>` is the set of partners it chooses to tell. Release-set membership, forwarding and one-hop transit work exactly as for any other released data (ADRs 1027 and 1224). No new service, port or store is added.
2. **The payload is a STIX 2.1 bundle.** Each sample is one JSON bundle in Structured Threat Information Expression (STIX) 2.1 holding `indicator` objects (and the `identity` of the publishing goatnet), so tools that already read STIX can consume it unchanged. The `<id>` is the STIX indicator id; a revoked or expired indicator is republished with `revoked: true` or its `valid_until`.
3. **Publishing is an administrator act.** Only a principal holding the goatnet's administrator role may publish on `release/*/security/indicators/**`; the fabric access list refuses anyone else. Nothing publishes an indicator automatically.
4. **A received indicator is advice, never an action.** Inbound indicators land origin-attributed under ADR 1020's quarantine, are listed for the receiving goatnet's administrators with their origin, and change no access rule, group or route. Acting on one (watching a peer, quarantining it under ADR 1091) is a separate decision by a receiving administrator, recorded in that goatnet's audit log.
5. **Onward sharing follows ADR 1224.** A receiving goatnet does not forward another goatnet's indicator; it may publish its own indicator that cites the original's id.

Build state: designed, not built. The first build is the access-list rule (decision 3), the listing for administrators (decision 4) and a `goat` verb to publish and revoke an indicator; each records its state in a `docs/design/` document when built.

## Alternatives considered

The chosen option, a released fabric topic, wins because it reuses the release, transit and quarantine rules every federated goatnet already runs, and adds no server any party must keep up for the others.

**A shared indicator service (a threat-intelligence platform, or a server for Trusted Automated Exchange of Intelligence Information, TAXII) hosted by one party.** Mature tooling, but it puts every goatnet's sharing behind one party's server and availability, which conflicts with each goatnet staying sovereign and running when cut off (ADRs 0206 and 1157). TAXII remains available to a goatnet that wants to export its own received indicators to such a tool locally.

**Automatic blocking on a received indicator.** Fastest response, but a forged or mistaken indicator from one partner would cut off another goatnet's people or systems. Rejected: the receiving goatnet keeps its access rules.

**Email or a chat channel between administrators.** Works today with nothing built, but indicators arrive unstructured, unattributed and unrevocable, and cannot be read by tools.

## Consequences

**Positive.** A sighting on one goatnet reaches its federated partners over the fabric they already run, in a format their tools read. Revocation travels the same way. Each goatnet stays in charge of its own access rules.

**Negative.** Indicators are only as good as the administrators who publish them; there is no automatic feed. A receiving goatnet that never reviews its list gains nothing. Indicator content may itself be sensitive, so a publisher chooses the release set with the same care as for any released data.

### Failure modes and rollback

| Part | Failure | What administrators see | Detection | Rollback |
|---|---|---|---|---|
| Publish | A mistaken or forged indicator is published | A wrong entry in partners' lists, attributed to the publisher | The publisher or a receiving administrator questions it; publication is in the audit log | The publisher republishes it with `revoked: true`; no receiving access rule changed, so nothing else is undone |
| Forwarding | The release gateway or federation link is down | No new entries from that partner | The federation health checks a goatnet already runs | The publisher republishes its active indicators once the link is back |
| Access list | A non-administrator can publish | Entries from an unexpected principal | The fabric access-list probe for the indicator key | Restore the access-list rule; revoke the entries |
| Receiving list | The listing for administrators does not render | Indicators arrive but are not shown | The listing's own health check | The indicators stay in the fabric; fixing the listing shows them |

## Assessor view (SCA-R)

Supports SI-5 (security alerts, advisories and directives) and IR-4(8) (correlation with external organizations) by giving each goatnet a structured, attributed channel to its federated partners. AC-3 and AC-4 are preserved: the receiving goatnet's access enforcement is unchanged by inbound data, and release is governed by the existing release-set rules. Publication and every action taken on a received indicator are audit events (AU-2), held in the tamper-evident audit log ([ADR 0811](0811-audit-log-integrity.md)). Residual risk: a mistaken indicator leads an administrator to a wrong action; compensated by origin attribution and the requirement that a person decides.

## Trigger conditions for revisit

- A federated partner requires automatic enforcement of indicators from a named source it trusts.
- Indicator volume makes per-administrator review impractical.
- A goatnet must exchange indicators with an outside sharing body that accepts only TAXII.
- STIX 2.1 is replaced by a successor standard in the tools goatnet operators use.
