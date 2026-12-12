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

An attest, attest-image or gh attestation verify step counts only when nothing can
switch it off or let it fail without failing its job: no step if:, and no
continue-on-error on the step or its job other than a literal false. A step that
does not count is named, and the workflow is refused.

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
    for _, step in job_steps_of(workflow):
        yield step


def job_steps_of(workflow):
    """Each step with the job it runs in."""
    for job in jobs_of(workflow).values():
        for step in (job or {}).get("steps") or []:
            if isinstance(step, dict):
                yield job or {}, step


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


REPRODUCE = "./.github/workflows/_reproduce-binary.yml"
SPDX = "https://spdx.dev/Document/v2.3"
# Release workflows whose rebuild-and-compare (ADR 1316) is designed, not built, each
# with its row in docs/design/reproducible-builds-checked.md section 5. They must still
# attest and verify before they publish; the reproduce step is required of them once
# the row is built, and the entry is removed in that change (a test holds every entry
# to a row still marked Designed).
REPRODUCE_DESIGNED = {
    "wg-cp0-release.yml": "2",
    "goat-pod-api-release.yml": "2",
    "grant-crypto-sdk-release.yml": "3",
    "snitch.yml": "7",
}


def needs_of(job):
    n = (job or {}).get("needs") or []
    return [n] if isinstance(n, str) else list(n)


def requires(job, dep):
    """True when `job` runs only if `dep` succeeded: GitHub's default for a need,
    unless the job's if: overrides it (always(), !cancelled(), failure()) without
    naming needs.<dep>.result == 'success'."""
    cond = str((job or {}).get("if", ""))
    if not re.search(r"always\(\)|cancelled\(\)|failure\(\)", cond):
        return True
    return bool(re.search(r"needs\.%s\.result\s*==\s*'success'" % re.escape(dep), cond))


def required_ancestors(jobs, name):
    """The jobs `name` cannot run without, through needs it requires to succeed."""
    seen, todo = set(), [name]
    while todo:
        j = todo.pop()
        for dep in needs_of(jobs.get(j)):
            if dep in jobs and dep not in seen and requires(jobs.get(j), dep):
                seen.add(dep)
                todo.append(dep)
    return seen


def unconditional(step, job):
    """An attest or verify step counts only when nothing can switch it off or let it
    fail unnoticed: no step if:, no continue-on-error on the step or its job (any
    value but a literal false, since an expression may be true), and
    attest-asset-sbom's attest input left at its default or literally true."""
    return why_conditional(step, job) is None


def why_conditional(step, job):
    """Why an attest or verify step does not count, or None when it does."""
    if "if" in step:
        return "an if:"
    if "continue-on-error" in step and not falsy(step["continue-on-error"]):
        return "continue-on-error on the step"
    if "continue-on-error" in (job or {}) and not falsy(job["continue-on-error"]):
        return "continue-on-error on its job"
    if uses(step, ASSET_SBOM):
        a = (step.get("with") or {}).get("attest", True)
        if not (a is True or str(a).strip().lower() == "true"):
            return "an attest input that is not literally true"
    return None


def verify_kinds(step):
    """For a step running gh attestation verify with --signer-workflow and
    --source-ref on every call: which predicates it checks ('provenance', 'sbom')."""
    run = str(step.get("run", ""))
    calls = [l for l in joined_lines(run) if re.search(r"\bgh\s+attestation\s+verify\b", l)]
    if not calls or not all("--signer-workflow" in c and "--source-ref" in c for c in calls):
        return set()
    kinds = set()
    if any(SPDX not in c for c in calls):
        kinds.add("provenance")
    if SPDX in run:
        kinds.add("sbom")
    return kinds


def publish_order_problems(name, workflow):
    """Per job that attaches release files: reproduce -> attest -> verify -> publish,
    each in a job the publishing job requires, or earlier in its own steps."""
    jobs = jobs_of(workflow)
    out = []
    for pname, pjob in jobs.items():
        steps = [s for s in (pjob or {}).get("steps") or [] if isinstance(s, dict)]
        at = next((i for i, s in enumerate(steps) if attaches_release_files(s)), None)
        if at is None:
            continue
        before = {a: [s for s in (jobs[a] or {}).get("steps") or [] if isinstance(s, dict)]
                  for a in required_ancestors(jobs, pname)}
        before[pname] = steps[:at]
        where = f"{name}: job '{pname}' publishes"
        if name not in REPRODUCE_DESIGNED and not any(
            str((jobs.get(a) or {}).get("uses", "")) == REPRODUCE for a in before if a != pname
        ):
            out.append(f"{where} with no reproduce job ({REPRODUCE}) it requires before it")
        att = {"provenance": None, "sbom": None}
        dead = []
        for jn, js in before.items():
            for i, s in enumerate(js):
                label = s.get("name") or s.get("uses") or "a step"
                if verify_kinds(s):
                    why = why_conditional(s, jobs.get(jn))
                    if why:
                        dead.append(f"{where} after a conditional gh attestation verify in '{jn}' "
                                    f"('{label}': {why}), which counts as none")
                    continue
                kind = "provenance" if uses(s, PROVENANCE) else (
                    "sbom" if uses(s, ASSET_SBOM) or (uses(s, ATTEST) and (s.get("with") or {}).get("sbom-path")) else None)
                if not kind or (uses(s, ASSET_SBOM) and falsy((s.get("with") or {}).get("attest", True))):
                    continue  # attest: false is the SBOM check alone, not an attestation
                why = why_conditional(s, jobs.get(jn))
                if why is None:
                    att[kind] = att[kind] or (jn, i)
                else:
                    dead.append(f"{where} after a conditional {kind} attestation in '{jn}' "
                                f"('{label}': {why}), which counts as none")
        out += dead
        for kind, spot in att.items():
            if spot is None:
                out.append(f"{where} with no unconditional {kind} attestation before it")
        def after(spot, jn, i):
            aj, ai = spot
            return (jn == aj and i > ai) or (jn != aj and aj in required_ancestors(jobs, jn))
        for kind, spot in att.items():
            if spot is None:
                continue
            if not any(kind in verify_kinds(s) and unconditional(s, jobs.get(jn)) and after(spot, jn, i)
                       for jn, js in before.items() for i, s in enumerate(js)):
                out.append(f"{where} with no gh attestation verify of its {kind} attestation "
                           "(with --signer-workflow and --source-ref) between attesting and publishing")
    return out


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

    problems += publish_order_problems(name, workflow)

    if pushes_ghcr_image(text, workflow):
        images = [(j, s) for j, s in job_steps_of(workflow) if uses(s, ATTEST_IMAGE)]
        if not images:
            problems.append(f"{name}: pushes a ghcr.io image without the attest-image action")
        for j, s in images:
            why = why_conditional(s, j)
            if why:
                problems.append(f"{name}: pushes a ghcr.io image after a conditional attest-image step "
                                f"('{s.get('name') or s.get('uses')}': {why}), which counts as none")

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
