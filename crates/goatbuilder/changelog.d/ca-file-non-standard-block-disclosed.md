---
heading: For someone deploying
title: "Fixed: a partner's CA file placed by hand could hold a block the check did not read"
---

Before #2027, a partner's CA file placed by hand, without the directory step
(no-directory mode), reached the peering edge as given. A certificate block in
a non-standard form was not read by admission or by the `goat-zenoh-edge`
role's certificate check, so the edge's partner CA file could hold a block that
was never compared with the agreement. A CA file the directory step places was
not affected.

Fixed in #2027: admission and the role's certificate check refuse anything
besides standard CERTIFICATE blocks, and the edge's CA files are written from
the certificates the check read, in standard form.

Not yet: the fix is in no goatbuilder release yet. An edge's CA files placed
before the fix stay as they are until the role runs again from a commit that
has it; that run rewrites the partner CA file in standard form, or refuses a
file that holds a non-standard block.
