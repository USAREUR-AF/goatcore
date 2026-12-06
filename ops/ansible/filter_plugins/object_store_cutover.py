# SPDX-License-Identifier: Apache-2.0
"""
Judgements for the object store cutover (ADR 1222), as Jinja filters.

rustfs-cutover.yml and minio-retire.yml gather facts on the host (free disk,
store sizes, bucket settings as the `mc` client prints them, writer counters,
soak rows) and decide on them here. The decisions live in Python, not in play
expressions, so each one has a unit test with fixed inputs
(tests/ansible_filter_plugins/test_object_store_cutover.py) and the plays stay
a list of gather, judge, assert.

Every filter takes what was measured and returns a mapping with `ok` and
`problems` (a list of sentences). Nothing here reads a host, a file or the
environment. A value that cannot be parsed is a problem, never a pass.

    {{ metrics.content | audit_writer_counters }}
    {{ host_facts | object_store_disk_budget(0.15, 1.05) }}
    {{ raw | object_store_bucket_settings }}
    {{ minio | object_store_settings_diff(rustfs, 'GOVERNANCE', 30) }}
    {{ info | object_store_retention_gate(written, 30, 60) }}
    {{ reports | object_store_compare_verdict(start, 7, now) }}
    {{ rows | object_store_soak_verdict(now, 7, start) }}
    {{ record_text | object_store_drill_gate(drill, goatnet, path) }}
    {{ record | object_store_cutover_rollback(command, site_id, retired, data_root) }}
    {{ journal_text | object_store_journal_summary(record, retired) }}
    {{ record | object_store_failed_handover(failed_at, stop, first, second) }}
    {{ record | object_store_return_window }}
    {{ record | object_store_return_until(started_epoch, margin, main, started_first, main_started_at) }}
    {{ diff | object_store_return_verdict(accepted, quota_bytes, used_bytes) }}
"""

import copy
import datetime as _dt
import json
import re

_COUNTER_LINE = re.compile(r"^(goat_audit_[a-z_]+_total)(?:\{[^}]*\})? ([0-9.eE+-]+)\s*$", re.M)
_UNITS = {"B": 1, "KIB": 1024, "MIB": 1024 ** 2, "GIB": 1024 ** 3, "TIB": 1024 ** 4,
          "KB": 1000, "MB": 1000 ** 2, "GB": 1000 ** 3, "TB": 1000 ** 4}
_LOCK_TEXT = re.compile(r"Object locking '([A-Z]+)' is configured for (\d+)\s*(DAYS?|YEARS?)", re.I)
_QUOTA_TEXT = re.compile(r"quota of ([0-9.]+)\s*([KMGT]i?B|B)\b", re.I)
_ISO = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})")


def _json_rows(text):
    """Every JSON object in `mc --json` output: one per line, or one document."""
    text = (text or "").strip()
    if not text:
        return []
    try:
        doc = json.loads(text)
        return [doc] if isinstance(doc, dict) else [r for r in doc if isinstance(r, dict)]
    except ValueError:
        rows = []
        for line in text.splitlines():
            line = line.strip()
            if line.startswith("{"):
                try:
                    rows.append(json.loads(line))
                except ValueError:
                    continue
        return rows


def _parse_time(value):
    """An ISO 8601 instant as an aware datetime, or None. The fraction is padded
    or cut to six digits: mc drops trailing zeros (".5"), RustFS prints nine,
    and fromisoformat before Python 3.11 accepts only three or six."""
    if isinstance(value, (int, float)):
        return _dt.datetime.fromtimestamp(float(value), _dt.timezone.utc)
    m = _ISO.search(str(value or ""))
    if not m:
        return None
    text = m.group(0).replace("Z", "+00:00")
    text = re.sub(r"\.(\d+)", lambda frac: "." + (frac.group(1) + "000000")[:6], text)
    text = re.sub(r"([+-]\d{2})(\d{2})$", r"\1:\2", text)
    try:
        return _dt.datetime.fromisoformat(text)
    except ValueError:
        return None


def audit_writer_counters(metrics_text):
    """The three counters the cutover decides on, summed over their label sets.

    A counter that the text does not carry is None, not 0: a writer that
    exposes no upload counter has not shown that it uploads.
    """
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


