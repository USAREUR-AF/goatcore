---
heading: For someone deploying
title: "Fixed: a LAN joiner's front door no longer stops with GB-641 before its LAN DNS is deployed"
---

At a LAN site whose signal federation is off, `join-node` runs the site's
front door (`lan-traefik-routes.yml`) in phase 13 before the site services
deploy lan-coredns, and the play's check that the site's LAN DNS answers the
identity console's name (`admin.auth.<site>.<zone>`) met nothing listening
there and stopped with GB-641. The front door now passes
`-e lan_routes_check_console_dns=false`: that run prints `NOT CHECKED in this
run` for the name. The Traefik run after the console's play, by then with
lan-coredns up, asks lan-coredns for the name and stops with GB-641 when it
has no answer. Every other caller of the play keeps the check.
