#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""object_store_compare_day.py -- the engine of the object-store-compare timer
(ADR 1222, the declarative cutover design).

Run every hour, after the role installs it, by object-store-compare.timer.
Most runs find nothing to do and exit at once. Reads the cutover record
rustfs-cutover.yml writes (/var/lib/goat/rustfs-cutover/cutover.json by
default) and decides which of two things this run is:

  before the handover (the record shows the mirror has proven itself --
  stages.second-writer.overlap_start is set -- and the first writer has not
  stopped): compare every full 24 hour window of the current overlap that
  has closed and is not yet compared, oldest first, MinIO against RustFS,
  with roles/rustfs-cutover/files/audit_store_diff.py (installed beside this
  file by the role), and append one row per window to days.jsonl:
    {since, until, status, missing_in_target, source_events, target_events}
  status is PASS only when the comparison ran to completion and
  missing_in_target (audit_store_diff.py's only_events: events MinIO, the
  subject, stored that RustFS, the target, lacks) is zero. A run that was
  missed (the host was off, a run timed out) catches up in the next one, so
  the newest row never falls behind by more than an hour past its window's
  close. The run stops at the first window that is not clean: a FAIL row is
  the evidence the guard reads, and later windows add nothing to it.

  after the handover (the record shows stages.consolidate.completed_at):
  run the same clean-day checks roles/rustfs-cutover/tasks/soak.yml performs,
  once per UTC day, and append one row to soak.jsonl IN THE SAME SHAPE that
  task writes (object_store_soak_verdict in ops/ansible/filter_plugins/
  object_store_cutover.py parses it; minio-retire.yml's retirement gate calls
  that filter). A run that finds today's row from this writer already written
  does nothing: a later row for the same day replaces the earlier one in the
  verdict, so an hourly row would let a clean hour hide a failed one. Each
  check below names the soak.yml task it mirrors.

  neither yet (no record, the mirror has not proven itself, or the few
  minutes between the first writer stopping and the site consolidating):
  there is nothing to compare or to soak-check. The run prints why and exits 0.

This file carries no credential. Every store read goes through the store's
own `docker compose run --rm --entrypoint mc mc-init` service, exactly as
roles/rustfs-cutover/tasks/measure.yml and writer-probe.yml read the stores,
so there is nothing secret to withhold from a log -- the lines this file
prints are day/hour markers, counts and container states, never an audit
event's own content.

Exit codes, read by the systemd service (SuccessExitStatus=0 1, the same
convention object-store-probe uses): 0 when a clean row was written, or when
there was nothing yet to do. 1 when a row was written and it is NOT clean
(a comparison that found events RustFS lacks, or a soak day with a problem --
the failed scheduled run is the alert, the same way rustfs-cutover.yml's
--tags soak works), or when the run could not complete at all.
"""
import argparse
import datetime
import json
import os
import re
import ssl
import subprocess
import sys
import time
import urllib.request

ISO = "%Y-%m-%dT%H:%M:%SZ"
DAY_SECONDS = 86400

# Mirrors audit_writer_counters() in ops/ansible/filter_plugins/object_store_cutover.py.
_COUNTER_LINE = re.compile(r"^(goat_audit_[a-z_]+_total)(?:\{[^}]*\})? ([0-9.eE+-]+)\s*$", re.M)
# Mirrors the _TIME regex in roles/rustfs-cutover/files/audit_store_diff.py.
_TIME = re.compile(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:?\d{2})$")


def log(msg):
    print(msg, flush=True)


def now_utc():
    return datetime.datetime.now(datetime.timezone.utc)


def fmt(dt):
    return dt.strftime(ISO)


def parse_iso(text):
    text = str(text or "").strip()
    if not text:
        return None
    try:
        return datetime.datetime.strptime(text, ISO).replace(tzinfo=datetime.timezone.utc)
    except ValueError:
        return None


def parse_mc_time(text):
    """Epoch seconds of an mc lastModified value, or None. Same shape as
    audit_store_diff.py's parse_time: the fraction may hold up to nine digits."""
    found = _TIME.match(str(text or "").strip())
    if not found:
        return None
    head, frac, zone = found.groups()
    zone = "+00:00" if zone == "Z" else (zone if ":" in zone else zone[:3] + ":" + zone[3:])
    try:
        return datetime.datetime.fromisoformat("%s.%s%s" % (head, ((frac or "") + "000000")[:6], zone)).timestamp()
    except ValueError:
        return None


