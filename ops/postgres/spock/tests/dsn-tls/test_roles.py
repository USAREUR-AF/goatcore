#!/usr/bin/env python3
"""spock-mesh-peering writes the DSNs spock_dsn_tls asks for.

Renders the role's own DSN templates (tasks/main.yml and tasks/per-database.yml)
with spock_dsn_tls off and on, for one local site and two peers:
  - off: every DSN is the passfile DSN, host=<mesh ip>, no TLS option
  - on: host=<name> hostaddr=<mesh ip>, verify-full, channel_binding=require,
    passfile and require_auth=scram-sha-256 kept, no client certificate, and
    sslrootcert naming the bundle file of the server's own site
  - on: the role refuses a missing publisher name or a site without a SPIRE
    server before any file or DSN changes, and writes the bundle files before
    the per-database pass
ory-narrow-repset, with ory_spock_dsn_tls off, on, and on with cert only:
  - off: the passfile DSNs as before
  - on: this node's DSN (host=postgres-a) presents the replicator's SPIRE
    certificate and verifies against this site's bundle, accepting the
    certificate login or the password; cert only drops the password file
  - on: the peer DSN is the cross-site form spock-mesh-peering writes
  - the stored-DSN heals touch a row with the switch off only when it carries
    TLS options, and the passfile heal leaves a cert-only DSN without passfile=
postgres-streaming-replication's primary_conninfo, off, on and cert only:
  - off: the string the role wrote before, unchanged
  - on: verify-full as the primary's name, this site's bundle, the
    replicator's certificate; cert only drops the password
  - the TLS checks run before the rebuild wipes anything
spock-mesh-peering's pg_hba.conf and pg_ident.conf (tasks/pg-hba.yml), on the
image's own pg_hba.conf:
  - every new replicator line sits above the first wide replicator line
  - step 4 is goat-pg-hba-tls's rules, except that the SCRAM lines keep no
    clientcert; held lines come first, ahead of the reject line
  - the CN is refused unless exactly one SPIRE entry carries it, pinned to this
    site's postgres-a or to none, and it may not take a per-service prefix;
    GOAT_PG_TLS=required is refused while any SCRAM or held line exists
Step 4 (spock_pg_hba_step4 and every cert-only switch) is refused before any change
in spock-mesh-peering, ory-narrow-repset and postgres-streaming-replication.
The Spock behaviour itself is measured by the lab harness in run.sh.
"""
import ast
import re
from pathlib import Path
import unittest

import jinja2
import yaml

ROOT = Path(__file__).resolve().parents[5]
ROLE = ROOT / "ops/ansible/roles/spock-mesh-peering"


def from_yaml(v):
    return yaml.safe_load(v)


def to_bool(v):
    return v if isinstance(v, bool) else str(v).strip().lower() in ("1", "true", "yes", "on")


def combine(a, b):
    out = dict(a)
    out.update(b)
    return out


def extract(key, container, attr=None):
    v = container[key]
    return v[attr] if attr else v


def dict2items(d):
    return [{"key": k, "value": v} for k, v in d.items()]


def items2dict(items, key_name="key", value_name="value"):
    return {i[key_name]: i[value_name] for i in items}


def split(s, sep=None):
    return s.split(sep)


def flatten(xs):
    out = []
    for x in xs:
        out.extend(flatten(x) if isinstance(x, (list, tuple)) else [x])
    return out


def intersect(a, b):
    return [x for x in a if x in b]


def regex_replace(s, pattern, repl=""):
    return re.sub(pattern, repl, s)


ENV = jinja2.Environment(undefined=jinja2.StrictUndefined)
# Ansible's template module renders files with trim_blocks on.
TPL = jinja2.Environment(undefined=jinja2.StrictUndefined, trim_blocks=True)
for e in (ENV, TPL):
    e.filters.update(bool=to_bool, combine=combine, extract=extract, dict2items=dict2items, items2dict=items2dict,
                     split=split, regex_replace=regex_replace,
                     flatten=flatten, intersect=intersect,
                     unique=lambda xs: list(dict.fromkeys(xs)), from_yaml=from_yaml)
    e.tests["match"] = lambda v, pattern: re.match(pattern, v) is not None
ORY = ROOT / "ops/ansible/roles/ory-narrow-repset"


def task(path, name_part):
    return next(t for t in yaml.safe_load(path.read_text()) if name_part in t.get("name", ""))


def render(template, ctx):
    out = ENV.from_string(template).render(**ctx).strip()
    try:
        return ast.literal_eval(out)
    except (ValueError, SyntaxError):
        return out


def dsns(tls):
    ctx = {
        "spock_dsn_tls": tls,
        "site_id": "zagros-a",
        "spock_mesh_publisher_name": "pg.zagros-a.example.org",
        "spock_mesh_local_publisher_host": "100.127.0.10 ",
        "spock_mesh_peer_bundle_dir": "/etc/goat/spock/bundles",
        "spock_mesh_replicator_user": "replicator",
        "spock_mesh_replicator_passfile": "/etc/goat/spock/replicator.pgpass",
        "spock_mesh_local_node_name": "zagros_a",
        "spock_db": {"name": "netbird"},
        "spock_mesh_target_peers": [
            {"site_id": "zagros-b", "node_name": "zagros_b", "publisher_host": "100.127.0.20",
             "publisher_name": "pg.zagros-b.example.org", "inventory_hostname": "b1"},
            {"site_id": "zagros-c", "node_name": "zagros_c", "publisher_host": "100.127.0.30",
             "publisher_name": "pg.zagros-c.example.org", "inventory_hostname": "c1"},
        ],
    }
    facts = task(ROLE / "tasks/main.yml", "the address and TLS parts of every DSN")["ansible.builtin.set_fact"]
    rendered = {k: render(v, ctx) for k, v in facts.items()}
    ctx.update(rendered)
    built = task(ROLE / "tasks/per-database.yml", "the DSN of each node")["ansible.builtin.set_fact"]["spock_mesh_db_dsns"]
    return render(built, ctx)


TAIL = "port=5432 dbname=netbird user=replicator passfile=/etc/goat/spock/replicator.pgpass require_auth=scram-sha-256"


