#!/usr/bin/env python3
"""Move a goatnet's sites to their ADR 1293 names: Spock nodes, subscriptions and stored site names.

    rename-goatnet.py --plan <plan.yaml> --run-dir <dir> [--from N] [--to N] [--apply]
    rename-goatnet.py --plan <plan.yaml> --run-dir <dir> --rollback N --apply

Staged delivery (docs/design/site-node-naming.md § "Moving a live site"): numbered,
idempotent phases, a fail-closed gate after each, a rollback for each phase that
changes state. Without --apply it prints what each phase would do and runs only
the read-only checks. Every site of the goatnet that moves is moved in one run,
because a subscription joins two sites.

The plan (generated per goatnet by the overlay; no secret in it):

    goatnet: zagros
    databases: [netbird, kratos, hydra]
    hub: {old: zagros_north, new: north}          # optional
    sites:
      - name: north                               # the new node name (the place)
        old: {netbird: zagros_north, kratos: zagros_north_kratos, hydra: zagros_north_hydra}
        old_site: zagros_north                    # optional: the name stored data carries; default the first database's node
        psql: "docker exec -i postgres-a psql -U postgres -v ON_ERROR_STOP=1 -tAXq"   # run with -d <db> appended
        stop: "docker stop management-a kratos hydra"   # the writers
        start: "docker start management-a kratos hydra"
    restamp:                                      # stored site names, rewritten at every site in repair mode
      - {db: kratos, sql: "UPDATE identities SET metadata_admin = jsonb_set(metadata_admin, '{owner_site}', to_jsonb(:'new'::text)) WHERE metadata_admin->>'owner_site' = :'old'"}

Phases:
  0 preflight     every site answers; each database's local node is the old or the new name;
                  every subscription replicates (read-only)
  1 stop writers  the plan's stop command at each site            rollback: start
  2 converge      each subscriber has applied its provider's latest change (spock.sync_event / wait_for_sync_event)
  3 capture       at each site and database, schema goat_rename: the node's interface DSN, its replication
                  sets and their tables, and each subscription's sets, forward origins, provider DSN and
                  provider. Stays on the server; nothing with a password is printed or written to --run-dir
  4 drop subs     every captured subscription                     rollback: create them again under their old names
  5 rename nodes  drop the local node and every peer node record, create the node under its new name with
                  the captured DSN, recreate the replication sets and their tables      rollback: the reverse
  6 restamp       the hub table and setting, and the plan's restamp statements, in repair mode at every site
                                                                  rollback: the reverse mapping
  7 resubscribe   each captured subscription under sub_<provider>_to_<subscriber>, synchronize_data false
                                                                  rollback: drop them
  8 converge check every new subscription replicates, and a sync event from every provider reaches every subscriber
  9 start writers the plan's start command at each site
 10 clean up      drop schema goat_rename at every site (only after acceptance; needs --apply)
"""

import argparse
import json
import shlex
import subprocess
import sys
import time
from pathlib import Path

import yaml

LAST = 10
# The new subscription's name: the derived form, from the one source (ADR 1293).
SUB_FORM = yaml.safe_load((Path(__file__).resolve().parent / "site-names.yaml").read_text())["derived"]["spock_subscription"]


class Gate(Exception):
    pass


def lit(s):
    return "'" + str(s).replace("'", "''") + "'"


class Site:
    def __init__(self, d):
        self.name = d["name"]
        self.old = d["old"]
        self.psql = d["psql"]
        self.stop = d.get("stop")
        self.start = d.get("start")
        # The site's name as stored data carries it (owner_site, the hub): its
        # node name in the first database, which has no database suffix.
        self.old_site = d.get("old_site")

    def q(self, db, sql, variables=None):
        cmd = shlex.split(self.psql) + ["-d", db]
        for k, v in (variables or {}).items():
            cmd += ["-v", "%s=%s" % (k, v)]
        r = subprocess.run(cmd, input=sql, capture_output=True, text=True)
        if r.returncode != 0:
            lines = (r.stderr or r.stdout).strip().splitlines()
            err = next((l for l in lines if "ERROR" in l), lines[-1] if lines else "exit %d" % r.returncode)
            raise Gate("%s/%s: %s" % (self.name, db, err.strip()))
        return r.stdout.strip()