def object_store_disk_budget(facts, min_free_fraction=0.15, ondisk_ratio_floor=1.0):
    """Do both stores, each grown to its quotas, fit above the low-disk line?

    facts: {fs_total_bytes, fs_avail_bytes,
            stores: {<name>: {used_bytes, logical_bytes (optional), quota_bytes: [per bucket, None = no quota]}}}

    The worst case is every bucket of every store filled to its quota. What a
    store may still add to the disk is its quotas minus what it already holds,
    times the on-disk ratio: the larger of the floor and the ratio measured on
    this host (bytes on disk over logical bytes), where a store holds enough to
    measure. A bucket with no quota has no bound, which is a refusal.
    """
    problems = []
    try:
        total = int(facts["fs_total_bytes"])
        avail = int(facts["fs_avail_bytes"])
        stores = dict(facts["stores"])
    except (KeyError, TypeError, ValueError):
        return {"ok": False, "problems": ["the host facts lack fs_total_bytes, fs_avail_bytes or stores"]}
    if total <= 0 or avail < 0 or avail > total:
        problems.append("the filesystem figures are not plausible (total %s, available %s)" % (total, avail))
    line = int(total * float(min_free_fraction))
    growth = 0
    detail = {}
    for name in sorted(stores):
        store = stores[name] or {}
        used = int(store.get("used_bytes") or 0)
        logical = int(store.get("logical_bytes") or 0)
        quotas = list(store.get("quota_bytes") or [])
        ratio = float(ondisk_ratio_floor)
        if logical >= 1024 ** 3 and used > 0:  # under 1 GiB the ratio is noise
            ratio = max(ratio, used / float(logical))
        if not quotas or any(q is None or int(q) <= 0 for q in quotas):
            problems.append("%s has a bucket with no quota, so its growth has no bound" % name)
            detail[name] = {"used_bytes": used, "quota_bytes": None, "ondisk_ratio": round(ratio, 4), "may_add_bytes": None}
            continue
        quota = sum(int(q) for q in quotas)
        may_add = max(0, int(quota * ratio) - used)
        growth += may_add
        detail[name] = {"used_bytes": used, "quota_bytes": quota, "ondisk_ratio": round(ratio, 4), "may_add_bytes": may_add}
    after = avail - growth
    if not problems and after < line:
        problems.append(
            "with every bucket of both stores at its quota the disk would have %d bytes available, under the "
            "%.0f%% line of %d bytes (short by %d bytes). Lower a quota; do not lower the line"
            % (after, float(min_free_fraction) * 100, line, line - after))
    return {"ok": not problems, "problems": problems, "fs_total_bytes": total, "fs_avail_bytes": avail,
            "line_bytes": line, "may_add_bytes": growth, "avail_after_bytes": after, "stores": detail}


def _quota_bytes(text):
    for row in _json_rows(text):
        for key in ("quota", "Quota", "quotaBytes"):
            if isinstance(row.get(key), (int, float)) and row[key] > 0:
                return int(row[key])
    m = _QUOTA_TEXT.search(text or "")
    if m:
        return int(float(m.group(1)) * _UNITS[m.group(2).upper()])
    return None


def object_store_quota_bytes(quota_text):
    """The hard quota `mc quota info` prints, in bytes, or None when it prints none."""
    return _quota_bytes(quota_text)


def object_store_du_bytes(du_text):
    """The logical bytes `mc --json du --versions` reports for one bucket (0 when unreadable)."""
    total = 0
    for row in _json_rows(du_text):
        if row.get("status") in (None, "success") and isinstance(row.get("size"), (int, float)):
            total += int(row["size"])
    return total


def _lifecycle_rules(text):
    """The rules of `mc ilm rule export`, reduced to what decides expiry.
    None when the text is not a lifecycle document (an empty export included)."""
    rows = _json_rows(text)
    if len(rows) != 1 or not isinstance(rows[0].get("Rules"), list):
        return None
    rules = []
    for rule in rows[0]["Rules"]:
        expiration = rule.get("Expiration") or {}
        noncurrent = rule.get("NoncurrentVersionExpiration") or {}
        rules.append({
            "id": rule.get("ID"),
            "status": rule.get("Status"),
            "prefix": ((rule.get("Filter") or {}).get("Prefix") or rule.get("Prefix") or ""),
            "expire_days": expiration.get("Days"),
            "expire_delete_marker": bool(expiration.get("ExpiredObjectDeleteMarker")),
            "noncurrent_days": noncurrent.get("NoncurrentDays"),
        })
    return sorted(rules, key=lambda r: str(r["id"]))


def object_store_bucket_settings(raw):
    """One bucket's settings from the `mc` output of four read commands.

    raw: {retention, versioning, lifecycle, quota}: the stdout of
    `mc retention info --default`, `mc version info`, `mc ilm rule export` and
    `mc quota info` for one bucket. Returns the settings and what could not be
    read. A command that failed prints no value, and a missing value is a
    problem here, so an error line is never recorded as a setting.
    """
    raw = raw or {}
    problems = []
    mode = days = None
    m = _LOCK_TEXT.search(raw.get("retention") or "")
    if m:
        mode = m.group(1).upper()
        days = int(m.group(2)) * (365 if m.group(3).upper().startswith("YEAR") else 1)
    else:
        for row in _json_rows(raw.get("retention")):
            if str(row.get("mode", "")).upper() in ("GOVERNANCE", "COMPLIANCE"):
                mode = str(row["mode"]).upper()
                v = re.match(r"(\d+)\s*(DAY|YEAR)", str(row.get("validity", "")), re.I)
                if v:
                    days = int(v.group(1)) * (365 if v.group(2).upper() == "YEAR" else 1)
    if mode is None or days is None:
        problems.append("the default retention could not be read")
    versioning_text = (raw.get("versioning") or "").lower()
    versioning = None
    if re.search(r"\bsuspended\b|un-?versioned|not enabled|disabled", versioning_text):
        versioning = "not-enabled"
    elif "enabled" in versioning_text:
        versioning = "enabled"
    else:
        problems.append("the versioning state could not be read")
    rules = _lifecycle_rules(raw.get("lifecycle"))
    if rules is None:
        problems.append("the lifecycle export is empty or is not a lifecycle document")
    quota = _quota_bytes(raw.get("quota"))
    if quota is None:
        problems.append("the bucket quota could not be read (a bucket with no quota reads the same)")
    return {"ok": not problems, "problems": problems, "lock_mode": mode, "lock_days": days,
            "versioning": versioning, "lifecycle_rules": rules, "quota_bytes": quota}


