#!/usr/bin/env python3
"""Probe Kratos with passkeys as the first factor (ADR 1319 decision 11).

Renders the role's kratos.yaml.j2 and identity-schema.json.j2 for a fixture
goatnet (zagros, example.org) with `ory_kratos_passwordless: true`, runs the
role's pinned Kratos image on Postgres in Docker, and checks:

  1. Kratos accepts the rendered config and starts.
  2. An identity with no credential and one with only a password both stay
     `active` after PROBE_WAIT_SECS (default 420): no reaper deactivates them.
  3. The browser login flow offers WebAuthn.
  4. An admin recovery code (`POST /admin/recovery/code`, `expires_in` 24h)
     signs the credential-less identity in, and its settings flow offers
     passkey registration.
  5. With the switch on the identity schema holds no recovery address, and a
     self-service recovery request for that identity's email queues no courier
     message. Control: the same request with the switch off and
     `ory_recovery_enabled: true` queues one.

Prints one PASS/FAIL line per check and exits 1 on any FAIL. Needs docker,
python3 with jinja2 and pyyaml. Touches nothing but its own containers.

  python3 ops/ansible/roles/ory/tests/passwordless_probe.py
"""
from __future__ import annotations

import glob
import http.cookiejar
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

import yaml
from jinja2 import Environment, FileSystemLoader, StrictUndefined

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", "..", "..", ".."))
ROLE = os.path.join(ROOT, "ops/ansible/roles/ory")
DEFAULTS = os.path.join(ROLE, "defaults/main.yml")
TEMPLATES = os.path.join(ROLE, "templates/ory")
PG_IMAGE = os.environ.get("PROBE_PG_IMAGE", "postgres:16-alpine")
WAIT = int(os.environ.get("PROBE_WAIT_SECS", "420"))
TAG = f"kpp{os.getpid()}"
PUB, ADM = 4433, 4434

results: list[tuple[bool, str]] = []


def check(ok: bool, what: str, evidence: str = "") -> None:
    results.append((ok, what))
    print(f"{'PASS' if ok else 'FAIL'}  {what}" + (f" ({evidence})" if evidence else ""), flush=True)


def sh(*args: str, check_rc: bool = True) -> str:
    r = subprocess.run(args, capture_output=True, text=True)
    if check_rc and r.returncode != 0:
        raise RuntimeError(f"{' '.join(args[:4])}: {r.stderr.strip()[-400:]}")
    return r.stdout


def render(overrides: dict, workdir: str) -> None:
    ctx = yaml.safe_load(open(DEFAULTS)) or {}
    ctx.update({"site_id": "zagros", "site_dns_zone": "example.org"})
    ctx.update(overrides)
    env = Environment(loader=FileSystemLoader(TEMPLATES), undefined=StrictUndefined, keep_trailing_newline=True)
    env.globals["lookup"] = lambda *a, **k: "probe-placeholder-value"
    env.filters["bool"] = lambda v: v if isinstance(v, bool) else str(v).strip().lower() in ("true", "yes", "on", "1")
    env.filters["to_json"] = json.dumps

    def resolve(v, depth=0):
        if isinstance(v, str) and "{{" in v and depth < 12:
            try:
                return resolve(env.from_string(v).render(**ctx), depth + 1)
            except Exception:
                return "probe-placeholder-value"
        return v

    for _ in range(6):
        ctx = {k: resolve(v) for k, v in ctx.items()}
    cfg = yaml.safe_load(env.get_template("kratos.yaml.j2").render(**ctx))
    # Reached over plain HTTP on loopback: the public URL and cookie domain the
    # role renders for the goatnet are replaced, nothing about sign-in is.
    cfg["serve"]["public"]["base_url"] = f"http://127.0.0.1:{PUB}/"
    cfg["serve"]["admin"]["base_url"] = f"http://127.0.0.1:{ADM}/"
    cfg.setdefault("session", {}).setdefault("cookie", {}).pop("domain", None)
    cfg.get("cookies", {}).pop("domain", None)
    cfg["dsn"] = "postgres://kratos:probe-db-password-20chars@db:5432/kratos?sslmode=disable"
    yaml.safe_dump(cfg, open(os.path.join(workdir, "kratos.yaml"), "w"))
    open(os.path.join(workdir, "identity-schema.json"), "w").write(
        env.get_template("identity-schema.json.j2").render(**ctx))


def kratos_image() -> str:
    return (yaml.safe_load(open(DEFAULTS)) or {})["ory_kratos_image"]


