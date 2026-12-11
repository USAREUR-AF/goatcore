#!/usr/bin/env python3
"""Render both ends of the front door's hop to an oauth2-proxy door for listener-mtls-probe.sh.

Writes <out>/door.env (oauth2-proxy-surface.env.j2 through ansible-playbook,
with oauth2_proxy_surface_listener_mtls on and the upstream at <upstream
host:port> over plain HTTP), <out>/dynamic.yml (Traefik's side) and
<out>/route.vars (HOST, NAME and TD for the probe).

Without a route file, the door is the admit door of a service named wiki and
Traefik's side is its service and serversTransport exactly as
traefik-acme/mgmt-dynamic.yml.j2 renders them with traefik_backend_mtls and
admit_door_listener_mtls on.

With a route file (a surface's Traefik route, rendered by the surface's own
role with its <surface>_oauth2_proxy_listener_mtls on), Traefik's side is that
file's services and serversTransports unchanged; the door's name, trust domain
and host are read from it. Each router keeps its rule and service and is moved
to the plain entry point web: its TLS, certificate resolver and middlewares
belong to the hop in front of Traefik, not to this one. DOOR_API_ROUTES and
DOOR_SKIP_AUTH_ROUTES, when set, are rendered into the door as the surface's
entry passes them. A second route file, rendered with the switch off, is
written as <out>/dynamic-off.yml the same way and must address the door's 4180
with no serversTransport.

With DOOR_ENV as well (a surface role's own door env file, rendered by that
role with its listener switch on), that file is <out>/door.env unchanged in
place of oauth2-proxy-surface's render: it must serve 4443 with the SVID files
the probe mounts at /svid, admit spiffe://<td>/traefik, name one plain-HTTP
upstream and carry the client and cookie secrets. route.vars then also gives
UP_HOST and UP_PORT (the upstream the stand-in service answers as) and GROUPS
(the first of OAUTH2_PROXY_ALLOWED_GROUPS, empty when it has none, for the
issuer to put in the identity's groups claim). The upstream arguments are
then not used.

Usage: render.py <out dir> <host> <upstream host> <upstream port> [<route on> [<route off>]]
       (with a route file, <host> is "-": it comes from the route's rule)
Needs: ansible-playbook on PATH, jinja2, pyyaml.
"""
import importlib.util
import os
import re
import sys
from pathlib import Path

import yaml

HERE = Path(__file__).resolve().parent
ANSIBLE = HERE.parents[3]
DOOR_URL = re.compile(r"^https://oauth2-proxy-([a-z0-9-]+):4443$")
SPIFFE_ID = re.compile(r"^spiffe://([^/]+)/oauth2-proxy-([a-z0-9-]+)$")
HOST_RULE = re.compile(r"^Host\(`([^`]+)`\)$")
UPSTREAM = re.compile(r"^http://([a-z0-9][a-z0-9.-]*):([0-9]{1,5})/?$")
SVID_FILES = {
    "OAUTH2_PROXY_TLS_CERT_FILE": "/svid/svid.pem",
    "OAUTH2_PROXY_TLS_KEY_FILE": "/svid/svid-key.pem",
    "OAUTH2_PROXY_TLS_CLIENT_CA_FILE": "/svid/bundle.pem",
}


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def plain_routers(http):
    """Each router with its rule and service, on the entry point web."""
    return {name: {"rule": r["rule"], "entryPoints": ["web"], "service": r["service"]}
            for name, r in http["routers"].items()}


def read_route(path):
    """(dynamic config, host, door name, trust domain) of a route file with the listener on."""
    http = yaml.safe_load(Path(path).read_text())["http"]
    routers, services = http.get("routers", {}), http.get("services", {})
    transports = http.get("serversTransports", {})
    if len(routers) != 1:
        sys.exit("render.py: %s: expected one router, found %d" % (path, len(routers)))
    router = next(iter(routers.values()))
    m = HOST_RULE.match(router["rule"])
    if not m:
        sys.exit("render.py: %s: the router's rule is not one Host(`...`): %s" % (path, router["rule"]))
    host = m.group(1)
    lb = services[router["service"]]["loadBalancer"]
    urls = [s["url"] for s in lb["servers"]]
    m = DOOR_URL.match(urls[0]) if len(urls) == 1 else None
    if not m:
        sys.exit("render.py: %s: the service does not address one door on 4443: %s" % (path, urls))
    name = m.group(1)
    transport = transports.get(lb.get("serversTransport", ""))
    ids = (transport or {}).get("spiffe", {}).get("ids", [])
    m = SPIFFE_ID.match(ids[0]) if len(ids) == 1 else None
    if not m or m.group(2) != name:
        sys.exit("render.py: %s: serversTransport %r does not name one ID spiffe://<td>/oauth2-proxy-%s: %s"
                 % (path, lb.get("serversTransport"), name, ids))
    return {"http": {"routers": plain_routers(http), "services": services, "serversTransports": transports}}, \
        host, name, m.group(1)


def read_route_off(path, name):
    http = yaml.safe_load(Path(path).read_text())["http"]
    for svc in http.get("services", {}).values():
        lb = svc["loadBalancer"]
        if [s["url"] for s in lb["servers"]] != ["http://oauth2-proxy-%s:4180" % name] or "serversTransport" in lb:
            sys.exit("render.py: %s: with the switch off the service must address http://oauth2-proxy-%s:4180 "
                     "with no serversTransport: %s" % (path, name, lb))
    return {"http": {"routers": plain_routers(http), "services": http["services"]}}


