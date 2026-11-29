---
heading: For someone deploying
title: "Changed: the output never carries a credential value, at any level or in any log"
---

Every line the tools under goatbuilder print is redacted before it reaches the
terminal, the run's `output.log` or a per-command log: the tokens the run
minted or loaded, NetBird setup keys and access tokens, GitHub tokens and
private keys each read `[credential withheld]`. Phase 6's single-use setup key
is shown once, at the end of the run, on a terminal only; it is kept in no log.
If you miss it, make another in the dashboard under Setup Keys.
