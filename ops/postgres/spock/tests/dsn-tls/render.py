#!/usr/bin/env python3
"""Render, for run.sh, what spock-mesh-peering writes at one site: its
pg_hba.conf and pg_ident.conf (templates/pg_hba.conf.j2, pg_ident.conf.j2 with
tasks/pg-hba.yml's facts) or one Spock DSN (tasks/main.yml's address and TLS
parts with tasks/per-database.yml's DSN of each node). The contexts come from
test_roles.py, so the harness runs on the same rendering the unit tests check.

  render.py hba <out dir> <peer ip> <standby ip or ""> <compose cidr> <step4 0|1> [<SCRAM line>...]
  render.py dsn <site_id> <publisher name> <publisher ip> <db>
"""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_roles as t  # noqa: E402


def hba(out, peer, standby, cidr, step4, *scram):
    ctx = t.hba_ctx(step4=step4 == "1", standby=standby, peers=(peer,), subnet=cidr, scram_extra=scram)
    out = Path(out)
    for name in ("pg_hba.conf", "pg_ident.conf"):
        text = t.TPL.from_string((t.ROLE / "templates" / (name + ".j2")).read_text()).render(**ctx)
        (out / name).write_text(text)


def dsn(site, name, ip, db):
    ctx = {
        "spock_dsn_tls": True, "site_id": site, "spock_mesh_publisher_name": name,
        "spock_mesh_local_publisher_host": ip, "spock_mesh_peer_bundle_dir": "/etc/goat/spock/bundles",
        "spock_mesh_replicator_user": "replicator",
        "spock_mesh_replicator_passfile": "/etc/goat/spock/replicator.pgpass",
        "spock_mesh_local_node_name": site.replace("-", "_"), "spock_db": {"name": db},
        "spock_mesh_target_peers": [],
    }
    facts = t.task(t.ROLE / "tasks/main.yml", "the address and TLS parts of every DSN")["ansible.builtin.set_fact"]
    ctx.update({k: t.render(v, ctx) for k, v in facts.items()})
    built = t.task(t.ROLE / "tasks/per-database.yml", "the DSN of each node")["ansible.builtin.set_fact"]["spock_mesh_db_dsns"]
    print(t.render(built, ctx)[ctx["spock_mesh_local_node_name"]])


if __name__ == "__main__":
    {"hba": hba, "dsn": dsn}[sys.argv[1]](*sys.argv[2:])
