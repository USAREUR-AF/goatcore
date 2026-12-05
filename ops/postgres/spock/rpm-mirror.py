#!/usr/bin/env python3
"""rpm-mirror.py: the RPM files the postgres-spock image installs from outside
package sources, pinned in build/rpms.lock and kept in a mirror image in GHCR,
so a build whose upstream source is down installs the same files from there.

  rpm-mirror.py inventory <image> [--platform linux/amd64|linux/arm64]
      Prints, as lock rows without url or sha256, every package <image> has
      that the Dockerfile's base does not have at the same build: what the
      image's own RUN steps installed, with each package's RPM header SHA-256
      and payload digest, read from the image's rpm database.
  rpm-mirror.py locate [--lock <path>]
      Fills each row's upstream url (PGDG, Rocky, pgEdge) where it is empty,
      by asking dnf in the base image where that exact package is.
  rpm-mirror.py fetch <dir> [--lock <path>]
      Downloads every row's file from its url into <dir>/<arch>/, checks its
      header SHA-256 and payload digest against the row, and fills in or checks
      its sha256. A file that cannot be fetched or does not match fails, naming
      it. With --lock it rewrites the lock with the sha256 values it found.
  rpm-mirror.py image <dir> <ref> [--push]
      Builds the mirror image from <dir>: FROM scratch, one variant per
      architecture holding that architecture's files and the noarch ones at /.
      Prints digest=<sha256:...>.
  rpm-mirror.py pin <ref>@sha256:<digest>
      Points the Dockerfile's RPM_MIRROR at a published mirror image.
  rpm-mirror.py check
      Offline: every row is complete (url and sha256 set), and the lock holds
      the exact versions the Dockerfile pins (pgBackRest, pgdg-libssh2, the
      pgEdge contrib, every Rocky same-release fix), for both architectures.

Lock rows (tab-separated): step arch file sha256 sha256header payloaddigest url.
step is the Dockerfile RUN the package belongs to (pgbackrest, contrib,
os-fixes); arch is the build's rpm arch (x86_64 or aarch64); a noarch package
has a row for each.
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
LOCK = HERE / "build/rpms.lock"
DOCKERFILE = HERE / "Dockerfile"
ARCHES = {"linux/amd64": "x86_64", "linux/arm64": "aarch64"}
COLUMNS = ["step", "arch", "file", "sha256", "sha256header", "payloaddigest", "url"]
QF = r"%{NAME}\t%{EPOCHNUM}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\t%{SHA256HEADER}\t%{PAYLOADDIGEST}\n"


def die(msg):
    print(f"rpm-mirror: {msg}", file=sys.stderr)
    sys.exit(1)


def run(*cmd, **kw):
    return subprocess.run(cmd, check=True, text=True, capture_output=True, **kw).stdout


def dockerfile_arg(name):
    m = re.search(rf"^ARG {name}=(\S+)$", DOCKERFILE.read_text(), re.M)
    if not m:
        die(f"the Dockerfile sets no ARG {name}")
    return m.group(1)


def base_image():
    m = re.search(r"^FROM (ghcr\.io/pgedge/\S+@sha256:[0-9a-f]{64})$", DOCKERFILE.read_text(), re.M)
    if not m:
        die("the Dockerfile has no pgEdge base pinned by digest")
    return m.group(1)


def os_fixes():
    """The Rocky same-release fixes the Dockerfile's os-fixes RUN names."""
    text = DOCKERFILE.read_text()
    m = re.search(r"set -- \\\n(.*?)\n \&\& mark=", text, re.S)
    if not m:
        die("the Dockerfile's os-fixes list (set -- ...) was not found")
    return [w.strip(" \\") for w in m.group(1).split() if w.strip(" \\")]


def nevra_file(name, epoch, version, release, arch):
    return f"{name}-{version}-{release}.{arch}.rpm"


