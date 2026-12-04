---
heading: For someone deploying
title: "Added: admission and the peering edge carry a partner's confirmed CA set"
---

When the agreement (v2) names a partner's next CA beside its current one
(ADR 1242), phase 10 of `goatbuilder federate deploy` admits the edge with
both: their CA file must hold exactly one certificate per CA fingerprint the
agreement names for them, in any order, and that file is what it places for the
edge. A certificate missing, extra or present twice is refused (GB-194), naming
it. A v1 agreement, or one naming no next CA, is admitted with its one CA as
before.

The `goat-zenoh-edge` role's certificate check takes the same set: the partner
CA file it installs holds one CA certificate per fingerprint the agreement names
for the partner, so the partner-facing listener trusts both CAs during the
overlap. A certificate the agreement does not name is refused before anything is
written.