def object_store_settings_diff(source, target, expect_mode="GOVERNANCE", expect_days=30,
                               source_quota_gib=None, target_quota_gib=None):
    """Is the target bucket protected the way the source bucket is?

    Versioning, the default retention and the lifecycle rules must be equal, and
    the default retention must be the expected mode and days on both. Each
    store's quota must be the one its site declares (a server enforcing another
    figure is the mismatch that makes an evictor measure against the wrong
    ceiling), and the target's must not exceed the source's.
    """
    problems = ["source: " + p for p in (source.get("problems") or [])] + ["target: " + p for p in (target.get("problems") or [])]
    for side, s in (("source", source), ("target", target)):
        if s.get("lock_mode") != expect_mode or s.get("lock_days") != int(expect_days):
            problems.append("%s default retention is %s %s days, expected %s %s days"
                            % (side, s.get("lock_mode"), s.get("lock_days"), expect_mode, expect_days))
        if s.get("versioning") != "enabled":
            problems.append("%s versioning is %s, expected enabled" % (side, s.get("versioning")))
    if source.get("lifecycle_rules") != target.get("lifecycle_rules"):
        problems.append("the lifecycle rules differ: source %s, target %s"
                        % (json.dumps(source.get("lifecycle_rules"), sort_keys=True),
                           json.dumps(target.get("lifecycle_rules"), sort_keys=True)))
    for side, s, declared in (("source", source, source_quota_gib), ("target", target, target_quota_gib)):
        if declared in (None, ""):
            problems.append("%s: the site declares no audit bucket quota" % side)
        elif s.get("quota_bytes") is not None and abs(s["quota_bytes"] - int(declared) * 1024 ** 3) > 0.01 * int(declared) * 1024 ** 3:
            problems.append("%s enforces a quota of %d bytes, and the site declares %s GiB"
                            % (side, s["quota_bytes"], declared))
    if source.get("quota_bytes") and target.get("quota_bytes") and target["quota_bytes"] > source["quota_bytes"] * 1.01:
        problems.append("the target quota (%d bytes) is larger than the source quota (%d bytes)"
                        % (target["quota_bytes"], source["quota_bytes"]))
    return {"ok": not problems, "problems": problems}


def object_store_retention_gate(retention_text, written, expect_days=30, tolerance_seconds=60, expect_mode="GOVERNANCE"):
    """Is one object, written with no retention header, locked by the bucket default?

    retention_text: the stdout of `mc retention info --json <object>`.
    written: when the object was written (its lastModified).
    The lock must be the expected mode with retain-until equal to the write
    time plus the expected days, within the tolerance.
    """
    problems = []
    mode = until = None
    for row in _json_rows(retention_text):
        stack = [row]
        while stack:
            node = stack.pop()
            if isinstance(node, dict):
                for key, value in node.items():
                    if isinstance(value, (dict, list)):
                        stack.append(value)
                    elif isinstance(value, str) and value.upper() in ("GOVERNANCE", "COMPLIANCE") and "mode" in key.lower():
                        mode = value.upper()
                    elif "until" in key.lower() and _parse_time(value):
                        until = _parse_time(value)
            elif isinstance(node, list):
                stack.extend(node)
    wrote = _parse_time(written)
    if mode is None or until is None:
        problems.append("the object carries no readable lock (mode %s, retain-until %s)" % (mode, until))
    if wrote is None:
        problems.append("the write time of the object could not be read")
    span = None
    if not problems:
        span = (until - wrote).total_seconds()
        if mode != expect_mode:
            problems.append("the object is locked %s, expected %s" % (mode, expect_mode))
        if abs(span - int(expect_days) * 86400) > int(tolerance_seconds):
            problems.append("retain-until is %.4f days after the write, expected %s days within %s s"
                            % (span / 86400.0, expect_days, tolerance_seconds))
    return {"ok": not problems, "problems": problems, "mode": mode,
            "retain_until": until.isoformat() if until else None,
            "locked_days": round(span / 86400.0, 5) if span is not None else None}