def step_of(name, version, release):
    # pgedge-libpq5 provides the postgresql-libs pgbackrest requires, and the
    # pgbackrest step installs it (the pgEdge repository has priority 1).
    if name in ("pgbackrest", "pgdg-libssh2", "pgedge-libpq5"):
        return "pgbackrest"
    if f"{name}-{version}-{release}" in {re.sub(r"-\d+:", "-", f) for f in os_fixes()}:
        return "os-fixes"
    return "contrib"


def read_lock(path=LOCK):
    rows = []
    for line in Path(path).read_text().splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        f = line.split("\t")
        if len(f) != len(COLUMNS):
            die(f"{path}: a row has {len(f)} fields, not {len(COLUMNS)}: {line}")
        rows.append(dict(zip(COLUMNS, f)))
    return rows


def write_lock(rows, path=LOCK):
    head = [h for h in Path(path).read_text().splitlines() if h.startswith("#")] if Path(path).exists() else []
    rows = sorted(rows, key=lambda r: (r["step"], r["arch"], r["file"]))
    body = ["\t".join(r[c] for c in COLUMNS) for r in rows]
    Path(path).write_text("\n".join(head + body) + "\n")


def rpmdb(image, platform):
    """Rows of the rpm database inside <image> for <platform>, read by the base
    image's rpm on amd64 (the database is arch-independent), no emulation."""
    with tempfile.TemporaryDirectory() as t:
        cid = run("docker", "create", "--platform", platform, image, "true").strip()
        try:
            run("docker", "cp", f"{cid}:/var/lib/rpm", f"{t}/rpm")
        finally:
            run("docker", "rm", cid)
        out = run("docker", "run", "--rm", "--platform", "linux/amd64", "--user", "root", "-v", f"{t}:/db",
                  "--entrypoint", "rpm", base_image(), "--dbpath", "/db/rpm", "-qa", "--qf", QF)
    return {tuple(r.split("\t")) for r in out.splitlines() if r and not r.startswith("gpg-pubkey")}


def cmd_inventory(a):
    arch = ARCHES[a.platform]
    added = rpmdb(a.image, a.platform) - rpmdb(base_image(), a.platform)
    for name, epoch, version, release, rarch, hdr, payload in sorted(added):
        if name.startswith("gpg-pubkey"):
            continue
        print("\t".join([step_of(name, version, release), arch, nevra_file(name, epoch, version, release, rarch),
                         "", hdr, payload, ""]))


def repos(arch):
    """The upstream repositories a row's url is looked up in, by name; the
    names differ from the base image's own repository ids, which dnf refuses
    to see twice."""
    rel = dockerfile_arg("ROCKY_RELEASE")
    live = "9.9"
    return {
        f"up-rocky-{live}-baseos": f"https://dl.rockylinux.org/pub/rocky/{live}/BaseOS/{arch}/os/",
        f"up-rocky-{live}-appstream": f"https://dl.rockylinux.org/pub/rocky/{live}/AppStream/{arch}/os/",
        f"up-rocky-vault-{rel}-baseos": f"https://dl.rockylinux.org/vault/rocky/{rel}/BaseOS/{arch}/os/",
        f"up-rocky-vault-{rel}-appstream": f"https://dl.rockylinux.org/vault/rocky/{rel}/AppStream/{arch}/os/",
        "up-pgdg-common": f"https://download.postgresql.org/pub/repos/yum/common/redhat/rhel-9-{arch}/",
        "up-pgedge": f"https://dnf.pgedge.com/release/9/RPMS/{arch}/",
        "up-pgedge-noarch": "https://dnf.pgedge.com/release/9/RPMS/noarch/",
    }