class Run:
    def __init__(self, plan, run_dir, apply):
        self.plan = plan
        self.sites = [Site(s) for s in plan["sites"]]
        for s in self.sites:
            s.old_site = s.old_site or s.old[plan["databases"][0]]
        self.by_old = {s.old[db]: s for s in self.sites for db in plan["databases"]}
        self.dbs = plan["databases"]
        self.run_dir = Path(run_dir)
        self.run_dir.mkdir(parents=True, exist_ok=True)
        self.apply = apply

    def log(self, msg):
        line = "%s %s" % (time.strftime("%H:%M:%SZ", time.gmtime()), msg)
        print(line, flush=True)
        with open(self.run_dir / "progress.log", "a") as f:
            f.write(line + "\n")

    def act(self, what, fn):
        if self.apply:
            self.log("  do: " + what)
            return fn()
        self.log("  would: " + what)

    def shell(self, cmd):
        r = subprocess.run(cmd, shell=True, capture_output=True, text=True)
        if r.returncode != 0:
            raise Gate("%s: exit %d %s" % (cmd, r.returncode, r.stderr.strip()[-200:]))

    # ---------------------------------------------------------------- reads
    def local_node(self, s, db):
        return s.q(db, "SELECT node_name FROM spock.node n JOIN spock.local_node l ON l.node_id = n.node_id")

    def subs(self, s, db):
        out = s.q(db, "SELECT sub_name || '|' || sub_enabled FROM spock.subscription ORDER BY 1")
        return [tuple(l.split("|")) for l in out.splitlines() if l]

    def status(self, s, db):
        out = s.q(db, "SELECT subscription_name || '|' || status FROM spock.sub_show_status() ORDER BY 1")
        return dict(l.split("|", 1) for l in out.splitlines() if l)

    # --------------------------------------------------------------- phases
    def p0(self):
        for s in self.sites:
            for db in self.dbs:
                node = self.local_node(s, db)
                if node not in (s.old[db], s.name):
                    raise Gate("%s/%s: local node is %r, neither the old %r nor the new %r" % (s.name, db, node, s.old[db], s.name))
                st = self.status(s, db)
                bad = {k: v for k, v in st.items() if v != "replicating"}
                if bad:
                    raise Gate("%s/%s: subscriptions not replicating: %s" % (s.name, db, bad))
                self.log("  %s/%s: node %s, %d subscription(s) replicating" % (s.name, db, node, len(st)))

    def p1(self):
        for s in self.sites:
            if s.stop:
                self.act("%s: stop writers" % s.name, lambda s=s: self.shell(s.stop))

    def r1(self):
        self.p9()

    def p2(self):
        for sub in self.sites:
            for db in self.dbs:
                rows = sub.q(db, "SELECT o.node_name FROM spock.subscription s JOIN spock.node o ON o.node_id = s.sub_origin")
                for prov_node in rows.splitlines():
                    prov = self.by_old.get(prov_node) or next((x for x in self.sites if x.name == prov_node), None)
                    if prov is None:
                        raise Gate("%s/%s: subscribes to %s, which the plan does not name" % (sub.name, db, prov_node))
                    lsn = prov.q(db, "SELECT spock.sync_event()")
                    ok = sub.q(db, "CALL spock.wait_for_sync_event(NULL, %s, %s::pg_lsn, 120)" % (lit(prov_node), lit(lsn)))
                    self.log("  %s/%s has applied %s up to %s %s" % (sub.name, db, prov_node, lsn, ok))

    CAPTURE = """
CREATE SCHEMA IF NOT EXISTS goat_rename;
CREATE TABLE IF NOT EXISTS goat_rename.node AS
  SELECT n.node_name, i.if_dsn FROM spock.node n JOIN spock.local_node l ON l.node_id = n.node_id
  JOIN spock.node_interface i ON i.if_id = l.node_local_interface;
CREATE TABLE IF NOT EXISTS goat_rename.repset AS
  SELECT set_name, replicate_insert, replicate_update, replicate_delete, replicate_truncate
  FROM spock.replication_set WHERE set_name NOT IN ('default', 'default_insert_only', 'ddl_sql');
CREATE TABLE IF NOT EXISTS goat_rename.repset_table AS
  SELECT rs.set_name, t.set_reloid::regclass::text AS rel
  FROM spock.replication_set_table t JOIN spock.replication_set rs ON rs.set_id = t.set_id;
CREATE TABLE IF NOT EXISTS goat_rename.sub AS
  SELECT s.sub_name, o.node_name AS provider, i.if_dsn AS provider_dsn, s.sub_replication_sets AS sets,
         s.sub_forward_origins AS forward_origins, s.sub_enabled AS enabled
  FROM spock.subscription s JOIN spock.node o ON o.node_id = s.sub_origin
  JOIN spock.node_interface i ON i.if_id = s.sub_origin_if;
SELECT (SELECT count(*) FROM goat_rename.repset) || ' set(s), ' || (SELECT count(*) FROM goat_rename.repset_table)
       || ' table(s), ' || (SELECT count(*) FROM goat_rename.sub) || ' subscription(s)';
"""

    def p3(self):
        for s in self.sites:
            for db in self.dbs:
                self.act("%s/%s: capture node, sets and subscriptions into goat_rename" % (s.name, db),
                         lambda s=s, db=db: self.log("    " + s.q(db, self.CAPTURE).splitlines()[-1]))

    def p4(self):
        for s in self.sites:
            for db in self.dbs:
                for (name, _) in self.subs(s, db):
                    self.act("%s/%s: sub_drop %s" % (s.name, db, name),
                             lambda s=s, db=db, name=name: s.q(db, "SELECT spock.sub_drop(%s, true)" % lit(name)))

    def r4(self):
        # Create the captured subscriptions again under their captured names.
        self._subscribe(lambda s, db, row: row["sub_name"])

    RENAME = """
DO $$
DECLARE dsn text; r record;
BEGIN
  SELECT if_dsn INTO dsn FROM goat_rename.node;
  IF (SELECT n.node_name FROM spock.node n JOIN spock.local_node l ON l.node_id = n.node_id) = :'to' THEN
    RETURN;  -- already done
  END IF;
  FOR r IN SELECT node_name FROM spock.node LOOP
    PERFORM spock.node_drop(r.node_name, true);
  END LOOP;
  PERFORM spock.node_create(node_name := :'to', dsn := dsn);
  FOR r IN SELECT * FROM goat_rename.repset LOOP
    PERFORM spock.repset_create(r.set_name, r.replicate_insert, r.replicate_update, r.replicate_delete, r.replicate_truncate);
  END LOOP;
  FOR r IN SELECT * FROM goat_rename.repset_table LOOP
    PERFORM spock.repset_add_table(r.set_name, r.rel::regclass, false);
  END LOOP;
END $$;
"""

    def _rename(self, to_new):
        for s in self.sites:
            for db in self.dbs:
                to = s.name if to_new else s.old[db]
                # psql variables do not expand inside a dollar-quoted body; substitute the literal.
                sql = self.RENAME.replace(":'to'", lit(to))
                self.act("%s/%s: node -> %s, sets and tables recreated" % (s.name, db, to),
                         lambda s=s, db=db, sql=sql: s.q(db, sql))

    def p5(self):
        self._rename(True)

    def r5(self):
        self._rename(False)

    def _restamp(self, forward):
        hub = self.plan.get("hub")
        for s in self.sites:
            for db in self.dbs:
                stmts = []
                if hub:
                    old, new = (hub["old"], hub["new"]) if forward else (hub["new"], hub["old"])
                    stmts.append("DO $$ BEGIN IF to_regclass('public.goat_hub_site') IS NOT NULL THEN "
                                 "UPDATE public.goat_hub_site SET site = %s WHERE site = %s; END IF; END $$;" % (lit(new), lit(old)))
                pairs = [(x.old_site, x.name) for x in self.sites]
                for r in self.plan.get("restamp") or []:
                    if r["db"] != db:
                        continue
                    for o, n in pairs:
                        o, n = (o, n) if forward else (n, o)
                        stmts.append(r["sql"].replace(":'old'", lit(o)).replace(":'new'", lit(n)) + ";")
                if not stmts:
                    continue
                sql = "SELECT spock.repair_mode(true);\n" + "\n".join(stmts) + "\nSELECT spock.repair_mode(false);"
                self.act("%s/%s: restamp %d statement(s) in repair mode" % (s.name, db, len(stmts)),
                         lambda s=s, db=db, sql=sql: s.q(db, "BEGIN;\n" + sql + "\nCOMMIT;"))
            if hub and self.apply:
                # The server setting exists where ory-narrow-repset wrote it; set it only there.
                new = hub["new"] if forward else hub["old"]
                if s.q(self.dbs[0], "SELECT coalesce(current_setting('goat.hub_site', true), '')"):
                    s.q(self.dbs[0], "ALTER SYSTEM SET goat.hub_site = %s" % lit(new))
                    s.q(self.dbs[0], "SELECT pg_reload_conf()")
                    self.log("  %s: goat.hub_site = %s" % (s.name, new))

    def p6(self):
        self._restamp(True)

    def r6(self):
        self._restamp(False)

    def _new_name(self, provider_old):
        p = self.by_old.get(provider_old) or next((x for x in self.sites if x.name == provider_old), None)
        return p.name if p else provider_old

    def _subscribe(self, name_of):
        for s in self.sites:
            for db in self.dbs:
                captured = s.q(db, "SELECT to_regclass('goat_rename.sub') IS NOT NULL") == "t"
                if not captured and not self.apply:
                    # A plan run captured nothing: describe the subscriptions as they stand.
                    rows = s.q(db, "SELECT json_build_object('sub_name', s.sub_name, 'provider', o.node_name) "
                                   "FROM spock.subscription s JOIN spock.node o ON o.node_id = s.sub_origin")
                    for line in rows.splitlines():
                        row = json.loads(line)
                        self.log("  would: %s/%s: sub_create %s (from %s, no data copy)" % (s.name, db, name_of(s, db, row), row["provider"]))
                    continue
                if not captured:
                    raise Gate("%s/%s: nothing captured (schema goat_rename); run phase 3 first" % (s.name, db))
                rows = s.q(db, "SELECT row_to_json(x) FROM goat_rename.sub x")
                have = {n for (n, _) in self.subs(s, db)}
                for line in rows.splitlines():
                    row = json.loads(line)
                    name = name_of(s, db, row)
                    if name in have:
                        continue
                    sql = ("SELECT spock.sub_create(subscription_name := %s, provider_dsn := (SELECT provider_dsn FROM goat_rename.sub WHERE sub_name = %s), "
                           "replication_sets := (SELECT sets FROM goat_rename.sub WHERE sub_name = %s), synchronize_data := false, "
                           "synchronize_structure := false, forward_origins := (SELECT coalesce(forward_origins, ARRAY[]::text[]) FROM goat_rename.sub WHERE sub_name = %s))"
                           % (lit(name), lit(row["sub_name"]), lit(row["sub_name"]), lit(row["sub_name"])))
                    self.act("%s/%s: sub_create %s (from %s, no data copy)" % (s.name, db, name, row["provider"]),
                             lambda s=s, db=db, sql=sql: s.q(db, sql))

    def p7(self):
        self._subscribe(lambda s, db, row: SUB_FORM.format(provider=self._new_name(row["provider"]), subscriber=s.name))

    def r7(self):
        for s in self.sites:
            for db in self.dbs:
                for (name, _) in self.subs(s, db):
                    if any(name == SUB_FORM.format(provider=p.name, subscriber=s.name) for p in self.sites):
                        self.act("%s/%s: sub_drop %s" % (s.name, db, name),
                                 lambda s=s, db=db, name=name: s.q(db, "SELECT spock.sub_drop(%s, true)" % lit(name)))

    def p8(self):
        if not self.apply:
            self.log("  would: wait for every new subscription to replicate and every sync event to arrive")
            return
        deadline = time.time() + 180
        while True:
            bad = {}
            for s in self.sites:
                for db in self.dbs:
                    want = int(s.q(db, "SELECT count(*) FROM goat_rename.sub"))
                    st = self.status(s, db)
                    if len(st) != want or any(v != "replicating" for v in st.values()):
                        bad["%s/%s" % (s.name, db)] = st
            if not bad:
                break
            if time.time() > deadline:
                raise Gate("subscriptions not replicating after 180s: %s" % bad)
            time.sleep(3)
        self.p2()

    def p9(self):
        for s in self.sites:
            if s.start:
                self.act("%s: start writers" % s.name, lambda s=s: self.shell(s.start))

    def p10(self):
        for s in self.sites:
            for db in self.dbs:
                self.act("%s/%s: drop schema goat_rename" % (s.name, db),
                         lambda s=s, db=db: s.q(db, "DROP SCHEMA IF EXISTS goat_rename CASCADE"))