class SpockDsnTls(unittest.TestCase):
    def test_off_is_the_passfile_dsn(self):
        self.assertEqual(dsns(False), {
            "zagros_a": f"host=100.127.0.10 {TAIL}",
            "zagros_b": f"host=100.127.0.20 {TAIL}",
            "zagros_c": f"host=100.127.0.30 {TAIL}",
        })

    def test_on_verifies_each_server_against_its_own_site_bundle(self):
        got = dsns(True)
        for node, site, ip in (("zagros_a", "zagros-a", "100.127.0.10"),
                               ("zagros_b", "zagros-b", "100.127.0.20"),
                               ("zagros_c", "zagros-c", "100.127.0.30")):
            self.assertEqual(got[node],
                             f"host=pg.{site}.example.org hostaddr={ip} {TAIL} channel_binding=require "
                             f"sslmode=verify-full sslrootcert=/etc/goat/spock/bundles/{site}.pem")
            self.assertNotIn("sslcert", got[node])
            self.assertNotIn("password=", got[node])

    def test_every_dsn_comes_from_the_one_fact(self):
        text = (ROLE / "tasks/per-database.yml").read_text()
        self.assertEqual(text.count("{{ spock_mesh_db_dsns["), 4, "node_create x2, sub_create x2")
        self.assertIn("{{ spock_mesh_db_dsns | dict2items }}", text)
        literals = re.findall(r"(?:dsn|provider_dsn)\s*:=\s*'([^']*)'", text)
        self.assertEqual(len(literals), 4)
        for lit in literals:
            self.assertRegex(lit, r"^\{\{ spock_mesh_db_dsns\[[a-z_.]+\] \}\}$")

    def test_refusals_and_bundles_come_first(self):
        names = [t.get("name", "") for t in yaml.safe_load((ROLE / "tasks/main.yml").read_text())]
        refuse = names.index("spock-mesh | refuse TLS DSNs without a verified name and a bundle for every site")
        bundles = names.index("spock-mesh | each site's SPIRE bundle on this host and each peer")
        per_db = names.index("spock-mesh | run the full peering pass for each federated database")
        self.assertLess(refuse, bundles)
        self.assertLess(bundles, per_db)
        inc = task(ROLE / "tasks/main.yml", "each site's SPIRE bundle on this host and each peer")
        self.assertEqual(inc["when"], "spock_dsn_tls | bool")
        self.assertTrue(inc["ansible.builtin.include_tasks"].endswith("/tasks/spock-peer-bundles.yml"))

    def test_bundle_files_hold_one_site_each(self):
        tasks = yaml.safe_load((ROOT / "ops/ansible/tasks/spock-peer-bundles.yml").read_text())
        write = next(t for t in tasks if "ansible.builtin.copy" in t)
        self.assertEqual(write["ansible.builtin.copy"]["dest"], "{{ spb_dir }}/{{ item.1.item }}.pem")
        self.assertEqual(write["ansible.builtin.copy"]["content"], "{{ item.1.stdout | trim }}\n")
        self.assertEqual(write["ansible.builtin.copy"]["mode"], "0644")

    def test_publisher_name_defaults_to_postgres_tls_name(self):
        d = yaml.safe_load((ROLE / "defaults/main.yml").read_text())["spock_mesh_publisher_name"]
        self.assertEqual(render(d, {"postgres_tls_name": "pg.zagros-a.example.org"}), "pg.zagros-a.example.org")
        self.assertEqual(render(d, {}), "")
        t = (ROLE / "tasks/peer-sites.yml").read_text()
        self.assertIn("hostvars[item].spock_mesh_publisher_name | default(hostvars[item].postgres_tls_name | default(''), true)", t)

    def test_off_by_default(self):
        defaults = yaml.safe_load((ROLE / "defaults/main.yml").read_text())
        self.assertIs(defaults["spock_dsn_tls"], False)
        self.assertEqual(render(defaults["spock_mesh_publisher_name"], {}), "")
        self.assertTrue(defaults["spock_mesh_peer_bundle_dir"].startswith("/etc/goat/spock/"))


def ory_ctx(tls, cert_only=False, peer_name="pg.zagros-b.example.org"):
    hostvars = {
        "a1": {"inventory_hostname": "a1", "site_id": "zagros-a", "participates_in_spock": True,
               "spire_enabled": True, "spock_mesh_publisher_name": "pg.zagros-a.example.org"},
        "b1": {"inventory_hostname": "b1", "site_id": "zagros-b", "participates_in_spock": True,
               "router_role": "A", "spire_enabled": True, "mesh_ip_a": "100.127.0.20"},
        "b2": {"inventory_hostname": "b2", "site_id": "zagros-b", "participates_in_spock": True,
               "router_role": "B"},
    }
    if peer_name:
        hostvars["b1"]["spock_mesh_publisher_name"] = peer_name
    return {
        "ory_spock_dsn_tls": tls,
        "ory_spock_dsn_tls_cert_only": cert_only,
        "ory_spock_replicator_passfile": "/etc/goat/spock/replicator.pgpass",
        "ory_spock_replicator_svid_dir": "/etc/goat/spock/svid",
        "ory_spock_peer_bundle_dir": "/etc/goat/spock/bundles",
        "ory_spock_postgres_container": "postgres-a",
        "ory_spock_replicator_user": "replicator",
        "ory_spock_db": "kratos",
        "ory_spock_sub_db": "kratos",
        "ory_spock_sub_peer_site": "zagros-b",
        "ory_spock_sub_peer_host": "b1",
        "ory_spock_sub_peer_pg_host": "100.127.0.20",
        "ory_spock_peer_sites": ["zagros-b"],
        "groups": {"mgmt_hosts": list(hostvars)},
        "hostvars": hostvars,
    }


def ory_render(ctx, path, name, fact):
    return render(task(ORY / "tasks" / path, name)["ansible.builtin.set_fact"][fact], ctx)


def ory_local(tls, cert_only=False):
    ctx = ory_ctx(tls, cert_only)
    facts = task(ORY / "tasks/main.yml", "the TLS part of this node's own DSN")["ansible.builtin.set_fact"]
    ctx.update({k: render(v, ctx) for k, v in facts.items()})
    return ory_render(ctx, "per_db.yml", "this node's DSN", "ory_spock_local_dsn")


ORY_TAIL = "port=5432 dbname=kratos user=replicator"
PF = "passfile=/etc/goat/spock/replicator.pgpass"
SVID = ("sslmode=verify-full sslrootcert=/etc/goat/spock/svid/spire-bundle.pem "
        "sslcert=/etc/goat/spock/svid/replicator-cert.pem sslkey=/etc/goat/spock/svid/replicator-key.pem")


