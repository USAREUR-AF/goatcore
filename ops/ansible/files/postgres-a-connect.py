#!/usr/bin/env python3
"""Close postgres-a's databases to PUBLIC; each keeps CONNECT for its owner and the roles named.

usage: postgres-a-connect.py CONTAINER SPEC

SPEC is base64 of JSON:
  {"databases": {DATABASE: [ROLE, ...], ...}, "apply": BOOL}

For each DATABASE that exists on the server, the roles that keep CONNECT are
its owner, every superuser, the ROLEs named that exist, and any role that holds
CONNECT through a grant of its own (or a role it is a member of). Every other
role loses it: CONNECT and TEMPORARY are revoked from PUBLIC, and in the
database CREATE on schema public is revoked from PUBLIC. A database not named
in SPEC is left as it is; a named database that does not exist is skipped, and
a named role that does not exist is reported and skipped.

Refused, before anything is written, in both modes: a session open now, of a
role that is not a superuser, in a named database, whose role would lose
CONNECT. Its service would be cut off at its next connection; name the role in
SPEC, or move the service, first.

With "apply" false nothing is written: the run prints what it would grant and
revoke. With "apply" true it grants CONNECT to each named role that does not
hold it, revokes PUBLIC's, and then checks that PUBLIC holds CONNECT on no
named database and every named role that exists holds it. A rerun changes
nothing.

Prints one JSON line: {"databases": {DATABASE: {"grant": [ROLE...],
"revoke_public": BOOL, "revoke_public_create": BOOL, "missing_roles": [ROLE...]}},
"skipped_databases": [...], "refused": [[DATABASE, ROLE], ...], "changed": BOOL}.
Exits 1 when refused or a check fails, 2 on a usage error.
"""
import base64
import json
import re
import subprocess
import sys

NAME = re.compile(r"[a-z_][a-z0-9_]*")


class Refused(Exception):
    pass


def ident(name):
    if not NAME.fullmatch(name):
        raise Refused(f"{name!r} is not a plain lower-case name")
    return '"' + name + '"'


def lit(text):
    return "'" + text.replace("'", "''") + "'"


def docker_psql(container, db, sql):
    # Every session as postgres runs with these options, so no object in the
    # database can stand in for a catalog one (ops/ci/check-postgres-psql-search-path.py).
    r = subprocess.run(["docker", "exec", "-u", "postgres", "-e",
                        "PGOPTIONS=-c search_path=pg_catalog,pg_temp -c restrict_nonsystem_relation_kind=view,foreign-table "
                        "-c standard_conforming_strings=on -c role=none",
                        container, "psql", "-X", "-U", "postgres",
                        "-d", db, "-qtA", "-F", "\t", "-v", "ON_ERROR_STOP=1", "-c", sql],
                       capture_output=True, text=True)
    if r.returncode != 0:
        raise Refused(f"psql in {db}: {r.stderr.strip()}")
    return [line for line in r.stdout.splitlines() if line != ""]


def holds_own_grant(role_sql, db_sql):
    """SQL: the role holds CONNECT on the database through a grant to it or a role it is a member of."""
    return (f"EXISTS (SELECT 1 FROM pg_catalog.pg_database d, "
            f"pg_catalog.aclexplode(coalesce(d.datacl, pg_catalog.acldefault('d', d.datdba))) e "
            f"WHERE d.datname = {db_sql} AND e.privilege_type = 'CONNECT' AND e.grantee <> 0 "
            f"AND pg_catalog.pg_has_role({role_sql}, e.grantee, 'MEMBER'))")