def object_store_compare_verdict(reports, overlap_start, days_required=7, now=None, max_age_seconds=None):
    """Do the event comparison reports cover the overlap, each one clean?

    reports: a list of {since, until, status, missing_in_target, source_events,
    target_events}, one per compared window. The windows must be whole days,
    consecutive, the first starting at overlap_start (within 60 s), and number at
    least days_required, so no hour of the overlap goes uncompared. Each
    must be PASS with nothing missing in the target, a source that is not empty,
    and a target total at or above the source total: a PASS with fewer target
    events is a failure, whatever the status line says. With `now` given, a
    window that has not ended yet is a problem: a day that is not over cannot
    have been compared. With max_age_seconds also given, the newest window must
    have ended no longer ago than that: the days since then were not compared.
    compared_until is the end of the newest window, for stage 5 to compare from.
    """
    problems = []
    start = _parse_time(overlap_start)
    if start is None:
        return {"ok": False, "problems": ["the start of the overlap is not recorded"], "clean_days": 0}
    current = _parse_time(now) if now not in (None, "") else None
    if now not in (None, "") and current is None:
        return {"ok": False, "problems": ["the current time could not be read"], "clean_days": 0}
    windows = []
    for i, rep in enumerate(reports or []):
        since, until = _parse_time(rep.get("since")), _parse_time(rep.get("until"))
        if since is None or until is None:
            problems.append("report %d has no readable window" % (i + 1))
            continue
        windows.append((since, until, rep, i + 1))
    windows.sort(key=lambda w: w[0])
    if windows and abs((windows[0][0] - start).total_seconds()) > 60:
        problems.append("the first report starts at %s, not at the start of the overlap (%s): the time between "
                        "was not compared" % (windows[0][0].isoformat(), start.isoformat()))
    if windows and current is not None and max_age_seconds not in (None, ""):
        newest = max(w[1] for w in windows)
        age = (current - newest).total_seconds()
        if age > int(max_age_seconds):
            problems.append("the newest report ends at %s, %.1f hours ago: the events since then were not compared"
                            % (newest.isoformat(), age / 3600.0))
    clean = 0
    previous_until = None
    for since, until, rep, n in windows:
        label = "report %d (%s to %s)" % (n, since.isoformat(), until.isoformat())
        if since < start:
            problems.append("%s starts before the overlap began (%s)" % (label, start.isoformat()))
        if abs((until - since).total_seconds() - 86400) > 60:
            problems.append("%s is not a 24 hour window" % label)
        if current is not None and until > current:
            problems.append("%s ends after the current time (%s)" % (label, current.isoformat()))
        if previous_until is not None and abs((since - previous_until).total_seconds()) > 60:
            problems.append("%s does not follow the window before it" % label)
        previous_until = until
        try:
            source, target = int(rep.get("source_events")), int(rep.get("target_events"))
            missing = int(rep.get("missing_in_target"))
        except (TypeError, ValueError):
            problems.append("%s lacks source_events, target_events or missing_in_target" % label)
            continue
        if str(rep.get("status")).upper() != "PASS":
            problems.append("%s is %s" % (label, rep.get("status")))
        elif missing != 0:
            problems.append("%s misses %d events in the target" % (label, missing))
        elif source <= 0:
            problems.append("%s compared an empty source window" % label)
        elif target < source:
            problems.append("%s counts %d target events against %d source events" % (label, target, source))
        else:
            clean += 1
    if clean < int(days_required) and not problems:
        problems.append("%d clean daily comparison(s), %d required" % (clean, int(days_required)))
    until = max((w[1] for w in windows), default=None)
    return {"ok": not problems and clean >= int(days_required), "problems": problems, "clean_days": clean,
            "compared_until": until.isoformat() if until else None,
            "compared_until_epoch": int(until.timestamp()) if until else None}


def object_store_soak_verdict(rows, now, days_required=7, soak_start=None):
    """Seven clean days in a row, the newest of them recent?

    rows: the soak rows of this host, oldest first: {day (YYYY-MM-DD, UTC),
    clean (bool), problems}. One row per day; a later row for the same day
    replaces the earlier one. A day that is not clean, or a day with no row,
    ends the run of clean days, so the count starts again after it.
    """
    problems = []
    current = _parse_time(now)
    if current is None:
        return {"ok": False, "problems": ["the current time could not be read"], "clean_days": 0}
    by_day = {}
    for row in rows or []:
        try:
            day = _dt.date.fromisoformat(str(row.get("day")))
        except ValueError:
            problems.append("a soak row has no readable day: %r" % (row.get("day"),))
            continue
        by_day[day] = bool(row.get("clean")) and not row.get("problems")
    start_day = None
    if soak_start:
        started = _parse_time(soak_start)
        start_day = started.date() if started else None
    today = current.astimezone(_dt.timezone.utc).date()
    newest = max(by_day) if by_day else None
    clean = 0
    if newest is not None:
        day = newest
        while by_day.get(day) and (start_day is None or day >= start_day):
            clean += 1
            day -= _dt.timedelta(days=1)
    if newest is None:
        problems.append("no soak row is recorded")
    elif (today - newest).days > 1:
        problems.append("the newest soak row is for %s, more than one day old" % newest.isoformat())
    if not problems and clean < int(days_required):
        problems.append("%d clean day(s) in a row up to %s, %d required" % (clean, newest.isoformat(), int(days_required)))
    return {"ok": not problems, "problems": problems, "clean_days": clean,
            "newest_day": newest.isoformat() if newest else None}


