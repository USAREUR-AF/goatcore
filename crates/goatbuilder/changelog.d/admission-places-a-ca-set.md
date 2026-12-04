---
heading: For someone deploying
title: "Added: admission places a partner's confirmed CA set"
---

When the agreement (v2) names a partner's next CA beside its current one
(ADR 1242), phase 10 of `goatbuilder federate deploy` admits the edge with
both: their CA file must hold exactly one certificate per CA fingerprint the
agreement names for them, in any order, and that file is what it places for the
edge. A certificate missing, extra or present twice is refused (GB-194), naming
it. A v1 agreement, or one naming no next CA, is admitted with its one CA as
before.