def read_door_env(path, td):
    """(env text, upstream host, upstream port, first allowed group) of a role's door env with the listener on."""
    text = Path(path).read_text()
    env = {}
    for line in text.splitlines():
        if line and not line.startswith("#") and "=" in line:
            k, v = line.split("=", 1)
            env[k] = v
    def need(ok, what):
        if not ok:
            sys.exit("render.py: %s: %s" % (path, what))
    need(env.get("OAUTH2_PROXY_HTTPS_ADDRESS") == "0.0.0.0:4443", "OAUTH2_PROXY_HTTPS_ADDRESS is not 0.0.0.0:4443")
    for k, v in SVID_FILES.items():
        need(env.get(k) == v, "%s is not %s, the file the probe mounts" % (k, v))
    ids = [i.strip() for i in env.get("OAUTH2_PROXY_TLS_CLIENT_SPIFFE_IDS", "").split(",")]
    need("spiffe://%s/traefik" % td in ids, "OAUTH2_PROXY_TLS_CLIENT_SPIFFE_IDS does not admit spiffe://%s/traefik" % td)
    m = UPSTREAM.match(env.get("OAUTH2_PROXY_UPSTREAMS", ""))
    need(m, "OAUTH2_PROXY_UPSTREAMS is not one http://<host>:<port>: %r" % env.get("OAUTH2_PROXY_UPSTREAMS"))
    for k in ("OAUTH2_PROXY_CLIENT_ID", "OAUTH2_PROXY_CLIENT_SECRET", "OAUTH2_PROXY_COOKIE_SECRET"):
        need(env.get(k), "%s is empty" % k)
    groups = [g.strip() for g in env.get("OAUTH2_PROXY_ALLOWED_GROUPS", "").split(",") if g.strip()]
    return text, m.group(1), m.group(2), (groups[0] if groups else "")


def main():
    if len(sys.argv) not in (5, 6, 7):
        sys.exit("usage: render.py <out dir> <host> <upstream host> <upstream port> [<route on> [<route off>]]")
    out, host, up_host, up_port = Path(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
    o2p = load("o2p_render", ANSIBLE / "tests/oauth2-proxy-upstream-mtls/test_upstream_mtls_render.py")
    written = ["door.env", "dynamic.yml", "route.vars"]

    if len(sys.argv) >= 6:
        dynamic, host, name, td = read_route(sys.argv[5])
        door = dict(
            o2p.DOOR,
            oauth2_proxy_surface_name=name,
            oauth2_proxy_surface_hostname=host,
            _oauth2_proxy_surface_trust_domain=td,
            oauth2_proxy_surface_api_routes=os.environ.get("DOOR_API_ROUTES", ""),
            oauth2_proxy_surface_skip_auth_routes=os.environ.get("DOOR_SKIP_AUTH_ROUTES", ""),
        )
        if len(sys.argv) == 7:
            (out / "dynamic-off.yml").write_text(yaml.safe_dump(read_route_off(sys.argv[6], name), sort_keys=False))
            written.append("dynamic-off.yml")
    else:
        front = load("front_render", ANSIBLE / "tests/backend-mtls/test_backend_mtls_render.py")
        name, td = o2p.DOOR["oauth2_proxy_surface_name"], o2p.TD
        door = dict(o2p.DOOR, oauth2_proxy_surface_pass_id_token=True,
                    oauth2_proxy_surface_session_cookie_minimal=False)
        http = yaml.safe_load(front.render(front.DYNAMIC, {
            "traefik_backend_mtls": True, "admit_door_listener_mtls": True,
            "external_service_wiki": {"name": "wiki", "door": "admit", "backend_url": "http://192.0.2.10:8080"},
        }))["http"]
        dynamic = {"http": {
            "routers": {"ext-wiki": {"rule": "Host(`%s`)" % host, "entryPoints": ["web"], "service": "ext-wiki"}},
            "services": {"ext-wiki": http["services"]["ext-wiki"]},
            "serversTransports": {"spiffe-oauth2-proxy-ext-wiki": http["serversTransports"]["spiffe-oauth2-proxy-ext-wiki"]},
        }}

    env = o2p.render(o2p.ENV, dict(
        door,
        oauth2_proxy_surface_upstream_host=up_host,
        oauth2_proxy_surface_upstream_port=up_port,
        oauth2_proxy_surface_upstream_mtls=False,
        oauth2_proxy_surface_listener_mtls=True,
    ))
    group = ""
    if os.environ.get("DOOR_ENV"):
        if len(sys.argv) < 6:
            sys.exit("render.py: DOOR_ENV needs a route file")
        env, up_host, up_port, group = read_door_env(os.environ["DOOR_ENV"], td)
    (out / "door.env").write_text(env)
    (out / "dynamic.yml").write_text(yaml.safe_dump(dynamic, sort_keys=False))
    (out / "route.vars").write_text("HOST=%s\nNAME=%s\nTD=%s\nUP_HOST=%s\nUP_PORT=%s\nGROUPS=%s\n"
                                    % (host, name, td, up_host, up_port, group))
    for p in written:
        os.chmod(out / p, 0o644)


if __name__ == "__main__":
    main()