def object_store_newest_object(listing_text):
    """The newest object of an `mc ls --recursive --json` listing, or {}."""
    newest = None
    for row in _json_rows(listing_text):
        if row.get("status") not in (None, "success") or row.get("type") == "folder":
            continue
        when = _parse_time(row.get("lastModified"))
        if when is None or not row.get("key"):
            continue
        if newest is None or when > newest[0]:
            newest = (when, row)
    if newest is None:
        return {}
    return {"key": newest[1]["key"], "last_modified": newest[0].isoformat(), "size": newest[1].get("size"),
            "epoch": int(newest[0].timestamp())}


# -- Recovery (docs/design/staged-delivery-pattern.md) -------------------------

_DRILL_FIELDS = (("goatnet", str), ("date", str), ("recovery_time_seconds", (int, float)),
                 ("audit_events_lost", int), ("verdict", str))
_STAMP = "%Y-%m-%dT%H:%M:%SZ"


def _load_mapping(value):
    """A mapping from a mapping or from JSON text; None when it is neither."""
    if isinstance(value, dict):
        return value
    try:
        doc = json.loads(str(value or ""))
    except ValueError:
        return None
    return doc if isinstance(doc, dict) else None


def object_store_drill_gate(record_text, drill=False, goatnet="", path=""):
    """May this run start? Only as the drill itself, or with a complete drill record.

    The drill record is JSON kept in the deployment overlay's state. One rule
    starts the drill: the overlay first commits the file with one field,
    `drill_goatnet`, and the drill flag is accepted only on that goatnet. A run
    cannot name itself the drill: with no file, or a file that names no drill
    goatnet, the flag is refused, and the refusal says what to write.
    Without the flag the record must carry the goatnet the drill ran on, its
    date, the measured recovery time in seconds (the return to MinIO), the
    audit events lost, and the verdict `pass`. A record that cannot be read is
    a refusal.
    """
    record = _load_mapping(record_text)
    where = path or "no path given (rustfs_cutover_drill_record)"
    goatnet = str(goatnet or "")
    problems = []
    if drill in (True, "true", "True", "yes", "1", 1):
        named = (record or {}).get("drill_goatnet")
        named = named if isinstance(named, str) else ""
        if not named:
            problems.append("the drill flag needs a file that names the drill goatnet, and %s %s. To start the drill, commit"
                            " that file to the deployment overlay with the one line {\"drill_goatnet\": \"%s\"}"
                            % (where, "names none" if record is not None else "does not exist or is not JSON",
                               goatnet or "<development goatnet>"))
        elif goatnet != named:
            problems.append("the drill flag runs only on the drill goatnet ('%s'); this run is for goatnet '%s'"
                            % (named, goatnet or "none"))
        return {"ok": not problems, "mode": "drill" if not problems else "", "problems": problems,
                "note": "this run is the drill on goatnet %s; its journal is the measurement" % goatnet}
    if record is None:
        return {"ok": False, "mode": "", "note": "",
                "problems": ["no drill record at %s; the drill on a development goatnet comes first" % where]}
    bad = []
    for key, kind in _DRILL_FIELDS:
        value = record.get(key)
        if isinstance(value, bool) or not isinstance(value, kind) or (isinstance(value, str) and not value.strip()):
            bad.append(key)
    if bad:
        problems.append("the drill record %s is incomplete: missing or invalid %s" % (where, ", ".join(bad)))
    else:
        if record["verdict"] != "pass":
            problems.append("the drill record %s has the verdict '%s', not 'pass'" % (where, record["verdict"]))
        if record["recovery_time_seconds"] <= 0:
            problems.append("the drill record %s has no measured recovery time (recovery_time_seconds must be above 0)" % where)
        if record["audit_events_lost"] < 0:
            problems.append("the drill record %s has a negative audit_events_lost" % where)
        if not re.match(r"^\d{4}-\d{2}-\d{2}", record["date"]):
            problems.append("the drill record %s has a date that is not YYYY-MM-DD" % where)
        named = record.get("drill_goatnet")
        if named is not None and named != record["goatnet"]:
            problems.append("the drill record %s is for goatnet '%s', and it names '%s' as the drill goatnet"
                            % (where, record["goatnet"], named))
    note = ""
    if not problems:
        note = ("drill record %s: goatnet %s, %s, recovery %s s, audit events lost %s"
                % (where, record["goatnet"], record["date"], record["recovery_time_seconds"], record["audit_events_lost"]))
    return {"ok": not problems, "mode": "record" if not problems else "", "problems": problems, "note": note}


