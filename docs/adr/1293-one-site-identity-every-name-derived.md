# ADR 1293 — A site is one identity, its goatnet and its place, and every name goat gives it is derived from that identity by one function

| Field | Value |
|---|---|
| Status | Proposed. Designed, not built: the derivation, the check and the migration driver are built in the changes that follow this one |
| Date | 2026-12-04 |
| Repo scope | goat core (`ops/naming/`, `crates/goatbuilder/src/names.rs`, `ops/ansible/filter_plugins/goat_names.py`, `ops/ci/check-site-names.py`, every role and tool that builds a name today); each deployment's overlay (its group_vars, inventories and the pins file) |
| Amends | [ADR 1282](1282-machine-names-and-labels.md): the `site` field of a machine name is the site's place; `site_name_code` is replaced by `site_place` |
| Related | [ADR 0205](0205-intra-site-vrrp-failover.md) (the A/B pair), [ADR 1084](1084-block-64r-mgmt-repset-and-two-node-federation.md) (Spock between sites), [ADR 1205](1205-the-highest-echelon-site-overrides-and-can-sever-every-other-site.md) (the hub), [ADR 1165](1165-island-mode-multi-writer-every-site-admits.md) (site and slot ranges), [`site-node-naming.md`](../design/site-node-naming.md) § "Every name goat derives from a site" |

## TL;DR (for a layperson)

A site today has several names that were each typed or computed separately: a configuration id,
a short code used in machine names, a database name, and copies of these typed again in other
files. They drift. One site can be called by its place in its machine names and by a letter in
its database, and the same database name is computed in eight places in two different ways.

This decision gives a site exactly two declared facts: the goatnet it belongs to and the place it
is at, each a short lower-case code. Every other name — its configuration key, its database
node, its mesh groups, its secret names, its DNS names, its machines' names — is computed from
those two facts by one function, written once, and checked in CI. Nothing else may type or
compute a name.

## Context

[`site-node-naming.md`](../design/site-node-naming.md) § "Every name goat derives from a site"
lists 25 kinds of name built from a site, host or goatnet. Measured on goatcore `6ce4ae2ad`:

- `site_id` is typed by hand and checked by nine grammars that disagree (one allows `_`, one
  forbids `-`, lengths range from 2-24 to unbounded).
- ADR 1282 added `site_name_code` for machine names and left `site_id` unchanged, so a site has
  two names, and a hyphenated `site_id` with no name code fails the machine-name check.
- The Spock node name is computed in eight independent copies as `site_id` with `-` replaced by
  `_`, plus `_a` when `intra_site_pair` is set, and in three more for Kratos and Hydra with
  `_<db>` added. Four node names are typed again by hand (`goatnet_site`, `goatnet_hub_site`, the
  keys of `goatnet_slot_ranges`, the Kratos admin host map), and nothing compares them with the
  computed name.
- `_a` names a machine, but a Spock node is a site: the standby is a streaming copy of the
  primary and carries the same node after a failover. Turning `intra_site_pair` on renames a live
  node and orphans its subscriptions.
- Environment variable names, NetBird group prefixes and Ansible group names are each computed in
  20 to 40 places, two of which differ from the rest (a hyphen kept in a variable name, `_` in a
  group prefix).

A probe on Spock 5 (image `postgres-spock`, two instances, databases `netbird` and `kratos`, one
node name in both databases of an instance) replicated in both directions in both databases.
Spock names each slot and replication origin `spk_<db>_<provider>_<subscription, shortened>`, so
a node name need not carry the database.

## Decision

### 1. A site is declared by two facts

| Fact | Declared in | Grammar | Meaning |
|---|---|---|---|
| `goatnet` | the site's group_vars | `^[a-z][a-z0-9]*(-[a-z0-9]+)*$`, at most 16 characters | the goatnet the site belongs to |
| `site_place` | the site's group_vars, once | `^[a-z][a-z0-9]{1,11}$` | the place the site is at, as the people there name it (a town or a base), never a letter or an ordinal |

Neither ever contains `_`. Every name below that replaces `-` with `_` can therefore be turned
back without loss. A place is unique within its goatnet. Two goatnets of one deployment on the
same rung at the same place give their sites different places (a second site at `north` is
`north2`), so no two machines of a deployment can share a name.

The goatnet's rung (`goatnet_rung`, ADR 1282) stays a goatnet fact. The derivation reads one
site's group_vars, so each site declares its `goatnet`, and each site of a goatnet that has a hub
declares the same `goatnet_hub_place`; the check in §5 refuses a goatnet whose sites name
different hubs.

