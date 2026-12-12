#!/usr/bin/env python3
"""Check declared relay listeners and every advertised enrollment pool address.

The fleets are the relay inventories present in ops/relay/health/:
relays-<goatnet>.conf belongs to <goatnet>, and relays.conf to the goatnet its
rows name in their fifth column. goat ships none; a deployment supplies its own.
A row without enroll_host= probes the goatnet's site_enrollment_dns from
ops/ansible/group_vars/<goatnet>_hosts/; a goatnet that declares none must set
enroll_host= on every row.

Each relay's :33073 gets a TLS handshake, not only a TCP connect. The relay's
certificate must chain to a trusted root and have at least RELAY_HC_MIN_DAYS
(default 25) days left; with tls_name=<fqdn> on its row it must also be issued
for that name. NetBird clients refuse a relay whose certificate fails any of
these, while its port stays open, so a connect alone reports such a relay
healthy. The roots are the system's, or the PEM bundle RELAY_HC_CA_FILE names.
Enrollment pool addresses keep the TCP connect: they serve the relays'
certificates, not the pool name's.
"""

import argparse
import ipaddress
import json
import math
import os
from pathlib import Path
import re
import socket
import ssl
import subprocess
import sys
import time

PORT = 33073
REPO = Path(__file__).resolve().parents[2]
INVENTORY = REPO / "ops" / "relay" / "health"
HOSTNAME = re.compile(r"(?=.{1,253}$)[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?\Z")


def discover_fleets(directory=INVENTORY):
    """{goatnet: inventory file name} for every relay inventory in directory."""
    fleets = {}
    for path in sorted(directory.glob("relays*.conf")):
        if path.name == "relays.conf":
            rows = (line.split("#", 1)[0].split() for line in path.read_text().splitlines())
            environment = next((f[4] for f in rows if len(f) >= 5), None)
        else:
            match = re.fullmatch(r"relays-([a-z0-9-]+)\.conf", path.name)
            environment = match and match.group(1)
        if environment:
            fleets[environment] = path.name
    return dict(sorted(fleets.items()))


def enroll_default(environment):
    """The goatnet's declared site_enrollment_dns (goatnet-facts.py), or None."""
    if environment not in _ENROLL_DEFAULTS:
        try:
            done = subprocess.run(
                [sys.executable, str(REPO / "ops" / "scripts" / "goatnet-facts.py"),
                 "var", environment, "site_enrollment_dns"],
                capture_output=True, text=True, timeout=30, check=False,
            )
            lines = done.stdout.split() if done.returncode == 0 else []
        except (OSError, subprocess.SubprocessError):
            lines = []
        _ENROLL_DEFAULTS[environment] = lines[0] if len(lines) == 1 else None
    return _ENROLL_DEFAULTS[environment]


_ENROLL_DEFAULTS = {}
FLEETS = discover_fleets()


def load_fleet(environment, directory=INVENTORY):
    """Read the dashboard inventory, rejecting ambiguous or empty fleets."""
    relays = []
    names = set()
    inventory = (FLEETS if directory == INVENTORY else discover_fleets(directory)).get(
        environment
    )
    if inventory is None:
        raise ValueError(f"{environment}: no relay inventory in {directory}")
    for number, line in enumerate((directory / inventory).read_text().splitlines(), 1):
        fields = line.split("#", 1)[0].split()
        if not fields:
            continue
        location = f"{inventory}:{number}"
        if len(fields) < 5:
            raise ValueError(
                f"{location}: expected five columns plus optional key=value tokens"
            )
        name, address, region, instance, goatnet, *tokens = fields
        if (
            not re.fullmatch(r"[a-z0-9-]+", name)
            or name in names
            or goatnet != environment
        ):
            raise ValueError(
                f"{location}: invalid/duplicate relay name or mismatched environment"
            )
        ipaddress.IPv4Address(address)
        options = {}
        for token in tokens:
            key, sep, value = token.partition("=")
            if not sep or not key or not value or key in options:
                raise ValueError(f"{location}: invalid/duplicate inventory token")
            options[key] = value
        host = options.get("enroll_host")
        if host is None:
            host = enroll_default(environment)
        if (
            not host
            or not HOSTNAME.fullmatch(host)
            or any(
                not label
                or len(label) > 63
                or label.startswith("-")
                or label.endswith("-")
                for label in host.split(".")
            )
        ):
            raise ValueError(f"{location}: missing or invalid enroll_host")
        tls_name = options.get("tls_name")
        if tls_name is not None and not HOSTNAME.fullmatch(tls_name):
            raise ValueError(f"{location}: invalid tls_name")
        names.add(name)
        relay = {"name": name, "ip": address, "host": host}
        if tls_name is not None:
            relay["tls_name"] = tls_name
        relays.append(relay)
    if not relays:
        raise ValueError(f"{environment}: empty relay inventory")
    return relays


def resolve_all(host):
    try:
        return sorted(
            {
                row[4][0]
                for row in socket.getaddrinfo(
                    host, PORT, socket.AF_INET, socket.SOCK_STREAM
                )
            }
        )
    except socket.gaierror:
        return []