def _position(record, retired=False):
    """Where the site is on the path, from its record alone."""
    record = record or {}
    stages = record.get("stages") or {}
    stop = stages.get("stop-first-writer") or {}
    consumers = record.get("consumers") or {}
    if retired:
        return "retired"
    if stop.get("completed_at"):
        return "past-point-of-no-return"
    if stop.get("started_at") or record.get("minio_gaps") or record.get("return_in_progress"):
        return "handover-open"
    if stages or "rustfs" in consumers.values():
        return "overlap"
    return "not-started"


def object_store_cutover_rollback(record, command="", site_id="", retired=False, minio_data_root=""):
    """The one place that says how to go back from the state a run reached.

    Every stop of the cutover and the retirement prints this text. It depends
    on the state in the record, not on the task that stopped.
    """
    position = _position(record, retired in (True, "true", "True", 1))
    command = (command or "rustfs-cutover.yml").strip()
    if position == "not-started":
        kind, text = "none", "none needed: no consumer has moved and no second writer runs."
    elif position == "overlap":
        kind = "rollback"
        text = ("%s --tags rollback   (MinIO holds every event. The readers go back to MinIO and the second writer stops."
                " Nothing is copied.)" % command)
    elif position in ("handover-open", "past-point-of-no-return"):
        kind = "return"
        lead = ("The point of no return is passed: no rollback by configuration exists. Return to MinIO: "
                if position == "past-point-of-no-return" else
                "The first writer was stopped, or its stop began, so MinIO may lack events. Return to MinIO: ")
        text = ("%s%s --tags return   (It counts the audit events that only RustFS holds and refuses while there are any."
                " With -e rustfs_cutover_return_accept_rustfs_only_events=%s it first copies their objects to MinIO,"
                " reads each copy back, and only then moves the writer and the readers. It deletes nothing.)"
                % (lead, command, site_id or "<site id>"))
    else:
        kind = "restore"
        text = ("none: MinIO is retired at this site, and --tags return refuses. The data directory %s was left in place."
                " Bringing MinIO back is a restore with its own reviewed plan." % (minio_data_root or "of MinIO"))
    return {"position": position, "kind": kind, "text": text}


def _journal_rows(journal_text):
    rows = []
    for line in (journal_text or "").splitlines():
        parts = line.split("\t")
        if len(parts) < 3:
            continue
        when = _parse_time(parts[0])
        if when is None:
            continue
        rows.append({"ts": parts[0], "when": when, "stage": parts[1], "result": parts[2],
                     "detail": parts[3] if len(parts) > 3 else ""})
    return rows


def object_store_journal_summary(journal_text, record=None, retired=False):
    """What the journal and the record say, for `--tags status`. Reads only.

    The journal has one line per stage start, end (`ok`) and stop (`stopped`).
    A start with no later end or stop of the same stage is a run that was
    interrupted. The recovery time of a rollback or a return is the time from
    its start to its end. `since_stop_seconds` counts from a stop that came
    before it with no stage end between, and `since_interrupted_start_seconds`
    from the start of a stage that was interrupted before it.
    """
    rows = _journal_rows(journal_text)
    record = record or {}
    open_start = {}
    last_stop = None      # the newest stop, for the status line
    pending_stop = None   # a stop that no later stage end has followed
    recoveries = []
    for row in rows:
        stage, result = row["stage"], row["result"]
        if result == "start":
            open_start[stage] = row
        elif result in ("ok", "stopped"):
            begun = open_start.pop(stage, None)
            if result == "stopped":
                last_stop = pending_stop = row
                continue
            if stage in ("rollback", "return") and begun is not None:
                entry = {"entry": stage, "started": begun["ts"], "ended": row["ts"],
                         "seconds": int((row["when"] - begun["when"]).total_seconds())}
                if pending_stop is not None and pending_stop["when"] <= begun["when"]:
                    entry["after_stop_at"] = pending_stop["ts"]
                    entry["after_stop_of"] = pending_stop["stage"]
                    entry["since_stop_seconds"] = int((row["when"] - pending_stop["when"]).total_seconds())
                # A stage that started before this recovery and wrote no end was interrupted.
                cut = [r for r in open_start.values() if r["when"] <= begun["when"]]
                if cut:
                    first = min(cut, key=lambda r: r["when"])
                    entry["after_interrupted_stage"] = first["stage"]
                    entry["after_interrupted_start"] = first["ts"]
                    entry["since_interrupted_start_seconds"] = int((row["when"] - first["when"]).total_seconds())
                    for r in cut:
                        open_start.pop(r["stage"], None)
                recoveries.append(entry)
            pending_stop = None
    interrupted = [{"stage": r["stage"], "started": r["ts"]} for r in sorted(open_start.values(), key=lambda r: r["when"])]
    stages = record.get("stages") or {}
    done = sorted(k for k, v in stages.items() if isinstance(v, dict) and v.get("completed_at"))
    begun = sorted(k for k, v in stages.items() if isinstance(v, dict) and not v.get("completed_at"))
    stop = stages.get("stop-first-writer") or {}
    position = _position(record, retired in (True, "true", "True", 1))
    state = [
        "position: %s" % position,
        "stages complete: %s" % (", ".join(done) or "none"),
        "stages begun and not complete: %s" % (", ".join(begun) or "none"),
        "consumers: %s" % (json.dumps(record.get("consumers") or {}, sort_keys=True)),
        "point of no return (stage 5): %s" % (("passed at " + str(stop.get("handover_boundary") or stop.get("completed_at")))
                                              if stop.get("completed_at") else "not passed"),
        "failed handovers: %d; times MinIO had no writer: %s" % (
            len(record.get("failed_handovers") or []),
            "; ".join("%s to %s" % (g.get("from"), g.get("until")) for g in (record.get("minio_gaps") or [])) or "none"),
        "rollbacks: %d; returns: %d%s" % (len(record.get("rollbacks") or []), len(record.get("returns") or []),
                                         "; a return is in progress" if record.get("return_in_progress") else ""),
    ]
    return {
        "rows": len(rows),
        "lines": ["%s  %-18s %-8s %s" % (r["ts"], r["stage"], r["result"], r["detail"]) for r in rows],
        "interrupted": interrupted,
        "last_stop": ({"stage": last_stop["stage"], "at": last_stop["ts"], "detail": last_stop["detail"]} if last_stop else {}),
        "recoveries": recoveries,
        "position": position,
        "state": state,
    }