class OryDsnTls(unittest.TestCase):
    def test_off_is_the_passfile_dsn(self):
        self.assertEqual(ory_local(False), f"host=postgres-a {ORY_TAIL} {PF} require_auth=scram-sha-256")
        self.assertEqual(ory_render(ory_ctx(False), "per_subscription.yml", "the peer's DSN", "ory_spock_sub_peer_dsn"),
                         f"host=100.127.0.20 {ORY_TAIL} {PF} require_auth=scram-sha-256")

    def test_on_own_node_presents_the_replicator_certificate(self):
        self.assertEqual(ory_local(True), f"host=postgres-a {ORY_TAIL} {PF} require_auth=scram-sha-256,none {SVID}")

    def test_cert_only_drops_the_password_file(self):
        got = ory_local(True, cert_only=True)
        self.assertEqual(got, f"host=postgres-a {ORY_TAIL} require_auth=none {SVID}")
        self.assertNotIn("passfile", got)

    def test_cert_only_without_tls_is_the_passfile_dsn(self):
        self.assertEqual(ory_local(False, cert_only=True), f"host=postgres-a {ORY_TAIL} {PF} require_auth=scram-sha-256")

    def test_on_peer_is_the_cross_site_form(self):
        got = ory_render(ory_ctx(True), "per_subscription.yml", "the peer's DSN", "ory_spock_sub_peer_dsn")
        self.assertEqual(got, f"host=pg.zagros-b.example.org hostaddr=100.127.0.20 {ORY_TAIL} {PF} "
                              "require_auth=scram-sha-256 channel_binding=require sslmode=verify-full "
                              "sslrootcert=/etc/goat/spock/bundles/zagros-b.pem")
        self.assertNotIn("sslcert", got)

    def peers(self, ctx):
        main = ORY / "tasks/main.yml"
        hosts = task(main, "the peer host of each peer site")["ansible.builtin.set_fact"]["ory_spock_peer_hosts"]
        for site in ctx["ory_spock_peer_sites"]:
            ctx["item"] = site
            ctx["ory_spock_peer_hosts"] = render(hosts, ctx)
        facts = task(main, "each peer site's SPIRE server host")["ansible.builtin.set_fact"]
        ctx.update({k: render(v, ctx) for k, v in facts.items()})
        return ctx

    def test_peer_host_is_router_a_and_spire_host_found(self):
        ctx = self.peers(ory_ctx(True))
        self.assertEqual(ctx["ory_spock_peer_hosts"], {"zagros-b": "b1"})
        self.assertEqual(ctx["ory_spock_spire_hosts"], {"zagros-b": "b1"})
        self.assertEqual(ctx["ory_spock_peers_unresolved"], [])

    def test_peer_without_a_name_is_refused(self):
        ctx = self.peers(ory_ctx(True, peer_name=None))
        self.assertEqual(ctx["ory_spock_peers_unresolved"], ["zagros-b"])
        ctx = self.peers(ory_ctx(True, peer_name=""))
        self.assertEqual(ctx["ory_spock_peers_unresolved"], ["zagros-b"])

    def test_peer_named_by_postgres_tls_name_only(self):
        ctx = ory_ctx(True, peer_name=None)
        ctx["hostvars"]["b1"]["postgres_tls_name"] = "pg.zagros-b.example.org"
        self.assertEqual(self.peers(ctx)["ory_spock_peers_unresolved"], [])
        got = ory_render(ctx, "per_subscription.yml", "the peer's DSN", "ory_spock_sub_peer_dsn")
        self.assertTrue(got.startswith("host=pg.zagros-b.example.org hostaddr=100.127.0.20 "), got)

    def test_held_groups_refuse_targets_and_peer_sites(self):
        def ok(name, ctx):
            t = task(ORY / "tasks/main.yml", name)
            self.assertEqual(t["delegate_to"], "localhost")
            c = dict(ctx)
            for k, v in t["vars"].items():
                c[k] = render(v, c)
            return render("{{ (" + t["ansible.builtin.assert"]["that"][0] + ") | bool }}", c)
        ctx = ory_ctx(True)
        ctx["groups"] = dict(ctx["groups"], held_hosts=["b2"])
        ctx.update(ory_spock_held_groups=["held_hosts"], site_id="zagros-a", ansible_play_hosts_all=["a1"])
        targets = "refuse a held host among this play's targets"
        sites = "refuse a held host's site among the peer sites"
        self.assertTrue(ok(targets, ctx))
        self.assertFalse(ok(targets, dict(ctx, ansible_play_hosts_all=["a1", "b2"])))
        self.assertFalse(ok(sites, ctx))
        self.assertTrue(ok(sites, dict(ctx, ory_spock_peer_sites=[])))
        self.assertTrue(ok(sites, dict(ctx, ory_spock_held_groups=[])))
        names = [t.get("name", "") for t in yaml.safe_load((ORY / "tasks/main.yml").read_text())]
        self.assertLess(names.index("ory-narrow-repset | " + targets), names.index("ory-narrow-repset | each database and everything in it belongs to postgres"))
        self.assertGreater(names.index("ory-narrow-repset | " + sites), names.index("ory-narrow-repset | compute peer site_ids for subscription mesh"))
        self.assertLess(names.index("ory-narrow-repset | " + sites), names.index("ory-narrow-repset | each peer site's SPIRE bundle on this host"))
        d = yaml.safe_load((ORY / "defaults/main.yml").read_text())
        self.assertEqual(d["ory_spock_held_groups"], "{{ spock_mesh_held_groups | default([]) }}")

    def test_refusals_come_before_any_dsn(self):
        names = [t.get("name", "") for t in yaml.safe_load((ORY / "tasks/main.yml").read_text())]
        per_db = names.index("ory-narrow-repset | install + populate per database")
        subs = names.index("ory-narrow-repset | wire subscriptions per database x peer")
        self.assertLess(names.index("ory-narrow-repset | refuse a certificate DSN without the replicator's SPIRE files"), per_db)
        self.assertLess(names.index("ory-narrow-repset | refuse TLS DSNs to a peer without a verified name and a bundle"), subs)
        self.assertLess(names.index("ory-narrow-repset | each peer site's SPIRE bundle on this host"), subs)

    def test_heal_with_switch_off_touches_only_tls_rows(self):
        for path, name in (("per_db.yml", "this node's stored DSN is its DSN"),
                           ("per_subscription.yml", "the peer's stored DSN is its DSN")):
            sql = task(ORY / "tasks" / path, name)["ansible.builtin.command"]["argv"][-1]
            ctx = ory_ctx(False)
            ctx.update(ory_spock_local_dsn="D", ory_spock_sub_peer_dsn="D", ory_spock_node_name="n",
                       ory_spock_sub_peer_node="p")
            off = ENV.from_string(sql).render(**ctx)
            self.assertIn("AND i.if_dsn ~ '(^|\\s)sslmode='", off, path)
            ctx["ory_spock_dsn_tls"] = True
            self.assertNotIn("sslmode", ENV.from_string(sql).render(**ctx), path)
        sql = task(ROLE / "tasks/per-database.yml", "are its DSN")["ansible.builtin.command"]["argv"][-1]
        off = ENV.from_string(sql).render(spock_dsn_tls=False, item={"key": "k", "value": "D"})
        self.assertIn("AND i.if_dsn ~ '(^|\\s)sslmode='", off)

    def test_passfile_heal_leaves_cert_only_dsns_without_passfile(self):
        sql = (ROOT / "ops/ansible/files/spock-dsn-passfile-heal.sql").read_text()
        self.assertIn("OR if_dsn ~ '(^|\\s)require_auth=none(\\s|$)' THEN ''", sql)
        self.assertIn("(if_dsn !~ '(^|\\s)passfile=' AND if_dsn !~ '(^|\\s)require_auth=none(\\s|$)')", sql)

    def test_ory_off_by_default(self):
        d = yaml.safe_load((ORY / "defaults/main.yml").read_text())
        self.assertEqual(d["ory_spock_dsn_tls"], "{{ spock_dsn_tls | default(false) }}")
        self.assertEqual(d["ory_spock_dsn_tls_cert_only"], "{{ spock_dsn_tls_cert_only | default(false) }}")
        self.assertTrue(render(d["ory_spock_replicator_svid_dir"], {}).startswith("/etc/goat/spock/"))