def probe_tcp(address, timeout):
    try:
        with socket.create_connection((address, PORT), timeout=timeout):
            return "OPEN"
    except ConnectionRefusedError:
        return "REFUSED"
    except OSError:
        return "FILTERED"


def probe_tls(address, timeout, name=None, min_days=25, cafile=None):
    """The relay's TLS state on :PORT: OPEN when the handshake verifies (the
    chain, and the name when one is given) and the certificate has at least
    min_days left; EXPIRES_IN_<n>D when it verifies but has fewer; UNTRUSTED
    when verification fails (expired, wrong name, untrusted chain); REFUSED
    or FILTERED as for a TCP connect."""
    context = ssl.create_default_context(cafile=cafile)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    if name is None:
        context.check_hostname = False
    try:
        with (
            socket.create_connection((address, PORT), timeout=timeout) as raw,
            context.wrap_socket(raw, server_hostname=name) as tls,
        ):
            not_after = tls.getpeercert()["notAfter"]
    except ssl.SSLCertVerificationError:
        return "UNTRUSTED"
    except ConnectionRefusedError:
        return "REFUSED"
    except (OSError, ssl.SSLError):
        return "FILTERED"
    days = int((ssl.cert_time_to_seconds(not_after) - time.time()) // 86400)
    return "OPEN" if days >= min_days else f"EXPIRES_IN_{max(days, 0)}D"


def check_fleets(fleets, timeout, regions=None, min_days=25, cafile=None):
    checks = []
    for environment, relays in fleets.items():
        for relay in relays:
            if regions is not None and relay["name"] not in regions:
                continue
            checks.append(
                {
                    "tier": "relay",
                    "environment": environment,
                    "relay": relay["name"],
                    "target": relay["ip"],
                    "tls_name": relay.get("tls_name"),
                    "result": probe_tls(
                        relay["ip"], timeout, relay.get("tls_name"), min_days, cafile
                    ),
                }
            )
        for host in sorted({relay["host"] for relay in relays}):
            addresses = resolve_all(host)
            if not addresses:
                checks.append(
                    {
                        "tier": "pool",
                        "environment": environment,
                        "target": host,
                        "result": "NODNS",
                    }
                )
            for address in addresses:
                checks.append(
                    {
                        "tier": "pool",
                        "environment": environment,
                        "target": f"{host}->{address}",
                        "result": probe_tcp(address, timeout),
                    }
                )
    return {
        "port": PORT,
        "healthy": bool(checks) and all(row["result"] == "OPEN" for row in checks),
        "checks": checks,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--environment", choices=["all", *FLEETS], default="all")
    parser.add_argument(
        "--regions",
        default=os.environ.get("REGIONS"),
        help="comma or space separated relay short names; pools are always checked in full",
    )
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    try:
        timeout = float(os.environ.get("RELAY_HC_TIMEOUT", "6"))
        if not math.isfinite(timeout) or timeout <= 0:
            raise ValueError("RELAY_HC_TIMEOUT must be a positive finite number")
        min_days = os.environ.get("RELAY_HC_MIN_DAYS", "25")
        if not min_days.isdigit():
            raise ValueError("RELAY_HC_MIN_DAYS must be a whole number of days")
        cafile = os.environ.get("RELAY_HC_CA_FILE") or None
        if cafile is not None and not Path(cafile).is_file():
            raise ValueError(f"RELAY_HC_CA_FILE: no such file {cafile}")
        environments = FLEETS if args.environment == "all" else [args.environment]
        fleets = {env: load_fleet(env) for env in environments}
        requested = None
        if args.regions is not None:
            requested = set(args.regions.replace(",", " ").split())
            known = {relay["name"] for relays in fleets.values() for relay in relays}
            if not requested or requested - known:
                raise ValueError(
                    "--regions must select known relay short names in the selected environment(s)"
                )
            if any(
                not any(relay["name"] in requested for relay in relays)
                for relays in fleets.values()
            ):
                raise ValueError(
                    "--regions leaves an environment empty; select --environment explicitly"
                )
        result = check_fleets(fleets, timeout, requested, int(min_days), cafile)
    except (OSError, ValueError, OverflowError) as exc:
        print(f"relay-fleet-healthcheck: {exc}", file=sys.stderr)
        return 2
    if args.json:
        print(json.dumps(result))
    else:
        print(f"{'ENVIRONMENT':<12} {'RELAY':<8} {'TIER':<6} {'TARGET':<60} :{PORT}")
        for row in result["checks"]:
            print(
                f"{row['environment']:<12} {row.get('relay', '-'):<8} {row['tier']:<6} {row['target']:<60} {row['result']}"
            )
        print(
            "RESULT: all relays serve a trusted certificate on :33073 and all pool members answer — healthy."
            if result["healthy"]
            else "RESULT: FAIL — a relay listener, its certificate or a DNS pool is not healthy."
        )
    return 0 if result["healthy"] else 1


if __name__ == "__main__":
    sys.exit(main())
