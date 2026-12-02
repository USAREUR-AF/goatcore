---
heading: For someone deploying
title: Added: join-node puts tcpdump, ethtool and the watchdog device on a network tap before goatrope
---

goatrope installs no package and refuses without `tcpdump` and `ethtool`, and its
`check` fails without a hardware watchdog device. `join-node --class network-tap`
phase 13 now runs `ops/ansible/network-tap-machine.yml` before goatrope's own play:
it installs both packages, loads the watchdog module a machine declares in its
host_vars as `tap_watchdog_module` (now and at every boot), and fails unless the
machine has `/dev/watchdog0`, saying what to declare. A machine whose firmware
gives it the device declares nothing.
