---
heading: For someone deploying
title: "Added: a two-driver peering's phase 11 over ipsec-fips runs on the edge driver"
---

A peering declared `drivers: two` whose agreement chose ipsec-fips used to
refuse phase 11 (GB-267). Now the controller stops at phase 11 with a
hand-off that carries the agreement alone, by sha256: `peering-edge.yml`
reads its values from the checkout at the hand-off's commit, and nothing
from `<work>`. The edge driver runs the hand-off's command, which runs
`peering-edge.yml` with `peering_transport_result` and writes what the edge
holds: the link interface and whether its service is active, the two peering
identities, our leaf certificate's subject and sha256, the partner CA's
sha256 and the interface's addresses. No private key is read. On the
controller, `goatbuilder federate import <peering> 11 <file> --sha256 <code>`
refuses a result whose identities are not the agreement's, whose leaf is not
issued to our identity, whose link service is not active, or whose interface
does not hold our link address (GB-277), and prints the partner CA's sha256
to read against the fingerprint the partner gave. The controller then goes
on with `--from 12`.
