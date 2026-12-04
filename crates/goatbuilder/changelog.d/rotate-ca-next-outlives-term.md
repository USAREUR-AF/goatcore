---
heading: For someone deploying
title: "Changed: rotate <partner> ca announce and gap need a next CA that outlives the agreement"
---

`--next-ca` must stay valid for the rest of the agreement's term (to the end of
the day its `expires` names) plus a leaf's lifetime (`FED_LEAF_DAYS`). A shorter
one, or an agreement on disk whose term cannot be read, is refused (GB-318)
before anything is written.
