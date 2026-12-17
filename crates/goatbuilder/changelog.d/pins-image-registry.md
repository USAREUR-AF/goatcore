---
heading: For someone deploying
title: "Added: a goatnet can pull every pinned image from its own registry"
---

A goatnet row in `ops/pins/fleet-pins.yaml` may name `image_registry: <host>:<port>/<namespace>`.
`goatbuilder pins` then writes every image pin of that goatnet's hosts under the registry,
keeping the upstream name and digest (`ghcr.io/o/x@sha256:...` becomes
`<registry>/ghcr.io/o/x@sha256:...`), and writes `docker_engine_image_registry` so the
`docker-engine` role trusts the registry with each host's client certificate. It refuses a
non-loopback registry without a port or when a member does not set the client certificate
settings, a vars file of a member, of its child groups or of its hosts, or a host's
inventory line, that sets `docker_engine_image_registry` to another registry or to a value
that is not text (design section 4 names the files), an
image pinned by tag, and an image already under the registry; `goatbuilder adopt` declares a
running reference without the registry prefix. Unset, nothing changes. See `docs/design/goat-image-registry.md`.
