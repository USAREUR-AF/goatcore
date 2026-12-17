#!/usr/bin/env python3
"""Every artifact a goatcore workflow publishes carries provenance and an SBOM.

ADR 1318 decision 1, as docs/design/sbom-and-provenance.md section 6 states the
check. For every workflow under .github/workflows/ this refuses:

  - a workflow that attaches files to a GitHub release (softprops/action-gh-release
    with `files`, `gh release upload`, or `gh release create` given files) without
    an actions/attest-build-provenance step and an SBOM step (actions/attest with
    `sbom-path`, or the composite action .github/actions/attest-asset-sbom).
    Creating a release page with no files attaches nothing and is not refused;
  - a workflow that pushes an image without the composite action
    .github/actions/attest-image, which attests provenance and one SBOM per
    platform. Every step that pushes an image is checked, whatever registry it
    names. A job that calls _image-build.yml is covered through it;
  - an image pushed on a run that is neither on main nor on a tag: a job that
    pushes has the job if: MAIN_OR_TAG (or MAIN_OR_TAG as one && term of it, with
    no top-level ||), or else every
    pushing step in it has that step if: or, for docker/build-push-action, that
    push: with outputs that do not push. The attest-image job needs every other
    push job, and its if: is absent, MAIN_OR_TAG, or
    `(MAIN_OR_TAG) && needs.<a job it needs>.outputs.<x> != ''`;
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

A gh attestation verify step is not judged from its shell text. It counts only
when ops/ci/release-verify-steps.txt (goat-owners) has its line: workflow, job
and step name, the attestations it proves, and a digest of the whole step with
the job's env, defaults, container, runs-on and continue-on-error and the
workflow's env and defaults. A verify step without its line is refused, and the
message prints the line to add once a reviewer has read the step's text for a
verify that cannot fail; a line that matches no step is refused. A publish step
in a verify step's job may not call a status function in its if:. An earlier
step in the same job can still change the environment through GITHUB_ENV or
GITHUB_PATH. A composite action under .github/actions that attaches release
files or pushes an image is refused. A job requires a need to succeed as requires() states: a status
function in its if: (any case) drops the requirement unless a top-level && term
restores it.

The granularity is the workflow: whether each asset a workflow names has its own
attestation is checked when the workflow runs, by its gh attestation verify step.

    check-release-attestations.py [--repo DIR]
"""
import argparse
import hashlib
import json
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


# Global flags, as `gh -R owner/repo release upload` and `gh release -R owner/repo upload`
# write them: a flag, then its value unless the value is the next command word.
FLAGS = r"(?:\s+-{1,2}[A-Za-z][\w-]*(?:=\S+|\s+(?!(?:release|upload|create)\b)[^\s-]\S*)?)*"
GH = r"\bgh" + FLAGS + r"\s+release" + FLAGS + r"\s+"


def gh_release_files(line):
    """True when a `gh release upload`, a `gh release create` given files, or a call
    to GitHub's upload host (uploads.github.com: `gh api`, curl) is on the line."""
    if re.search(GH + r"upload\b", line) or re.search(r"\buploads\.github\.com\b", line):
        return True
    m = re.search(GH + r"create\b(.*)", line)
    if not m:
        return False
    # A word is a run of quoted and unquoted parts, so --title="Release notes" is one.
    words = re.findall(r"(?:\"[^\"]*\"|'[^']*'|[^\s\"'])+", m.group(1))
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


def step_pushes(step):
    """A step that may push an image: a registry-bound docker/build-push-action, or
    a run with docker push, buildx imagetools create, crane, oras, skopeo, or a
    docker buildx build that pushes."""
    if uses(step, BUILD_PUSH) and registry_bound(step):
        return True
    run = str(step.get("run", ""))
    return bool(SHELL_PUSH.search(run)) or any(
        re.search(r"\bdocker\s+buildx\s+build\b.*(--push\b|type=registry|push=true)", line)
        for line in joined_lines(run)
    )


def pushes_image(workflow):
    """A workflow with a step that may push an image, to any registry."""
    return any(step_pushes(s) for s in steps_of(workflow))