def object_store_failed_handover(record, failed_at, first_stop, first_after, second_after):
    """The record after a stage 5 handover that failed and was undone.

    The play has started the first writer again. The attempt moves out of
    `stages` into `failed_handovers`, so stage 5 has not begun and can be tried
    again. The time MinIO had no writer is kept in `minio_gaps`: the rollback of
    stages 2 to 4 refuses while one is recorded, and the return counts it. The
    first writer's baseline becomes its state after the restart, and the
    baseline it replaces is kept with the attempt.
    """
    new = copy.deepcopy(record or {})
    stages = new.setdefault("stages", {})
    attempt = stages.pop("stop-first-writer", {}) or {}
    first_stop = first_stop or {}
    down_from = first_stop.get("started_at") or attempt.get("started_at") or failed_at
    began, ended = _parse_time(down_from), _parse_time(failed_at)
    second = stages.setdefault("second-writer", {})
    entry = dict(attempt)
    entry.update({
        "failed_at": failed_at,
        "first_writer_stop": first_stop,
        "first_writer_restarted": True,
        "first_writer_down": {"from": down_from, "until": failed_at,
                              "seconds": int((ended - began).total_seconds()) if began and ended else None},
        "first_writer_after": first_after or {},
        "second_writer_after": second_after or {},
        "first_writer_baseline_before": second.get("first_writer_baseline", {}),
    })
    new.setdefault("failed_handovers", []).append(entry)
    new.setdefault("minio_gaps", []).append({"from": down_from, "until": failed_at, "cause": "stage 5 handover failed"})
    if first_after:
        second["first_writer_baseline"] = {"counters": first_after.get("counters", {}),
                                           "restarts": first_after.get("restarts"),
                                           "started_at": first_after.get("started_at")}
    return new


def object_store_return_window(record):
    """From when the two stores must be compared before a return to MinIO.

    It is the earliest time at which MinIO had, or may have had, no writer: a
    recorded gap, the handover boundary, or the start of a stage 5 that did not
    finish. A return that was interrupted keeps the window it started with.
    """
    record = record or {}
    kept = (record.get("return_in_progress") or {}).get("since")
    stop = (record.get("stages") or {}).get("stop-first-writer") or {}
    marks = [(g.get("from"), "MinIO had no writer from %s (%s)" % (g.get("from"), g.get("cause", "recorded gap")))
             for g in (record.get("minio_gaps") or [])]
    if stop.get("handover_boundary"):
        marks.append((stop["handover_boundary"], "the handover boundary of stage 5"))
    elif stop.get("started_at"):
        marks.append((stop["started_at"], "stage 5 began and did not finish"))
    if kept:
        marks.append((kept, "the window of the return that was begun earlier"))
    times = [(_parse_time(m), m, why) for m, why in marks if _parse_time(m) is not None]
    if not times:
        return {"ok": False, "problems": ["the record shows no time at which the first writer stopped, so there is nothing to return from"]}
    when, text, why = min(times, key=lambda t: t[0])
    return {"ok": True, "problems": [], "since": when.strftime(_STAMP), "since_epoch": int(when.timestamp()), "reason": why}


