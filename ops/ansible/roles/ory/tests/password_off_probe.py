#!/usr/bin/env python3
"""Probe the read that gates turning passwords off (ADR 1319 decision 11).

Migrates the role's pinned Kratos image's schema into Postgres in Docker,
writes fixture identities, and runs files/kratos-passkey-gaps.sql (the read
tasks/password-off-gate.yml makes) against them:

  1. it lists every active identity without a passwordless WebAuthn
     credential (no credential, a password only, a passkey registered as a
     second factor), and neither an active one with a passwordless passkey nor
     an inactive one;
  2. once each of them holds a passwordless passkey, it lists none.

Prints one PASS/FAIL line per check and exits 1 on any FAIL. Needs docker,
python3 with jinja2 and pyyaml.

  python3 ops/ansible/roles/ory/tests/password_off_probe.py
"""
from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(__file__))
from passwordless_probe import ROLE, kratos_image, render, sh  # noqa: E402

TAG = f"kpo{os.getpid()}"
DB_PW = "probe-db-password-20chars"  # the FIPS image refuses one under 14 bytes
NID = "00000000-0000-0000-0000-000000000001"
GAPS_SQL = os.path.join(ROLE, "files/kratos-passkey-gaps.sql")

FIXTURE = f"""
INSERT INTO networks (id, created_at, updated_at) VALUES ('{NID}', now(), now()) ON CONFLICT DO NOTHING;
CREATE TABLE probe_ids(name text PRIMARY KEY, id uuid DEFAULT gen_random_uuid(), state text, cred text);
INSERT INTO probe_ids(name, state, cred) VALUES
  ('bare', 'active', NULL), ('pw', 'active', 'password'), ('pl', 'active', 'webauthn-passwordless'),
  ('mfa', 'active', 'webauthn-second-factor'), ('gone', 'inactive', NULL);
INSERT INTO identities (id, schema_id, traits, created_at, updated_at, nid, state, state_changed_at)
  SELECT id, 'default', jsonb_build_object('email', name || '@example.org'), now(), now(), '{NID}', state, now()
    FROM probe_ids;
INSERT INTO identity_credentials (id, config, identity_credential_type_id, identity_id, created_at, updated_at, nid)
  SELECT gen_random_uuid(),
         CASE cred WHEN 'password' THEN '{{"hashed_password":"$2a$12$probe"}}'::jsonb
                   WHEN 'webauthn-passwordless' THEN '{{"credentials":[{{"id":"AQ==","public_key":"AQ==","is_passwordless":true}}]}}'::jsonb
                   ELSE '{{"credentials":[{{"id":"Ag==","public_key":"Ag==","is_passwordless":false}}]}}'::jsonb END,
         (SELECT id FROM identity_credential_types WHERE name = CASE WHEN cred = 'password' THEN 'password' ELSE 'webauthn' END),
         id, now(), now(), '{NID}'
    FROM probe_ids WHERE cred IS NOT NULL;
"""

# Each listed identity registers a passwordless passkey.
REGISTER_ALL = f"""
INSERT INTO identity_credentials (id, config, identity_credential_type_id, identity_id, created_at, updated_at, nid)
  SELECT gen_random_uuid(), '{{"credentials":[{{"id":"Aw==","public_key":"Aw==","is_passwordless":true}}]}}'::jsonb,
         (SELECT id FROM identity_credential_types WHERE name = 'webauthn'), id, now(), now(), '{NID}'
    FROM probe_ids WHERE name IN ('bare', 'pw', 'mfa');
"""

results: list[bool] = []


def check(ok: bool, what: str, evidence: str) -> None:
    results.append(ok)
    print(f"{'PASS' if ok else 'FAIL'}  {what} ({evidence})", flush=True)


def psql(sql: str) -> str:
    r = subprocess.run(["docker", "exec", "-i", f"{TAG}-db", "psql", "-X", "-q", "-U", "kratos", "-d", "kratos",
                        "-tA", "-v", "ON_ERROR_STOP=1", "-f", "-"], input=sql, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(r.stderr.strip()[-400:])
    return r.stdout


def gaps() -> list[str]:
    return sorted(line.split(" ", 1)[1] for line in psql(open(GAPS_SQL).read()).splitlines() if line.strip())


def main() -> int:
    net = f"{TAG}-net"
    work = tempfile.mkdtemp(prefix="kratos-password-off-probe-")
    os.chmod(work, 0o755)
    try:
        sh("docker", "network", "create", net)
        sh("docker", "run", "-d", "--name", f"{TAG}-db", "--network", net, "--network-alias", "db",
           "-e", "POSTGRES_USER=kratos", "-e", f"POSTGRES_PASSWORD={DB_PW}", "-e", "POSTGRES_DB=kratos",
           os.environ.get("PROBE_PG_IMAGE", "postgres:16-alpine"))
        for _ in range(60):
            if subprocess.run(["docker", "exec", f"{TAG}-db", "pg_isready", "-U", "kratos"], capture_output=True).returncode == 0:
                break
            time.sleep(1)
        render({"ory_kratos_passwordless": True, "ory_kratos_password_enabled": False}, work)
        sh("docker", "run", "--rm", "-v", f"{work}:/etc/config:ro", "--network", net,
           "-e", "SECRETS_COOKIE=probe-cookie-secret-32-characters", "-e", "SECRETS_CIPHER=probe-cipher-secret-32-character",
           kratos_image(), "migrate", "sql", "-e", "--yes", "-c", "/etc/config/kratos.yaml")
        psql(FIXTURE)
        got = gaps()
        want = ["bare@example.org", "mfa@example.org", "pw@example.org"]
        check(got == want, "the read lists each active identity without a passwordless passkey, and no other",
              f"listed {got}")
        psql(REGISTER_ALL)
        got = gaps()
        check(got == [], "once each holds a passwordless passkey, the read lists none", f"listed {got}")
    finally:
        for n in (f"{TAG}-db",):
            subprocess.run(["docker", "rm", "-f", n], capture_output=True)
        subprocess.run(["docker", "network", "rm", net], capture_output=True)
        for f in os.listdir(work):
            os.remove(os.path.join(work, f))
        os.rmdir(work)
    print(f"password-off probe: {sum(results)} of {len(results)} checks passed")
    return 0 if results and all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
