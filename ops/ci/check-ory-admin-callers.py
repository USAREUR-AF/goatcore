#!/usr/bin/env python3
"""Every container caller of the Kratos or Hydra admin API joins the internal
ory-admin network and names the API by its alias there.

The admin APIs (Kratos 4434, Hydra 4445) authenticate no caller. Containers
reach them only as kratos-admin:4434 and hydra-admin:4445 on the Docker network
ory-admin (ops/compose/mgmt-host/docker-compose.ory.yml); the ory-admin-guard
role refuses the admin ports on every other bridge, mgmt included. So:

  1. A compose file, or a role with a compose template, does not name
     kratos:4434, hydra:4445, mgmt-host-kratos-1:4434 or mgmt-host-hydra-1:4445:
     those resolve on mgmt, where the port is refused.
  2. A compose file, or a role with a compose template (its defaults, vars and
     templates read together, since a URL in defaults reaches the container
     through an env template), that names kratos-admin:4434 or
     hydra-admin:4445 declares `ory-admin` as an external network named
     ory-admin and puts a service on it.
  3. A shell script that names kratos-admin:4434 or hydra-admin:4445 runs its
     container with `--network ory-admin`, or dials from inside selfservice-ui
     (`docker exec selfservice-ui`, a container the Ory overlay puts on
     ory-admin); one that runs a container with
     `docker run --network` names none of the mgmt names in rule 1.
  4. Group and host variables (ops/ansible/group_vars, host_vars) name none of
     the mgmt names in rule 1.

Comment lines are not read. A compose file or script that runs its own Kratos
or Hydra (names an oryd/kratos or oryd/hydra image: a test fixture, or the Ory
overlay itself, which tests/test_ory_admin_network.py checks) is skipped. So is
a script that creates its own Docker network and starts a container on it with
the network alias kratos or hydra (ops/ory-fips/tests/probe.sh, which takes the
images as arguments): the names it dials resolve on that network, not on mgmt.

    python3 ops/ci/check-ory-admin-callers.py            # the repository
    python3 ops/ci/check-ory-admin-callers.py --root DIR
"""

import argparse
import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SKIP_DIRS = {".git", "target", "node_modules", "vendor"}

OLD = re.compile(r"(?<![\w.-])(?:kratos|mgmt-host-kratos-1):4434(?!\d)"
                 r"|(?<![\w.-])(?:hydra|mgmt-host-hydra-1):4445(?!\d)")
ALIAS = re.compile(r"(?<![\w.-])(?:kratos-admin:4434|hydra-admin:4445)(?!\d)")
OWN_ORY = re.compile(r"oryd/(?:kratos|hydra)[:@]")
OWN_NET = re.compile(r"docker network create\b")
OWN_ALIAS = re.compile(r"--network-alias[ =][\"']?(?:kratos|hydra)[\"']?(?![\w-])")
DOCKER_RUN_NET = re.compile(r"docker run\b[^\n]*--network")
DECLARED = re.compile(r"(?m)^  ory-admin:[ \t]*\n((?:    .*\n?)+)")
JOINED = re.compile(r"(?m)^\s+-\s+[\"']?ory-admin[\"']?\s*$|^      ory-admin:\s*$")
NETWORK_FLAG = re.compile(r"--network[ =][\"']?ory-admin[\"']?(?![\w-])")
EXEC_ON_ORY_ADMIN = re.compile(r"docker exec\s+(?:-\S+\s+)*selfservice-ui(?![\w-])")


def code(text: str) -> str:
    """The text without comment lines (YAML/shell `#`, Jinja `{#`)."""
    return "\n".join(l for l in text.splitlines()
                     if not l.lstrip().startswith(("#", "{#")))


def is_compose(p: Path) -> bool:
    n = p.name
    return "compose" in n and (n.endswith((".yml", ".yaml", ".yml.j2", ".yaml.j2")))


def joins(text: str) -> bool:
    m = DECLARED.search(text)
    if not m:
        return False
    body = m.group(1)
    return ("external: true" in body and re.search(r"name:\s*[\"']?ory-admin[\"']?\s*$", body, re.M)
            is not None and JOINED.search(text) is not None)