STREAM = ROOT / "ops/ansible/roles/postgres-streaming-replication"


def conninfo(tls, cert_only=False):
    ctx = {"postgres_streaming_tls": tls, "postgres_streaming_tls_cert_only": cert_only,
           "postgres_primary_tls_name": "pg.zagros-a.example.org", "postgres_primary_lan_ip": "192.0.2.10",
           "postgres_primary_port": 5432, "postgres_replicator_svid_dir": "/etc/goat/spock/svid",
           "postgres_standby_app_name": "zagros_b", "postgres_replicator_password": "pw"}
    tasks = STREAM / "tasks/main.yml"
    ctx["postgres_streaming_conn_target"] = render(
        task(tasks, "Standby | primary_conninfo")["ansible.builtin.set_fact"]["postgres_streaming_conn_target"], ctx)
    return ctx["postgres_streaming_conn_target"], render(
        task(tasks, "primary_conninfo, with the password")["ansible.builtin.set_fact"]["postgres_streaming_conninfo"], ctx)


SSL = ("sslmode=verify-full sslrootcert=/etc/goat/spock/svid/spire-bundle.pem "
       "sslcert=/etc/goat/spock/svid/replicator-cert.pem sslkey=/etc/goat/spock/svid/replicator-key.pem")


class StreamingConninfoTls(unittest.TestCase):
    def test_off_is_the_old_string(self):
        self.assertEqual(conninfo(False)[1],
                         "application_name=zagros_b user=replicator password=pw host=192.0.2.10 port=5432 sslmode=prefer")
        self.assertEqual(conninfo(False, cert_only=True)[1], conninfo(False)[1])

    def test_on(self):
        target, full = conninfo(True)
        self.assertEqual(full, "application_name=zagros_b user=replicator password=pw require_auth=scram-sha-256,none "
                               f"host=pg.zagros-a.example.org hostaddr=192.0.2.10 port=5432 {SSL}")
        self.assertNotIn("password", target)

    def test_cert_only_drops_the_password(self):
        self.assertEqual(conninfo(True, cert_only=True)[1],
                         "application_name=zagros_b user=replicator require_auth=none "
                         f"host=pg.zagros-a.example.org hostaddr=192.0.2.10 port=5432 {SSL}")

    def test_basebackup_and_auto_conf_use_the_facts(self):
        text = (STREAM / "tasks/main.yml").read_text()
        self.assertIn("primary_conninfo = '{{ postgres_streaming_conninfo }}'", text)
        self.assertIn('-d "user=replicator {{ postgres_streaming_conn_target }}"', text)
        self.assertEqual(text.count("password={{"), 0)

    def test_checks_before_the_rebuild(self):
        names = [t.get("name", "") for t in yaml.safe_load((STREAM / "tasks/main.yml").read_text())]
        self.assertLess(names.index("Standby | refuse a TLS primary_conninfo without the primary's name or the replicator's SPIRE files"),
                        names.index("Standby | rebuild via pg_basebackup"))

    def test_primary_writes_the_standby_line_where_the_server_reads(self):
        t = task(STREAM / "tasks/main.yml", "Primary | admit the standby for replication in pg_hba")
        sh = t["ansible.builtin.shell"]
        self.assertIn("SHOW hba_file", sh)
        self.assertNotIn("PGDATA", sh)
        self.assertIn("postgres_standby_lan_ip", sh)
        self.assertIn("{{ postgres_streaming_role_hba_dir }}/*) echo \"role-written $HBA\"; exit 0", sh)
        d = yaml.safe_load((STREAM / "defaults/main.yml").read_text())
        self.assertEqual(d["postgres_streaming_role_hba_dir"], "{{ spock_mesh_hba_dir | default('/etc/goat/spock/pg') }}")

    def test_primary_checks_the_live_rule(self):
        tasks = yaml.safe_load((STREAM / "tasks/main.yml").read_text())
        names = [t.get("name", "") for t in tasks]
        write = names.index("Primary | admit the standby for replication in pg_hba")
        live = names.index("Primary | the standby's line is live in the server's pg_hba_file_rules")
        self.assertEqual(live, write + 1)
        t = tasks[live]
        self.assertEqual(t["ansible.builtin.include_tasks"], "{{ role_path }}/../../tasks/postgres-standby-hba-live.yml")
        form = t["vars"]["pshl_form"]
        for out, cert_only, want in [("hba changed /etc/postgresql/pg_hba.conf", False, "any"),
                                     ("", False, "any"),
                                     ("role-written /etc/goat/spock/pg/pg_hba.conf", False, "cert"),
                                     ("", True, "cert")]:
            ctx = {"postgres_streaming_hba_write": {"stdout": out}, "postgres_streaming_tls_cert_only": cert_only}
            self.assertEqual(render(form, ctx), want, (out, cert_only))

    def test_streaming_off_by_default(self):
        d = yaml.safe_load((STREAM / "defaults/main.yml").read_text())
        self.assertEqual(d["postgres_streaming_tls"], "{{ spock_dsn_tls | default(false) }}")

    def test_primary_name_defaults_to_router_a_postgres_tls_name(self):
        d = yaml.safe_load((STREAM / "defaults/main.yml").read_text())["postgres_primary_tls_name"]
        hv = {"a1": {"site_id": "zagros-a", "router_role": "a", "postgres_tls_name": "pg.zagros-a.example.org"},
              "b1": {"site_id": "zagros-a", "router_role": "B", "postgres_tls_name": "pg-b.zagros-a.example.org"},
              "x1": {"site_id": "zagros-b", "router_role": "A", "postgres_tls_name": "pg.zagros-b.example.org"}}
        ctx = {"groups": {"mgmt_hosts": ["x1", "b1", "a1"]}, "hostvars": hv, "site_id": "zagros-a"}
        self.assertEqual(render(d, ctx), "pg.zagros-a.example.org")
        del hv["a1"]["postgres_tls_name"]
        self.assertEqual(render(d, ctx), "")
        self.assertEqual(render(d, {"groups": {}, "hostvars": {}}), "")


