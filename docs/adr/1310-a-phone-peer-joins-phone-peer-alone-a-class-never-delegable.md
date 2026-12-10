# ADR 1310 — A phone peer joins PHONE-PEER alone, a class that is never delegable

| Field | Value |
|---|---|
| Status | Proposed (2026-12-08). Until it is accepted, `join-node` refuses a phone peer at its first phase (GB-430), because the type declares no NetBird group |
| Date | 2026-12-08 |
| Repo scope | goat core (`ops/goatbuilder/targets/phone-peer.yaml`, `crates/goatbuilder/src/joinnode.rs`, `ops/ansible/netbird_acl_taxonomy.yml`); each deployment's rule intents hold the class's rules |
| Supersedes | — |
| Superseded by | — |
| Amends | [ADR 1275](1275-a-machine-join-node-adds-joins-the-netbird-group-its-type-declares.md) (a row 2h for the phone-peer type; 2e's reserved tiers gain `PHONE-PEER`) |
| Related | [ADR 1300](1300-a-scapegoat-machine-joins-scapegoat-alone-a-class-never-delegable.md) and [ADR 1284](1284-a-first-bite-machine-joins-first-bite-alone-a-class-never-delegable.md) (classes decided the same way), [ADR 1219](1219-peering-edge-on-the-mesh-reaches-only-the-core-router.md) (`FABRIC-CORE` and the outbound shape), [ADR 1175](1175-handsets-join-on-the-stock-netbird-app-and-a-handset-key.md) (`HANDSET`, a person's phone), [ADR 1257](1257-every-machine-kind-is-a-goatbuilder-build-target-type-declared-as-data.md) (target types as data), `docs/design/phone-peer-profile.md` (the design) |

## TL;DR (for a layperson)

A phone peer is a phone that joins a goatnet as an ordinary machine on the private network: it runs its own data router and reports its health, but keeps no copy of the goatnet's databases. When goatbuilder adds one, the phone must join the right group on the private network, and today goatbuilder refuses because no decision says which group. This decision gives it its own group, `PHONE-PEER`, which only phone peers join and only the operator may enrol. The group's router may reach the site's data router and name server, the site's monitoring machine may read its health figures, and only an administrator may connect to it. If we had chosen differently, a phone that is often off and out of reach would hold the groups of the site's own servers, which reach everything.

## Context

`join-node` phase 10 enrols a machine on the mesh with a setup key that carries the NetBird groups its type declares (`mesh_groups:`, [ADR 1275](1275-a-machine-join-node-adds-joins-the-netbird-group-its-type-declares.md) decision 1). A type that declares none, other than core and phone, is refused before the machine changes (GB-430).

The phone-peer type (`ops/goatbuilder/targets/phone-peer.yaml` and `docs/design/phone-peer-profile.md`, both added by #2873) is a phone that is a node at a site and not a replication member. In phase 13 it runs its own Zenoh router and a node exporter bound to its mesh address, and nothing else of the site. It declares no group, so its join is refused at the first phase.

The full phone member (`--class phone`) takes the groups of the founder's own peer, `INFRA` and the management hosts' tier, because it runs the site's management and is part of the substrate. A phone peer runs no management, no database and no identity service, so the substrate's groups would give it reach it does not need: `INFRA` is reachable from and reaches every peer (rule A). Its needs are three: its router reaches the site's core router, the site's monitoring reads its node exporter, and an administrator reaches it to finish the join (phases 11 to 14) and to read it afterwards.

ADR 1275 2a, 2b, 2f, ADR 1284 and ADR 1300 settled the same question for five other types the same way: a node class of its own, never delegable, declared by that one type only, its rules in each deployment's intents, and the public `zagros` taxonomy listing the class with no rules, so a site without them refuses the join (GB-431). `join-node` already enforces that form (`DECLARABLE_GROUPS`, `RESERVED_GROUPS` and the GB-431 checks in `crates/goatbuilder/src/joinnode.rs`).

## Decision

1. **The site's taxonomy gains a node class `PHONE-PEER`, never delegable.** No custodian self-service: like `VENDOR-GATEWAY`, `SCAPEGOAT` and `BREAKGLASS`, only the operator enrols it, through `join-node`.
2. **Its reach.** All rules are one way (`bidirectional: false`):
   - `phone-peer → fabric-core` on tcp 7447 (port-set `fabric`): its router to the site's core router, the outbound rule `PEERING-EDGE` has (ADR 1219);
   - `phone-peer → infra (mesh dns only)` on udp 5353 (port-set `mesh-dns`): the mesh nameserver;
   - `infra → phone-peer` on tcp 9100 (the node exporter role's default `node_exporter_port`): the site's obs machine, which sits in `INFRA` (ADR 1275, row obs), reads its node exporter;
   - `platform-admin → phone-peer` on tcp 22 (port-set `shell`): how `join-node` finishes it in phases 11 to 14.

   It has no lateral reach and is never a `P2P` destination. No other phone peer, and no member of any other class, reaches it.
3. **The phone-peer type declares `mesh_groups: [PHONE-PEER]`, and only that type may declare it.** `join-node` phase 10 mints its setup key with exactly `PREFIX-PHONE-PEER` for the machine's scope, and no other group. `PHONE-PEER` joins ADR 1275 2e's reserved tiers, so no overlay's type may declare it. The full member keeps the founder peer's groups; this changes nothing for `--class phone`.
4. **The rules are each deployment's.** Each deployment's rule intents carry them, as they carry `SCAPEGOAT`'s. The public `zagros` taxonomy lists the class with no rules, so a site whose intents lack them fails closed. Before the machine changes, `join-node` refuses unless the site's taxonomy has the group and a one-way rule of its intents lets `PLATFORM-ADMIN` reach it on SSH (GB-431, the check 2a, 2b and 2f use).
5. **What it may publish stays the fabric's rules.** This class grants transport to the core router only. Which keys a phone peer's router may carry, and who may read them, are the fabric's write and read rules. Nothing here grants a key or a reader.

## Alternatives considered

- **The founder peer's groups, as `core` and `phone` take.** `INFRA` reaches and is reached by every peer, and the management hosts' tier is for machines that run management. Rejected: a phone peer runs neither, and a phone is the machine most likely to be lost.
- **`HANDSET` (ADR 1175).** A device attribute held beside `OBSERVER` by a person's phone, in no ACL rule, and a person's device tier that no type declares (ADR 1275 2e). Rejected: a phone peer is a machine of the goatnet, not a person's device, and it needs rules `HANDSET` has none of.
- **`VENDOR-GATEWAY` or `SCAPEGOAT`, as they stand.** The same outbound shape, but neither lets the obs machine read a node exporter, and each is reserved to its one type. Rejected.
- **`KID` or another delegable gear class.** Its rules are whatever a site's gear intents give every member. Rejected, for 2a's reason: a machine a site's own staff could enrol must not get reach chosen for another class.

## Consequences

**Positive.**
- `join-node` can build a phone peer end to end, on a site whose intents carry the class's rules.
- Every member of `PHONE-PEER` is a phone peer, so its rules and its acceptance rows can be read as the phone peer's.
- A lost or stolen phone peer reaches the core router's fabric port and the nameserver, and nothing else on the mesh.

**Negative.**
- A deployment must write `PHONE-PEER`'s rules before it can join a phone peer; until then its run is refused (GB-431).
- One more class in every site's taxonomy.
- The obs rule names `INFRA`, the smallest group that holds the obs machine, so the site's management hosts may also read the node exporter.
- `join-node` checks that the admin's one-way SSH rule exists, not that the site's intents grant nothing more. The narrowing check and the ACL assertions hold the applied ACL to decision 2.

## Assessor view (SCA-R)

Access control by group membership (AC-3, AC-4, AC-6): a phone peer's reach comes from one declared group, named in a reviewed type file, which only that type may declare and only the operator may enrol (AC-2). Its enrolment is refused unless the site's declared rules give an administrator its one way in. Configuration management (CM-2, CM-3) holds the group in the type file and the refusals in code with tests. Information flow over the fabric stays under the fabric's own write and read rules (AC-4), unchanged here. Monitoring (SI-4) reads the node over one port from the obs machine's group. The residual risk is a site's rules for the class granting more than decision 2 describes; the narrowing check and the ACL assertions (ADR 1126) remain the control for the applied ACL. No waiver is needed.

## Trigger conditions for revisit

- A local service on a phone peer needs a site's identity service (tcp 443 to `INFRA`), or reach beyond decision 2.
- A phone peer's health publishers need a destination other than the core router's fabric port.
- A site wants phone peers to reach each other.
