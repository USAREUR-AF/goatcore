#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What a consumer role would do to the stand-in host. Each stub role calls
this with the variables the cutover gave it; the call is recorded, so a test
can check both the effect and the variables."""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import world as W  # noqa: E402

kind, given = sys.argv[1], json.loads(sys.argv[2])
world = W.load()
v = world["vars"]
world["roles"].append(dict(given, role=kind))
endpoint = {"minio": v["minio_endpoint"], "rustfs": v["rustfs_endpoint"]}.get(given.get("store"))

if kind == "audit-subscriber":
    broken = world.get("break_writer") == given["name"]
    c = W.container(given["image"], env={"AUDIT_SUBSCRIBER_S3_ENDPOINT": endpoint},
                    mounts=["%s=/state" % given["state_dir"]] + (["%s=/tail" % given["tail_dir"]] if given["tail_dir"] else []))
    c["started_at"] = W.stamp()
    c["metrics"] = None if broken else {"uploaded": 3, "write_errors": 0, "drops": 0}
    if broken:
        c["status"], c["restarts"] = "restarting", 7
    previous = world["containers"].get(given["name"])
    if previous and previous["status"] == "running" and previous["env"] == c["env"]:
        pass  # compose up with no change leaves a running container alone
    else:
        world["containers"][given["name"]] = c
elif kind == "goat-zenoh-portal":
    c = world["containers"]["goat-zenoh-portal"]
    if c["env"].get("PORTAL_AUDIT_S3_ENDPOINT") != endpoint:
        c["env"]["PORTAL_AUDIT_S3_ENDPOINT"] = endpoint
        c["started_at"] = W.stamp()
        c["log"] = "audit tail failed\n" if world.get("break_portal") else ""
elif kind == "audit-fifo-evict":
    world["evictor"] = {"store": given["store"], "enabled": given["enabled"]}
elif kind == "rollback-ledger":
    world["ledger"].append({"action": given["action"], "component": given["component"], "ref": given["ref"], "ts": time.time()})
W.save(world)