def cmd_locate(a):
    rows = read_lock(a.lock)
    for arch in sorted({r["arch"] for r in rows if not r["url"]}):
        want = [r for r in rows if r["arch"] == arch and not r["url"]]
        # repoquery, not download --url: it prints what it finds and goes on
        # past a package no answering repository has.
        args = ["dnf", "repoquery", "--location", f"--forcearch={arch}", "--disablerepo=*", "--setopt=*.countme=0",
                "--setopt=skip_if_unavailable=True", "--setopt=timeout=30", "--setopt=retries=2"]
        for name, url in repos(arch).items():
            args.append(f"--repofrompath={name},{url}")
        args += [r["file"][: -len(".rpm")] for r in want]
        p = subprocess.run(["docker", "run", "--rm", "--platform", "linux/amd64", "--user", "root",
                            "--entrypoint", args[0], base_image(), *args[1:]], text=True, capture_output=True)
        urls = {u.rsplit("/", 1)[1]: u for u in p.stdout.split() if u.startswith("https://") and u.endswith(".rpm")}
        for r in want:
            r["url"] = urls.get(r["file"], "")
            if not r["url"]:
                print(f"rpm-mirror: {arch} {r['file']}: no upstream answered for it", file=sys.stderr)
    write_lock(rows, a.lock)
    missing = [r for r in rows if not r["url"]]
    if missing:
        die(f"{len(missing)} rows have no url")


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def cmd_fetch(a):
    rows = read_lock(a.lock)
    out = Path(a.dir)
    bad = []
    for r in rows:
        d = out / r["arch"]
        d.mkdir(parents=True, exist_ok=True)
        dest = d / r["file"]
        if not r["url"]:
            bad.append(f"{r['arch']} {r['file']}: no url")
            continue
        if not dest.exists():
            try:
                req = urllib.request.Request(r["url"], headers={"User-Agent": "rpm-mirror"})
                with urllib.request.urlopen(req, timeout=60) as resp, open(f"{dest}.part", "wb") as f:
                    shutil.copyfileobj(resp, f)
                os.replace(f"{dest}.part", dest)
            except OSError as e:
                bad.append(f"{r['arch']} {r['file']}: {r['url']}: {e}")
                continue
        got = sha256(dest)
        if r["sha256"] and r["sha256"] != got:
            bad.append(f"{r['arch']} {r['file']}: sha256 {got}, the lock pins {r['sha256']}")
            dest.unlink()
            continue
        r["sha256"] = got
    # Header SHA-256 and payload digest, read by the base image's rpm: the file
    # is the exact package the published image has installed.
    have = [r for r in rows if (out / r["arch"] / r["file"]).exists()]
    if have:
        qf = r"%{SHA256HEADER}\t%{PAYLOADDIGEST}\n"
        files = [f"/m/{r['arch']}/{r['file']}" for r in have]
        res = run("docker", "run", "--rm", "--platform", "linux/amd64", "-v", f"{out.resolve()}:/m:ro",
                  "--entrypoint", "rpm", base_image(), "-qp", "--nosignature", "--nodigest", "--qf", qf, *files)
        for r, line in zip(have, res.splitlines()):
            hdr, payload = line.split("\t")
            if (hdr, payload) != (r["sha256header"], r["payloaddigest"]):
                bad.append(f"{r['arch']} {r['file']}: header/payload {hdr}/{payload}, the lock pins "
                           f"{r['sha256header']}/{r['payloaddigest']}")
    if a.write:
        write_lock(rows, a.lock)
    if bad:
        die("not mirrored:\n  " + "\n  ".join(bad))
    print(f"rpm-mirror: {len(rows)} files in {out}, each matching the lock", file=sys.stderr)


MIRROR_DOCKERFILE = """FROM scratch
ARG TARGETARCH
COPY ${TARGETARCH}/ /
"""


def cmd_image(a):
    src = Path(a.dir)
    with tempfile.TemporaryDirectory() as t:
        t = Path(t)
        for platform, arch in ARCHES.items():
            d = t / platform.split("/")[1]
            d.mkdir()
            for f in sorted((src / arch).glob("*.rpm")):
                shutil.copy2(f, d / f.name)
                os.utime(d / f.name, (0, 0))
        (t / "Dockerfile").write_text(MIRROR_DOCKERFILE)
        out = "type=registry" if a.push else f"type=oci,dest={t}/mirror.tar"
        meta = t / "meta.json"
        run("docker", "buildx", "build", "--platform", ",".join(ARCHES), "--provenance=false", "--sbom=false",
            "--build-arg", "SOURCE_DATE_EPOCH=0", "--output", f"{out},name={a.ref},rewrite-timestamp=true",
            "--metadata-file", str(meta), str(t), env=dict(os.environ, SOURCE_DATE_EPOCH="0"))
        digest = json.loads(meta.read_text())["containerimage.digest"]
    print(f"digest={digest}")