HBA = ROOT / "ops/postgres/spock/conf/pg_hba.conf"
WIDE = re.compile(r"^host\s+(all|replication)\s+replicator\s+0\.0\.0\.0/0\s")


SPIRE_DEFAULTS = ROOT / "ops/ansible/roles/spire/defaults/main.yml"
ENTRIES_VARS = ROOT / "ops/ansible/vars/spock-replicator-spire-entries.yml"


def lookup(kind, path):
    assert kind == "ansible.builtin.file", kind
    return Path(path).read_text()


def named(ctx, host, name):
    """ctx with host's postgres_tls_name set to name."""
    ctx["hostvars"][host]["postgres_tls_name"] = name
    return ctx


def hba_ctx(step4=False, held=(), scram_extra=(), cn="pg-replicator.zagros-a.example.org",
            rows=None, tls="on", standby="192.0.2.11", platform=None, standby_pair=True,
            peers=("100.127.0.20 ", "100.127.0.30"), subnet="172.30.0.0/16 "):
    """Site zagros-a: a1 router A, SPIRE server, Spock; a2 router B, the
    streaming standby (agent-only); b1 on another site. rows, when given, is
    the SPIRE host's own spire_registration_entries (else the defaults file)."""
    hostvars = {
        "a1": {"inventory_hostname": "a1", "site_id": "zagros-a", "participates_in_spock": True,
               "router_role": "A", "intra_site_pair": True, "spire_enabled": True},
        "a2": {"inventory_hostname": "a2", "site_id": "zagros-a", "participates_in_spock": False,
               "router_role": "B", "intra_site_pair": standby_pair, "spire_agent_only": True},
        "b1": {"inventory_hostname": "b1", "site_id": "zagros-b", "participates_in_spock": True,
               "router_role": "B", "intra_site_pair": True},
    }
    hostvars["a1"]["spire_platform_workload_entries"] = platform if platform is not None else [
        {"cn_dns_name": "door-admit-x", "parent_node": "a1"}]
    if rows is not None:
        hostvars["a1"]["spire_registration_entries"] = rows
    ctx = {
        "site_id": "zagros-a", "groups": {"mgmt_hosts": ["a1", "a2", "b1"]}, "hostvars": hostvars,
        "spock_mesh_spire_hosts": {"zagros-a": "a1"}, "spock_dsn_tls": True, "lookup": lookup,
        "role_path": str(ROLE),
        "spock_mesh_hba_running": {"stdout_lines": HBA.read_text().splitlines()},
        "spock_mesh_compose_subnet": {"stdout": subnet},
        "postgres_standby_lan_ip": standby,
        "spock_mesh_target_peers": [{"publisher_host": h} for h in peers],
        "spock_mesh_hba_scram_lines": list(scram_extra), "spock_mesh_hba_held_lines": list(held),
        "spock_pg_hba_step4": step4, "spock_replicator_spiffe_cn": cn, "goat_pg_tls": tls,
        "spock_mesh_replicator_user": "replicator",
    }
    facts = task(ROLE / "tasks/pg-hba.yml", "the replicator's lines")["ansible.builtin.set_fact"]
    for k, v in facts.items():
        ctx[k] = render(v, ctx)
    for k, v in yaml.safe_load(ENTRIES_VARS.read_text()).items():
        ctx[k] = render(v, ctx)
    return ctx


def hba_lines(ctx, name="pg_hba.conf.j2"):
    text = TPL.from_string((ROLE / "templates" / name).read_text()).render(**ctx)
    return [l for l in text.splitlines() if l.split("#", 1)[0].strip()]


def hba_assert(ctx):
    """Index of the first condition that fails (assert stops there), or None."""
    t = task(ROLE / "tasks/pg-hba.yml", "the replicator's mapped CN")
    c = dict(ctx)
    for k, v in t.get("vars", {}).items():
        c[k] = render(v, c)
    for i, cond in enumerate(t["ansible.builtin.assert"]["that"]):
        if not render("{{ (" + cond + ") | bool }}", c):
            return i
    return None


def norm(l):
    return " ".join(l.split("#", 1)[0].split())