def pushing_jobs(workflow):
    """The jobs with a step that may push an image, each with those steps."""
    out = {}
    for name, job in jobs_of(workflow).items():
        steps = [s for s in (job or {}).get("steps") or [] if isinstance(s, dict) and step_pushes(s)]
        if steps:
            out[name] = steps
    return out


# The condition that only a run on main or on a tag meets (G); a push job or step
# and an attest-image job are held to it.
MAIN_OR_TAG = "github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/tags/')"


def matching_paren(s, i):
    """The index of the parenthesis closing the one at s[i], or -1; quoted strings
    ('...', with '' for a quote) are skipped."""
    depth, quoted = 0, False
    for k in range(i, len(s)):
        ch = s[k]
        if ch == "'":
            quoted = not quoted
        elif quoted:
            continue
        elif ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
            if depth == 0:
                return k
    return -1


def top_level_or(s):
    depth, quoted = 0, False
    for k, ch in enumerate(s):
        if ch == "'":
            quoted = not quoted
        elif quoted:
            continue
        elif ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
        elif depth == 0 and s.startswith("||", k):
            return True
    return False


def normalised(cond):
    """An if: or push: value as an expression: ${{ }} removed, whitespace runs
    made one space, parentheses around the whole removed."""
    s = str(cond).strip()
    m = re.fullmatch(r"\$\{\{(.*)\}\}", s, re.S)
    if m:
        s = m.group(1)
    s = " ".join(s.split())
    while s.startswith("(") and matching_paren(s, 0) == len(s) - 1:
        s = s[1:-1].strip()
    return s


def and_terms(s):
    """A normalised condition with no top-level || as its top-level && terms, each
    normalised; a term that is itself such a condition is split in turn, so
    `a && (b && c)` gives a, b and c."""
    terms, depth, quoted, start = [], 0, False, 0
    for k, ch in enumerate(s):
        if ch == "'":
            quoted = not quoted
        elif quoted:
            continue
        elif ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
        elif depth == 0 and s.startswith("&&", k):
            terms.append(s[start:k])
            start = k + 2
    terms.append(s[start:])
    out = []
    for t in (normalised(t) for t in terms):
        if t != s and t and not top_level_or(t) and "&&" in t:
            out.extend(and_terms(t))
        else:
            out.append(t)
    return out


def after_main_or_tag(cond):
    """For a condition that is MAIN_OR_TAG, or that has MAIN_OR_TAG as one of its
    top-level && terms and no top-level ||: the other terms joined by && ('' for
    none). Otherwise None, and for a condition written as more than one ${{ }}
    expression. `(MAIN_OR_TAG) && <more>`, `<more> && (MAIN_OR_TAG)` and
    `github.event_name != 'pull_request' && (MAIN_OR_TAG)` all qualify."""
    s = normalised(cond)
    if "${{" in s or "}}" in s:
        return None
    if s == MAIN_OR_TAG:
        return ""
    if top_level_or(s):
        return None
    terms = and_terms(s)
    if MAIN_OR_TAG not in terms or "" in terms:
        return None
    terms.remove(MAIN_OR_TAG)
    return " && ".join(terms)


def main_or_tag_only(cond):
    return after_main_or_tag(cond) is not None


def why_step_ungated(step):
    """Why a pushing step can push on a run that is neither on main nor on a tag,
    or None: its if: holds it to MAIN_OR_TAG, or, for docker/build-push-action,
    its push: does and its outputs do not push."""
    if "if" in step and main_or_tag_only(step["if"]):
        return None
    if uses(step, BUILD_PUSH):
        w = step.get("with") or {}
        if re.search(r"type=registry|push=true", str(w.get("outputs", ""))):
            return "its outputs push and its if: is not the main-or-tag condition"
        if "push" in w and main_or_tag_only(w["push"]):
            return None
        return "neither its if: nor its push: is the main-or-tag condition"
    return "its if: is not the main-or-tag condition"