### 2. Every name is a projection of the two facts

One function, `site_names(goatnet, place, rung)`, returns every name below. Examples are for the
synthetic goatnet `zagros` at place `north` on rung `lab`.

| Name kind | Form | Example | Scope |
|---|---|---|---|
| Site key (the value of `site_id`) | `<goatnet>-<place>` | `zagros-north` | deployment |
| Ansible group | `<key_us>_hosts`, `<key_us>_<type>_hosts` | `zagros_north_hosts` | deployment |
| Environment variable and secret prefix | `<KEY_US>_` | `ZAGROS_NORTH_` | deployment |
| NetBird group prefix | `<KEY>` upper case, `-` kept | `ZAGROS-NORTH` | deployment |
| NetBird nameserver groups | `<key>-mesh-dns`, `<key>-handset-dns` | `zagros-north-mesh-dns` | goatnet |
| Service host name, mesh zone directory | `<svc>.<key>.<site_dns_zone>`, `ops/dns/<key>/` | `get.zagros-north.<zone>` | deployment |
| Spock node, in every database | `<place>` | `north` | goatnet |
| Spock subscription, in every database | `sub_<provider place>_to_<subscriber place>` | `sub_south_to_north` | goatnet |
| Spock slot and replication origin | built by Spock; goat reads them from the catalog and never builds them | `spk_netbird_south_sub_sout…` | — |
| This site, as surfaces read it (`goatnet_site`, `GOAT_SITE`) | `<place>` | `north` | goatnet |
| The hub (`goatnet_hub_site`, table `goat_hub_site`, setting `goat.hub_site`) | the hub site's `<place>`, from `goatnet_hub_place`, the same at every site of the goatnet | `north` | goatnet |
| Keys of `goatnet_slot_ranges` | places of the goatnet | `north:0-499,south:500-999` | goatnet |
| Machine name `site` field (ADR 1282) | `<place>` | `core-a-lab-north-karbon` | deployment |
| Streaming standby application names | `<place>_a`, `<place>_b` | `north_a` | site |
| pgBackRest stanza | `<key>-netbird` | `zagros-north-netbird` | site |
| Certificate identity, CA path, Zenoh stack, router leaf, SPIFFE trust domain | `site_id` (the key) where they use it today | `urn:goat:zagros-north:infra:<svc>` | deployment |

Scope says where a name must be unique. A name used only inside one goatnet's own systems
(Spock, the hub, surfaces' site) uses the place alone. A name that shares a namespace with other
goatnets (an operator's environment and team store, DNS, an overlay's inventory and warrant files)
uses the key.

### 3. Slots: a site-level name never carries one, a machine-level name always does

A Spock node, a subscription, the hub and every group, secret and DNS name belong to the site and
carry no slot and no hardware. Machine names (ADR 1282) and standby application names belong to a
machine and always carry its slot. Turning a pair on or off, a failover, or replacing a machine's
hardware therefore changes no site-level name. A replaced machine keeps its machine name when
its slot and hardware tag are unchanged; a new hardware tag gives it a new machine name at its
rebuild (ADR 1282 §5), and nothing at the site level changes.

### 4. Every consumer takes the names unaltered

| Consumer | Its rule | Longest name it receives | Fits |
|---|---|---|---|
| DNS label | `[a-z0-9-]`, at most 63 | key, 29 | yes |
| Postgres identifier (unquoted) | `[a-z_][a-z0-9_]*`, at most 63 bytes | a re-seed copy name `sub_<12>_to_<12>_copy`, 37 | yes |
| POSIX environment variable | `[A-Z_][A-Z0-9_]*` | `<KEY_US>_` plus suffix | yes |
| Ansible group and variable | `[A-Za-z_][A-Za-z0-9_]*` | `<key_us>_<type>_hosts` | yes |
| NetBird group | printable | `<KEY>-<SUFFIX>` | yes |
| Machine name field | `[a-z0-9]+` | place, 12 | yes |

The grammar in §1 is chosen so that no consumer needs an escape or a truncation.

### 5. One derivation, checked

- The forms are data: `ops/naming/site-names.yaml`, with test vectors in
  `ops/naming/vectors.yaml`.
- Two implementations read the same data and must reproduce every vector: Rust
  (`crates/goatbuilder/src/names.rs`, verb `goatbuilder names <site group> [--json]`) for
  goatbuilder, and an Ansible filter (`ops/ansible/filter_plugins/goat_names.py`, used as
  `{{ goatnet | goat_site_names(site_place) }}`) for roles, plays and the Python tools. CI runs
  both against the vectors.
- `ops/ci/check-site-names.py` refuses:
  - a group_vars or inventory that sets a derived name (`site_id`, `goatnet_site`,
    `goatnet_hub_site`, `site_name`, `site_name_code`, `goatnet_slot_ranges` keys that are not
    places, `postgres_*_app_name`) other than through a pin in §7;
  - a `goatnet` or `site_place` outside the grammar, a place used twice in a goatnet, or a
    machine name used twice in a deployment;
  - a role, play, template, script or crate that builds a name by hand: the patterns of
    today's copies (`site_id | replace('-', '_')`, `site_id | upper`, `'_a' if intra_site_pair`,
    `mgmt-<site>-01`, `ory_sub_`, and their Rust, Python and shell forms), outside the two
    implementations.
