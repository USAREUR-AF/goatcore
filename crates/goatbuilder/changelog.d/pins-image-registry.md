---
heading: For someone deploying
title: "Added: a goatnet can pull every pinned image from its own registry"
---

A goatnet row in `ops/pins/fleet-pins.yaml` may name `image_registry: <host>[:<port>]/<namespace>`.
`goatbuilder pins` then writes every image pin of that goatnet's hosts under the registry,
keeping the upstream name and digest (`ghcr.io/o/x@sha256:...` becomes
`<registry>/ghcr.io/o/x@sha256:...`), and writes `docker_engine_image_registry` so the
`docker-engine` role trusts the registry with each host's client certificate. It refuses a
non-loopback registry when a member does not set the client certificate settings, and an
image pinned by tag. Unset, nothing changes. See `docs/design/goat-image-registry.md`.