class Client:
    def __init__(self):
        self.jar = http.cookiejar.CookieJar()
        handler = urllib.request.HTTPCookieProcessor(self.jar)

        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *a, **k):
                return None

        self.opener = urllib.request.build_opener(handler, NoRedirect())

    def req(self, method: str, url: str, body=None, headers=None):
        data = json.dumps(body).encode() if body is not None else None
        h = {"Accept": "application/json"}
        if data is not None:
            h["Content-Type"] = "application/json"
        h.update(headers or {})
        r = urllib.request.Request(url, data=data, method=method, headers=h)
        try:
            resp = self.opener.open(r, timeout=20)
            return resp.status, resp.headers, resp.read().decode()
        except urllib.error.HTTPError as e:
            return e.code, e.headers, e.read().decode()
        except (urllib.error.URLError, ConnectionError, TimeoutError) as e:
            return 0, None, str(e)


def start(net: str, workdir: str) -> str:
    name = f"{TAG}-kratos"
    sh("docker", "rm", "-f", name, check_rc=False)
    common = ["-v", f"{workdir}:/etc/config:ro", "--network", net,
              "-e", "SECRETS_COOKIE=probe-cookie-secret-32-characters",
              "-e", "SECRETS_CIPHER=probe-cipher-secret-32-character"]
    # The FIPS image refuses a database password shorter than 14 bytes (it is an
    # HMAC key in SCRAM-SHA-256), so the probe's is 25.
    sh("docker", "run", "--rm", *common, kratos_image(), "migrate", "sql", "-e", "--yes", "-c", "/etc/config/kratos.yaml")
    sh("docker", "run", "-d", "--name", name, *common, "-p", f"127.0.0.1:{PUB}:{PUB}", "-p", f"127.0.0.1:{ADM}:{ADM}",
       kratos_image(), "serve", "-c", "/etc/config/kratos.yaml", "--dev", "--watch-courier")
    c = Client()
    for _ in range(60):
        st, _, _ = c.req("GET", f"http://127.0.0.1:{ADM}/admin/health/ready")
        if st == 200:
            return name
        time.sleep(1)
    raise RuntimeError("kratos did not become ready: " + sh("docker", "logs", "--tail", "20", name, check_rc=False))


def identity(c: Client, email: str, password: str | None) -> str:
    body = {"schema_id": "default", "traits": {"email": email, "name": email.split("@")[0]}}
    if password:
        body["credentials"] = {"password": {"config": {"password": password}}}
    st, _, out = c.req("POST", f"http://127.0.0.1:{ADM}/admin/identities", body)
    if st != 201:
        raise RuntimeError(f"create identity {email}: {st} {out[:300]}")
    return json.loads(out)["id"]


def groups(flow_json: str) -> set:
    return {n.get("group") for n in json.loads(flow_json).get("ui", {}).get("nodes", [])}


def csrf(flow_json: str) -> str:
    for n in json.loads(flow_json)["ui"]["nodes"]:
        if n.get("attributes", {}).get("name") == "csrf_token":
            return n["attributes"]["value"]
    return ""


def courier_messages_to(c: Client, address: str) -> int:
    st, _, out = c.req("GET", f"http://127.0.0.1:{ADM}/admin/courier/messages")
    return sum(1 for m in (json.loads(out) if st == 200 else []) if m.get("recipient") == address)


def self_service_recovery(c: Client, email: str) -> int:
    st, _, out = c.req("GET", f"http://127.0.0.1:{PUB}/self-service/recovery/browser")
    if st != 200:
        return st
    flow = json.loads(out)
    st, _, _ = c.req("POST", f"http://127.0.0.1:{PUB}/self-service/recovery?flow={flow['id']}",
                     {"method": "code", "email": email, "csrf_token": csrf(out)})
    return st