- `goatbuilder standup`, `goatbuilder join-node` and the scaffold take `--place` (and the
  goatnet from the tree) and write only `goatnet` and `site_place`; every name they need comes
  from the derivation.

### 6. Migration of live sites

A live site is renamed by a driver in the staged-delivery pattern: numbered idempotent phases,
a fail-closed gate after each, a rollback per phase. It reads a mapping generated from the
overlay (old name to new name, per kind, per site), renames secrets and NetBird groups, and
rewires Spock per database: drop the subscriptions in both directions, drop the node, create it
under the new name, subscribe again, and check convergence. Machine names follow ADR 1282 §5
(renamed at rebuild). A goatnet's first run is on its dev rung; preprod and prod follow with the
cost measured there, in a window the operator approves.

### 7. Pins: a name bound to state that cannot move yet

A name that is bound to stored state or to issued trust (the Hydra pairwise salt, a pgBackRest
stanza with backups, a certificate identity or SPIFFE trust domain already issued, a Zenoh
router id) keeps its current value on a live site until the event that re-issues it anyway (CA
rotation, a rebuild, a new backup chain). Each such value is a line in the overlay's
`ops/naming/pins.yaml`: site, kind, value, reason, and the event that retires it. The check
accepts a pinned value only from that file. A new site has no pins.

## Alternatives considered

- **Keep `site_id` typed and derive only the Spock names.** Leaves nine grammars and every other
  copy in place; the place and the id stay two names for one site.
- **The key as the Spock node name (`zagros_north`).** A re-seed copy name would reach
  `4 + 29 + 4 + 29 + 5 = 71` bytes, past Postgres's 63.
- **Always a slot in the Spock node name (`north_a`).** The node is the site's: after a failover
  `_a` names the machine that is no longer live. No consumer needs the slot.
- **Keep `_<db>` on Kratos and Hydra nodes.** Measured unnecessary: Spock separates slots and
  origins by database itself. It makes one site two names to compare against.
- **One implementation, called from both goatbuilder and Ansible.** goatbuilder runs at a joiner
  without the overlay's Python, and roles run in tests without goatbuilder. Two implementations
  held to one data file and one vector set cost less than either dependency.
- **The place alone as the site key.** Two goatnets of one deployment at one place (a dev and a
  preprod site in one building) would collide in environment variables, the team store, DNS and
  the overlay's inventory.

## Consequences

**Positive.** A site has two declared facts and one name per purpose, the same in every file and
tool. A failover, pairing, or hardware replacement changes no site-level name. The check refuses
a hand-built name in code or a hand-typed one in configuration, so the copies cannot return.

**Negative.** Every live site is renamed once, through the driver, in a window per goatnet: its
Spock nodes and subscriptions, secrets, NetBird groups and DNS names. Names bound to state stay
pinned until their next re-issue, so a live site carries a short pins file until then. Places for
existing sites must be chosen.

## Assessor view (SCA-R)

The single derivation serves CM-2 and CM-8: a site and its components are identified the same
way in the configuration baseline, the database, the mesh and the inventory, and CM-6, because
the check enforces the naming setting in CI rather than by review. The migration driver's phases,
gates and per-phase rollback serve CM-3 (configuration change control) and CP-10 (recovery). The
pins file records each retained legacy identity with its reason and retirement event (CM-3
documentation of exceptions). The residual risk is a name built outside the code the check reads
(an operator's ad-hoc command), which the convergence check of the next deploy reports.

## Trigger conditions for revisit

- A site needs a name a consumer in §4 cannot take unaltered.
- A goatnet needs more than one Spock node at one site.
- Spock changes how it names slots or origins.
