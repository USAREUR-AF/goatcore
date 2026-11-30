---
heading: For someone deploying
title: Changed: join-node names what a declared service it does not build waits on
---

At a joining site, the plan's and the summary's not-run listing now names what
each such service waits on, rather than only "no join-node step builds it yet
(gate row I3)":
- Grafana, isitup, the consistency console, the compliance proxy and the
  onboarding intake collector read "waits on gate rows I1, I4", with the
  reason (an OAuth2 client written to the site's Hydra, or a forward to the
  portal);
- grant-keyd and the herd connector read "waits on ADR 1164" (the site's own
  SPIRE server).
