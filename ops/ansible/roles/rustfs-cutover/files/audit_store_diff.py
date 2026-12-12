#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Compare the audit objects of two object stores by event, on the site host.

rustfs-cutover.yml runs this for the return to MinIO (`--tags return`) and for
a second attempt at stage 5 after a failed handover. It answers one question:
which audit events does the SUBJECT store hold that the AGAINST store lacks,
among the objects the subject stored since a given time?

    audit_store_diff.py --subject-dir /opt/rustfs --against-dir /opt/minio \
        --bucket audit-integrity --prefix <subscriber id> --since <epoch> \
        [--until <epoch>] [--margin 190] [--copy --spool <dir> --list-out <file>]

How it reads. Every call goes through the store's own init service
(`docker compose run --rm -T --entrypoint mc mc-init ...` in the store's compose
directory), which carries the store's alias, scheme, CA and credentials. No
endpoint and no credential is on a command line or in this file.

How it compares. Both writers store the same event under different object
keys, and each event carries the key of its own object in `event_id`. A writer
also stamps an event that carries no time of its own when it receives it, so
the `ts` of one event can differ by a millisecond or two between two writers.
So an event is identified by a hash of all its fields but those two, and its
time is compared within --time-tolerance seconds. Each event of the other store
pairs with one event of the subject, never with two. Pairing is greedy, by the
nearest time: two different events with the same fingerprint within the
tolerance can pair with each other's copies. The count is then off by one in
either direction, and a copy can add an object whose events the other store
already holds. Readers of the audit bucket must therefore treat a repeated
event as one event (docs/operations/object-store-migration.md). The two writers flush at
different moments, so the subject's objects are compared with the objects the
other store stored up to --margin seconds earlier or later.

--copy. Each subject object that holds an event the other store lacks is copied
to the other store under the same key, through a read-only mount of a spool
directory. Each copy is read back and its sha256 compared with the source. A
key that the other store already holds with other bytes is never overwritten:
it is reported and the run fails. A key it holds with the same bytes (a copy
made by an earlier run) counts as held. One line per copied object is appended
to --list-out (key, bytes, sha256, events only the subject held).

