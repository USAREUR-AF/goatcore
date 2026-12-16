---
heading: For someone deploying
title: Added: goatbuilder mitigate throws and lifts a component's switch on every goatnet
---

`goatbuilder mitigate <component> --reason "<why>" --ack "<you>"` throws the switch the component's `mitigation:` stanza declares (`firewall-close` closes its ports, `stop` stops and masks its unit, `route-off` takes its Traefik route off) on every goatnet the component runs on, then runs the stanza's `verify` on every host. It writes a record under `ops/release/mitigations/` naming the goatnets verified, and exits 3 until every goatnet is; run it again once an unreachable host is back. `--lift` reopens the switch the same way and closes the record. `--dry-run` prints what would run. `graduate.py status` lists each switch still thrown. Each host keeps one row per throw and lift in `/var/lib/goat/<ledger>/mitigation.jsonl`.
