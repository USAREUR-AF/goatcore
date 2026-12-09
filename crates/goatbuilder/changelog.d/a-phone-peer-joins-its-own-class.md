---
heading: For someone deploying
title: "Added: a phone peer joins PHONE-PEER alone, a class never delegable (ADR 1310)"
---

`join-node --class phone-peer` now mints the phone's setup key with its account's
`PHONE-PEER` group alone, where before the run was refused at its first phase (GB-430).
The class's rules, which each deployment's intents carry, let the phone's router reach
the core router's fabric port and the mesh nameserver, let the obs machine read its node
exporter on tcp 9100, and let only `PLATFORM-ADMIN` reach it, on tcp 22. Only the
phone-peer type may declare it. A site whose taxonomy lacks the group, or whose rule
intents give `PLATFORM-ADMIN` no one-way SSH rule to it, refuses the run before the
phone changes (GB-431). The public `zagros` taxonomy lists the class with no rules.
