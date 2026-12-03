---
heading: For someone deploying
title: Fixed: join-node and standup encrypt a node's disk before the baseline installs Docker
---

`join-node` had no disk-encryption step. A node that declares `luks_installer_partitions` and `luks_encrypted_lvs` reached phase 13 with `/opt/docker-data` unmounted, and the baseline had installed Docker before the encrypted volume existed. Phase 5 now runs `site-cache-client.yml` (so apt reaches the site cache first, as the baseline's own role arranges) and then `mgmt-host-luks.yml`, limited to the node, before the baseline, so Docker's data-root is on the mounted encrypted LV. A node that declares no LUKS entry gets a SKIP line saying so. A node whose `platform_family` encrypts with LUKS in every model, and that declares no entry and no exclusion, is refused at the run's first phase, a resumed run included, before it changes (GB-481). `standup` phase 2, the observability host's baseline leg and `goat-standup.sh` now run the site cache, Tang and LUKS before the baseline too. `luks-unlock` refuses, at its first step, to mount an encrypted LV over a directory that holds files, a symlink, or another device's mount.
