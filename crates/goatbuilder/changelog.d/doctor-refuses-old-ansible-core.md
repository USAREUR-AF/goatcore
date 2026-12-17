---
heading: For someone deploying
title: Changed: doctor refuses ansible-core older than 2.19
---

`goatbuilder doctor` fails the `tool:ansible-playbook` row when `ansible-playbook` is ansible-core 2.18 or older, and names the version to install. On those versions a template turns an unset value into an empty string, so `federate` phase 13 refused a founder's SPIRE server host that does not set `goatnet_founder`, as if it were at a joining site (GB-493). The goatlite tutorial installs 2.20.11.
