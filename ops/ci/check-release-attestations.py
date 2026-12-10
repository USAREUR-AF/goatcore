#!/usr/bin/env python3
"""Every artifact a goatcore workflow publishes carries provenance and an SBOM.

ADR 1318 decision 1, as docs/design/sbom-and-provenance.md section 6 states the
check. For every workflow under .github/workflows/ this refuses:

  - a workflow that attaches files to a GitHub release (softprops/action-gh-release
    with `files`, `gh release upload`, or `gh release create` given files) without
    an actions/attest-build-provenance step and an SBOM step (actions/attest with
    `sbom-path`, or the composite action .github/actions/attest-asset-sbom).
    Creating a release page with no files attaches nothing and is not refused;
  - a workflow that pushes a ghcr.io image without the composite action
    .github/actions/attest-image, which attests provenance and one SBOM per
    platform. A job that calls _image-build.yml is covered through it;
  - a registry-bound image build that leaves BuildKit's attestations on: a
    docker/build-push-action step that may push (a `push` other than false, or
    `outputs` naming a registry or push=true) without `provenance: false`, or with
    `sbom: true`; and a `docker buildx build` run that pushes without
    `--provenance=false`. A build that exports to the local image store or a file
    (`load: true`, `outputs: type=docker,...`) puts no attestation in a registry
    index, so it is not refused, even when that image is pushed later;
  - a row of ops/pins/fleet-pins.yaml with `image_workflow: null` whose ghcr.io
    image a goatcore workflow pushes: the row must name that workflow.

peering-fixtures.yml and ansible-collections.yml push CI fixture images only this
repository's own jobs pull, which no release ships and no goatnet runs: they are
outside ADR 1318 (design section 1) and not checked.

The granularity is the workflow: whether each asset a workflow names has its own
attestation is checked when the workflow runs, by its gh attestation verify step.

    check-release-attestations.py [--repo DIR]
"""
import argparse
import re
import sys
from pathlib import Path

import yaml

REPO = Path(__file__).resolve().parents[2]
WORKFLOWS = ".github/workflows"
PINS = "ops/pins/fleet-pins.yaml"
IMAGE_BUILD = "_image-build.yml"
OUTSIDE = {
    "peering-fixtures.yml": "CI fixture images (ADR 1318 decision 1, design section 1)",
    "ansible-collections.yml": "CI fixture images (ADR 1318 decision 1, design section 1)",
}

GH_RELEASE = "softprops/action-gh-release@"
PROVENANCE = "actions/attest-build-provenance@"
ATTEST = "actions/attest@"
ASSET_SBOM = "./.github/actions/attest-asset-sbom"
ATTEST_IMAGE = "./.github/actions/attest-image"
BUILD_PUSH = "docker/build-push-action@"

# ghcr.io/<org>/<name>; a pin writes the org as {{ ghcr_org }}.
GHCR_NAME = re.compile(r"ghcr\.io/(?:\{\{[^}]*\}\}|[^/\s\"']+)/([a-z0-9](?:[a-z0-9._-]*[a-z0-9])?)")
SHELL_PUSH = re.compile(
    r"\bdocker\s+push\b|\bdocker\s+buildx\s+imagetools\s+create\b|\bcrane\s+(push|copy)\b"
    r"|\boras\s+push\b|\bskopeo\s+copy\b"
)
# gh release create flags that take a value; anything else positional after the
# tag is a file to attach.
GH_CREATE_VALUE_FLAGS = {
    "-t", "--title", "-n", "--notes", "-F", "--notes-file", "--target", "-R", "--repo",
    "--discussion-category", "--notes-start-tag",
}


def load_yaml(text):
    return yaml.safe_load(text) or {}


def jobs_of(workflow):
    jobs = workflow.get("jobs") or {}
    return jobs if isinstance(jobs, dict) else {}


def steps_of(workflow):
    for job in jobs_of(workflow).values():
        for step in (job or {}).get("steps") or []:
            if isinstance(step, dict):
                yield step


def uses(step, prefix):
    return str(step.get("uses", "")).startswith(prefix)


def joined_lines(script):
    """A shell script with backslash continuations joined, one command per line."""
    return re.sub(r"\\\n\s*", " ", script).splitlines()


def gh_release_files(line):
    """True when a `gh release upload`, or a `gh release create` given files, is on the line."""
    if re.search(r"\bgh\s+release\s+upload\b", line):
        return True
    m = re.search(r"\bgh\s+release\s+create\b(.*)", line)
    if not m:
        return False
    words = re.findall(r"\"[^\"]*\"|'[^']*'|\S+", m.group(1))
    positional, skip = [], False
    for w in words:
        if w in ("|", "||", "&&", ";", ">", ">>") or w.startswith("#"):
            break
        if skip:
            skip = False
            continue
        if w.startswith("-"):
            skip = w in GH_CREATE_VALUE_FLAGS
            continue
        positional.append(w)
    return len(positional) > 1


def attaches_release_files(step):
    if uses(step, GH_RELEASE):
        return bool((step.get("with") or {}).get("files"))
    return any(gh_release_files(line) for line in joined_lines(str(step.get("run", ""))))


def falsy(value):
    return value is False or str(value).strip().lower() == "false"