def cmd_pin(a):
    if not re.fullmatch(r"[a-z0-9./_-]+@sha256:[0-9a-f]{64}", a.ref):
        die("pin takes an image by digest: <ref>@sha256:<digest>")
    text = DOCKERFILE.read_text()
    new, n = re.subn(r"^ARG RPM_MIRROR=\S+$", f"ARG RPM_MIRROR={a.ref}", text, flags=re.M)
    if n != 1:
        die("the Dockerfile has no single ARG RPM_MIRROR line")
    DOCKERFILE.write_text(new)
    print(f"ARG RPM_MIRROR={a.ref}")


def cmd_check(a):
    rows = read_lock(a.lock)
    fails = []
    for r in rows:
        for c in COLUMNS:
            if not r[c]:
                fails.append(f"{r['arch']} {r['file']}: no {c}")
        if r["sha256"] and not re.fullmatch(r"[0-9a-f]{64}", r["sha256"]):
            fails.append(f"{r['arch']} {r['file']}: sha256 is not 64 hex digits")
    want = {
        "pgbackrest": [f"pgbackrest-{dockerfile_arg('PGBACKREST_VERSION')}-1PGDG.{dockerfile_arg('PGBACKREST_RHEL_SUFFIX')}.{{arch}}.rpm",
                       f"pgdg-libssh2-{dockerfile_arg('PGDG_LIBSSH2_VERSION')}-1PGDG.{dockerfile_arg('PGBACKREST_RHEL_SUFFIX')}.{{arch}}.rpm"],
        "contrib": [f"pgedge-postgresql16-contrib-{dockerfile_arg('POSTGRES_CONTRIB_VERSION')}-{dockerfile_arg('PGEDGE_CONTRIB_RELEASE')}.{{arch}}.rpm"],
        "os-fixes": [],
    }
    for fix in os_fixes():
        nevr = re.sub(r"-\d+:", "-", fix)
        want["os-fixes"].append(nevr + ".{arch}.rpm|" + nevr + ".noarch.rpm")
    for arch in ARCHES.values():
        files = {(r["step"], r["file"]) for r in rows if r["arch"] == arch}
        for step, names in want.items():
            for n in names:
                if not any((step, alt.format(arch=arch)) in files for alt in n.split("|")):
                    fails.append(f"{arch}: the Dockerfile pins {n.split('|')[0].format(arch=arch)} ({step}); the lock has no row for it")
    if fails:
        die("build/rpms.lock does not cover the build:\n  " + "\n  ".join(fails))
    print(f"rpm-mirror: build/rpms.lock covers every pinned package, {len(rows)} rows")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("inventory")
    s.add_argument("image")
    s.add_argument("--platform", default="linux/amd64", choices=ARCHES)
    s = sub.add_parser("locate")
    s.add_argument("--lock", default=LOCK)
    s = sub.add_parser("fetch")
    s.add_argument("dir")
    s.add_argument("--lock", default=LOCK)
    s.add_argument("--write", action="store_true")
    s = sub.add_parser("image")
    s.add_argument("dir")
    s.add_argument("ref")
    s.add_argument("--push", action="store_true")
    s = sub.add_parser("pin")
    s.add_argument("ref")
    s = sub.add_parser("check")
    s.add_argument("--lock", default=LOCK)
    a = p.parse_args()
    {"inventory": cmd_inventory, "locate": cmd_locate, "fetch": cmd_fetch, "image": cmd_image, "pin": cmd_pin, "check": cmd_check}[a.cmd](a)


if __name__ == "__main__":
    main()
