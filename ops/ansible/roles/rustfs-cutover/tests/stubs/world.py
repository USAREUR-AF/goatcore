#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""A stand-in host for the cutover tests: one JSON file that says which
containers exist, what each bucket is set to, and which commands were run.

The stub `docker`, `df`, `du` and `stat` commands in bin/ and the stub roles in
roles/ read and change it. Nothing here starts a container or opens a socket.
STUB_WORLD names the directory that holds world.json.
"""
import datetime
import json
import os
import sys
import time

GIB = 1024 ** 3
LIFECYCLE = json.dumps({"Rules": [
    {"ID": "audit-integrity-three-tier", "Status": "Enabled", "Filter": {"Prefix": ""}, "Expiration": {"Days": 30},
     "NoncurrentVersionExpiration": {"NoncurrentDays": 1}},
    {"ID": "audit-integrity-zombie-delete-markers", "Status": "Enabled", "Filter": {"Prefix": ""},
     "Expiration": {"ExpiredObjectDeleteMarker": True}}]})
BUCKETS = ("audit-integrity", "telemetry-otlp", "runtime-detection-archive")


def path():
    return os.path.join(os.environ["STUB_WORLD"], "world.json")


def load():
    with open(path(), encoding="utf-8") as fh:
        return json.load(fh)


def save(world):
    tmp = path() + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(world, fh, indent=1, sort_keys=True)
    os.replace(tmp, path())


def stamp(epoch=None):
    return datetime.datetime.fromtimestamp(epoch or time.time(), datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def container(image, env=None, mounts=None, health="none"):
    return {"image": image, "status": "running", "health": health, "restarts": 0, "started_at": stamp(time.time() - 3600),
            "exit_code": 0, "env": env or {}, "mounts": mounts or [], "log": "", "metrics": None}


def store(quota_gib):
    return {"retention": "Object locking 'GOVERNANCE' is configured for 30DAYS.",
            "versioning": "versioning is enabled", "lifecycle": LIFECYCLE,
            "quota_gib": {BUCKETS[0]: quota_gib, BUCKETS[1]: 1, BUCKETS[2]: 1},
            "du_bytes": {b: 0 for b in BUCKETS}, "object_lock_days": 30, "last_flush": time.time() - 30}


def fresh(v):
    """A site before the cutover: MinIO with one writer and a portal, RustFS deployed and empty."""
    minio_ep, rustfs_ep = v["minio_endpoint"], v["rustfs_endpoint"]
    world = {
        "vars": v, "calls": [], "roles": [], "ledger": [],
        "fs": {"total": 1000 * GIB, "avail": 600 * GIB},
        "used": {"minio": 20 * GIB, "rustfs": 0},
        "stores": {"minio": store(100), "rustfs": store(60)},
        "containers": {
            "minio": container("registry.example.test/minio@sha256:" + "a" * 64, health="healthy"),
            "rustfs": container(v["rustfs_image"], health="healthy"),
            "audit-subscriber": container(v["writer_image"], env={"AUDIT_SUBSCRIBER_S3_ENDPOINT": minio_ep},
                                          mounts=["/var/lib/goat-audit-subscriber=/state", "/opt/audit-subscriber/tail=/tail"]),
            "goat-zenoh-portal": container(v["portal_image"], env={"PORTAL_AUDIT_S3_ENDPOINT": minio_ep}),
        },
    }
    world["containers"]["audit-subscriber"]["metrics"] = {"uploaded": 120, "write_errors": 2, "drops": 0}
    return world


def writers_to(world, endpoint):
    return [n for n, c in world["containers"].items()
            if c["status"] == "running" and c["env"].get("AUDIT_SUBSCRIBER_S3_ENDPOINT") == endpoint]


if __name__ == "__main__":
    # world.py init '<json vars>'   |   world.py get <dotted.path>   |   world.py set <dotted.path> '<json>'
    # world.py del <dotted.path>: remove a key (a site "born without MinIO" has
    # no minio container at all, not merely a stopped one).
    cmd = sys.argv[1]
    if cmd == "init":
        os.makedirs(os.environ["STUB_WORLD"], exist_ok=True)
        save(fresh(json.loads(sys.argv[2])))
    elif cmd == "get":
        node = load()
        for part in sys.argv[2].split("."):
            node = node[int(part)] if isinstance(node, list) else node[part]
        print(json.dumps(node) if isinstance(node, (dict, list)) else node)
    elif cmd == "set":
        world = load()
        node = world
        parts = sys.argv[2].split(".")
        for part in parts[:-1]:
            node = node[part]
        node[parts[-1]] = json.loads(sys.argv[3])
        save(world)
    elif cmd == "del":
        world = load()
        node = world
        parts = sys.argv[2].split(".")
        for part in parts[:-1]:
            node = node[part]
        del node[parts[-1]]
        save(world)
