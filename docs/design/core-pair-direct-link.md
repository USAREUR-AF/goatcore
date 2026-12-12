# The core pair's direct link

**Status:** designed, not built.

At a site whose LAN addresses are assigned by network gear the operator does
not control, Core A and Core B are joined by one cable of their own, and the
pair's replication and failover run on it. The link does not pass through the
site's router or switch, so it keeps working whatever that gear does.

It is one way to carry the first of the three site management links in
[node-topologies-and-replication-mechanisms.md](node-topologies-and-replication-mechanisms.md#the-site-management-links)
([ADR 1326](../adr/1326-every-connection-between-machines-rides-netbird-and-the-site-management-links-are-the-named-exception.md)
decision 2). The link's rules do not change: it stays inside the site, admits
only its named peer by address in the host firewall, carries its own mutual
TLS, and NetBird is never its fallback.

## Why the address has to stay fixed

The pair depends on each core finding the other at one address, in three
places:

| Where | What uses the address |
|---|---|
| The standby's connection | Core B dials Core A at `postgres_primary_lan_ip` |
| The primary's admission | `pg_hba.conf` on each core admits `replication` from the peer as a `/32` (`postgres_standby_lan_ip` on Core A) |
| Failover | VRRP is sent unicast to the peer (keepalived `unicast_src_ip` and `unicast_peer`) |

When a core's LAN address is a lease from a router the operator cannot
configure, a changed lease stops the `/32` matching. With TLS required the
stream is then refused, the standby falls behind, and failover cannot find its
peer. A reservation on that router fixes the address only for as long as the
router's owner keeps it.

## The link

| Part | Rule |
|---|---|
| Cable | One Ethernet cable from Core A to Core B, on a port of each machine that carries nothing else. No router, switch or patch panel shared with other equipment |
| Addresses | A private `/30` set statically on the two ports. The site's group values declare the two addresses; `postgres_primary_lan_ip` and `postgres_standby_lan_ip` take them |
| What it carries | PostgreSQL streaming replication (TCP 5432, mutual TLS) and VRRP (IP protocol 112) between the two cores. Nothing else is admitted on the two ports |
| Host firewall | Each core admits those two from the other end of the `/30` only, on that interface only |

Every other machine of the site stays on the site LAN. The two observability
machines need an address there that does not change, so the site reserves one
for each. The two cores get a reservation each as well: it is how
observability and the break-glass node reach them, and it is the fallback path
for the pair if the cable or a port fails.

## Which sites use it

| Site | Pair's link |
|---|---|
| The operator selects and manages the router and the switch | The management LAN, with fixed addresses on the operator's own router; the direct link is optional and removes the switch from the pair's path |
| The LAN's addresses come from gear the operator does not control | The direct link. Reservations on that gear are the fallback and cover the observability machines |
| One core machine | No pair, so no link |

## Accept when

- With NetBird stopped on both cores and the site's switch powered off, Core B
  holds a current copy, and takes over when Core A is switched off.
- With the site's router replaced or its leases cleared, replication does not
  pause.
- From any address other than the peer's end of the `/30`, a connection to
  5432 or a VRRP packet on the two ports is refused.

## Not built

The interface's static address, the firewall rule for it and the acceptance
checks are not in any role. Today a pair at such a site replicates through
NetBird, with `postgres_primary_lan_ip` set to Core A's mesh address.