def image_gate_problems(name, workflow):
    """Who may push and when the push is attested:
      - every job with the attest-image action requires (needs, transitively, to
        succeed) every other job that pushes an image;
      - such a job's if: is absent, MAIN_OR_TAG, or
        `(MAIN_OR_TAG) && needs.<a job it requires>.outputs.<x> != ''`;
      - a job that pushes has the job if: MAIN_OR_TAG or MAIN_OR_TAG && ..., in any order,
        or else every pushing step in it is held to MAIN_OR_TAG (why_step_ungated)."""
    jobs = jobs_of(workflow)
    pushers = pushing_jobs(workflow)
    out = []
    for aname, ajob in jobs.items():
        if not any(isinstance(s, dict) and uses(s, ATTEST_IMAGE) for s in (ajob or {}).get("steps") or []):
            continue
        ancestors = required_ancestors(jobs, aname)
        missing = sorted(set(pushers) - ancestors - {aname})
        if missing:
            out.append(f"{name}: attest-image job '{aname}' can run without the push job(s) "
                       f"{', '.join(missing)} succeeding: it must need each of them")
        if "if" in (ajob or {}):
            more = after_main_or_tag(ajob["if"])
            m = re.fullmatch(r"needs\.([A-Za-z0-9_-]+)\.outputs\.[A-Za-z0-9_-]+ != ''", more or "")
            if more != "" and not (m and m.group(1) in ancestors):
                out.append(f"{name}: attest-image job '{aname}' has the if: '{normalised(ajob['if'])}': only the "
                           "main-or-tag condition, alone or with `&& needs.<a job it needs>.outputs.<x> != ''`, is allowed")
    for pname, steps in pushers.items():
        if "if" in (jobs[pname] or {}) and main_or_tag_only(jobs[pname]["if"]):
            continue
        for s in steps:
            why = why_step_ungated(s)
            if why:
                out.append(f"{name}: job '{pname}' pushes in '{s.get('name') or s.get('uses') or 'a step'}' "
                           f"on a run that is neither on main nor on a tag: {why}, and the job's if: is not either")
    return out


def pushed_image_names(text, workflow):
    names = set()
    for job in jobs_of(workflow).values():
        if str((job or {}).get("uses", "")).endswith("/" + IMAGE_BUILD):
            image = ((job or {}).get("with") or {}).get("image_name")
            if image:
                names.add(str(image))
    if pushes_image(workflow):
        # A workflow-level env value (IMAGE_NAME: zenoh-pqc) used as ${IMAGE_NAME}
        # or ${{ env.IMAGE_NAME }} in the image reference.
        for key, value in (workflow.get("env") or {}).items():
            for ref in ("${{ env.%s }}" % key, "${%s}" % key, "$%s" % key):
                text = text.replace(ref, str(value))
        names.update(GHCR_NAME.findall(text))
    return names


REPRODUCE = "./.github/workflows/_reproduce-binary.yml"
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


STATUS = re.compile(r"\b(?:always|cancelled|failure|success)\s*\(\s*\)", re.I)


def requires(job, dep):
    """True when `job` runs only if `dep` succeeded. GitHub requires every need
    to succeed unless the job's if: calls a status function (always(),
    cancelled(), failure(), success(); names in any case). With one, the need
    is required only when the condition has no top-level || and either
    needs.<dep>.result == 'success' is one of its top-level && terms, or every
    status function in it is a bare success() term."""
    cond = str((job or {}).get("if", ""))
    if not STATUS.search(cond):
        return True
    s = normalised(cond)
    if "${{" in s or top_level_or(s):
        return False
    terms = and_terms(s)
    want = re.compile(r"needs\.%s\.result\s*==\s*'success'" % re.escape(dep), re.I)
    if any(want.fullmatch(t) for t in terms):
        return True
    return all(re.fullmatch(r"success\s*\(\s*\)", t, re.I) for t in terms if STATUS.search(t))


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


