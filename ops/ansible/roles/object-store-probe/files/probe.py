#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Store-neutral object store probe: one pass against one S3 store.

It asks the store over S3, as ONE READ-ONLY identity, and writes goat_s3_*
series for node_exporter's textfile collector. Every series carries the label
store="<name>". The same code and the same series set serve MinIO and RustFS,
so no alert depends on what a server exports about itself. It writes nothing
to the store: whether the store accepts an audit write is answered by the
audit writers' own counters, which is why every writer is scraped.

One timer, one script, one output file per store. Two kinds of work:

  every run   a signed listing request over verified TLS, and each bucket's
              quota, default retention and lifecycle rules. A few requests.
  when due    bytes, versions, delete markers and objects per bucket, by
              listing. One request per 1,000 entries, so it runs only every
              usage_interval_seconds, after the output of the fast part is
              written. --usage-now forces it.

Exit status: 0 every check passed, 1 a check failed, 3 the probe could not
run (bad configuration, no textfile directory). A failed check still writes
the output file: the failure is the measurement.
"""
import argparse
import calendar
import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import uuid

PREFIX = "goat_s3_"
MODES = ("governance", "compliance", "none")
REASONS = ("tls", "auth", "network", "other")
CHECKS = ("quota", "retention", "lifecycle")
NAME = re.compile(r"^[a-z0-9][a-z0-9.-]{1,62}$")
# The audit writer's keys are <site>/YYYY/MM/DD/HH/<object>.
HOUR = re.compile(r"^[^/]+/(\d{4})/(\d{2})/(\d{2})/(\d{2})/")

HELP = {
    "up": "1 when a signed request to the store succeeded over verified TLS",
    "probe_failure": "1 for the reason the last signed request failed, else 0",
    "probe_last_run_timestamp_seconds": "when the probe last ran, pass or fail",
    "probe_last_success_timestamp_seconds": "when every check of a probe pass last succeeded",
    "probe_duration_seconds": "wall time of the last probe pass",
    "probe_commands": "client commands the last probe pass ran",
    "probe_check_success": "1 when the probe could read this setting, 0 when the read failed",
    "bucket_quota_configured": "1 when the bucket has a hard quota",
    "bucket_quota_bytes": "the bucket's hard quota, 0 when none",
    "bucket_quota_expected": "1 when this site declares a quota for the bucket",
    "bucket_default_retention_days": "the bucket's default retention in days, 0 when none",
    "bucket_default_retention_mode": "1 for the bucket's default retention mode",
    "bucket_default_retention_expected_days": "default retention days this site declares, 0 for none",
    "bucket_default_retention_expected_mode": "1 for the default retention mode this site declares",
    "bucket_lifecycle_rules": "enabled lifecycle rules on the bucket",
    "bucket_lifecycle_expected": "1 when this site declares lifecycle rules for the bucket",
    "bucket_bytes": "bytes held by every version in the bucket",
    "bucket_versions": "object versions in the bucket, delete markers not counted",
    "bucket_delete_markers": "delete markers in the bucket",
    "bucket_objects": "current objects in the bucket",
    "bucket_usage_timestamp_seconds": "when the bucket was last measured by listing",
    "bucket_usage_scan_seconds": "wall time of the last listing of the bucket",
    "bucket_usage_success": "1 when the last listing of the bucket completed",
    "bucket_usage_interval_seconds": "how often the bucket is measured by listing",
    "bucket_oldest_hour_timestamp_seconds": "start of the oldest hour prefix that holds an object version",
    "bucket_newest_hour_timestamp_seconds": "start of the newest hour prefix that holds an object version",
}


class Failure(RuntimeError):
    """The probe itself cannot run. Distinct from a failed check."""


class CommandError(RuntimeError):
    def __init__(self, reason, code=""):
        super().__init__(reason)
        self.reason, self.code = reason, code


def classify(text):
    """Map a client error to one reason. The text itself is never logged."""
    low = text.lower()
    if "x509" in low or "tls:" in low or "certificate" in low:
        return "tls"
    if any(word in low for word in ("accessdenied", "access denied", "invalidaccesskeyid",
                                    "access key id", "signaturedoesnotmatch", "insufficient permissions")):
        return "auth"
    if any(word in low for word in ("connection refused", "no such host", "timeout", "timed out",
                                    "unreachable", "connection reset", "eof", "dial tcp", "lookup ")):
        return "network"
    return "other"


class MC:
    """Runs the pinned mc client in a container, one command per run."""

    def __init__(self, config):
        self.config = config
        self.count = 0

    def argv(self, name):
        config = self.config
        argv = ["docker", "run", "--rm", "--name", name, "--network", config["network"],
                "--env-file", config["env_file"]]
        ca_path = config.get("ca_path") or ""
        config_dir = []
        if ca_path:
            # HTTPS storage: mc verifies the server against the site CA alone,
            # never --insecure. All three settings are needed (see
            # ops/ci/check-mc-trust.py): with fewer, a root in the image's
            # system trust is still accepted.
            argv += ["-e", "MC_CONFIG_DIR=/mc-config",
                     "-e", "SSL_CERT_FILE=/mc-config/certs/CAs/storage-ca.crt",
                     "-e", "SSL_CERT_DIR=/mc-no-system-certs",
                     "--tmpfs", "/mc-config:rw,mode=1777",
                     "--tmpfs", "/mc-no-system-certs:mode=0555",
                     "-v", ca_path + ":/mc-config/certs/CAs/storage-ca.crt:ro"]
            config_dir = ["--config-dir", "/mc-config"]
        return argv + ["--entrypoint", "mc", config["mc_image"], *config_dir]

    def start(self, args, as_json=True):
        self.count += 1
        name = "%s-%s-%s" % (self.config["container_prefix"], self.config["store"], uuid.uuid4().hex[:10])
        argv = self.argv(name) + (["--json"] if as_json else []) + list(args)
        try:
            process = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        except OSError:
            raise CommandError("other") from None
        return name, process

    @staticmethod
    def stop(name, process):
        if process.poll() is None:
            process.kill()
        process.wait()
        process.stdout.close()
        # The docker client is gone; make sure the container is too.
        subprocess.run(["docker", "rm", "-f", name], stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, check=False)

    def run(self, *args, as_json=True, timeout=None, limit=4 * 2**20):
        """One short command. Returns its JSON rows, or raw bytes."""
        name, process = self.start(args, as_json)
        try:
            output, _ = process.communicate(timeout=timeout or self.config["command_timeout"])
        except subprocess.TimeoutExpired:
            self.stop(name, process)
            raise CommandError("network", "timeout") from None
        if len(output) > limit:
            raise CommandError("other", "output too large")
        if not as_json:
            if process.returncode:
                raise CommandError("other")
            return output
        rows = self.rows(output.splitlines())
        self.raise_on_error(rows, process.returncode)
        return rows

    @staticmethod
    def rows(lines):
        out = []
        for line in lines:
            if not line.strip():
                continue
            try:
                row = json.loads(line)
            except ValueError:
                raise CommandError("other", "malformed output") from None
            if not isinstance(row, dict):
                raise CommandError("other", "malformed output")
            out.append(row)
        return out

    @staticmethod
    def raise_on_error(rows, returncode):
        for row in rows:
            if row.get("status") == "error":
                error = row.get("error")
                text = json.dumps(error) if not isinstance(error, str) else error
                code = ""
                if isinstance(error, dict):
                    cause = (error.get("cause") or {}).get("error") or {}
                    code = cause.get("Code", "") if isinstance(cause, dict) else ""
                raise CommandError(classify(text), str(code)[:60])
        if returncode:
            raise CommandError("other")

    def stream(self, *args, timeout):
        """A long listing, one JSON row at a time, in constant memory."""
        name, process = self.start(args)
        deadline = time.monotonic() + timeout
        try:
            for line in process.stdout:
                if time.monotonic() > deadline:
                    raise CommandError("network", "timeout")
                if not line.strip():
                    continue
                try:
                    row = json.loads(line)
                except ValueError:
                    raise CommandError("other", "malformed output") from None
                self.raise_on_error([row], 0)
                yield row
            if process.wait() != 0:
                raise CommandError("other")
        finally:
            self.stop(name, process)


def validate(config):
    required = {"store": str, "alias": str, "env_file": str, "mc_image": str, "textfile_dir": str,
                "state_dir": str, "network": str, "container_prefix": str, "buckets": list,
                "command_timeout": int, "usage_timeout": int, "usage_interval_seconds": int}
    for key, kind in required.items():
        if not isinstance(config.get(key), kind):
            raise Failure("configuration key %s is missing or has the wrong type" % key)
    if not re.match(r"^[a-z][a-z0-9-]{1,30}$", config["store"]):
        raise Failure("store name is not a plain lowercase label")
    names = [bucket.get("name", "") for bucket in config["buckets"] if isinstance(bucket, dict)]
    if not names or len(names) != len(config["buckets"]) or any(not NAME.match(str(name)) for name in names):
        raise Failure("buckets must list at least one valid S3 bucket name")
    if config["usage_interval_seconds"] < 60:
        raise Failure("usage_interval_seconds is at least 60")
    for bucket in config["buckets"]:
        mode = str(bucket.get("expect_retention_mode", "none")).lower()
        if mode not in MODES:
            raise Failure("expect_retention_mode is governance, compliance or none")
        if (mode == "none") != (int(bucket.get("expect_retention_days", 0)) == 0):
            raise Failure("expect_retention_mode and expect_retention_days disagree for " + bucket["name"])
    if not Path(config["textfile_dir"]).is_dir():
        raise Failure("node exporter textfile directory is missing")


class Series:
    def __init__(self, store):
        self.store = store
        self.values = {}

    def add(self, name, value, **labels):
        labels = dict(store=self.store, **labels)
        text = ",".join('%s="%s"' % (key, labels[key]) for key in sorted(labels))
        self.values.setdefault(name, []).append("%s%s{%s} %s" % (PREFIX, name, text, format_value(value)))

    def write(self, directory, filename):
        lines = []
        for name in sorted(self.values):
            lines += ["# HELP %s%s %s" % (PREFIX, name, HELP[name]), "# TYPE %s%s gauge" % (PREFIX, name)]
            lines += sorted(self.values[name])
        fd, temporary = tempfile.mkstemp(prefix=".goat-s3-", dir=directory)
        try:
            # node_exporter reads the directory as an unprivileged user; the
            # file holds no secret. mkstemp creates it 0600.
            os.fchmod(fd, 0o644)
            with os.fdopen(fd, "w") as stream:
                stream.write("\n".join(lines) + "\n")
            os.replace(temporary, Path(directory) / filename)
        finally:
            if os.path.exists(temporary):
                os.unlink(temporary)


def format_value(value):
    if isinstance(value, bool):
        return "1" if value else "0"
    if isinstance(value, int):
        return str(value)
    return repr(round(float(value), 3))


def load_state(path):
    try:
        with open(path) as stream:
            state = json.load(stream)
        return state if isinstance(state, dict) else {}
    except (OSError, ValueError):
        return {}


def save_state(path, state):
    fd, temporary = tempfile.mkstemp(prefix=".state-", dir=path.parent)
    try:
        with os.fdopen(fd, "w") as stream:
            json.dump(state, stream, sort_keys=True)
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def note(config, message):
    print("goat-s3-probe store=%s %s" % (config["store"], message), file=sys.stderr)


def parse_validity(text):
    """mc prints a default retention as 30DAYS or 1YEARS; 0 means none."""
    match = re.match(r"^(\d+)\s*(DAYS?|YEARS?)?$", str(text).strip().upper())
    if not match:
        raise CommandError("other", "unreadable retention validity")
    return int(match.group(1)) * (365 if (match.group(2) or "").startswith("YEAR") else 1)


def check_retention(mc, target):
    try:
        rows = mc.run("retention", "info", "--default", target)
    except CommandError as error:
        # mc reports a bucket created without Object Lock as an error with no
        # cause. That is a measurement (no lock), not a failed read.
        if error.reason == "other" and not error.code:
            probe = mc.run("stat", target)
            if probe and (probe[0].get("ObjectLock") or {}).get("enabled", "") == "":
                return 0, "none"
        raise
    if len(rows) != 1:
        raise CommandError("other", "unexpected retention output")
    mode = str(rows[0].get("mode") or "").lower() or "none"
    days = parse_validity(rows[0].get("validity", "0"))
    if mode not in MODES or (mode == "none") != (days == 0):
        raise CommandError("other", "unexpected retention output")
    return days, mode


def check_lifecycle(mc, target):
    try:
        rows = mc.run("ilm", "rule", "export", target)
    except CommandError as error:
        if error.code == "NoSuchLifecycleConfiguration":
            return 0
        raise
    if len(rows) != 1 or not isinstance(rows[0].get("config"), dict):
        raise CommandError("other", "unexpected lifecycle output")
    rules = rows[0]["config"].get("Rules") or []
    return sum(1 for rule in rules if isinstance(rule, dict) and rule.get("Status") == "Enabled")


def check_quota(mc, target):
    rows = mc.run("quota", "info", target)
    if len(rows) != 1:
        raise CommandError("other", "unexpected quota output")
    quota = rows[0].get("quota", 0)
    if type(quota) is not int or quota < 0:
        raise CommandError("other", "unexpected quota output")
    hard = rows[0].get("type", "hard") == "hard"
    return quota if hard else 0


def core_pass(config, mc, now, series):
    """Reachability and bucket settings. Adds to series; returns (all_ok, up)."""
    ok = True
    state_path = Path(config["state_dir"]) / (config["store"] + ".state.json")
    state = load_state(state_path)
    started = time.monotonic()
    alias = config["alias"]

    # One signed listing of the first bucket, not recursive: it proves the
    # name resolves, TLS verifies against the site CA, the identity is
    # accepted and the store can read its own metadata.
    reason = ""
    try:
        mc.run("ls", "%s/%s/" % (alias, config["buckets"][0]["name"]))
    except CommandError as error:
        reason, ok = error.reason, False
        note(config, "check=reach result=fail reason=%s code=%s" % (error.reason, error.code or "-"))
    series.add("up", not reason)
    for name in REASONS:
        series.add("probe_failure", reason == name, reason=name)

    for bucket in config["buckets"]:
        name = bucket["name"]
        target = "%s/%s" % (alias, name)
        expect_mode = str(bucket.get("expect_retention_mode", "none")).lower()
        series.add("bucket_quota_expected", bool(bucket.get("expect_quota", False)), bucket=name)
        series.add("bucket_lifecycle_expected", bool(bucket.get("expect_lifecycle", False)), bucket=name)
        series.add("bucket_default_retention_expected_days", int(bucket.get("expect_retention_days", 0)), bucket=name)
        for mode in MODES:
            series.add("bucket_default_retention_expected_mode", mode == expect_mode, bucket=name, mode=mode)
        results = {}
        for check, function in (("quota", check_quota), ("retention", check_retention), ("lifecycle", check_lifecycle)):
            if reason:
                results[check] = None
                continue
            try:
                results[check] = function(mc, target)
            except CommandError as error:
                results[check] = None
                note(config, "check=%s bucket=%s result=fail reason=%s code=%s"
                     % (check, name, error.reason, error.code or "-"))
        for check in CHECKS:
            series.add("probe_check_success", results[check] is not None, bucket=name, check=check)
            ok = ok and results[check] is not None
        # A value is written only when it was read. A failed read leaves the
        # series out and probe_check_success at 0; it never writes a made-up 0
        # that a rule would take for "no quota" or "no retention".
        if results["quota"] is not None:
            series.add("bucket_quota_configured", results["quota"] > 0, bucket=name)
            series.add("bucket_quota_bytes", results["quota"], bucket=name)
        if results["retention"] is not None:
            days, measured = results["retention"]
            series.add("bucket_default_retention_days", days, bucket=name)
            for mode in MODES:
                series.add("bucket_default_retention_mode", mode == measured, bucket=name, mode=mode)
        if results["lifecycle"] is not None:
            series.add("bucket_lifecycle_rules", results["lifecycle"], bucket=name)

    if ok:
        state["last_success"] = now
    series.add("probe_last_run_timestamp_seconds", now)
    series.add("probe_last_success_timestamp_seconds", int(state.get("last_success", 0)))
    series.add("probe_duration_seconds", time.monotonic() - started)
    series.add("probe_commands", mc.count)
    save_state(state_path, state)
    return ok, not reason


def measure_bucket(config, mc, target):
    """Bytes, versions and delete markers from one version listing, then
    current objects from a second, cheaper listing. The stores do not return
    versions in the same order, so nothing here depends on the order."""
    size = versions = markers = 0
    oldest = newest = None
    for row in mc.stream("ls", "--recursive", "--versions", target, timeout=config["usage_timeout"]):
        if row.get("type") != "file":
            continue
        if row.get("isDeleteMarker"):
            markers += 1
            continue
        if type(row.get("size")) is not int or row["size"] < 0:
            raise CommandError("other", "version without a size")
        versions += 1
        size += row["size"]
        hour = HOUR.match(str(row.get("key", "")))
        if hour:
            stamp = "".join(hour.groups())
            oldest = stamp if oldest is None or stamp < oldest else oldest
            newest = stamp if newest is None or stamp > newest else newest
    rows = mc.run("du", target, timeout=config["usage_timeout"])
    if len(rows) != 1 or type(rows[0].get("objects")) is not int:
        raise CommandError("other", "unexpected du output")
    measured = {"bytes": size, "versions": versions, "delete_markers": markers, "objects": rows[0]["objects"]}
    for key, stamp in (("oldest_hour", oldest), ("newest_hour", newest)):
        if stamp is not None:
            try:
                measured[key] = calendar.timegm(time.strptime(stamp, "%Y%m%d%H"))
            except ValueError:
                # An hour stamp that does not parse is left out of the series.
                measured.pop(key, None)
    return measured


def usage_due(config, now):
    state = load_state(Path(config["state_dir"]) / (config["store"] + ".usage.json"))
    return now - int(state.get("last_attempt", 0)) >= config["usage_interval_seconds"]


def usage_pass(config, mc, now, series, measure):
    """Bucket usage. With measure False it only re-states the last values, so
    every run writes them and their age. Returns all_ok."""
    ok = True
    state_path = Path(config["state_dir"]) / (config["store"] + ".usage.json")
    state = load_state(state_path)
    buckets = state.setdefault("buckets", {})
    if measure:
        state["last_attempt"] = now
    for bucket in config["buckets"]:
        name = bucket["name"]
        if not bucket.get("measure_usage", True):
            continue
        if measure:
            begun = time.monotonic()
            try:
                measured = measure_bucket(config, mc, "%s/%s" % (config["alias"], name))
                measured.update(timestamp=int(time.time()), scan_seconds=round(time.monotonic() - begun, 3), success=1)
                buckets[name] = measured
            except CommandError as error:
                ok = False
                buckets.setdefault(name, {})["success"] = 0
                note(config, "check=usage bucket=%s result=fail reason=%s code=%s" % (name, error.reason, error.code or "-"))
        series.add("bucket_usage_interval_seconds", config["usage_interval_seconds"], bucket=name)
        # After a failed listing the last good values stay, with the time they
        # were measured, so a quota rule keeps its input and the age is visible.
        last = buckets.get(name)
        if not isinstance(last, dict):
            continue
        series.add("bucket_usage_success", int(last.get("success", 0)), bucket=name)
        if "timestamp" in last:
            for key in ("bytes", "versions", "delete_markers", "objects"):
                series.add("bucket_" + key, int(last[key]), bucket=name)
            series.add("bucket_usage_timestamp_seconds", int(last["timestamp"]), bucket=name)
            series.add("bucket_usage_scan_seconds", last["scan_seconds"], bucket=name)
            for key in ("oldest_hour", "newest_hour"):
                if key in last:
                    series.add("bucket_%s_timestamp_seconds" % key, int(last[key]), bucket=name)
    save_state(state_path, state)
    return ok


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--config", required=True)
    parser.add_argument("--usage-now", action="store_true", help="measure bucket usage in this run, due or not")
    arguments = parser.parse_args(argv)
    try:
        with open(arguments.config) as stream:
            config = json.load(stream)
        validate(config)
        # The lock is held for the whole pass and released when the file closes.
        with open(Path(config["state_dir"]) / (config["store"] + ".lock"), "w") as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError:
                raise Failure("another pass for this store is still running") from None
            mc, now = MC(config), int(time.time())
            filename = "goat_s3_probe_%s.prom" % config["store"]
            series = Series(config["store"])
            ok, up = core_pass(config, mc, now, series)
            # A store that does not answer is not listed: the listing would only
            # time out, and the last values stay with their age.
            measure = (arguments.usage_now or usage_due(config, now)) and up
            if measure:
                # The fast part is written BEFORE the listing starts: a long
                # listing must not make the store look unwatched.
                early = Series(config["store"])
                early.values = {name: list(lines) for name, lines in series.values.items()}
                usage_pass(config, mc, now, early, False)
                early.write(config["textfile_dir"], filename)
            ok = usage_pass(config, mc, now, series, measure) and ok
            series.write(config["textfile_dir"], filename)
    except Failure as error:
        print("goat-s3-probe: " + str(error), file=sys.stderr)
        return 3
    except (OSError, ValueError) as error:
        print("goat-s3-probe: cannot run: " + type(error).__name__, file=sys.stderr)
        return 3
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