def walk(root: Path):
    for p in sorted(root.rglob("*")):
        if p.is_file() and not (set(p.relative_to(root).parts) & SKIP_DIRS):
            yield p


def check(root: Path) -> list:
    bad = []
    roles = root / "ops" / "ansible" / "roles"
    for p in walk(root / "ops"):
        rel = p.relative_to(root).as_posix()
        in_role_templates = roles in p.parents and p.parent.name == "templates"
        if is_compose(p) and not in_role_templates:
            text = p.read_text(encoding="utf-8", errors="replace")
            if OWN_ORY.search(text):
                continue
            body = code(text)
            for m in sorted(set(OLD.findall(body))):
                bad.append(f"{rel}: names {m}, which is refused on mgmt; use kratos-admin:4434 / "
                           "hydra-admin:4445 on the ory-admin network")
            if ALIAS.search(body) and not joins(text):
                bad.append(f"{rel}: names an Ory admin alias but does not declare ory-admin "
                           "(external: true, name: ory-admin) and put a service on it")
        elif p.suffix in (".sh", ".bash"):
            text = p.read_text(encoding="utf-8", errors="replace")
            if OWN_ORY.search(text):
                continue
            if OWN_NET.search(code(text)) and OWN_ALIAS.search(code(text)):
                continue
            body = code(text)
            if ALIAS.search(body) and not (NETWORK_FLAG.search(body) or EXEC_ON_ORY_ADMIN.search(body)):
                bad.append(f"{rel}: names an Ory admin alias but runs no container with "
                           "--network ory-admin and does not dial from selfservice-ui")
            if DOCKER_RUN_NET.search(body):
                for m in sorted(set(OLD.findall(body))):
                    bad.append(f"{rel}: names {m}, which is refused on mgmt; use kratos-admin:4434 / "
                               "hydra-admin:4445 with --network ory-admin")
        elif (p.suffix in (".yml", ".yaml") and {"group_vars", "host_vars"} & set(p.parts)):
            body = code(p.read_text(encoding="utf-8", errors="replace"))
            for m in sorted(set(OLD.findall(body))):
                bad.append(f"{rel}: names {m}, which is refused on mgmt; use kratos-admin:4434 / "
                           "hydra-admin:4445 on the ory-admin network")
    if roles.is_dir():
        for role in sorted(d for d in roles.iterdir() if d.is_dir()):
            composes = [t for t in (role / "templates").glob("*") if t.is_file() and is_compose(t)]
            if not composes:
                continue
            files = [f for sub in ("defaults", "vars", "templates") for f in sorted((role / sub).rglob("*"))
                     if f.is_file()]
            texts = {f: f.read_text(encoding="utf-8", errors="replace") for f in files}
            if any(OWN_ORY.search(t) for f, t in texts.items() if f in composes):
                continue
            rel = role.relative_to(root).as_posix()
            for f, t in texts.items():
                for m in sorted(set(OLD.findall(code(t)))):
                    bad.append(f"{f.relative_to(root).as_posix()}: names {m}, which is refused on mgmt; "
                               "use kratos-admin:4434 / hydra-admin:4445 on the ory-admin network")
            # A non-compose template counts only when a compose template names the file it renders
            # (an env_file, a mounted config); one a script or a unit reads is the script's case above.
            served = [f for f in texts if f in composes or "templates" not in f.relative_to(role).parts
                      or any(f.name.removesuffix(".j2") in texts[c] for c in composes)]
            if any(ALIAS.search(code(texts[f])) for f in served) and not any(joins(texts[c]) for c in composes):
                bad.append(f"{rel}: names an Ory admin alias but no compose template of the role declares "
                           "ory-admin (external: true, name: ory-admin) and puts a service on it")
    return bad


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", type=Path, default=REPO)
    a = ap.parse_args()
    bad = check(a.root)
    for b in bad:
        print("check-ory-admin-callers: " + b, file=sys.stderr)
    if bad:
        return 1
    print("check-ory-admin-callers: every compose file, role and script that names an Ory admin API "
          "reaches it on ory-admin")
    return 0


if __name__ == "__main__":
    sys.exit(main())
