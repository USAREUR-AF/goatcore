#!/usr/bin/env python3
"""LAB ONLY. One synthetic platform administrator on a lab goatnet's founder,
with a password and an enrolled TOTP second factor, so a drill can sign in on
the web path at aal2 (gate rows I4 and I5). Run on the founder box, which
publishes Kratos's admin (4434) and public (4433) APIs on loopback.

    seed-platform-admin.py seed   --email NAME@example.org --out FILE
    seed-platform-admin.py remove --email NAME@example.org

seed creates the identity with a random password and its login group,
PLATFORM-ADMIN, in metadata_public (as the founder's first administrators are
made, ops/ansible/roles/ory/tasks/bootstrap-admin.yml), then enrols TOTP through
the API settings flow: Kratos's admin import takes no TOTP credential. It writes
the email, identity id, password and TOTP secret to FILE as JSON, created new
with mode 0600, and prints neither secret. It refuses an identity that already
exists and a FILE that exists, and removes a half-made identity when enrolment
fails. remove deletes the identity, and is quiet when there is none.

Only example.org addresses: the identity is synthetic, on a lab goatnet."""
import argparse
import base64
import hashlib
import hmac
import json
import os
import secrets
import struct
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

GROUP = "PLATFORM-ADMIN"


class Refused(Exception):
    pass


def call(method, url, body=None, token=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method, headers={"Accept": "application/json"})
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("X-Session-Token", token)
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            raw = r.read()
            return r.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        raw = e.read()
        try:
            return e.code, json.loads(raw) if raw else None
        except ValueError:
            return e.code, None


def find(admin, email):
    code, found = call("GET", f"{admin}/admin/identities?credentials_identifier={urllib.parse.quote(email)}")
    if code != 200:
        raise Refused(f"Kratos admin API answered {code} to the identity lookup")
    return found or []


def totp_now(secret):
    key = base64.b32decode(secret, casefold=True)
    mac = hmac.new(key, struct.pack(">Q", int(time.time()) // 30), hashlib.sha1).digest()
    off = mac[-1] & 0x0F
    return "%06d" % ((struct.unpack(">I", mac[off:off + 4])[0] & 0x7FFFFFFF) % 1000000)


def enrol_totp(public, email, password):
    code, flow = call("GET", f"{public}/self-service/login/api")
    if code != 200:
        raise Refused(f"TOTP enrolment: the login flow answered {code}")
    code, login = call("POST", f"{public}/self-service/login?flow={flow['id']}",
                       {"method": "password", "identifier": email, "password": password})
    token = (login or {}).get("session_token")
    if code != 200 or not token:
        raise Refused(f"TOTP enrolment: the password sign-in answered {code}")
    code, flow = call("GET", f"{public}/self-service/settings/api", token=token)
    if code != 200:
        raise Refused(f"TOTP enrolment: the settings flow answered {code}")
    secret = next(((n.get("attributes", {}).get("text") or {}).get("text", "")
                   for n in flow.get("ui", {}).get("nodes", [])
                   if n.get("attributes", {}).get("id") == "totp_secret_key"), "")
    if not secret:
        raise Refused("TOTP enrolment: the settings flow offered no TOTP secret (is totp enabled in kratos.yaml?)")
    code, _ = call("POST", f"{public}/self-service/settings?flow={flow['id']}",
                   {"method": "totp", "totp_code": totp_now(secret)}, token=token)
    if code != 200:
        raise Refused(f"TOTP enrolment: Kratos refused the TOTP code ({code})")
    return secret


def seed(a):
    if os.path.lexists(a.out):
        raise Refused(f"{a.out} exists; seed writes a new file only")
    if find(a.kratos_admin, a.email):
        raise Refused(f"{a.email} already exists; remove it first")
    password = secrets.token_urlsafe(24)
    code, ident = call("POST", f"{a.kratos_admin}/admin/identities", {
        "schema_id": "default", "state": "active",
        "traits": {"email": a.email, "name": a.email},
        "metadata_public": {"groups": [GROUP]},
        "credentials": {"password": {"config": {"password": password}}},
        "verifiable_addresses": [{"value": a.email, "via": "email", "verified": True, "status": "completed"}],
    })
    if code not in (200, 201) or not (ident or {}).get("id"):
        raise Refused(f"Kratos admin API answered {code} to the identity create")
    try:
        secret = enrol_totp(a.kratos_public, a.email, password)
        fd = os.open(a.out, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "w") as f:
            json.dump({"email": a.email, "identity_id": ident["id"], "group": GROUP,
                       "password": password, "totp_secret": secret}, f, indent=2)
            f.write("\n")
    except BaseException:
        call("DELETE", f"{a.kratos_admin}/admin/identities/{ident['id']}")
        raise
    print(f"seed-platform-admin: {a.email} ({ident['id']}) is a {GROUP} with password and TOTP; "
          f"its secrets are in {a.out} (0600)", file=sys.stderr)


def remove(a):
    found = find(a.kratos_admin, a.email)
    if not found:
        print(f"seed-platform-admin: none to remove for {a.email}", file=sys.stderr)
        return
    for ident in found:
        code, _ = call("DELETE", f"{a.kratos_admin}/admin/identities/{ident['id']}")
        if code not in (204, 404):
            raise Refused(f"Kratos admin API answered {code} to the delete of {ident['id']}")
        print(f"seed-platform-admin: removed {a.email} ({ident['id']})", file=sys.stderr)


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("seed", "remove"):
        p = sub.add_parser(name)
        p.add_argument("--email", required=True)
        p.add_argument("--kratos-admin", default="http://127.0.0.1:4434")
        p.add_argument("--kratos-public", default="http://127.0.0.1:4433")
        if name == "seed":
            p.add_argument("--out", required=True)
    a = ap.parse_args(argv)
    if not a.email.endswith("@example.org"):
        print("seed-platform-admin: only an @example.org address: the identity is synthetic", file=sys.stderr)
        return 2
    try:
        (seed if a.cmd == "seed" else remove)(a)
    except Refused as e:
        print(f"seed-platform-admin: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
