#!/usr/bin/env python3
"""Render, for run.sh, what one site's roles hand postgres-a's pg_hba writer
(ops/ansible/tasks/postgres-a-hba.yml): spock-mesh-peering's spock-replicator
block and postgres-streaming-replication's streaming-standby block, as the
writer's SPEC (base64 JSON); or one Spock DSN (tasks/main.yml's address and
TLS parts with tasks/per-database.yml's DSN of each node). The contexts come
from test_roles.py, so the harness runs on the same rendering the unit tests
check.

  render.py spec <peer ip> <standby ip or ""> <compose cidr> [<SCRAM line>...]
  render.py off
  render.py dsn <site_id> <publisher name> <publisher ip> <db>
"""
import base64
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_roles as t  # noqa: E402


def emit(blocks):
    print(base64.b64encode(json.dumps({"blocks": blocks}).encode()).decode())


def spec(peer, standby, cidr, *scram):
    blocks = [t.hba_block(t.hba_ctx(peers=(peer,), subnet=cidr, scram_extra=scram))]
    if standby:
        blocks.append(t.streaming_block(True, standby))
    emit(blocks)


def off():
    emit([{"name": "spock-replicator", "lines": [], "ident_lines": []},
          {"name": "streaming-standby", "lines": [], "ident_lines": []}])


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
    {"spec": spec, "off": off, "dsn": dsn}[sys.argv[1]](*sys.argv[2:])
