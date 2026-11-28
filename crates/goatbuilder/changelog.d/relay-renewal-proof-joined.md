---
heading: For someone deploying
title: "Changed: a stand-up no longer waits in phase 7 for the relays' renewal proof; a phase-12 gate joins it"
---

The relay play starts `certbot renew --dry-run` on each relay as a detached
unit and checks that `certbot.timer` is enabled. A stand-up passes
`relay_renewal_proof_wait_seconds=0` in phase 7, so the proof runs beside the
phases that follow. Phase 12 ends with a new gate, "every relay proved
unattended certificate renewal", which waits up to 600 s for the result and
fails the stand-up when a relay's proof failed (`X-CERTBOT-001`) or left no
result (`X-CERTBOT-002`). `relay-server.yml` and `goat-relay-deploy.yml` run by
hand wait for the proof at the end of the play. (#1532)
