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
the admission. The mode and the configuration path are read as the core
machine resolves them (`ansible-inventory --host`). Before approval it runs
the role's play in check mode with that entry, with Ansible's diff size
limit raised. The summary shows the hunks of the core configuration's diff
that name the partner as the rules the core will load for it, and every
other hunk, counted, as applied by this restart, not part of this
admission; the agreement's fragment follows, labelled as the agreed rules.
The approval digest covers the partner's hunks only. A dry run that shows
no partner hunk while the entry changes, whose diff Ansible skipped, or
that adds or removes another sovereign's rules is refused (GB-195), as are
`FED_CORE_ACL_SEED` or `FED_CORE_ACL_OUT` (GB-194) and a core group of more
than one machine (GB-236). The dry run after placing must show the same
partner hunks, or nothing restarts and the placed files are put back
(GB-195). `goatbuilder federate backout <partner>` on such a core reads no
org fragment either: it takes the partner out of `zenoh_sovereign_peerings`,
runs the role's play, and converges only when the live configuration no
longer holds the partner's rules. Per-vendor cores and `FED_CORE_ACL_ORG`
work as before. (#1921)
