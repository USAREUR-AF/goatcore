# ADR 1285 — grant-keyd is single-homed at the founder: one writer of keys/** per goatnet

| Field | Value |
|---|---|
| Status | Proposed. Built in the change that adds this record: the standby a joining site declares, its refusal (GB-487), the router's grant, the gauge and the per-site alert |
| Date | 2026-12-03 |
| Repo scope | goat core (`crates/goatbuilder/src/joinnode.rs`, `ops/ansible/roles/grant-keyd/`, `ops/ansible/roles/goat-zenoh/templates/config.json5.j2`, `ops/grant-crypto/keyd/`, `ops/compose/goat-obs/prometheus/rules/grant-keyd.yml`, `ops/pins/fleet-pins.yaml`) |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 1164](1164-per-site-spire-trust-domains.md) (a SPIRE trust domain per site, which gives each joining site a key service of its own), [ADR 1084](1084-block-64r-mgmt-repset-and-two-node-federation.md) §D3 (single-homed admin surfaces, a different class), [ADR 1165](1165-island-mode-multi-writer-every-site-admits.md) (which writes stay at one site) |

## TL;DR (for a layperson)

Encrypted data on a goatnet is opened with keys that one program, the key service, hands
out to the people allowed to read it. If two key services handed out keys at once, readers
could get two different answers about who may read what. So a goatnet has exactly one key
service that hands out keys, at its first site. Every other site runs a copy that is
switched on and connected but stays silent, ready for the day an operator moves the job to
it. Moving the job is designed and not built yet.

## Context

grant-keyd signs and publishes the key bundles of each release-set on `keys/**`. A bundle
carries the release-set's generation; a member reads the newest. Two key services
publishing for the same release-set would each mint their own generations from their own
view of the audience, so a revoke written at one could be undone by the other's next
bundle.

ADR 1164 gives each site its own SPIRE server, and join-node runs a key service at each
joining site so the site holds a working one. Until this record, the rule that only one of
them publishes was written in one place only: `single_homed_role: A` for `grant-keyd` in
`ops/pins/fleet-pins.yaml`. The deployment doctrine's single-homed row covers the admin
surfaces of ADR 1084 §D3 and does not name grant-keyd.

## Decision

1. **One writer of `keys/**` per goatnet: the founder site's grant-keyd**, on its
   `router_role` A host (`single_homed_role: A` in `ops/pins/fleet-pins.yaml`).
2. **Every other site's grant-keyd runs in standby, and the site declares it.**
   `grant_keyd_standby: true` in the site's own `group_vars/<site>_hosts`, so every run of
   `grant-keyd-deploy.yml` for the site keeps it. join-node refuses a joining site's plan
   without it, with it false, or with it in `group_vars/all` (GB-487). In standby the
   daemon runs, holds its SVID and its router connection, reports health, and publishes
   nothing.
3. **A standby cannot write `keys/**`.** At a site that declares the standby, the router
   grants the key service's identity (`infra-keyd`) read and deliver only, not the
   `infra-w-keys` rule.
4. **Each key service reports its role.** grant-keyd exports `grant_keyd_standby` (1 in
   standby, 0 for the writer). `GrantKeydMoreThanOneWriter` fires when more than one key
   service scraped by one Prometheus reports 0. Each site's Prometheus scrapes its own
   site.
5. **Designed, not built:**
   - Moving the writer to another site (a standby taking over).
   - A goatnet-wide check from the key service's side: a standby that receives a
     `keys/**` bundle signed by a signer other than the goatnet's writer counts it in a
     metric, so a second writer anywhere on the goatnet is seen at every standby site.

## Alternatives considered

**A writer at every site, each signing for its own site.** Each site could rotate keys
while cut off. Recipients would have to trust every site's signer for every release-set,
and two sites could publish different generations for one release-set during a partition,
with no rule for which wins. Rejected for now; trigger 1 reopens it.

**No key service at a joining site until it takes over.** Simpler, but the site would
hold no working key service to move the job to, and the takeover would start from a cold
deploy. The standby costs one idle container per site.

**Leave the rule in the pins file alone.** The pins record which host runs it; they do not
say why a second writer is refused, and code citing only the pins gives a reviewer no
decision to check against.

## Consequences

**Positive.** A second writer is refused when join-node makes the plan, refused by the
router if deployed anyway, and visible on the site's alerts. Each joining site holds a
ready key service.

**Negative.** While the founder site is cut off, no other site rotates keys: a grant or
revoke made elsewhere is not distributed until the founder is back. Containment of a
revoke in that window is on the read side, by withdrawing the release-set's scope at the
edge (grant-keyed-encryption, ADR 1169). The per-site alert does not see a writer at
another site until the goatnet-wide check in decision 5 is built.

## Assessor view (SCA-R)

This concentrates key distribution (SC-12, key establishment and management) in one
service per goatnet, with the write right enforced by the data fabric's access control
(AC-3, AC-6) and not only by configuration. A misconfigured second writer is refused at
planning, refused at the router and alerted on at its site (SI-4). The residual risk is
that a revoke does not reach recipients while the writer's site is partitioned; the
compensating control is the edge scope withdrawal. No waiver is needed.

## Trigger conditions for revisit

1. A goatnet needs keys rotated at a site cut off from its founder for longer than its
   operators accept.
2. The takeover in decision 5 is built: this record is amended to say how the writer moves.
3. A goatnet's founder site is retired.