def registry_bound(step):
    """A docker/build-push-action step that may push to a registry."""
    w = step.get("with") or {}
    push = w.get("push")
    return (push is not None and not falsy(push)) or bool(
        re.search(r"type=registry|push=true", str(w.get("outputs", "")))
    )


def build_push_problem(step):
    """Why a docker/build-push-action step leaves attestations on a registry index, or None."""
    if not registry_bound(step):
        return None
    w = step.get("with") or {}
    if not falsy(w.get("provenance", True)):
        return "may push without `provenance: false`"
    if "sbom" in w and not falsy(w["sbom"]):
        return "may push with `sbom` on"
    return None


def buildx_push_problems(step):
    for line in joined_lines(str(step.get("run", ""))):
        if not re.search(r"\bdocker\s+buildx\s+build\b", line):
            continue
        if re.search(r"--push\b|type=registry|push=true", line) and "--provenance=false" not in line:
            yield "`docker buildx build` pushes without `--provenance=false`"


def pushes_ghcr_image(text, workflow):
    if "ghcr.io" not in text:
        return False
    for step in steps_of(workflow):
        if uses(step, BUILD_PUSH) and registry_bound(step):
            return True
        run = str(step.get("run", ""))
        if SHELL_PUSH.search(run) or any(
            re.search(r"\bdocker\s+buildx\s+build\b.*(--push\b|type=registry|push=true)", line)
            for line in joined_lines(run)
        ):
            return True
    return False


def pushed_image_names(text, workflow):
    names = set()
    for job in jobs_of(workflow).values():
        if str((job or {}).get("uses", "")).endswith("/" + IMAGE_BUILD):
            image = ((job or {}).get("with") or {}).get("image_name")
            if image:
                names.add(str(image))
    if pushes_ghcr_image(text, workflow):
        # A workflow-level env value (IMAGE_NAME: zenoh-pqc) used as ${IMAGE_NAME}
        # or ${{ env.IMAGE_NAME }} in the image reference.
        for key, value in (workflow.get("env") or {}).items():
            for ref in ("${{ env.%s }}" % key, "${%s}" % key, "$%s" % key):
                text = text.replace(ref, str(value))
        names.update(GHCR_NAME.findall(text))
    return names


def workflow_problems(name, text):
    """Problems of one workflow file, and the ghcr.io image names it pushes."""
    if name in OUTSIDE:
        return [], set()
    workflow = load_yaml(text)
    steps = list(steps_of(workflow))
    problems = []

    if any(attaches_release_files(s) for s in steps):
        if not any(uses(s, PROVENANCE) for s in steps):
            problems.append(f"{name}: attaches release files without an actions/attest-build-provenance step")
        if not any(
            uses(s, ASSET_SBOM) or (uses(s, ATTEST) and (s.get("with") or {}).get("sbom-path")) for s in steps
        ):
            problems.append(
                f"{name}: attaches release files without an SBOM step (attest-asset-sbom, or actions/attest with sbom-path)"
            )

    if pushes_ghcr_image(text, workflow) and not any(uses(s, ATTEST_IMAGE) for s in steps):
        problems.append(f"{name}: pushes a ghcr.io image without the attest-image action")

    for s in steps:
        label = s.get("name") or s.get("uses") or "a step"
        if uses(s, BUILD_PUSH):
            why = build_push_problem(s)
            if why:
                problems.append(f"{name}: '{label}' {why} (BuildKit attestations on)")
        for why in buildx_push_problems(s):
            problems.append(f"{name}: '{label}' {why} (BuildKit attestations on)")

    return problems, pushed_image_names(text, workflow)


def pin_problems(pins, pushed):
    problems = []
    rows = pins.get("components", pins) if isinstance(pins, dict) else {}
    for key, row in rows.items():
        if not isinstance(row, dict) or "image_workflow" not in row or row["image_workflow"] is not None:
            continue
        m = GHCR_NAME.search(str(row.get("fleet") or ""))
        if m and m.group(1) in pushed:
            problems.append(
                f"{PINS}: {key} has image_workflow: null, but {', '.join(sorted(pushed[m.group(1)]))} "
                f"pushes ghcr.io/…/{m.group(1)}: name that workflow"
            )
    return problems


def problems(workflows, pins):
    """workflows: {file name: text}; pins: the parsed fleet-pins.yaml."""
    found, pushed = [], {}
    for name in sorted(workflows):
        p, names = workflow_problems(name, workflows[name])
        found += p
        for n in names:
            pushed.setdefault(n, set()).add(name)
    return found + pin_problems(pins, pushed)


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--repo", type=Path, default=REPO)
    args = ap.parse_args(argv)
    wdir = args.repo / WORKFLOWS
    workflows = {p.name: p.read_text() for p in sorted(wdir.glob("*.y*ml"))}
    pins = load_yaml((args.repo / PINS).read_text())
    found = problems(workflows, pins)
    for p in found:
        print(f"::error::{p}")
    if found:
        print(f"check-release-attestations: {len(found)} problem(s); see docs/design/sbom-and-provenance.md section 6")
        return 1
    print(f"check-release-attestations: {len(workflows)} workflows, {len(OUTSIDE)} outside ADR 1318: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
