# The LAN front door

On a goatnet that enrolls devices over its local network, the mgmt host's
Traefik (`ops/ansible/lan-traefik-routes.yml`, rendering
`templates/lan-traefik/lan-mgmt-dynamic.yml.j2`) serves the site LAN only what a
new device needs to enroll into NetBird. The NetBird dashboard, the rest of the
sign-in service, management's REST API, the identity console and every
per-service router that names `lan-mesh-allowlist@file` are reachable only
through NetBird.

The rule it serves: every connection between the goatnet's machines travels
inside a NetBird tunnel. The one exception is enrollment, before a device has
joined the mesh. NetBird's management and signal gRPC services are both the
enrollment endpoint and, after it, the peer's control channel; they stay off the
mesh because a control plane cannot ride the mesh it manages. A goatnet whose
front door is on the internet (`traefik-acme.yml`) serves the same rule with
`acme_front_door_enrollment_only` ([relay-enrollment-isolation.md](relay-enrollment-isolation.md)).

Status: **built** (the routers, the switch, the refusal, a goatlite's render of
both and their tests); **not measured** on a running goatnet. A goatlite carries
`lan_front_door_full_surface: true` until it names the box's mesh address in
`lite.mesh_ip` (below).

## What the LAN reaches

| Host | Requests | Who makes them, and when |
|---|---|---|
| `public_mgmt_fqdn` (`netbird.<zone>`) | `PathPrefix(/management.ManagementService/)` | the NetBird client: `GetServerKey`, `Login` with a setup key or a JWT, `GetPKCEAuthorizationFlow`, then `Sync` for as long as it runs |
| `public_mgmt_fqdn` | `PathPrefix(/signalexchange.SignalExchange/)` | the NetBird client, to set up peer connections |
| `oauth2.<site>.<zone>` | `Path(/oauth2/auth)`, `Path(/oauth2/token)` | SSO enrollment (`netbird up` without a setup key): the browser's PKCE authorization request, then the client's code-for-token exchange |
| `auth.<site>.<zone>`, Kratos | `PathPrefix` `/self-service/login`, `/self-service/recovery`, `/self-service/verification`, `/self-service/settings`, `/self-service/methods/oidc/callback/`; `Path(/.well-known/ory/webauthn.js)` | the person at that device: sign-in during the PKCE flow, including the return from an upstream identity provider where `icam_federation` declares one; first, from an administrator's recovery code, setting a password or passkey (recovery, then settings); verification; the passkey script |
| `auth.<site>.<zone>`, selfservice-ui | `Path` `/login`, `/consent`, `/error`, `/recovery`, `/verification`, `/settings`, `/` and `/welcome` (where Kratos returns the browser after recovery, settings and a sign-in with no OAuth2 request: `default_browser_return_url`); the static files `/theme.css`, `/style.css`, `/main.css`, `/auth-layout.css`, `/content-layout.css`, `/favico.png`, `/ory-small.svg`, `/ory-logo.svg`, `PathPrefix(/assets/)` | the pages of those flows, Hydra's consent and error pages, and what they load |

The NetBird routers carry no IP allowlist: a device dials them from any LAN
address. The identity routers carry `lan-enroll-allowlist`: the site LAN
(`lan_allowlist_cidr`), the mesh (`100.64.0.0/10`) and the mgmt Docker network.
Each enrollment router has a higher priority than the mesh-only router on its
name, which takes every other path.

Not on the LAN: management's REST API (`/api` on the apex and on
`mgmt.<site>`), the dashboard, `mgmt-read.<site>`, the identity console at
`admin.auth.<site>`, Kratos's sessions, logout, registration, schemas and
health, selfservice-ui's `/sessions` and `/logout`, and Hydra's
discovery, JWKS, userinfo and logout. Management and the oauth2-proxy
containers reach Hydra from the mgmt Docker network, which `lan-mesh-allowlist`
admits.

The device-authorization flow is not on the LAN: Hydra's device grant is off at
its pin, so management offers only PKCE (`templates/management.json.j2`). A site
that turns the device grant on adds `/oauth2/device/auth` and the device
verification page to `lan-hydra-enroll`; designed, not built.

### How the list was established

From the code at the pins, read for every request the enrollment makes:

