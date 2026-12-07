---
heading: For someone deploying
title: "Fixed: a founder's sites: is not drift, and a pins row without ca_id_var signs its intent"
---

Tutorial 2 has you declare the founder and the joiner under the environment's `sites:` in
`ops/goatbuilder/goatbuilder.yaml`. `gen-config.py` never wrote that section, so `doctor` and
`validate` refused the file as edited by hand (GB-613), and regenerating it dropped the sites.
`gen-config.py` and goatbuilder's own comparison now carry each environment's `sites:` from the
committed file as written; every section the sources generate is still compared value for value.

A goatnet's row in `ops/pins/fleet-pins.yaml` written as tutorial 1 shows it names no `ca_id_var`,
so its intent had no `ca_id` and `intent-sign` refused it. `goatbuilder pins` and
`generate-pins.py` now read the CA id from `goat_ca_id` when the row names no key; a row that
names one is read as before. (#2672)