# A verify step is not judged from its shell text. Each one is compared, whole, with
# an approved copy: APPROVED holds one line per workflow, job and step name, with
# the kinds the step proves and a digest of the parsed step (every key) and of what
# can change how it runs: the job's env, defaults, container, runs-on and
# continue-on-error, and the workflow's env and defaults (a BASH_ENV there runs
# before the step's script). A reviewer reads a step's text for a verify that
# cannot fail before its line is added; CODEOWNERS holds the file to goat-owners.
APPROVED = "ops/ci/release-verify-steps.txt"
VERIFY = re.compile(r"\bgh\s+attestation\s+verify\b")
KINDS = {"provenance": {"provenance"}, "sbom": {"sbom"}, "provenance+sbom": {"provenance", "sbom"}}


def verify_step(step):
    """True for a step whose text has gh attestation verify."""
    return bool(VERIFY.search(" ".join(str(v) for v in step.values())))


def step_digest(step, job, workflow):
    job, workflow = job or {}, workflow or {}
    body = {"step": step,
            "job": {k: job.get(k) for k in ("env", "defaults", "container", "runs-on", "continue-on-error")},
            "workflow": {k: workflow.get(k) for k in ("env", "defaults")}}
    return "sha256:" + hashlib.sha256(json.dumps(body, sort_keys=True, default=str).encode()).hexdigest()


def step_key(name, jn, step, job):
    return (name, jn, str(step.get("name") or ""))


def approved_line(name, jn, step, job, workflow, kinds="<provenance|sbom|provenance+sbom>"):
    return " | ".join(step_key(name, jn, step, job) + (kinds, step_digest(step, job, workflow)))