| Part | Source read | What it gives |
|---|---|---|
| NetBird client | `shared/management/proto/management.proto` and `shared/signal/proto/signalexchange.proto` in the NetBird fork; `client/internal/auth/pkce_flow.go` | the two gRPC services; the PKCE flow calls only the authorization and token endpoints management hands it, and runs its redirect listener on the device itself (`http://localhost:53000/`) |
| management | `ops/ansible/templates/management.json.j2` | PKCE configured, device flow absent; management fetches Hydra's discovery and JWKS itself, from the mgmt Docker network |
| Kratos | `ops/ansible/roles/ory/templates/ory/kratos.yaml.j2` | each flow's `ui_url` on `auth.<site>`; the return URL `auth.<site>/`; registration disabled; recovery by code; the `oidc` method and its callback where `icam_federation` lists providers |
| Hydra | `ops/ansible/roles/ory/templates/ory/hydra.yaml.j2` | login, consent, logout and error pages on `auth.<site>` |
| selfservice-ui | `oryd/kratos-selfservice-ui-node` v1.3.1: `src/index.ts`, `src/routes/*.ts`, `public/`, the views' asset links, and `@ory/elements-markup` 0.5.0's `dist/` | the page routes and every static file the pages load; the goat image (`ops/ory-consent/`) patches handlers and one view, and adds no route |

A request trace of an enrollment through this door (the VM founder harness,
`ops/e2e/vm/founder.sh`, with `lite.mesh_ip` set) is designed, not built.

## The full-surface switch

`lan_front_door_full_surface: true` puts the site LAN in `lan-mesh-allowlist`
and leaves the apex's other paths open, so every router admits the LAN. The
enrollment routers are the same with or without it.

The goatlite render (`ops/scripts/goatlite-render.py`, LAN profile) sets it
when `goatlite.yaml` names no `lite.mesh_ip`, and the example site
`group_vars/_examples/zagros_hosts` carries it.

Without the switch, enrolled machines reach everything but enrollment at the
host's mesh address, so `lan-traefik-routes.yml` requires `mesh_ip_a` to be a
NetBird address (`100.64.0.0/10`) and otherwise stops with GB-679 before it
changes anything.

## A goatlite serving enrollment only

A goatlite serves enrollment only once `lite.mesh_ip` in `goatlite.yaml` names the
box's own NetBird address; the box has one only after it enrolls on its own
mesh. With it, the render (`ops/scripts/goatlite-render.py`) writes:

| What | With `lite.mesh_ip` |
|---|---|
| `mesh_ip_a` | the box's mesh address |
| `lan_front_door_full_surface` | absent: the LAN front door serves enrollment only |
| LAN zone (`ops/dns/<name>/<zone>.hosts`, served by lan-coredns) | for devices before they enroll: the box's own name, `netbird.<zone>`, `auth.<name>.<zone>` and `oauth2.<name>.<zone>` at the LAN address; every other name at the mesh address |
| mesh zone (`ops/dns/<name>/mesh-hosts`, mesh CoreDNS on `mesh_ip_a`, port 5353) | for enrolled machines: every service name at the mesh address; `netbird.<zone>` at the LAN address, where NetBird's management and signal stay |
| the goatnet's nameserver group | mesh CoreDNS: `goat-netbird-account-init.yml` seeds it at `mesh_ip_a:5353`, and `goat-coredns.yml` creates it or updates an existing one (`goat_coredns_netbird_api`, the management API at `mgmt.<name>.<zone>`, reached through the mesh) |
| data router | listens on the mesh address alone (no `goat_zenoh_listen_lan_host`, ADR 1328); its leaf names the mesh address, and the goat contexts dial it there (`ops/scripts/create-founder-identity.sh` repoints an installed context) |
| mgmt-identity leaf | names the mesh address and the LAN address, where the front door serves enrollment |

An enrolled machine resolves every name through the mesh zone, so the dashboard
and every sign-in path it uses (discovery, keys, userinfo, sessions, logout)
arrive from its mesh address, which every router admits. Both standup drivers
(`goat-standup.sh`, `goatbuilder standup`) run `goat-coredns.yml` in phase 12 for
a goatlite whose `goatlite.yaml` names `lite.mesh_ip`.

`lite.mesh_ip` must lie in NetBird's range, and a goatlite grown to the internet
takes `lite.internet.mesh_ip` instead; the render and the goatbuilder schema
refuse anything else. The steps (remove any hosts-file pin, enroll the box with
`mesh-enroll-host.yml`, set `lite.mesh_ip`, move the two leaves aside, run the
standup again from phase 1, sign in from an enrolled machine) are section 9 of
`docs/tutorials/00-goatlite.md`. Status: the render, the plan step and their tests
are **built** (`tests/test_goatlite_render_mesh_ip.py`); the steps are **not
measured** on a goatlite.

## Tests

`tests/test_lan_front_door_enrollment.py` renders the template with the
read-only dashboard and the identity console on and off. Without the switch, the
routers that admit the site LAN, by name and rule, must equal the table above;
every router admits the mesh; the dashboard, admin and catch-all routers do not
admit the LAN; each enrollment router outranks its name's catch-all. With the
switch, every router but the refusal routers admits the LAN and the apex has no
allowlist. It also checks GB-679's address test and its place before the render,
and that a goatlite's render and the example site carry the switch.
`tests/test_mesh_allowlist_ingress.py` admits `lan_allowlist_cidr` in
`lan-enroll-allowlist` and `lan-mesh-allowlist` only.