def read_json(path):
    try:
        with open(path, "r", encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return None


def read_jsonl(path):
    rows = []
    try:
        with open(path, "r", encoding="utf-8") as fh:
            for line in fh:
                line = line.strip()
                if not line.startswith("{"):
                    continue
                try:
                    rows.append(json.loads(line))
                except ValueError:
                    continue
    except FileNotFoundError:
        # No ledger yet: the first run of an overlap starts one.
        return rows
    except OSError as exc:
        log("cannot read %s (%s); treating it as empty" % (path, exc.__class__.__name__))
    return rows


def append_jsonl(path, row):
    os.makedirs(os.path.dirname(path), mode=0o750, exist_ok=True)
    # Owner-only from the moment the file exists: the ledgers are evidence
    # the plays read as root, and no other user needs them.
    fd = os.open(path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
    with os.fdopen(fd, "a", encoding="utf-8") as fh:
        fh.write(json.dumps(row, sort_keys=True) + "\n")
    os.chmod(path, 0o600)


def counters(metrics_text):
    sums = {}
    for name, value in _COUNTER_LINE.findall(metrics_text or ""):
        try:
            sums[name] = sums.get(name, 0.0) + float(value)
        except ValueError:
            continue
    out = {}
    for key, name in (("uploaded", "goat_audit_batches_uploaded_total"),
                      ("write_errors", "goat_audit_write_errors_total"),
                      ("drops", "goat_audit_drop_total")):
        out[key] = int(sums[name]) if name in sums else None
    return out


def http_get(url, timeout=10):
    try:
        with urllib.request.urlopen(url, timeout=timeout) as resp:
            return resp.read().decode("utf-8", "replace")
    except Exception:
        return None


def run(argv, cwd=None, timeout=60):
    """A subprocess that returns (rc, stdout_text, stderr_text); never raises."""
    try:
        done = subprocess.run(argv, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               timeout=timeout, check=False)
        return done.returncode, done.stdout.decode("utf-8", "replace"), done.stderr.decode("utf-8", "replace")
    except subprocess.TimeoutExpired:
        return None, "", "timed out after %s s" % timeout
    except OSError as exc:
        return None, "", str(exc)


# ---------------------------------------------------------------------------
# Measurements. Each one names the rustfs-cutover task it mirrors.
# ---------------------------------------------------------------------------

def health_check(url, ca_path):
    """Mirrors measure.yml's "RustFS answers its health path over TLS,
    verified with the site CA". Returns (ok, detail)."""
    if not url:
        return False, "no health URL configured"
    try:
        if url.startswith("https://"):
            ctx = ssl.create_default_context(cafile=ca_path) if ca_path and os.path.exists(ca_path) \
                else ssl.create_default_context()
        else:
            ctx = None
        req = urllib.request.Request(url, method="GET")
        with urllib.request.urlopen(req, timeout=10, context=ctx) as resp:
            return resp.status == 200, str(resp.status)
    except Exception as exc:
        return False, str(exc)[:200]


def docker_inspect_state(container):
    """Mirrors writer-probe.yml's "the writer's container"."""
    rc, out, _ = run(["docker", "inspect", "--format",
                      "{{.State.Status}} {{.RestartCount}} {{.State.StartedAt}}", container], timeout=10)
    parts = out.split()
    if rc != 0 or len(parts) < 3:
        return "absent", -1, ""
    return parts[0], int(parts[1]), parts[2]


def newest_object(compose_dir, bucket, prefix):
    """Mirrors writer-probe.yml's "the newest object under the writer prefix"."""
    rc, out, _ = run(["docker", "compose", "run", "--rm", "-T", "--entrypoint", "mc", "mc-init",
                      "--json", "ls", "--recursive", "local/%s/%s/" % (bucket, prefix)],
                     cwd=compose_dir, timeout=120)
    if rc != 0:
        return {}
    newest = None
    for line in out.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            row = json.loads(line)
        except ValueError:
            continue
        if row.get("status") not in (None, "success") or row.get("type") == "folder" or not row.get("key"):
            continue
        when = parse_mc_time(row.get("lastModified"))
        if when is None:
            continue
        if newest is None or when > newest[0]:
            newest = (when, row)
    if newest is None:
        return {}
    when, row = newest
    return {"key": row["key"], "last_modified": fmt(datetime.datetime.fromtimestamp(when, datetime.timezone.utc)),
            "size": row.get("size"), "epoch": int(when)}


def disk_free(mount):
    """Mirrors measure.yml's "the mount that holds both stores"."""
    rc, out, _ = run(["df", "-B1", "--output=size,avail", mount], timeout=10)
    lines = [l for l in out.strip().splitlines() if l.strip()]
    if rc != 0 or not lines:
        return None, None
    parts = lines[-1].split()
    if len(parts) < 2:
        return None, None
    return int(parts[0]), int(parts[1])


def du_bytes(path):
    """Mirrors measure.yml's "bytes each store holds on disk"."""
    rc, out, _ = run(["du", "-sb", path], timeout=120)
    if rc != 0:
        return 0
    return int((out.split() or ["0"])[0])


def rustfs_mem_percent(container):
    """Mirrors soak.yml's "RustFS memory against its limit". Returns a float
    percent, or None when it could not be read."""
    rc, out, _ = run(["docker", "stats", "--no-stream", "--format", "{{.MemPerc}}", container], timeout=15)
    if rc != 0:
        return None
    digits = re.sub(r"[^0-9.]", "", out or "")
    if not digits:
        return None
    try:
        return float(digits)
    except ValueError:
        return None


def writer_probe(container, metrics_url, cfg):
    """Mirrors tasks/writer-probe.yml: is one writer storing right now?"""
    c = counters(http_get(metrics_url) or "")
    status, restarts, started_at = docker_inspect_state(container)
    newest = newest_object(cfg["rustfs_compose_dir"], cfg["bucket"], cfg["prefix"])
    fresh = bool(newest) and (int(time.time()) - int(newest.get("epoch", 0))) <= int(cfg["fresh_object_seconds"])
    return {"counters": c, "status": status, "restarts": restarts, "started_at": started_at,
            "newest": newest, "fresh": fresh}


# ---------------------------------------------------------------------------
# Before the handover: the daily event comparison.
# ---------------------------------------------------------------------------

def run_diff(cfg, since_dt, until_dt):
    cmd = [cfg["python"], cfg["audit_store_diff_path"],
           "--subject-dir", cfg["minio_compose_dir"],
           "--against-dir", cfg["rustfs_compose_dir"],
           "--bucket", cfg["bucket"],
           "--prefix", cfg["prefix"],
           "--since", str(int(since_dt.timestamp())),
           "--until", str(int(until_dt.timestamp())),
           "--margin", str(int(cfg["margin_seconds"])),
           "--time-tolerance", str(cfg["time_tolerance_seconds"])]
    rc, out, err = run(cmd, timeout=int(cfg.get("timeout_seconds", 1800)))
    if rc is None:
        log("audit_store_diff.py did not run: %s" % err.strip()[:300])
        return None
    line = ""
    for text_line in out.splitlines():
        if text_line.strip().startswith("{"):
            line = text_line.strip()
    if not line:
        log("audit_store_diff.py printed no result (exit %s): %s" % (rc, err.strip()[:300]))
        return None
    try:
        return json.loads(line)
    except ValueError:
        log("audit_store_diff.py printed a result that is not JSON (exit %s)" % rc)
        return None


def compare_day(cfg, overlap_start):
    """Compare every closed, not yet compared window of the current overlap,
    oldest first. Stops at the first window that is not clean."""
    start = parse_iso(overlap_start)
    if start is None:
        log("stages.second-writer.overlap_start (%r) is not a readable time; nothing was compared" % overlap_start)
        return 1
    rows = read_jsonl(cfg["days_path"])
    # Only rows of the CURRENT overlap anchor the next window. After a
    # rollback and a new overlap, the ledger still holds the old overlap's
    # rows; anchoring on those would make every later window miss the new
    # overlap start, and round 2 would refuse ("does not start at the
    # overlap"). Rows that end at or before the overlap start are history.
    ends = [parse_iso(r.get("until")) for r in rows]
    ends = [e for e in ends if e is not None and e > start]
    since = max(ends) if ends else start
    compared = 0
    while True:
        until = since + datetime.timedelta(seconds=DAY_SECONDS)
        if until > now_utc():
            if compared == 0:
                log("the next comparison window (%s to %s) is not over yet; nothing to do" % (fmt(since), fmt(until)))
            return 0
        rc = compare_window(cfg, since, until)
        compared += 1
        if rc != 0:
            return rc
        since = until


def compare_window(cfg, since, until):
    """One window, one row: 0 when the row is clean, 1 when it is not."""
    diff = run_diff(cfg, since, until)
    if diff is None:
        row = {"since": fmt(since), "until": fmt(until), "status": "FAIL",
               "missing_in_target": None, "source_events": None, "target_events": None}
        append_jsonl(cfg["days_path"], row)
        log("compare %s to %s: FAIL (the comparison did not complete)" % (row["since"], row["until"]))
        return 1
    missing = diff.get("only_events")
    clean = bool(diff.get("ok")) and isinstance(missing, int) and not isinstance(missing, bool) and missing == 0
    row = {
        "since": fmt(since),
        "until": fmt(until),
        "status": "PASS" if clean else "FAIL",
        "missing_in_target": missing if isinstance(missing, int) and not isinstance(missing, bool) else None,
        "source_events": diff.get("subject_events"),
        "target_events": diff.get("against_events"),
    }
    append_jsonl(cfg["days_path"], row)
    log("compare %s to %s: %s (missing_in_target=%s, source_events=%s, target_events=%s)"
        % (row["since"], row["until"], row["status"], row["missing_in_target"],
           row["source_events"], row["target_events"]))
    return 0 if clean else 1


# ---------------------------------------------------------------------------
# After the handover: the daily soak row, in rustfs-cutover.yml's own shape.
# ---------------------------------------------------------------------------

def soak_day(cfg):
    container = cfg["first_writer_container"]
    today_day = now_utc().strftime("%Y-%m-%d")
    for r in read_jsonl(cfg["soak_path"]):
        if r.get("day") == today_day and (r.get("writer") or {}).get("container") == container:
            log("the soak row for %s is already written; nothing to do until the next UTC day" % today_day)
            return 0

    problems = []

    # Mirrors measure.yml's "RustFS answers its health path over TLS".
    health_ok, health_detail = health_check(cfg["health_url"], cfg["ca_path"])
    if not health_ok:
        problems.append("RustFS health answered %s" % health_detail)

    probe = writer_probe(container, cfg["first_writer_metrics_url"], cfg)

    rows = read_jsonl(cfg["soak_path"])
    prev = None
    for r in rows:
        if (r.get("writer") or {}).get("container") == container:
            prev = r

    # Mirrors soak.yml's "judge today" _problems block.
    if probe["status"] != "running":
        problems.append("the writer is %s" % probe["status"])
    if not probe["fresh"]:
        problems.append("no RustFS object newer than %s s" % cfg["fresh_object_seconds"])
    c = probe["counters"]
    if c.get("write_errors") is None or c.get("drops") is None:
        problems.append("the writer counters could not be read")
    elif prev and (prev.get("writer") or {}).get("started_at") == probe["started_at"]:
        prev_counters = (prev.get("writer") or {}).get("counters") or {}
        if int(c["write_errors"] or 0) > int(prev_counters.get("write_errors") or 0):
            problems.append("write errors rose from %s to %s" % (prev_counters.get("write_errors"), c["write_errors"]))
        if int(c["drops"] or 0) > int(prev_counters.get("drops") or 0):
            problems.append("drops rose from %s to %s" % (prev_counters.get("drops"), c["drops"]))
    else:
        if prev:
            problems.append("the writer restarted since the row before (%s to %s); its counters started again"
                            % ((prev.get("writer") or {}).get("started_at"), probe["started_at"]))
        if int(c.get("write_errors") or 0) > 0:
            problems.append("%s write error(s) since the writer started" % c.get("write_errors"))
        if int(c.get("drops") or 0) > 0:
            problems.append("%s drop(s) since the writer started" % c.get("drops"))

    # Mirrors measure.yml's "the mount that holds both stores" and soak.yml's disk line.
    total, avail = disk_free(cfg["data_mount"])
    if total is None or avail is None:
        problems.append("the disk at %s could not be read" % cfg["data_mount"])
        total, avail = 0, 0
    line_bytes = int(total * float(cfg["min_free_fraction"]))
    if avail < line_bytes:
        problems.append("the disk has %d B available, under the line of %d B" % (avail, line_bytes))

    # Mirrors soak.yml's "RustFS memory against its limit".
    mem_percent = rustfs_mem_percent(cfg["rustfs_container"])
    if mem_percent is None:
        problems.append("RustFS memory could not be read")
    elif mem_percent > float(cfg["memory_fraction"]) * 100:
        problems.append("RustFS memory is at %s%% of its limit" % mem_percent)

    # Mirrors measure.yml's "bytes each store holds on disk" (for the row only;
    # it is not a soak condition).
    rustfs_used = du_bytes(cfg["rustfs_data_root"])
    minio_used = du_bytes(cfg["minio_data_root"])

    today = now_utc()
    row = {
        "day": today.strftime("%Y-%m-%d"),
        "ts": fmt(today),
        "site_id": cfg["site_id"],
        "clean": len(problems) == 0,
        "problems": problems,
        "writer": {
            "container": container,
            "started_at": probe["started_at"],
            "restarts": probe["restarts"],
            "counters": c,
        },
        "newest_object": probe["newest"] or {},
        "fs_avail_bytes": avail,
        "line_bytes": line_bytes,
        "rustfs_memory_percent": ("%s" % mem_percent) if mem_percent is not None else "",
        "rustfs_used_bytes": rustfs_used,
        "minio_used_bytes": minio_used,
    }
    append_jsonl(cfg["soak_path"], row)
    log("soak for %s: %s. %s" % (cfg["site_id"], "clean" if row["clean"] else "NOT clean", "; ".join(problems)))
    return 0 if row["clean"] else 1


# ---------------------------------------------------------------------------
# Dispatch.
# ---------------------------------------------------------------------------

def check_mode(cfg):
    """Validates what was rendered and installed, without touching either
    ledger: the config carries every field the real run needs, and the
    comparison engine this role installed is present and readable."""
    required = ["cutover_record_path", "days_path", "soak_path", "minio_compose_dir",
                "rustfs_compose_dir", "bucket", "prefix", "audit_store_diff_path", "site_id"]
    missing = [k for k in required if not cfg.get(k)]
    if missing:
        log("configuration is missing: %s" % ", ".join(missing))
        return 1
    if not os.path.isfile(cfg["audit_store_diff_path"]):
        log("the comparison engine is not installed at %s" % cfg["audit_store_diff_path"])
        return 1
    for path in (cfg["days_path"], cfg["soak_path"]):
        try:
            os.makedirs(os.path.dirname(path), mode=0o750, exist_ok=True)
        except OSError as exc:
            log("cannot create the directory for %s: %s" % (path, exc))
            return 1
    log("object-store-compare: configuration and engine check out")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--config", required=True)
    parser.add_argument("--check", action="store_true",
                        help="validate the configuration and the installed engine; touch nothing")
    args = parser.parse_args()

    cfg = read_json(args.config)
    if cfg is None:
        log("the configuration at %s could not be read" % args.config)
        return 1

    if args.check:
        return check_mode(cfg)

    record = read_json(cfg["cutover_record_path"])
    if record is None:
        log("no cutover record yet at %s; nothing to do" % cfg["cutover_record_path"])
        return 0

    stages = record.get("stages") or {}
    consolidate_done = bool((stages.get("consolidate") or {}).get("completed_at"))
    stop_done = bool((stages.get("stop-first-writer") or {}).get("completed_at"))
    overlap_start = (stages.get("second-writer") or {}).get("overlap_start")

    try:
        if consolidate_done:
            return soak_day(cfg)
        if stop_done:
            log("the handover has started but the site has not consolidated on RustFS yet; nothing to do")
            return 0
        if overlap_start:
            return compare_day(cfg, overlap_start)
        log("the mirror has not proven itself yet (no overlap_start recorded); nothing to do")
        return 0
    except Exception as exc:  # noqa: BLE001 -- a clean failure line, never a raw traceback
        log("object-store-compare failed: %s" % str(exc)[:300])
        return 1


if __name__ == "__main__":
    sys.exit(main())
