---
heading: For someone deploying
title: Fixed: phase 10 admits and backs out on a slot-pool core without an org fragment
---

On a core router the goat-zenoh role runs with `zenoh_identity_model:
per-uuid-slot-pool` (every goatlite core), phase 10 of `goatbuilder
federate <partner>` stopped with GB-194: it fetched the org fragment at
`goat_zenoh_acl_org_path`, which the role creates only for per-vendor cores.
On such a core, with `FED_CORE_ACL_ORG` unset, admission now fetches, merges
and places no org fragment: the role renders the whole access control from
its declarations, and the partner's `zenoh_sovereign_peerings` entry carries
the admission. Before approval it runs the role's play in check mode with
that entry, and the summary shows the diff of the core configuration as the
rules the core will load; the agreement's fragment follows, labelled as the
agreed rules. The approval digest covers that diff, and the dry run after
placing must match it, or nothing restarts and the placed files are put back
(GB-195). `goatbuilder federate backout <partner>` on such a core reads no
org fragment either: it takes the partner out of `zenoh_sovereign_peerings`
and runs the role's play. Per-vendor cores and `FED_CORE_ACL_ORG` work as
before. (#1921)