def parse_approved(text):
    """APPROVED's lines: {(workflow, job, step): (kinds, digest)}, and its problems."""
    out, bad = {}, []
    for n, line in enumerate(str(text or "").splitlines(), 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        cells = [c.strip() for c in line.split(" | ")]
        if len(cells) != 5 or cells[3] not in KINDS or not re.fullmatch(r"sha256:[0-9a-f]{64}", cells[4]):
            bad.append(f"{APPROVED} line {n}: not `workflow | job | step | provenance, sbom or provenance+sbom | sha256:<digest>`")
            continue
        if tuple(cells[:3]) in out:
            bad.append(f"{APPROVED} line {n}: a second line for {' | '.join(cells[:3])}: keep one")
            continue
        out[tuple(cells[:3])] = (KINDS[cells[3]], cells[4])
    return out, bad


def named_once(step, job):
    label = step.get("name")
    return bool(label) and sum(1 for s in (job or {}).get("steps") or []
                               if isinstance(s, dict) and s.get("name") == label) == 1


def approved_kinds(approved, name, jn, step, job, workflow):
    """The kinds an approved verify step proves; empty for any other step, and for
    one whose name is not its alone in its job."""
    entry = approved.get(step_key(name, jn, step, job))
    if not entry or not named_once(step, job) or entry[1] != step_digest(step, job, workflow):
        return set()
    return entry[0]


def verify_step_problems(name, workflow, approved, seen):
    """Every verify step must match its approved line, named once in its job; seen
    collects the keys found. A publish step in a verify step's job may not call a
    status function in its if:, which would publish after the verify failed."""
    out = []
    for jn, job in jobs_of(workflow).items():
        steps = [s for s in (job or {}).get("steps") or [] if isinstance(s, dict)]
        verifies = [s for s in steps if verify_step(s)]
        for s in steps:
            if verifies and attaches_release_files(s) and STATUS.search(str(s.get("if", ""))):
                out.append(f"{name}: job '{jn}' publishes in '{s.get('name') or s.get('uses')}' with a status "
                           "function in its if:, beside a verify step: it would publish after the verify failed")
        for step in verifies:
            key = step_key(name, jn, step, job)
            seen.add(key)
            if not named_once(step, job):
                out.append(f"{name}: job '{jn}' has a gh attestation verify step with "
                           f"{'no name' if not key[2] else 'the name ' + repr(key[2]) + ' used twice'}: "
                           f"each is approved in {APPROVED} by a name it alone has in its job")
                continue
            if approved_kinds(approved, name, jn, step, job, workflow):
                continue
            changed = " (its approved line has another digest: the step or its job changed)" if key in approved else ""
            out.append(f"{name}: job '{jn}' step '{key[2]}' runs gh attestation verify and is not approved in "
                       f"{APPROVED}{changed}. A reviewer reads the step's text for a verify that cannot fail; "
                       f"then the line is: {approved_line(name, jn, step, job, workflow)}")
    return out


def publish_order_problems(name, workflow, approved):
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
                if approved_kinds(approved, name, jn, s, jobs.get(jn), workflow):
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
            if not any(kind in approved_kinds(approved, name, jn, s, jobs.get(jn), workflow) and unconditional(s, jobs.get(jn)) and after(spot, jn, i)
                       for jn, js in before.items() for i, s in enumerate(js)):
                out.append(f"{where} with no approved gh attestation verify of its {kind} attestation "
                           f"({APPROVED}) between attesting and publishing")
    return out


def workflow_problems(name, text, approved, seen):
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

    problems += verify_step_problems(name, workflow, approved, seen)
    problems += publish_order_problems(name, workflow, approved)

    if pushes_image(workflow):
        images = [(j, s) for j, s in job_steps_of(workflow) if uses(s, ATTEST_IMAGE)]
        if not images:
            problems.append(f"{name}: pushes an image without the attest-image action")
        for j, s in images:
            why = why_conditional(s, j)
            if why:
                problems.append(f"{name}: pushes an image after a conditional attest-image step "
                                f"('{s.get('name') or s.get('uses')}': {why}), which counts as none")
        problems += image_gate_problems(name, workflow)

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


def action_problems(actions):
    """actions: {path under .github/actions: action.yml text}. A composite action
    that attaches release files or pushes an image would publish from inside a
    step the publishing job's checks do not see: a release is published, and an
    image pushed, only from a workflow's own steps."""
    out = []
    for name in sorted(actions):
        action = load_yaml(actions[name]) or {}
        for step in ((action.get("runs") or {}).get("steps") or []):
            if not isinstance(step, dict):
                continue
            what = ("attaches release files" if attaches_release_files(step)
                    else "pushes an image" if step_pushes(step) else None)
            if what:
                out.append(f"{name}: the composite action {what} in "
                           f"'{step.get('name') or step.get('uses') or 'a step'}': publish from a workflow's own steps")
    return out


def problems(workflows, pins, actions=None, approved=""):
    """workflows: {file name: text}; pins: the parsed fleet-pins.yaml; actions:
    {path: action.yml text} of the composite actions under .github/actions;
    approved: APPROVED's text."""
    lines, found = parse_approved(approved)
    found += action_problems(actions or {})
    seen, pushed = set(), {}
    for name in sorted(workflows):
        p, names = workflow_problems(name, workflows[name], lines, seen)
        found += p
        for n in names:
            pushed.setdefault(n, set()).add(name)
    for key in sorted(set(lines) - seen):
        found.append(f"{APPROVED}: the line for {' | '.join(key)} matches no verify step: remove it")
    return found + pin_problems(pins, pushed)


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--repo", type=Path, default=REPO)
    args = ap.parse_args(argv)
    wdir = args.repo / WORKFLOWS
    workflows = {p.name: p.read_text() for p in sorted(wdir.glob("*.y*ml"))}
    pins = load_yaml((args.repo / PINS).read_text())
    actions = {str(p.relative_to(args.repo)): p.read_text()
               for p in sorted((args.repo / ".github/actions").glob("*/action.y*ml"))}
    approved = (args.repo / APPROVED).read_text() if (args.repo / APPROVED).exists() else ""
    found = problems(workflows, pins, actions, approved)
    for p in found:
        print(f"::error::{p}")
    if found:
        print(f"check-release-attestations: {len(found)} problem(s); see docs/design/sbom-and-provenance.md section 6")
        return 1
    print(f"check-release-attestations: {len(workflows)} workflows, {len(actions)} composite actions, "
          f"{len(OUTSIDE)} outside ADR 1318: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