class PgHbaTls(unittest.TestCase):
    CERT = ["hostssl replication replicator 192.0.2.11/32 cert map=spiffe",
            "hostssl all replicator 172.30.0.0/16 cert map=spiffe"]
    SCRAM = ["hostssl all replicator 100.127.0.20/32 scram-sha-256",
             "hostssl all replicator 100.127.0.30/32 scram-sha-256",
             "hostssl replication replicator 100.127.0.20/32 scram-sha-256",
             "hostssl replication replicator 100.127.0.30/32 scram-sha-256"]
    DRIFT = "hostssl all replicator 100.127.0.11/32 scram-sha-256"

    def test_new_lines_above_the_first_wide_line(self):
        lines = [norm(l) for l in hba_lines(hba_ctx(scram_extra=[self.DRIFT]))]
        wide = next(i for i, l in enumerate(lines) if WIDE.match(l + " "))
        for want in self.CERT + self.SCRAM + [self.DRIFT]:
            self.assertIn(want, lines)
            self.assertLess(lines.index(want), wide, want)
        base = [norm(l) for l in HBA.read_text().splitlines() if l.split("#", 1)[0].strip()]
        self.assertEqual([l for l in lines if l not in self.CERT + self.SCRAM + [self.DRIFT]], base)
        self.assertNotIn("hostnossl all all all reject", lines)

    def test_no_standby_no_standby_line(self):
        lines = [norm(l) for l in hba_lines(hba_ctx(standby=""))]
        self.assertNotIn(self.CERT[0], lines)
        self.assertIn(self.CERT[1], lines)

    def test_step4_is_the_converter_form_minus_clientcert_on_scram_lines(self):
        held = "host all replicator 100.127.0.99/32 scram-sha-256"
        lines = [norm(l) for l in hba_lines(hba_ctx(step4=True, held=[held], scram_extra=[self.DRIFT]))]
        self.assertEqual(lines[:2], [held, "hostnossl all all all reject"])
        rest = lines[2:]
        for l in rest:
            f = l.split()
            if f[0] == "local":
                continue
            self.assertEqual(f[0], "hostssl", l)
            if l in self.SCRAM + [self.DRIFT]:
                self.assertNotIn("clientcert", l)
            else:
                self.assertTrue(l.endswith(" clientcert=verify-full"), l)
                self.assertEqual(l.count("clientcert="), 1, l)
        for want in self.SCRAM + [self.DRIFT]:
            self.assertIn(want, rest)
        for want in self.CERT:
            self.assertIn(want + " clientcert=verify-full", rest)
        self.assertIn("hostssl all replicator 0.0.0.0/0 scram-sha-256 clientcert=verify-full", rest)

    def held_assert(self, ctx):
        t = task(ROLE / "tasks/pg-hba.yml", "each held line is in the new file once")
        c = dict(ctx)
        c["spock_mesh_hba_rendered"] = [l for l in TPL.from_string((ROLE / "templates/pg_hba.conf.j2").read_text())
                                        .render(**ctx).splitlines() if not re.match(r"^\s*(#|$)", l)]
        return [render("{{ (" + cond + ") | bool }}", c) for cond in t["ansible.builtin.assert"]["that"]]

    def test_held_line_written_once_ahead_of_everything(self):
        held = ["host all replicator 100.127.0.99/32 scram-sha-256",
                "host replication replicator 100.127.0.99/32 scram-sha-256"]
        for step4 in (False, True):
            with self.subTest(step4=step4):
                ctx = hba_ctx(step4=step4, held=held)
                ctx["spock_mesh_hba_baseline"] = ctx["spock_mesh_hba_baseline"] + ["host   all  replicator  100.127.0.99/32   scram-sha-256"]
                lines = [norm(l) for l in hba_lines(ctx)]
                self.assertEqual(lines[:2], held)
                self.assertEqual(sum(1 for l in lines if "100.127.0.99/32" in l), 2)
                self.assertEqual(self.held_assert(ctx), [True, True])

    def test_held_line_assert_catches_a_changed_line(self):
        ctx = hba_ctx(held=["host all replicator 100.127.0.99/32 scram-sha-256"])
        ctx["spock_mesh_hba_held_lines"] = ["host all replicator 100.127.0.99/32 scram-sha-256",
                                            "host all replicator 100.127.0.98/32 scram-sha-256"]
        ok = self.held_assert(ctx)
        self.assertEqual(ok, [True, True])
        # A line above the held lines (the template changed) is refused.
        t = task(ROLE / "tasks/pg-hba.yml", "each held line is in the new file once")
        c = dict(ctx, spock_mesh_hba_rendered=["local all all trust"] + ctx["spock_mesh_hba_held_lines"])
        self.assertFalse(render("{{ (" + t["ansible.builtin.assert"]["that"][0] + ") | bool }}", c))
        c = dict(ctx, spock_mesh_hba_rendered=ctx["spock_mesh_hba_held_lines"] + [ctx["spock_mesh_hba_held_lines"][0]])
        self.assertFalse(render("{{ (" + t["ansible.builtin.assert"]["that"][1] + ") | bool }}", c))

    def held_groups(self, name, ctx):
        t = task(ROLE / "tasks/main.yml", name)
        self.assertTrue(t["delegate_to"] == "localhost")
        c = dict(ctx)
        for k, v in t["vars"].items():
            c[k] = render(v, c)
        return render("{{ (" + t["ansible.builtin.assert"]["that"][0] + ") | bool }}", c)

    def test_held_groups_refuse_targets_and_peers(self):
        groups = {"held_hosts": ["c1"], "other": ["a1"]}
        base = {"groups": groups, "spock_mesh_held_groups": ["held_hosts", "absent_group"], "inventory_hostname": "a1"}
        targets = "refuse a held host among this play's targets"
        peers = "refuse a held host among the peers"
        self.assertTrue(self.held_groups(targets, dict(base, ansible_play_hosts_all=["a1"])))
        self.assertFalse(self.held_groups(targets, dict(base, ansible_play_hosts_all=["a1", "c1"])))
        self.assertTrue(self.held_groups(targets, dict(base, spock_mesh_held_groups=[], ansible_play_hosts_all=["c1"])))
        self.assertTrue(self.held_groups(peers, dict(base, spock_mesh_target_peers=[{"inventory_hostname": "b1"}])))
        self.assertFalse(self.held_groups(peers, dict(base, spock_mesh_target_peers=[{"inventory_hostname": "c1"}])))
        names = [t.get("name", "") for t in yaml.safe_load((ROLE / "tasks/main.yml").read_text())]
        first_change = names.index("spock-mesh | ensure local replicator role exists with cluster-shared password")
        first_delegate = names.index("spock-mesh | remote-side: ensure replicator role exists on each peer")
        self.assertLess(names.index("spock-mesh | " + targets), first_change)
        self.assertLess(names.index("spock-mesh | " + peers), first_delegate)
        self.assertGreater(names.index("spock-mesh | " + peers), names.index("spock-mesh | the peer sites (tasks/peer-sites.yml)"))

    def test_ident_maps_the_one_cn(self):
        self.assertEqual([norm(l) for l in hba_lines(hba_ctx(), "pg_ident.conf.j2")],
                         ["spiffe pg-replicator.zagros-a.example.org replicator"])

    def test_replicator_entries_one_per_postgres_host(self):
        ctx = hba_ctx()
        self.assertEqual(ctx["spock_replicator_spire_entries"], [
            {"spiffe_id": "postgres-replicator", "cn_dns_name": "pg-replicator.zagros-a.example.org",
             "selector": "docker:label:com.docker.compose.service:postgres-a-replicator-helper"},
            {"spiffe_id": "postgres-replicator", "cn_dns_name": "pg-replicator.zagros-a.example.org",
             "selector": "docker:label:com.docker.compose.service:postgres-a-replicator-helper", "parent_node": "a2"}])
        self.assertEqual(len(hba_ctx(standby_pair=False)["spock_replicator_spire_entries"]), 1)
        ctx = hba_ctx()
        ctx["spock_dsn_tls"] = False
        self.assertEqual(render(yaml.safe_load(ENTRIES_VARS.read_text())["spock_replicator_spire_entries"], ctx), [])

    def test_assert_passes_the_good_case(self):
        self.assertIsNone(hba_assert(hba_ctx()))
        self.assertIsNone(hba_assert(hba_ctx(standby_pair=False)))
        self.assertIsNone(hba_assert(named(hba_ctx(), "a1", "pg.zagros-a.example.org")))
        # The SPIRE host's own list, when it sets one, replaces the defaults file.
        self.assertIsNone(hba_assert(hba_ctx(rows=[{"cn_dns_name": "goat-id-console"}])))

    def test_assert_refusals(self):
        cn = "pg-replicator.zagros-a.example.org"
        cases = {
            "empty CN": (hba_ctx(cn=""), 0),
            "a second row on the server host": (hba_ctx(rows=[{"cn_dns_name": cn}]), 2),
            "a second row on the standby": (hba_ctx(rows=[{"cn_dns_name": cn, "parent_node": "a2"}]), 2),
            "pinned to another site": (hba_ctx(rows=[{"cn_dns_name": cn, "parent_node": "b1"}]), 3),
            "pinned to a host outside the inventory": (hba_ctx(rows=[{"cn_dns_name": cn, "parent_node": "x9"}]), 3),
            "also a platform entry": (hba_ctx(platform=[{"cn_dns_name": cn}]), 4),
            "per-service prefix": (hba_ctx(cn="oauth2-proxy-x"), 5),
            "the server entry's CN": (hba_ctx(cn="postgres-a"), 6),
            "a server's postgres_tls_name": (named(hba_ctx(), "b1", cn), 6),
            "required with SCRAM lines": (hba_ctx(tls="required"), 7),
        }
        for name, (ctx, idx) in cases.items():
            with self.subTest(name):
                self.assertEqual(hba_assert(ctx), idx)

    def test_spire_folds_the_same_entries(self):
        names = [t.get("name", "") for t in yaml.safe_load((ROOT / "ops/ansible/roles/spire/tasks/main.yml").read_text())]
        inc = names.index("spire | the Spock replicator's entries")
        fold = names.index("spire | fold in the Spock replicator's entries")
        self.assertLess(inc, fold)
        self.assertLess(fold, names.index("spire | reconcile registration entries"))
        t = task(ROOT / "ops/ansible/roles/spire/tasks/main.yml", "spire | the Spock replicator's entries")
        self.assertEqual(t["ansible.builtin.include_vars"]["file"], "{{ role_path }}/../../vars/spock-replicator-spire-entries.yml")
        t = task(ROLE / "tasks/pg-hba.yml", "the replicator's SPIRE entries, as roles/spire folds them")
        self.assertEqual(t["ansible.builtin.include_vars"]["file"], "{{ role_path }}/../../vars/spock-replicator-spire-entries.yml")

    def test_spire_refuses_a_server_cn(self):
        t = task(ROOT / "ops/ansible/roles/spire/tasks/main.yml",
                 "spire | refuse a replicator entry without its CN, or with a per-service or server CN")

        def ok(ctx):
            c = dict(ctx)
            for k, v in t.get("vars", {}).items():
                c[k] = render(v, c)
            return all(render("{{ (" + cond + ") | bool }}", c) for cond in t["ansible.builtin.assert"]["that"])

        cn = "pg-replicator.zagros-a.example.org"
        self.assertTrue(ok(named(hba_ctx(), "a1", "pg.zagros-a.example.org")))
        self.assertFalse(ok(hba_ctx(cn="postgres-a")))
        self.assertFalse(ok(named(hba_ctx(), "b1", cn)))
        self.assertFalse(ok(hba_ctx(cn="door-admit-x")))

    def test_step4_waits_for_the_standby_cert_line(self):
        tasks = yaml.safe_load((ROLE / "tasks/pg-hba.yml").read_text())
        names = [t.get("name", "") for t in tasks]
        gate = next(i for i, n in enumerate(names) if "step 4 waits for the streaming standby" in n)
        self.assertLess(gate, names.index("spock-mesh | pg_hba | write pg_hba.conf"))
        t = tasks[gate]
        self.assertEqual(t["ansible.builtin.include_tasks"], "{{ role_path }}/../../tasks/postgres-standby-hba-live.yml")
        self.assertEqual(t["vars"]["pshl_form"], "cert")
        self.assertEqual(t["vars"]["pshl_standby_ip"], "{{ postgres_standby_lan_ip }}")
        self.assertEqual(t["when"], ["spock_pg_hba_step4 | bool", "intra_site_pair | default(false) | bool",
                                     "postgres_standby_lan_ip | default('') | length > 0"])

    def test_standby_check_sql(self):
        tasks = yaml.safe_load((SHARED / "tasks/postgres-standby-hba-live.yml").read_text())
        q = tasks[0]["ansible.builtin.command"]["argv"][-1]
        anyf = render(q, {"pshl_form": "any", "pshl_standby_ip": "192.0.2.11"})
        cert = render(q, {"pshl_form": "cert", "pshl_standby_ip": "192.0.2.11"})
        for s_ in (anyf, cert):
            self.assertIn("FROM pg_hba_file_rules r", s_)
            self.assertIn("current_setting('hba_file')", s_)
            self.assertIn("r.address = '192.0.2.11'", s_)
            self.assertIn("r.user_name = ARRAY['replicator']", s_)
        self.assertNotIn("auth_method", anyf)
        self.assertIn("r.auth_method = 'cert'", cert)
        self.assertIn("'map=spiffe' = ANY (r.options)", cert)
        self.assertIn("r.line_number < COALESCE", cert)
        a = tasks[1]["ansible.builtin.assert"]["that"]
        self.assertIn("(pshl_rules.stdout | trim).split('|') | last | int >= 1", a)

    def test_pg_hba_runs_before_the_per_database_pass(self):
        names = [t.get("name", "") + str(t.get("ansible.builtin.include_tasks", "")) for t in
                 yaml.safe_load((ROLE / "tasks/main.yml").read_text())]
        hba = next(i for i, n in enumerate(names) if "pg-hba.yml" in n)
        per = next(i for i, n in enumerate(names) if "per-database.yml" in n)
        self.assertLess(hba, per)


