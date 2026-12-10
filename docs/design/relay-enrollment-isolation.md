# Relay enrollment isolation

Status: built. The shared rathole target and the standalone client-template
fallback both use `127.0.0.1:8443`, matching the management stack's loopback
binding for the enrollment entrypoint, and so do the hand-deployed
`ops/relay/client.toml` and `ops/relay/setup-client.sh`. Websecure remains separate. Explicit
custom target overrides are retained for custom stacks; they must provide
an equivalent isolation boundary. Sites overriding the target to port 443
must review that override before rollout. This does not repair the broader
Docker-source allowlist policy on other ingress paths.

## Enrollment only on the enrollment entrypoint

Off the mesh, a request reaches Traefik's `enrollment` entrypoint and nothing
else. With `acme_front_door_enrollment_only: true` in a goatnet's group vars,
the routers there that serve anything are NetBird's management gRPC service
(`mgmt-public`, narrowed to `PathPrefix(/management.ManagementService/)`), its
signal gRPC service (`signal`), and, where their switches are on, the
token-gated relay metrics ingest and the signal federation fallback, whose
callers are outside the mesh by design. Management's REST API under `/api` is
then reached through the mesh only, at `mgmt-mesh-apex` and `mgmt-mesh`. A
request for any other path on the public name gets Traefik's 404. Without the
switch, `mgmt-public` takes every path on the public name, as before. This is
the internet counterpart of the LAN front door ([lan-front-door.md](lan-front-door.md)).

Status: **built** (the switch and its render test,
`tests/test_acme_front_door_enrollment_only.py`); **not measured** on a running
goatnet. `traefik-acme.yml` applies it.

## The acceptance row

The `relay-refuses-mesh-only-hosts` acceptance row checks every declared relay
IP, without requiring an inventory label that could silently skip it. Its
control is the first call a new device makes: a gRPC `GetServerKey` to
NetBird's management service on the public enrollment hostname, over HTTP/2,
which must answer HTTP 200 with a gRPC content type. A Traefik 404, a REST
401 or a web page fails it. The control holds with and without
`acme_front_door_enrollment_only`. The row then requires HTTP 404 for the
dashboard root, authentication session-check path and OAuth discovery path
with their protected Host headers on the same connection destination. Using
real API paths avoids treating an exposed service's ordinary root-page 404 as
isolation. TLS still verifies the enrollment name; curl uses the relay IP
directly and bypasses HTTP proxies. Redirects are not followed. A timeout, TLS
error or missing tool is UNKNOWN. A broken positive control or a response
other than the required routing refusal fails.

This is a compound probe with its positive control inside each relay check;
it must not use `must_refuse` verdict inversion. Tests cover failed controls,
reachable protected routes, TLS/transport errors, explicit target overrides,
and the default listener binding. Live enrollment and isolation testing on a
canary deployment remains required before rollout.

The mesh-only allowlists admit 100.64.0.0/10 and the `mgmt` Docker network's own
subnet, read from the live network by `ops/ansible/tasks/mgmt-network-subnet.yml`.
They no longer admit all of 172.16.0.0/12, which let in any off-host client
numbered inside it.

The websecure publish is IPv4-only (`0.0.0.0:443:443`): a `[::]` publish is served
by docker-proxy, which also delivers off-host clients from the bridge gateway.
`tests/test_mesh_allowlist_ingress.py` fails if that shape or any rathole target
reverts to websecure.

Run: `python3 -m unittest discover -s tests -p 'test_relay_enrollment_isolation.py'`,
`python3 -m unittest discover -s tests -p 'test_mesh_allowlist_ingress.py'` and
`python3 -m pytest tests/test_acme_front_door_enrollment_only.py`.
