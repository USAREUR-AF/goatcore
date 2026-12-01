---
heading: For someone deploying
title: "Added: doctor --target first-bite --live reads first-bite on each machine"
---

`goatbuilder doctor --target first-bite --site <site> --live` now reads each
first-bite machine and holds it to its declaration:
- the service is active, and systemd has not restarted it;
- its settings file captures on the interface the machine declares
  (`first_bite_interface`), and that interface exists;
- its dictionary is on the machine;
- its current release is the one the pins name.

A fact that could not be read is UNKNOWN, never a pass. Without `--live` the row
says what `--live` reads.
