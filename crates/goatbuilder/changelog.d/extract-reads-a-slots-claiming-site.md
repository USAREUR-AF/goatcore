---
heading: For someone deploying
title: "Changed: extract reports a slot's created site, and every site field as a site id"
---

`goatbuilder extract` now reports a portal slot's `created_site` from `slots.claimed_site`
(portal registry version 30): the site that claimed the slot. A slot claimed before version 30,
at a portal with no site, or read from a registry below 30 shows `created_site` as unrecorded,
with the reason.

Every `owner_site` and `created_site` in the file is now a site id (`zagros-b`), so the two
compare. A person's `owner_site`, which Kratos records as a Spock node name (`zagros_b`), is
reported as the site id whose group_vars name that node. A node that no site's group_vars name,
or that two sites' group_vars name, is unrecorded, and the reason names the node; `goatbuilder
import` still marks that person with the `owner_site` indicator, giving the reason.

This fixes `goatbuilder import` at a site whose id has a hyphen: it compares a person's
`owner_site` with the extract's site id, so with the node name it marked every person of
`zagros-b` as owned by `zagros_b`, another site.