def main() -> int:
    net = f"{TAG}-net"
    work = tempfile.mkdtemp(prefix="kratos-passwordless-probe-")
    os.chmod(work, 0o755)
    try:
        sh("docker", "network", "create", net)
        sh("docker", "run", "-d", "--name", f"{TAG}-db", "--network", net, "--network-alias", "db",
           "-e", "POSTGRES_USER=kratos", "-e", "POSTGRES_PASSWORD=probe-db-password-20chars", "-e", "POSTGRES_DB=kratos", PG_IMAGE)
        for _ in range(60):
            if subprocess.run(["docker", "exec", f"{TAG}-db", "pg_isready", "-U", "kratos"], capture_output=True).returncode == 0:
                break
            time.sleep(1)

        render({"ory_kratos_passwordless": True}, work)
        schema = json.load(open(os.path.join(work, "identity-schema.json")))
        email_kratos = schema["properties"]["traits"]["properties"]["email"]["ory.sh/kratos"]
        cfg = yaml.safe_load(open(os.path.join(work, "kratos.yaml")))
        check(cfg["selfservice"]["methods"]["webauthn"]["config"]["passwordless"] is True
              and cfg["selfservice"]["flows"]["recovery"]["enabled"] is True
              and "recovery" not in email_kratos,
              "the switch renders WebAuthn passwordless, the recovery flow on, and no recovery address")
        try:
            start(net, work)
            check(True, "Kratos accepts the rendered passwordless config and starts", kratos_image().split("@")[0])
        except RuntimeError as e:
            check(False, "Kratos accepts the rendered passwordless config and starts", str(e)[-300:])
            return 1

        c = Client()
        bare = identity(c, "bare@example.org", None)
        withpw = identity(c, "pw@example.org", "probe-Password-only-1234")
        print(f"waiting {WAIT}s for any reaper to act", flush=True)
        time.sleep(WAIT)
        states = {}
        for name, iid in (("no credential", bare), ("password only", withpw)):
            st, _, out = c.req("GET", f"http://127.0.0.1:{ADM}/admin/identities/{iid}")
            states[name] = json.loads(out).get("state") if st == 200 else f"HTTP {st}"
        check(all(s == "active" for s in states.values()),
              f"identities stay active after {WAIT}s", ", ".join(f"{k}: {v}" for k, v in states.items()))

        b = Client()
        st, _, out = b.req("GET", f"http://127.0.0.1:{PUB}/self-service/login/browser")
        check(st == 200 and "webauthn" in groups(out), "the browser login flow offers WebAuthn",
              f"HTTP {st}, groups {sorted(g for g in groups(out) if g)}" if st == 200 else f"HTTP {st}")

        st, _, out = c.req("POST", f"http://127.0.0.1:{ADM}/admin/recovery/code", {"identity_id": bare, "expires_in": "24h"})
        ok = st == 201
        signed_in = settings_webauthn = False
        if ok:
            code = json.loads(out)
            r = Client()
            # The link is the UI's recovery page with the flow id; the UI would
            # fetch the flow (which sets the CSRF cookie) and post the code.
            m = re.search(r"[?&]flow=([0-9a-f-]+)", code["recovery_link"])
            if m:
                fid = m.group(1)
                _, _, fl = r.req("GET", f"http://127.0.0.1:{PUB}/self-service/recovery/flows?id={fid}")
                st3, _, res = r.req("POST", f"http://127.0.0.1:{PUB}/self-service/recovery?flow={fid}",
                                    {"method": "code", "code": code["recovery_code"], "csrf_token": csrf(fl)})
                body = json.loads(res) if res.startswith("{") else {}
                redirect = body.get("redirect_browser_to") or body.get("continue_with", [{}])[0].get("redirect_browser_to", "")
                sm = re.search(r"[?&]flow=([0-9a-f-]+)", redirect or "")
                signed_in = any(ck.name.startswith("ory_kratos_session") for ck in r.jar)
                if sm:
                    _, _, sf = r.req("GET", f"http://127.0.0.1:{PUB}/self-service/settings/flows?id={sm.group(1)}")
                    settings_webauthn = sf.startswith("{") and "webauthn" in groups(sf)
        check(ok and signed_in, "an admin recovery code (expires_in 24h) signs a credential-less identity in",
              f"mint HTTP {st}, session cookie {'set' if signed_in else 'absent'}")
        check(settings_webauthn, "that session's settings flow offers passkey registration")

        before = courier_messages_to(c, "bare@example.org")
        st = self_service_recovery(Client(), "bare@example.org")
        time.sleep(5)
        after = courier_messages_to(c, "bare@example.org")
        check(after == before, "with no recovery address, self-service recovery queues no message",
              f"recovery submit HTTP {st}, messages {before} -> {after}")

        # Control: the switch off and the recovery flow on; the address is back.
        render({"ory_kratos_passwordless": False, "ory_recovery_enabled": True}, work)
        start(net, work)
        c2 = Client()
        # A recovery address is stored when an identity's traits are saved, so the
        # control uses an identity created under the schema that names one.
        identity(c2, "ctl@example.org", None)
        before = courier_messages_to(c2, "ctl@example.org")
        st = self_service_recovery(Client(), "ctl@example.org")
        time.sleep(5)
        after = courier_messages_to(c2, "ctl@example.org")
        check(after > before, "control: with the recovery address, the same request queues a message",
              f"recovery submit HTTP {st}, messages {before} -> {after}")
    finally:
        for n in (f"{TAG}-kratos", f"{TAG}-db"):
            subprocess.run(["docker", "rm", "-f", n], capture_output=True)
        subprocess.run(["docker", "network", "rm", net], capture_output=True)
        for f in glob.glob(os.path.join(work, "*")):
            os.remove(f)
        os.rmdir(work)
    failed = [w for ok, w in results if not ok]
    print(f"passwordless probe: {len(results) - len(failed)} of {len(results)} checks passed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