def state(container, databases):
    """What the server holds now, for the databases named."""
    psql = lambda db, sql: docker_psql(container, db, sql)
    existing = set(psql("postgres", "SELECT datname FROM pg_catalog.pg_database "
                                    "WHERE datallowconn AND NOT datistemplate"))
    roles = set(psql("postgres", "SELECT rolname FROM pg_catalog.pg_roles"))
    out = {}
    for db, keep in databases.items():
        if db not in existing:
            continue
        d = lit(db)
        owner = psql("postgres", f"SELECT pg_catalog.pg_get_userbyid(datdba) FROM pg_catalog.pg_database "
                                 f"WHERE datname = {d}")[0]
        public = psql("postgres", "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_database d, "
                                  "pg_catalog.aclexplode(coalesce(d.datacl, pg_catalog.acldefault('d', d.datdba))) e "
                                  f"WHERE d.datname = {d} AND e.grantee = 0 "
                                  "AND e.privilege_type IN ('CONNECT', 'TEMPORARY'))")[0] == "t"
        public_create = psql(db, "SELECT pg_catalog.has_schema_privilege('public', 'public', 'CREATE') "
                                 "FROM pg_catalog.pg_namespace WHERE nspname = 'public'") == ["t"]
        own_grant = set(psql("postgres", "SELECT r.rolname FROM pg_catalog.pg_roles r WHERE "
                                         + holds_own_grant("r.oid", d)))
        sessions = set(psql("postgres", "SELECT DISTINCT r.rolname FROM pg_catalog.pg_stat_activity a "
                                        "JOIN pg_catalog.pg_roles r ON r.oid = a.usesysid "
                                        f"WHERE a.datname = {d} AND NOT r.rolsuper "
                                        "AND a.backend_type IN ('client backend', 'walsender')"))
        out[db] = {"owner": owner, "public": public, "public_create": public_create,
                   "own_grant": sorted(own_grant), "sessions": sorted(sessions)}
    return {"databases": out, "roles": sorted(roles)}


def plan(spec, now):
    """What a run does: per database the grants, the revokes, the roles missing, and the refusals."""
    roles = set(now["roles"])
    result, refused, skipped = {}, [], []
    for db, keep in spec["databases"].items():
        if db not in now["databases"]:
            skipped.append(db)
            continue
        s = now["databases"][db]
        kept = set(keep) | {s["owner"]} | set(s["own_grant"])
        for who in s["sessions"]:
            if who not in kept:
                refused.append([db, who])
        result[db] = {"grant": sorted(r for r in keep if r in roles and r not in s["own_grant"] and r != s["owner"]),
                      "revoke_public": s["public"], "revoke_public_create": s["public_create"],
                      "missing_roles": sorted(r for r in keep if r not in roles)}
    changed = any(p["grant"] or p["revoke_public"] or p["revoke_public_create"] for p in result.values())
    return {"databases": result, "skipped_databases": sorted(skipped), "refused": sorted(refused),
            "changed": changed and not refused}


def statements(p):
    """[(database to run in, SQL)] that carry out plan p."""
    out = []
    for db, d in sorted(p["databases"].items()):
        for role in d["grant"]:
            out.append(("postgres", f"GRANT CONNECT ON DATABASE {ident(db)} TO {ident(role)}"))
        if d["revoke_public"]:
            out.append(("postgres", f"REVOKE CONNECT, TEMPORARY ON DATABASE {ident(db)} FROM PUBLIC"))
        if d["revoke_public_create"]:
            out.append((db, "REVOKE CREATE ON SCHEMA public FROM PUBLIC"))
    return out


def check_spec(spec):
    if not isinstance(spec.get("databases"), dict) or not isinstance(spec.get("apply"), bool):
        raise Refused("SPEC needs databases (a mapping of database to roles) and apply (true or false)")
    for db, keep in spec["databases"].items():
        ident(db)
        if not isinstance(keep, list):
            raise Refused(f"database {db}: the roles that keep CONNECT must be a list")
        for role in keep:
            ident(role)
            if role in ("public", "all"):
                raise Refused(f"database {db}: {role} is not a role that can keep CONNECT")


def main(argv):
    if len(argv) != 3:
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        return 2
    container, raw = argv[1], argv[2]
    try:
        spec = json.loads(base64.b64decode(raw))
        check_spec(spec)
        p = plan(spec, state(container, spec["databases"]))
        if p["refused"]:
            print(json.dumps(p))
            print("refused: sessions open now of roles that would lose CONNECT: "
                  + ", ".join(f"{who} in {db}" for db, who in p["refused"]), file=sys.stderr)
            return 1
        if spec["apply"]:
            for db, sql in statements(p):
                docker_psql(container, db, sql)
            after = plan(spec, state(container, spec["databases"]))
            bad = [db for db, d in after["databases"].items() if d["grant"] or d["revoke_public"] or d["revoke_public_create"]]
            if bad or after["refused"]:
                print(json.dumps(p))
                print(f"check failed after the write: {bad or after['refused']}", file=sys.stderr)
                return 1
        print(json.dumps(p))
        return 0
    except Refused as e:
        print(f"refused: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