NAMES = {0: "preflight", 1: "stop writers", 2: "converge", 3: "capture", 4: "drop subscriptions", 5: "rename nodes",
         6: "restamp", 7: "resubscribe", 8: "converge check", 9: "start writers", 10: "clean up"}


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--plan", required=True)
    ap.add_argument("--run-dir", required=True)
    ap.add_argument("--from", dest="start", type=int, default=0)
    ap.add_argument("--to", dest="end", type=int, default=9)
    ap.add_argument("--rollback", type=int, metavar="N", help="undo phases N down to 4, newest first")
    ap.add_argument("--apply", action="store_true")
    a = ap.parse_args()
    run = Run(yaml.safe_load(Path(a.plan).read_text()), a.run_dir, a.apply)
    try:
        if a.rollback is not None:
            for n in range(min(a.rollback, 7), 3, -1):
                fn = getattr(run, "r%d" % n, None)
                if fn:
                    run.log("rollback %d %s" % (n, NAMES[n]))
                    fn()
            run.log("rollback done; writers are still stopped: run --from 9 --to 9 --apply after checking")
            return 0
        for n in range(a.start, min(a.end, LAST) + 1):
            run.log("phase %d %s%s" % (n, NAMES[n], "" if a.apply else " (plan)"))
            getattr(run, "p%d" % n)()
            run.log("phase %d gate: passed" % n)
    except Gate as e:
        run.log("GATE FAILED: %s" % e)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
