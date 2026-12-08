---
heading: For someone deploying
title: "Fixed: the identity console's sign-in name gets its router and certificate, at internet and LAN sites"
---

`goatbuilder deploy --component id-admin-console` and `join-node` now run the
site's Traefik play after the console's: `traefik-acme.yml` at a site that takes
its certificate by ACME, `lan-traefik-routes.yml` at a LAN site. The LAN Traefik
template declares the console's router at `admin.auth.<site>.<zone>`, and the
LAN `mgmt-identity` leaf a goatlite render writes names it. Before, Traefik
served its default certificate for that name.

A LAN site whose leaf was minted before this change keeps the old leaf, because
`mint-site-certs.sh` skips a leaf that exists. Add the name to the manifest,
move the old pair aside, mint `--only mgmt-identity` and re-run
`lan-traefik-routes.yml`: the steps are in
[host-site-node-credentialing.md](../../../docs/operations/host-site-node-credentialing.md#adding-the-identity-consoles-name-to-an-existing-sites-leaf).
(#2772)