SHARED = ROOT / "ops/ansible"
IMG = "ghcr.io/spiffe/spiffe-helper:0.10.1@sha256:" + "2" * 64


class ReplicatorSvidHelper(unittest.TestCase):
    CTX = {"srs_image": IMG, "srs_uid": 26, "srs_socket_dir": "/run/spire/sockets",
           "srs_compose_dir": "/opt/mgmt-host", "srs_svid_dir": "/etc/goat/spock/svid", "ansible_managed": "x"}

    def rendered(self, name):
        return TPL.from_string((SHARED / "templates/spock" / name).read_text()).render(**self.CTX)

    def test_compose_service_is_the_entry_selector(self):
        c = yaml.safe_load(self.rendered("docker-compose.postgres-a-replicator-helper.yml.j2"))
        svc = c["services"]["postgres-a-replicator-helper"]
        sel = render(yaml.safe_load((SHARED / "vars/spock-replicator-spire-entries.yml").read_text())
                     ["spock_replicator_spire_entries"], hba_ctx())[0]["selector"]
        self.assertEqual(sel, "docker:label:com.docker.compose.service:postgres-a-replicator-helper")
        self.assertEqual(svc["user"], "26:26")
        self.assertEqual(svc["network_mode"], "none")
        self.assertEqual(svc["cap_drop"], ["ALL"])
        self.assertIn("/etc/goat/spock/svid:/svid", svc["volumes"])
        self.assertIn("/run/spire/sockets:/run/spire/sockets:ro", svc["volumes"])

    def test_helper_writes_the_files_dsns_name_with_this_domain_only(self):
        conf = self.rendered("postgres-a-replicator-helper.conf.j2")
        for line in ('svid_file_name            = "replicator-cert.pem"',
                     'svid_key_file_name        = "replicator-key.pem"',
                     'svid_bundle_file_name     = "spire-bundle.pem"',
                     "include_federated_domains = false", 'cert_dir                  = "/svid"'):
            self.assertIn(line, conf)

    def test_image_must_be_pinned_by_digest(self):
        t = task(SHARED / "tasks/spock-replicator-svid.yml", "refuse a helper image")
        cond = t["ansible.builtin.assert"]["that"][0]
        self.assertTrue(render("{{ (" + cond + ") | bool }}", {"srs_image": IMG}))
        self.assertFalse(render("{{ (" + cond + ") | bool }}", {"srs_image": "ghcr.io/spiffe/spiffe-helper:0.10.1"}))
        self.assertFalse(render("{{ (" + cond + ") | bool }}", {"srs_image": ""}))

    def test_included_before_the_files_are_used(self):
        names = [t.get("name", "") for t in yaml.safe_load((ROLE / "tasks/main.yml").read_text())]
        self.assertLess(names.index("spock-mesh | the replicator's SPIRE certificate on this host"),
                        names.index("spock-mesh | each site's SPIRE bundle on this host and each peer"))
        names = [t.get("name", "") for t in yaml.safe_load((STREAM / "tasks/main.yml").read_text())]
        self.assertLess(names.index("Standby | the replicator's SPIRE certificate on this host"),
                        names.index("Standby | the replicator's certificate, key and this site's bundle"))
        self.assertEqual(render(yaml.safe_load((ROLE / "defaults/main.yml").read_text())["spock_replicator_svid_dir"], {}),
                         render(yaml.safe_load((STREAM / "defaults/main.yml").read_text())["postgres_replicator_svid_dir"], {}))