It never deletes or overwrites anything on either store. It prints one JSON
object on standard output and exits 0 when the comparison (and the copy) is
complete, 1 otherwise.
"""
import argparse
import datetime
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

CHUNK_OBJECTS = 40
CHUNK_BYTES = 64 * 1024 * 1024
DOCKER = os.environ.get("AUDIT_STORE_DIFF_DOCKER", "docker")


class Failed(Exception):
    pass


def mc(compose_dir, args, mount=None, user=None):
    """Run one mc command through the store's init service. Returns stdout bytes."""
    cmd = [DOCKER, "compose", "run", "--rm", "-T"]
    if user is not None:
        cmd += ["-u", user]
    if mount:
        cmd += ["-v", mount]
    cmd += ["--entrypoint", "mc", "mc-init"] + list(args)
    done = subprocess.run(cmd, cwd=compose_dir, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if done.returncode != 0:
        tail = done.stderr.decode("utf-8", "replace").strip().splitlines()[-1:] or [""]
        raise Failed("mc %s in %s exited %d: %s" % (args[0] if args[0] != "--json" else args[1], compose_dir,
                                                     done.returncode, tail[0][:200]))
    return done.stdout


_TIME = re.compile(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:?\d{2})$")


def parse_time(text):
    """Epoch seconds of an mc lastModified value, or None. The fraction may
    have up to nine digits (RustFS)."""
    found = _TIME.match(str(text or "").strip())
    if not found:
        return None
    head, frac, zone = found.groups()
    zone = "+00:00" if zone == "Z" else (zone if ":" in zone else zone[:3] + ":" + zone[3:])
    try:
        return datetime.datetime.fromisoformat("%s.%s%s" % (head, ((frac or "") + "000000")[:6], zone)).timestamp()
    except ValueError:
        return None


def listing(compose_dir, bucket, prefix):
    """Every object under the prefix: [{key, mtime, size}], oldest first."""
    out = mc(compose_dir, ["--json", "ls", "--recursive", "local/%s/%s/" % (bucket, prefix)])
    rows = []
    for line in out.decode("utf-8", "replace").splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            row = json.loads(line)
        except ValueError:
            continue
        if row.get("status") not in (None, "success"):
            raise Failed("listing of %s/%s in %s reported: %s" % (bucket, prefix, compose_dir, json.dumps(row.get("error", row))[:200]))
        if row.get("type") == "folder" or not row.get("key"):
            continue
        when = parse_time(row.get("lastModified"))
        if when is None:
            raise Failed("listing row with no readable time: %s" % line[:200])
        rows.append({"key": row["key"], "mtime": when, "size": int(row.get("size") or 0)})
    rows.sort(key=lambda r: (r["mtime"], r["key"]))
    return rows


def read_objects(compose_dir, bucket, prefix, rows):
    """The bodies of the listed objects, in order. One mc call per chunk."""
    bodies = []
    for chunk in chunks(rows):
        paths = ["local/%s/%s/%s" % (bucket, prefix, r["key"]) for r in chunk]
        data = mc(compose_dir, ["cat"] + paths)
        if len(data) == sum(r["size"] for r in chunk):
            at = 0
            for r in chunk:
                bodies.append(data[at:at + r["size"]])
                at += r["size"]
            continue
        # A size changed between the listing and the read: read one by one.
        for r in chunk:
            bodies.append(mc(compose_dir, ["cat", "local/%s/%s/%s" % (bucket, prefix, r["key"])]))
    return bodies


def chunks(rows):
    batch, size = [], 0
    for r in rows:
        if batch and (len(batch) >= CHUNK_OBJECTS or size + r["size"] > CHUNK_BYTES):
            yield batch
            batch, size = [], 0
        batch.append(r)
        size += r["size"]
    if batch:
        yield batch


def events(body):
    """One (fingerprint, time) pair per event line.

    The fingerprint is a hash of the event without `event_id` (the key of the
    object it is in) and without `ts`. A writer stamps an event that carries no
    time of its own when it receives it, so two writers can differ by a
    millisecond or two (lab run, 2026-12-05: 7 in 100 events). The time is
    compared apart, within a tolerance. A time that cannot be read stays in the
    fingerprint and must then be equal.
    """
    out = []
    for line in body.splitlines():
        line = line.strip()
        if not line:
            continue
        when = None
        try:
            event = json.loads(line)
            if isinstance(event, dict):
                event.pop("event_id", None)
                when = parse_time(event.get("ts"))
                if when is not None:
                    event.pop("ts", None)
                line = json.dumps(event, sort_keys=True, separators=(",", ":")).encode()
        except ValueError:
            pass  # A line that is not JSON is compared as it is.
        out.append((hashlib.sha256(line).digest()[:16], when))
    return out


def index(pairs):
    """{fingerprint: [[time, used], ...]} for the events of one object."""
    held = {}
    for mark, when in pairs:
        held.setdefault(mark, []).append([when, False])
    return held


def take(cache, mark, when, tolerance):
    """Pair one subject event with one unused event the other store holds: the
    same fingerprint, the nearest time within the tolerance. True when paired.
    An event is used once, so two events on the subject need two on the other
    store."""
    best = None
    for _, held in cache.values():
        for slot in held.get(mark, ()):
            if slot[1]:
                continue
            if when is None or slot[0] is None:
                if when is None and slot[0] is None:
                    slot[1] = True
                    return True
                continue
            gap = abs(slot[0] - when)
            if gap <= tolerance and (best is None or gap < best[0]):
                best = (gap, slot)
    if best is None:
        return False
    best[1][1] = True
    return True


def run(args):
    started = time.time()
    since, margin, tolerance = float(args.since), float(args.margin), float(args.time_tolerance)
    until = float(args.until) if args.until else None
    subject_all = listing(args.subject_dir, args.bucket, args.prefix)
    against_all = listing(args.against_dir, args.bucket, args.prefix)
    subject = [r for r in subject_all if r["mtime"] >= since and (until is None or r["mtime"] <= until)]
    against = [r for r in against_all if r["mtime"] >= since - margin]
    against_keys = dict((r["key"], r) for r in against_all)

    result = {
        "ok": True, "problems": [], "subject_dir": args.subject_dir, "against_dir": args.against_dir,
        "since": datetime.datetime.fromtimestamp(since, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "since_epoch": int(since), "until_epoch": int(until) if until else None, "margin_seconds": int(margin),
        "time_tolerance_seconds": tolerance,
        "subject_objects": len(subject), "subject_events": 0, "subject_bytes": sum(r["size"] for r in subject),
        "against_objects": 0, "against_events": 0, "same_key_objects": 0,
        "only_events": 0, "only_objects": 0, "only_bytes": 0, "only_keys_sample": [],
        "copied": {"asked": bool(args.copy), "copied_objects": 0, "copied_bytes": 0,
                 "verified_objects": 0, "collisions": [], "list_file": args.list_out or ""},
    }
    cache = {}        # against key -> (mtime, events of that object, each used once)
    cursor = 0        # next against object not yet loaded
    spool = None
    if args.copy:
        # Everything this run creates is owner-only, the directories between
        # the spool and each copied file included (makedirs gives a mode to the
        # last directory alone).
        os.umask(0o077)
        os.makedirs(args.spool, exist_ok=True)
        # mkdtemp makes the directory 0700: the audit events copied through it
        # are readable by root alone, on the host and in the mc container.
        spool = tempfile.mkdtemp(prefix="copy-", dir=args.spool)
    try:
        for chunk in chunks(subject):
            low, high = chunk[0]["mtime"] - margin, chunk[-1]["mtime"] + margin
            for key in [k for k, v in cache.items() if v[0] < low]:
                del cache[key]
            load = []
            while cursor < len(against) and against[cursor]["mtime"] <= high:
                if against[cursor]["mtime"] >= low:
                    load.append(against[cursor])
                cursor += 1
            for r, body in zip(load, read_objects(args.against_dir, args.bucket, args.prefix, load)):
                pairs = events(body)
                cache[r["key"]] = (r["mtime"], index(pairs))
                result["against_objects"] += 1
                result["against_events"] += len(pairs)
            bodies = read_objects(args.subject_dir, args.bucket, args.prefix, chunk)
            # An object the other store holds under the same key with the same
            # bytes (an earlier copy) is held there, whenever it was stored.
            twins = [against_keys[r["key"]] for r in chunk
                     if r["key"] in against_keys and against_keys[r["key"]]["size"] == r["size"]]
            twin_sums = dict((t["key"], hashlib.sha256(b).hexdigest())
                             for t, b in zip(twins, read_objects(args.against_dir, args.bucket, args.prefix, twins)))
            to_copy = []
            for r, body in zip(chunk, bodies):
                if twin_sums.get(r["key"]) == hashlib.sha256(body).hexdigest():
                    result["same_key_objects"] += 1
                    result["subject_events"] += len(events(body))
                    continue
                pairs = events(body)
                result["subject_events"] += len(pairs)
                only = [1 for mark, when in pairs if not take(cache, mark, when, tolerance)]
                if not only:
                    continue
                result["only_events"] += len(only)
                result["only_objects"] += 1
                result["only_bytes"] += r["size"]
                if len(result["only_keys_sample"]) < 10:
                    result["only_keys_sample"].append(r["key"])
                if args.copy:
                    to_copy.append((r, body, len(only)))
            if to_copy:
                copy_chunk(args, spool, to_copy, against_keys, result)
    finally:
        if spool:
            shutil.rmtree(spool, ignore_errors=True)
    if result["copied"]["collisions"]:
        result["ok"] = False
        result["problems"].append("%d object key(s) exist on the other store with other bytes and were not overwritten: %s"
                                  % (len(result["copied"]["collisions"]), ", ".join(result["copied"]["collisions"][:5])))
    if args.copy and result["copied"]["verified_objects"] != result["only_objects"] - len(result["copied"]["collisions"]):
        result["ok"] = False
        result["problems"].append("not every copied object was read back and verified")
    result["seconds"] = round(time.time() - started, 1)
    return result


def copy_chunk(args, spool, to_copy, against_keys, result):
    """Copy the objects to the other store, then read each one back."""
    wanted = []
    for r, body, only in to_copy:
        # The other store holds this key with other bytes: never overwrite it.
        if r["key"] in against_keys:
            result["copied"]["collisions"].append(r["key"])
            continue
        path = os.path.join(spool, r["key"])
        os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
        # Owner-only from creation: the file holds audit events.
        with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "wb") as fh:
            fh.write(body)
        wanted.append((r, body, only, "copied"))
    if wanted:
        # The mc image runs as a non-root user that cannot read the private
        # spool, so this one copy runs as root in its container. The spool is
        # mounted read-only.
        mc(args.against_dir, ["--json", "cp", "--recursive", "/copy/", "local/%s/%s/" % (args.bucket, args.prefix)],
           mount="%s:/copy:ro" % spool, user="0")
    for name in os.listdir(spool):
        shutil.rmtree(os.path.join(spool, name), ignore_errors=True)
    # Read back from the other store and compare with the source.
    rows = [{"key": r["key"], "size": len(body)} for r, body, _, _ in wanted]
    back = read_objects(args.against_dir, args.bucket, args.prefix, rows) if rows else []
    lines = []
    for (r, body, only, state), copy in zip(wanted, back):
        want, got = hashlib.sha256(body).hexdigest(), hashlib.sha256(copy).hexdigest()
        if want != got:
            result["ok"] = False
            result["problems"].append("%s on the other store differs from its source after the copy" % r["key"])
            continue
        result["copied"]["verified_objects"] += 1
        result["copied"]["copied_objects"] += 1
        result["copied"]["copied_bytes"] += len(body)
        against_keys[r["key"]] = {"key": r["key"], "mtime": time.time(), "size": len(body)}
        lines.append("%s\t%d\t%s\t%d\n" % (r["key"], len(body), want, only))
    if args.list_out and lines:
        with open(args.list_out, "a", encoding="utf-8") as fh:
            fh.writelines(lines)
        os.chmod(args.list_out, 0o600)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--subject-dir", required=True)
    parser.add_argument("--against-dir", required=True)
    parser.add_argument("--bucket", required=True)
    parser.add_argument("--prefix", required=True)
    parser.add_argument("--since", required=True)
    parser.add_argument("--until", default="")
    parser.add_argument("--margin", default="190")
    parser.add_argument("--time-tolerance", default="2")
    parser.add_argument("--copy", action="store_true")
    parser.add_argument("--spool", default="")
    parser.add_argument("--list-out", default="")
    args = parser.parse_args()
    if args.copy and not args.spool:
        parser.error("--copy needs --spool")
    try:
        result = run(args)
    except Failed as exc:
        result = {"ok": False, "problems": [str(exc)], "only_events": None}
    print(json.dumps(result, sort_keys=True))
    return 0 if result.get("ok") else 1


if __name__ == "__main__":
    sys.exit(main())
