#!/usr/bin/env python3
"""Explicit root/privileged-SSH reinstatement of a NetBird user's role (rule X6).

A demotion caps the user's role at every site; only this step lifts the cap.
It writes no role: after it, the grant (`goat admin platform-admin grant`, the
dashboard, or the netbird-admin-reconcile timer) sets the role as usual.
"""
import argparse
import json
from pathlib import Path
import re
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--user", required=True, help="NetBird user id (users.id)")
    parser.add_argument("--actor", required=True)
    parser.add_argument("--reason", required=True)
    parser.add_argument("--config", default="/etc/goat/reinstatement-netbird.json")
    args = parser.parse_args()
    if not re.fullmatch(r"[A-Za-z0-9@._:|-]{1,256}", args.user):
        parser.error("user must be a NetBird user id")
    for value, limit in ((args.actor, 256), (args.reason, 512)):
        if not value.strip() or len(value.encode()) > limit or "\n" in value or "\r" in value:
            parser.error("actor and reason must be bounded, nonempty single lines")
    config = json.loads(Path(args.config).read_text())
    container, database = config["postgres_container"], config["database"]
    for value in (container, database):
        if not isinstance(value, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", value):
            parser.error("invalid configured PostgreSQL container or database")
    command = ["docker", "exec", "-i", "-u", "postgres", container, "psql", "-X",
               "-U", "postgres", "-d", database, "-v", "ON_ERROR_STOP=1", "-tAXq",
               "--set=user=" + args.user, "--set=actor=" + args.actor, "--set=reason=" + args.reason]
    result = subprocess.run(command, input="""
BEGIN;
SET LOCAL lock_timeout = '5s';
SELECT json_build_object('user', :'user', 'actor', :'actor', 'reinstated',
  goat_reinstate_netbird_role(:'user', :'actor' || ' reason=' || :'reason'));
COMMIT;
""", text=True, capture_output=True, timeout=30)
    if result.returncode:
        raise SystemExit("reinstatement refused; inspect the privileged database audit/log")
    receipt = json.loads(result.stdout.strip())
    if receipt.get("user") != args.user or receipt.get("actor") != args.actor:
        raise SystemExit("reinstatement receipt mismatch")
    print(json.dumps(receipt))
    if not receipt.get("reinstated"):
        raise SystemExit("no standing role cap for this user here; nothing was reinstated")


if __name__ == "__main__":
    main()
