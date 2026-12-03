---
heading: For someone deploying
title: "Added: a two-driver peering's phase 13 runs the SPIRE forwards on the edge driver"
---

A peering declared `drivers: two` used to refuse every run that reached
phase 13 (GB-267). Now the controller stops at phase 13 with a hand-off
that carries, by sha256, what phase 9 rendered for the edge group, and no
SPIRE bundle file. The edge driver runs the hand-off's command, which runs
`peering-spire.yml` with `peering_spire_half=edge`: the bundle forwards on
the edge alone, writing where the edge listens for our SPIRE server and
whether each forward socket is active. It needs every carried file named
with `--expect`, reads them under its own `<work>` only, and refuses a
file in the rendered folder that was not carried (GB-278). On the
controller, `goatbuilder federate import <peering> 13 <file> --sha256
<code>` refuses a result for another peering, a forward that is not
active, a listen address that is not an IPv4 address, a result made at
another commit or from other carried files than the stop's, an import
while the checkout is no longer at the stop's commit, or a result whose
partner, inbound forward, listen address or SPIRE setting differs from
what was rendered and declared for the edge, each read as the edge's play
reads it (rendered, host_vars, the edge group's group_vars, its parent
groups', all, the role's default, each file read as the stop's commit holds
it; the import reads a narrow shape of inventory and vars files and refuses
anything else, naming the file and the key: a symlinked, vaulted or
unreadable vars file, an anchor, alias, merge key or YAML tag, a host line
outside a section or a host that is not a plain name, two vars files for one
group, a value set inline in the inventory, in a vars file ending .json or
with no extension, in another group of the edge's hosts, beside the
inventory, in the role's vars or the play's vars, and peering_spire_enabled
spelled other than true or false) (GB-277), and `goatbuilder federate
<peering> --from 13` runs `peering_spire_half=core`, the tasks on our
SPIRE server host alone, told that address. It uses an imported result
only for the stop it was imported for: each new stop needs a new edge run
and import, and after the rendered files or the commit changed, once
phase 13 passed or failed, or when the imported file is gone or changed,
it makes a new hand-off and runs no play. With one driver,
`peering_spire_half` defaults to `both` and phase 13 runs as before.