def object_store_return_until(record, started_epoch, margin, main_writer="minio",
                              writer_started_first=False, main_started_at=""):
    """Up to when the return compares the RustFS objects, and until when it waits first.

    While the main writer stores to MinIO, the newest RustFS objects hold events
    that MinIO also receives but may not have stored yet. They are left out: the
    comparison ends `margin` seconds before the return started. That rule alone
    misses events MinIO never received. A RustFS object stored up to `margin`
    seconds after a time MinIO had no writer still holds events from that time,
    so the comparison reaches at least `margin` seconds past the newest end of
    one: a recorded gap, or the start of the main writer when that is later than
    the window of the return. When that end is the later one, the return first
    waits until `margin` seconds after it, by when MinIO has stored its copy of
    every event received before it, so an event that both stores hold is not
    counted as RustFS only.

    With no writer on MinIO, or one this return started because none ran, every
    RustFS object counts and nothing waits.
    """
    record = record or {}
    margin = int(margin or 0)
    started = int(started_epoch or 0)
    if main_writer != "minio" or writer_started_first in (True, "true", "True", 1):
        return {"ok": True, "problems": [], "until_epoch": "", "wait_until_epoch": 0, "gap_end": "",
                "reason": "no writer stored to MinIO beside RustFS, so every RustFS object counts"}
    window = object_store_return_window(record)
    since = window.get("since_epoch") if window.get("ok") else None
    ends = [(_parse_time(g.get("until")), "MinIO had no writer until %s" % g.get("until"))
            for g in (record.get("minio_gaps") or [])]
    begun = _parse_time(main_started_at)
    if begun is not None and (since is None or begun.timestamp() >= since):
        ends.append((begun, "the main writer started at %s" % begun.strftime(_STAMP)))
    ends = [(when, why) for when, why in ends if when is not None]
    base = started - margin
    if ends:
        when, why = max(ends, key=lambda e: e[0])
        floor = int(when.timestamp()) + margin
        if floor > base:
            return {"ok": True, "problems": [], "until_epoch": floor, "wait_until_epoch": floor + margin,
                    "gap_end": when.strftime(_STAMP),
                    "reason": "%s, and RustFS objects stored up to %d s after it can hold events from before it" % (why, margin)}
    return {"ok": True, "problems": [], "until_epoch": base, "wait_until_epoch": 0, "gap_end": "",
            "reason": "the newest RustFS objects, stored in the last %d s, hold events MinIO also receives" % margin}


def object_store_return_verdict(diff, accepted=False, quota_bytes=None, used_bytes=0):
    """May the return go on, given the count of events that only RustFS holds?

    A comparison that failed is a refusal. A count above zero is a refusal
    unless the operator accepted it; then the objects must fit under the MinIO
    bucket quota, because they are copied there first.
    """
    problems = []
    diff = diff if isinstance(diff, dict) else {}
    only = diff.get("only_events")
    if not diff.get("ok") or not isinstance(only, int) or isinstance(only, bool):
        problems.append("the two stores could not be compared by event: %s"
                        % ("; ".join(diff.get("problems") or []) or "the comparison gave no count"))
        return {"ok": False, "problems": problems, "only_events": None, "needs_copy": False}
    objects, size = int(diff.get("only_objects") or 0), int(diff.get("only_bytes") or 0)
    accepted = accepted in (True, "true", "True", 1)
    if only > 0 and not accepted:
        problems.append("RustFS holds %d audit event(s) that MinIO lacks, in %d object(s) of %d bytes, stored since %s"
                        % (only, objects, size, diff.get("since")))
    if only > 0 and accepted:
        if quota_bytes in (None, "", 0, "0"):
            problems.append("the quota of the MinIO audit bucket could not be read, so the copy is not known to fit")
        elif int(used_bytes or 0) + size > int(quota_bytes):
            problems.append("the copy does not fit: the MinIO audit bucket holds %d bytes, the copy adds %d, and its quota is %d"
                            % (int(used_bytes or 0), size, int(quota_bytes)))
    return {"ok": not problems, "problems": problems, "only_events": only, "only_objects": objects,
            "only_bytes": size, "needs_copy": only > 0}


class FilterModule(object):
    def filters(self):
        return {
            "audit_writer_counters": audit_writer_counters,
            "object_store_disk_budget": object_store_disk_budget,
            "object_store_bucket_settings": object_store_bucket_settings,
            "object_store_settings_diff": object_store_settings_diff,
            "object_store_retention_gate": object_store_retention_gate,
            "object_store_compare_verdict": object_store_compare_verdict,
            "object_store_soak_verdict": object_store_soak_verdict,
            "object_store_newest_object": object_store_newest_object,
            "object_store_quota_bytes": object_store_quota_bytes,
            "object_store_du_bytes": object_store_du_bytes,
            "object_store_drill_gate": object_store_drill_gate,
            "object_store_cutover_rollback": object_store_cutover_rollback,
            "object_store_journal_summary": object_store_journal_summary,
            "object_store_failed_handover": object_store_failed_handover,
            "object_store_return_window": object_store_return_window,
            "object_store_return_until": object_store_return_until,
            "object_store_return_verdict": object_store_return_verdict,
        }