DRIFT = ROOT / "ops/ansible/roles/spock-drift-watch"


class DriftWatchPeersTls(unittest.TestCase):
    """The peers drift-watch derives from spock-mesh-peering's peer sites carry
    tls_name and bundle_site exactly when spock_drift_watch_tls is on."""

    def peers(self, tls):
        ctx = {
            "spock_drift_watch_tls": tls,
            "spock_drift_watch_peers": [],
            "site_id": "zagros-a",
            "spock_mesh_local_publisher_host": "100.127.0.10 ",
            "spock_mesh_publisher_name": "pg.zagros-a.example.org",
            "spock_drift_watch_peer_user": "replicator",
            "spock_drift_watch_replicator_passfile": "/etc/goat/spock/replicator.pgpass",
            "spock_mesh_target_peers": [
                {"site_id": "zagros-b", "publisher_host": "100.127.0.20", "publisher_name": "pg.zagros-b.example.org"},
            ],
        }
        t = task(DRIFT / "tasks/peers.yml", "The peers drift-watch reads")["ansible.builtin.set_fact"]
        return render(t["spock_drift_watch_peer_list"], ctx)

    def test_tls_on_names_each_server_and_its_site_bundle(self):
        got = self.peers(True)
        self.assertEqual([(p["name"], p["host"], p["tls_name"], p["bundle_site"]) for p in got], [
            ("zagros-a", "100.127.0.10", "pg.zagros-a.example.org", "zagros-a"),
            ("zagros-b", "100.127.0.20", "pg.zagros-b.example.org", "zagros-b"),
        ])
        self.assertTrue(all(p["passfile"] == "/etc/goat/spock/replicator.pgpass" for p in got))

    def test_tls_off_carries_neither_key(self):
        for p in self.peers(False):
            self.assertNotIn("tls_name", p)
            self.assertNotIn("bundle_site", p)

    def test_tls_asserts_read_the_derived_list(self):
        for name in ("With TLS on, each peer", "With TLS off, no peer"):
            self.assertEqual(task(DRIFT / "tasks/peers.yml", name)["loop"], "{{ spock_drift_watch_peer_list }}")


class Step4Refused(unittest.TestCase):
    """Step 4 is refused in every role that has a step 4 switch, before any change."""
    CASES = (
        (ROLE / "tasks/main.yml", "spock-mesh | ", ("spock_pg_hba_step4", "spock_dsn_tls_cert_only"),
         "spock-mesh | resolve cluster-shared replicator password from env"),
        (ORY / "tasks/main.yml", "ory-narrow-repset | ", ("ory_spock_dsn_tls_cert_only",),
         "ory-narrow-repset | resolve cluster-shared replicator password from env"),
        (ROOT / "ops/ansible/roles/postgres-streaming-replication/tasks/main.yml", "Streaming | ",
         ("postgres_streaming_tls_cert_only",), "Primary | ensure replicator role exists with provided password"),
    )
    NAME = "refuse step 4 until postgres-a keeps its pg_hba lines across a recreate"

    def test_refused_when_any_switch_is_on(self):
        for path, prefix, switches, _ in self.CASES:
            t = task(path, self.NAME)
            that = t["ansible.builtin.assert"]["that"]
            off = {s: False for s in switches}
            with self.subTest(path.parent.parent.name, all_off=True):
                self.assertTrue(all(render("{{ (" + c + ") | bool }}", off) for c in that))
            for s in switches:
                with self.subTest(path.parent.parent.name, on=s):
                    ctx = dict(off, **{s: True})
                    self.assertFalse(all(render("{{ (" + c + ") | bool }}", ctx) for c in that))
            msg = t["ansible.builtin.assert"]["fail_msg"]
            self.assertIn("entrypoint", msg)
            self.assertIn("at every start", msg)
            self.assertIn("Nothing was changed.", msg)
            self.assertNotIn("run_once", t)

    def test_refused_before_any_change(self):
        for path, prefix, _, first_change in self.CASES:
            names = [x.get("name", "") for x in yaml.safe_load(path.read_text())]
            with self.subTest(path.parent.parent.name):
                self.assertLess(names.index(prefix + self.NAME), names.index(first_change))


if __name__ == "__main__":
    unittest.main()
