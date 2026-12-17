#!/usr/bin/env python3
"""Every artifact a goatcore workflow publishes carries provenance and an SBOM.

ops/ci/check-release-attestations.py refuses a workflow that attaches release
files without a provenance step and an SBOM step, one that pushes an image
without the attest-image action, an image push that a run off main and every
tag can make, a registry-bound image build that leaves BuildKit's attestations on, and a fleet-pins row with image_workflow: null whose
image a goatcore workflow pushes (ADR 1318, docs/design/sbom-and-provenance.md
section 6). These cases run its rules on small workflows, then the checker on
this tree."""
import importlib.util
import subprocess
import sys
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CHECK = ROOT / "ops/ci/check-release-attestations.py"

spec = importlib.util.spec_from_file_location("check_release_attestations", CHECK)
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

PROVENANCE = """
      - uses: actions/attest-build-provenance@0000000000000000000000000000000000000000 # v4
        with:
          subject-checksums: SHA256SUMS"""
ASSET_SBOM = """
      - uses: ./.github/actions/attest-asset-sbom
        with:
          asset: dist/tool
          kind: go
          out: tool.json"""
ATTEST_SBOM = """
      - uses: actions/attest@0000000000000000000000000000000000000000 # v4
        with:
          subject-path: dist/tool
          sbom-path: tool.spdx.json"""
ATTEST_IMAGE = """
      - uses: ./.github/actions/attest-image
        with:
          image: ghcr.io/example-org/tool"""


G = "(github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/tags/'))"


def workflow(*steps, job_if=None):
    """A one-job workflow; each step is YAML already indented as a step of `steps:`."""
    body = "".join(s.lstrip("\n") + "\n" for s in steps)
    gate = f"    if: {job_if}\n" if job_if else ""
    return ("name: t\non: push\npermissions:\n  contents: read\njobs:\n  j:\n" + gate
            + "    runs-on: ubuntu-24.04\n    steps:\n" + body)


def gated(*steps):
    """A one-job workflow that runs only on main or a tag."""
    return workflow(*steps, job_if=G)


def step_if(step, cond):
    return step.replace("      - uses:", f"      - if: {cond}\n        uses:", 1).replace(
        "      - run:", f"      - if: {cond}\n        run:", 1)


def release(files="dist/*"):
    return f"""
      - uses: softprops/action-gh-release@0000000000000000000000000000000000000000 # v2
        with:
          files: {files}"""


def run(script):
    return "\n      - run: |\n" + textwrap.indent(textwrap.dedent(script).strip("\n"), "          ")


def build_push(**inputs):
    lines = "\n".join(f"          {k}: {v}" for k, v in inputs.items())
    return "\n      - uses: docker/build-push-action@0000000000000000000000000000000000000000 # v7\n        with:\n" + lines


def approved_for(workflows, kinds="provenance+sbom"):
    """APPROVED's text with a line for every named verify step in these workflows."""
    lines = []
    for name, text in workflows.items():
        w = mod.load_yaml(text)
        for jn, job in mod.jobs_of(w).items():
            for s in (job or {}).get("steps") or []:
                if isinstance(s, dict) and mod.verify_step(s) and s.get("name"):
                    lines.append(mod.approved_line(name, jn, s, job, w, kinds))
    return "\n".join(lines)


def check(workflows, pins=None, approved=None, kinds="provenance+sbom"):
    """The checker's problems, with the workflows' verify steps approved unless
    approved (APPROVED's text) is given."""
    if approved is None:
        approved = approved_for(workflows, kinds)
    return mod.problems(workflows, pins or {}, approved=approved)


def has(got, *parts):
    return all(any(part in g for g in got) for part in parts)


class ReleaseFiles(unittest.TestCase):
    def test_release_files_need_provenance_and_an_sbom(self):
        got = check({"r.yml": workflow(release())})
        self.assertTrue(has(got, "without an actions/attest-build-provenance step", "without an SBOM step"), got)

    def test_provenance_without_an_sbom_is_refused(self):
        got = check({"r.yml": workflow(PROVENANCE, release())})
        self.assertTrue(has(got, "without an SBOM step"), got)
        self.assertFalse(has(got, "without an actions/attest-build-provenance step"), got)

    def test_a_release_page_without_files_is_not_an_asset(self):
        no_files = """
      - uses: softprops/action-gh-release@0000000000000000000000000000000000000000 # v2
        with:
          tag_name: v1"""
        self.assertEqual(check({"r.yml": workflow(no_files)}), [])
        page = run('gh release create "$TAG" --verify-tag --latest=false --title "goat ${TAG#goatcore/v}" --notes-file "$RUNNER_TEMP/notes.md"')
        self.assertEqual(check({"s.yml": workflow(page)}), [])

    def test_a_quoted_option_value_is_one_word(self):
        for line in ('gh release create "$TAG" --title="Release notes" --notes-file notes.md',
                     "gh release create \"$TAG\" --title='Release notes for '\"$TAG\""):
            self.assertEqual(check({"q.yml": workflow(run(line))}), [], line)
        files = run('gh release create "$TAG" --title="Release notes" dist/tool')
        self.assertTrue(has(check({"q.yml": workflow(files)}), "without an actions/attest-build-provenance step"))

    def test_gh_flags_before_release_and_the_upload_host_are_assets(self):
        for line in ('gh -R "$GITHUB_REPOSITORY" release upload "$TAG" dist/tool',
                     'gh --repo "$GITHUB_REPOSITORY" release create "$TAG" dist/tool',
                     'gh api -X POST "https://uploads.github.com/repos/$GITHUB_REPOSITORY/releases/1/assets?name=tool" --input dist/tool',
                     'curl -sS -X POST --data-binary @dist/tool "https://uploads.github.com/repos/$GITHUB_REPOSITORY/releases/1/assets?name=tool"'):
            self.assertTrue(has(check({"a.yml": workflow(run(line))}), "without an actions/attest-build-provenance step"), line)
        self.assertEqual(check({"v.yml": workflow(run('gh -R "$GITHUB_REPOSITORY" release view "$TAG"'))}), [])

    def test_gh_flags_between_release_and_its_command_are_assets(self):
        for line in ('gh release -R o/r upload "$TAG" dist/tool',
                     'gh release --repo=o/r create "$TAG" dist/tool',
                     'gh -R o/r release --repo o/r upload "$TAG" dist/tool'):
            self.assertTrue(has(check({"a.yml": workflow(run(line))}), "without an actions/attest-build-provenance step"), line)
        for line in ('gh release -R o/r view "$TAG"', 'gh release --repo=o/r create "$TAG" --notes x'):
            self.assertEqual(check({"v.yml": workflow(run(line))}), [], line)

    def test_a_composite_action_that_publishes_or_pushes_is_refused(self):
        def action(step):
            return "name: a\nruns:\n  using: composite\n  steps:\n" + step.lstrip("\n") + "\n        shell: bash\n"
        got = mod.problems({}, {}, {".github/actions/up/action.yml": action(run('gh release upload "$TAG" dist/tool'))})
        self.assertTrue(has(got, ".github/actions/up/action.yml: the composite action attaches release files"), got)
        got = mod.problems({}, {}, {".github/actions/push/action.yml": action(run("docker push ghcr.io/example-org/tool:1"))})
        self.assertTrue(has(got, "the composite action pushes an image"), got)
        self.assertEqual(mod.problems({}, {}, {".github/actions/ok/action.yml": action(run("echo hi"))}), [])

    def test_gh_release_create_with_files_and_upload_are_assets(self):
        create = run('gh release create "$TAG" --title "t" \\\n  dist/tool SHA256SUMS')
        self.assertTrue(has(check({"c.yml": workflow(create)}), "without an actions/attest-build-provenance step"))
        upload = run('gh release upload "$TAG" dist/tool --clobber')
        self.assertTrue(has(check({"u.yml": workflow(upload)}), "without an actions/attest-build-provenance step"))


SPDX = "https://spdx.dev/Document/v2.3"
VERIFY = run(f"""
    set -euo pipefail
    gh attestation verify "dist/tool" --bundle "p.jsonl" --repo "$GITHUB_REPOSITORY" \\
      --signer-workflow "$GITHUB_REPOSITORY/.github/workflows/r.yml" --source-ref "$GITHUB_REF"
    gh attestation verify "dist/tool" --bundle "s.jsonl" --repo "$GITHUB_REPOSITORY" \\
      --signer-workflow "$GITHUB_REPOSITORY/.github/workflows/r.yml" --predicate-type {SPDX} \\
      --source-ref "$GITHUB_REF"
""").replace("      - run: |", "      - name: Verify the attestations\n        run: |")


def with_key(step, line):
    """The verify step with one more key, before its run:."""
    return step.replace("        run: |", f"        {line}\n        run: |", 1)


def staged(attest_steps=None, verify=VERIFY, release_if=None, attest_if=None, reproduce=True, needs_attest=True):
    """reproduce -> attest (attest, verify) -> release: the order ADR 1318 asks."""
    attest_steps = attest_steps if attest_steps is not None else [PROVENANCE, ASSET_SBOM]
    jobs = ""
    if reproduce:
        jobs += f"  reproduce:\n    uses: {mod.REPRODUCE}\n"
    jobs += "  attest:\n" + (f"    needs: [reproduce]\n" if reproduce else "")
    jobs += (f"    if: {attest_if}\n" if attest_if else "") + "    runs-on: ubuntu-24.04\n    steps:\n"
    jobs += "".join(s.lstrip("\n") + "\n" for s in attest_steps + ([verify] if verify else []))
    jobs += "  release:\n" + (f"    needs: [attest]\n" if needs_attest else "")
    jobs += (f"    if: {release_if}\n" if release_if else "") + "    runs-on: ubuntu-24.04\n    steps:\n"
    jobs += release().lstrip("\n") + "\n"
    return "name: t\non: push\npermissions:\n  contents: read\njobs:\n" + jobs


class PublishOrder(unittest.TestCase):
    """reproduce -> attest -> gh attestation verify (both predicates, --signer-workflow,
    --source-ref) -> publish, per publishing job (ADR 1318)."""

    def test_the_order_passes(self):
        self.assertEqual(check({"r.yml": staged()}), [])

    def test_publish_before_attest_is_refused(self):
        got = check({"r.yml": workflow(release(), PROVENANCE, ASSET_SBOM, VERIFY)})
        self.assertTrue(has(got, "no unconditional provenance attestation before it",
                            "no unconditional sbom attestation before it"), got)

    def test_an_if_false_attest_is_refused(self):
        off = PROVENANCE.replace("      - uses:", "      - if: false\n        uses:")
        got = check({"r.yml": staged([off, ASSET_SBOM])})
        self.assertTrue(has(got, "conditional provenance attestation", "no unconditional provenance attestation"), got)

    def test_a_conditional_attest_input_is_refused(self):
        sbom = ASSET_SBOM + "\n          attest: ${{ env.SIGN }}"
        self.assertTrue(has(check({"r.yml": staged([PROVENANCE, sbom])}), "conditional sbom attestation"))

    def test_continue_on_error_on_an_attest_step_or_its_job_is_refused(self):
        coe = PROVENANCE.replace("      - uses:", "      - continue-on-error: true\n        uses:")
        got = check({"r.yml": staged([coe, ASSET_SBOM])})
        self.assertTrue(has(got, "conditional provenance attestation", "continue-on-error on the step",
                            "no unconditional provenance attestation"), got)
        expr = PROVENANCE.replace("      - uses:", "      - continue-on-error: ${{ env.SOFT }}\n        uses:")
        self.assertTrue(has(check({"r.yml": staged([expr, ASSET_SBOM])}), "continue-on-error on the step"))
        job = staged().replace("  attest:\n", "  attest:\n    continue-on-error: true\n")
        got = check({"r.yml": job})
        self.assertTrue(has(got, "continue-on-error on its job", "conditional provenance attestation",
                            "conditional sbom attestation", "conditional gh attestation verify"), got)
        off = PROVENANCE.replace("      - uses:", "      - continue-on-error: false\n        uses:")
        self.assertEqual(check({"r.yml": staged([off, ASSET_SBOM])}), [])

    def test_an_if_or_continue_on_error_on_the_verify_step_is_refused(self):
        for key in ("if: false", "continue-on-error: true"):
            v = with_key(VERIFY, key)
            got = check({"r.yml": staged(verify=v)})
            self.assertTrue(has(got, "conditional gh attestation verify", "no approved gh attestation verify of its provenance",
                                "no approved gh attestation verify of its sbom"), (key, got))

    def test_no_verify_is_refused(self):
        got = check({"r.yml": staged(verify=None)})
        self.assertTrue(has(got, "no approved gh attestation verify of its provenance", "no approved gh attestation verify of its sbom"), got)

    def test_a_verify_approved_for_provenance_only_is_refused(self):
        got = check({"r.yml": staged()}, kinds="provenance")
        self.assertTrue(has(got, "no approved gh attestation verify of its sbom"), got)
        self.assertFalse(has(got, "of its provenance"), got)

    def test_no_reproduce_is_refused_unless_its_row_is_designed(self):
        got = check({"r.yml": staged(reproduce=False)})
        self.assertTrue(has(got, "no reproduce job"), got)
        self.assertEqual(check({"wg-cp0-release.yml": staged(reproduce=False)}), [])

    def test_a_job_level_gate_on_the_attest_job_passes_when_the_release_requires_it(self):
        gate = "github.ref_type == 'tag'"
        self.assertEqual(check({"r.yml": staged(attest_if=gate)}), [])
        self.assertEqual(check({"r.yml": staged(attest_if=gate, release_if="${{ !cancelled() && needs.attest.result == 'success' }}")}), [])

    def test_a_release_that_runs_without_its_attest_job_is_refused(self):
        got = check({"r.yml": staged(release_if="${{ always() }}")})
        self.assertTrue(has(got, "no reproduce job", "no unconditional provenance attestation"), got)

    def test_a_release_that_also_runs_on_a_failed_attest_job_is_refused(self):
        for cond in ("${{ !cancelled() && (needs.attest.result == 'success' || needs.attest.result == 'failure') }}",
                     "${{ always() && needs.attest.result == 'success' || github.event_name == 'push' }}"):
            got = check({"r.yml": staged(release_if=cond)})
            self.assertTrue(has(got, "no reproduce job", "no unconditional provenance attestation"), (cond, got))
        self.assertEqual(check({"r.yml": staged(release_if="${{ !cancelled() && (needs.attest.result == 'success') }}")}), [])

    def test_a_status_function_in_any_case_drops_the_need_unless_a_term_restores_it(self):
        for cond in ("${{ success() || github.event_name == 'push' }}", "${{ Always() }}", "${{ always( ) }}",
                     "${{ !Cancelled() }}", "${{ FAILURE() || needs.attest.result == 'success' }}"):
            got = check({"r.yml": staged(release_if=cond)})
            self.assertTrue(has(got, "no reproduce job", "no unconditional provenance attestation"), (cond, got))
        for cond in ("${{ success() && github.ref_type == 'tag' }}", "${{ Success( ) }}",
                     "${{ Always() && needs.attest.result == 'success' }}"):
            self.assertEqual(check({"r.yml": staged(release_if=cond)}), [], cond)

    def test_every_reproduce_exemption_names_a_row_still_designed(self):
        doc = (ROOT / "docs/design/reproducible-builds-checked.md").read_text()
        section = doc.split("## 5.", 1)[1].split("\n## ", 1)[0]
        rows = {}
        for line in section.splitlines():
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if len(cells) >= 3 and cells[0].isdigit():
                rows[cells[0]] = cells
        for wf, row in mod.REPRODUCE_DESIGNED.items():
            self.assertIn(row, rows, f"{wf}: row {row} is not in reproducible-builds-checked.md section 5")
            self.assertIn(wf, " ".join(rows[row]), f"{wf}: row {row} does not name it")
            self.assertEqual(rows[row][-1], "Designed", f"{wf}: row {row} is {rows[row][-1]}: remove the exemption")


class ApprovedSteps(unittest.TestCase):
    """A gh attestation verify step counts only by its line in release-verify-steps.txt:
    a digest of the whole step and of the job and workflow settings that run it."""
    BASE = staged()
    LINES = approved_for({"r.yml": BASE})

    def refused(self, text, *parts):
        got = check({"r.yml": text}, approved=self.LINES)
        self.assertTrue(has(got, "runs gh attestation verify and is not approved", "A reviewer reads the step's text",
                            *parts), got)

    def test_the_approved_step_passes(self):
        self.assertEqual(len(self.LINES.splitlines()), 1)
        self.assertEqual(check({"r.yml": self.BASE}, approved=self.LINES), [])

    def test_any_change_to_the_step_or_what_runs_it_is_refused(self):
        b = self.BASE
        line = "r.yml | attest | Verify the attestations | <provenance|sbom|provenance+sbom> | sha256:"
        for changed in (b.replace('--bundle "p.jsonl"', '--bundle "q.jsonl"'),
                        with_key(b, "shell: bash"),
                        with_key(b, "continue-on-error: true"),
                        b.replace("  attest:\n", "  attest:\n    continue-on-error: true\n"),
                        b.replace("  attest:\n", "  attest:\n    defaults:\n      run:\n        shell: sh\n"),
                        b.replace("jobs:\n", "defaults:\n  run:\n    shell: sh\njobs:\n", 1),
                        b.replace("  attest:\n", "  attest:\n    env:\n      BASH_ENV: ./setup.sh\n"),
                        b.replace("jobs:\n", "env:\n  BASH_ENV: ./setup.sh\njobs:\n", 1),
                        b.replace("    runs-on: ubuntu-24.04\n", "    runs-on: ubuntu-22.04\n", 1),
                        b.replace("    runs-on: ubuntu-24.04\n", "    runs-on: ubuntu-24.04\n    container: alpine:3\n", 1)):
            self.assertNotEqual(changed, b)
            self.refused(changed, "its approved line has another digest", line)

    def test_the_reviewers_shapes_fail_the_same_way(self):
        b = self.BASE
        for changed in (b.replace('"$GITHUB_REF"\n  release:', '"$GITHUB_REF" || true\n  release:'),
                        b.replace("set -euo pipefail", "set -euo pipefail\n          set +e"),
                        b.replace('          gh attestation verify "dist/tool" --bundle "s.jsonl"',
                                  '          echo gh attestation verify "dist/tool" --bundle "s.jsonl"')):
            self.assertNotEqual(changed, b)
            self.refused(changed, "its approved line has another digest", "no approved gh attestation verify of its provenance")

    def test_an_unused_or_malformed_line_is_refused(self):
        gone = self.LINES + "\nother.yml | j | Gone | sbom | sha256:" + "0" * 64
        got = check({"r.yml": self.BASE}, approved=gone)
        self.assertEqual(got, [mod.APPROVED + ": the line for other.yml | j | Gone matches no verify step: remove it"])
        got = check({"r.yml": self.BASE}, approved=self.LINES + "\nr.yml | attest | x | both | sha256:1")
        self.assertTrue(has(got, "not `workflow | job | step | provenance, sbom or provenance+sbom | sha256:<digest>`"), got)
        got = check({"r.yml": self.BASE}, approved=self.LINES + "\n" + self.LINES.splitlines()[0])
        self.assertTrue(has(got, "a second line for r.yml | attest | Verify the attestations: keep one"), got)

    def test_a_verify_step_needs_a_name_it_alone_has_in_its_job(self):
        twice = "\n      - name: Verify the attestations\n        run: echo done"
        got = check({"r.yml": staged(attest_steps=[PROVENANCE, ASSET_SBOM, twice])})
        self.assertTrue(has(got, "the name 'Verify the attestations' used twice", "no approved gh attestation verify"), got)
        unnamed = VERIFY.replace("      - name: Verify the attestations\n        run: |", "      - run: |")
        got = check({"r.yml": staged(verify=unnamed)})
        self.assertTrue(has(got, "a gh attestation verify step with no name"), got)

    def test_a_publish_step_beside_a_verify_may_not_call_a_status_function(self):
        ok = workflow(PROVENANCE, ASSET_SBOM, VERIFY, release())
        self.assertEqual(check({"wg-cp0-release.yml": ok}), [])
        for cond in ("${{ always() }}", "${{ Success( ) && github.ref_type == 'tag' }}", "${{ !cancelled() }}"):
            got = check({"wg-cp0-release.yml": workflow(PROVENANCE, ASSET_SBOM, VERIFY, step_if(release(), cond))})
            self.assertTrue(has(got, "with a status function in its if:, beside a verify step"), (cond, got))

    def test_the_real_file_holds_the_nine_steps(self):
        lines, bad = mod.parse_approved((ROOT / mod.APPROVED).read_text())
        self.assertEqual(bad, [])
        self.assertEqual(len(lines), 9)


class Images(unittest.TestCase):
    def test_a_ghcr_push_needs_attest_image(self):
        push = run("docker push ghcr.io/example-org/tool:sha-abc")
        got = check({"i.yml": gated(push)})
        self.assertEqual(len(got), 1, got)
        self.assertIn("attest-image", got[0])
        self.assertEqual(check({"i.yml": gated(push, ATTEST_IMAGE)}), [])

    def test_a_conditional_attest_image_is_refused(self):
        push = run("docker push ghcr.io/example-org/tool:sha-abc")
        for key in ("if: false", "continue-on-error: true"):
            step = ATTEST_IMAGE.replace("      - uses:", f"      - {key}\n        uses:")
            got = check({"i.yml": gated(push, step)})
            self.assertTrue(has(got, "conditional attest-image step"), (key, got))
        job = gated(push, ATTEST_IMAGE).replace("    runs-on:", "    continue-on-error: true\n    runs-on:")
        self.assertTrue(has(check({"i.yml": job}), "conditional attest-image step", "continue-on-error on its job"))

    def test_every_pushing_step_is_checked_whatever_registry_it_names(self):
        pushes = {
            "another registry": run("docker push registry.example.org/tool:1"),
            "a variable": run('docker push "$REGISTRY/tool:1"'),
            "vars.*": run('docker push "${{ vars.REGISTRY }}/tool:1"'),
            "an env build tag": build_push(push="true", provenance="false", tags="${{ env.IMAGE }}:1"),
            "a vars.* build tag": build_push(push="true", provenance="false", tags="${{ vars.REGISTRY }}/tool:1"),
        }
        for case, push in pushes.items():
            with self.subTest(case):
                got = check({"i.yml": gated(push)})
                self.assertTrue(has(got, "without the attest-image action"), got)
                self.assertEqual(check({"i.yml": gated(push, ATTEST_IMAGE)}), [])
                self.assertTrue(has(check({"i.yml": workflow(push, ATTEST_IMAGE)}), "neither on main nor on a tag"))

    def test_a_registry_bound_build_must_turn_provenance_off(self):
        on = build_push(push="true", tags="ghcr.io/example-org/tool:1")
        got = check({"i.yml": gated(on, ATTEST_IMAGE)})
        self.assertEqual(len(got), 1, got)
        self.assertIn("provenance: false", got[0])
        off = build_push(push="true", provenance="false", sbom="false", tags="ghcr.io/example-org/tool:1")
        self.assertEqual(check({"i.yml": gated(off, ATTEST_IMAGE)}), [])

    def test_an_expression_push_and_a_registry_output_are_registry_bound(self):
        expr = build_push(push="${{ github.event_name != 'pull_request' }}", tags="ghcr.io/example-org/tool:1")
        self.assertEqual(len(check({"i.yml": gated(expr, ATTEST_IMAGE)})), 1)
        out = build_push(outputs="type=image,name=ghcr.io/example-org/tool,push-by-digest=true,push=true")
        self.assertEqual(len(check({"i.yml": gated(out, ATTEST_IMAGE)})), 1)

    def test_sbom_on_is_refused(self):
        on = build_push(push="true", provenance="false", sbom="true", tags="ghcr.io/example-org/tool:1")
        got = check({"i.yml": gated(on, ATTEST_IMAGE)})
        self.assertEqual(len(got), 1, got)
        self.assertIn("sbom", got[0])

    def test_a_local_or_file_build_is_not_registry_bound(self):
        load = build_push(load="true", tags="tool:smoke")
        self.assertEqual(check({"i.yml": workflow(load)}), [])
        tar = build_push(outputs="type=docker,dest=/tmp/image/tool.tar")
        self.assertEqual(check({"i.yml": workflow(tar)}), [])

    def test_buildx_build_push_must_turn_provenance_off(self):
        on = run("docker buildx build --platform linux/amd64 \\\n  --push -t ghcr.io/example-org/tool:1 .")
        got = check({"i.yml": gated(on, ATTEST_IMAGE)})
        self.assertEqual(len(got), 1, got)
        self.assertIn("--provenance=false", got[0])
        off = run("docker buildx build --provenance=false --sbom=false \\\n  --push -t ghcr.io/example-org/tool:1 .")
        self.assertEqual(check({"i.yml": gated(off, ATTEST_IMAGE)}), [])

    def test_ci_fixture_workflows_are_outside(self):
        push = run("docker push ghcr.io/example-org/peering-fixture-a:1")
        self.assertEqual(check({"peering-fixtures.yml": gated(push)}), [])
        self.assertEqual(len(check({"other.yml": gated(push)})), 1)


class ImageGate(unittest.TestCase):
    """Only a run on main or a tag pushes an image, and the job that attests it
    needs every job that pushes (design section 6)."""
    PUSH = run("docker push ghcr.io/example-org/tool:sha-abc")

    def two_jobs(self, push_if=G, attest_if=None, push=None, needs="[push]"):
        def gate(cond):
            return f"    if: {cond}\n" if cond is not None else ""
        steps = (push or self.PUSH).lstrip("\n") + "\n"
        return ("name: t\non: push\npermissions:\n  contents: read\njobs:\n"
                "  push:\n" + gate(push_if) + "    runs-on: ubuntu-24.04\n"
                "    outputs:\n      digest: ${{ steps.p.outputs.digest }}\n    steps:\n" + steps
                + "  other:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: true\n"
                "  attest:\n" + (f"    needs: {needs}\n" if needs else "") + gate(attest_if)
                + "    runs-on: ubuntu-24.04\n    steps:\n" + ATTEST_IMAGE.lstrip("\n") + "\n")

    def test_the_attest_job_passes_with_no_if_the_gate_or_the_gate_and_a_pushed_digest(self):
        for cond in (None, G, "${{ %s }}" % G, "${{ %s && needs.push.outputs.digest != '' }}" % G):
            self.assertEqual(check({"i.yml": self.two_jobs(attest_if=cond)}), [], cond)

    def test_an_attest_job_if_that_can_skip_or_diverge_is_refused(self):
        for cond in ("false", "${{ always() }}",
                     "${{ github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/tags/') || github.event_name == 'workflow_dispatch' }}",
                     "${{ github.ref_type == 'tag' }}",
                     "${{ %s && needs.other.outputs.digest != '' }}" % G,
                     "${{ %s && github.event_name == 'push' }}" % G):
            got = check({"i.yml": self.two_jobs(attest_if=cond)})
            self.assertTrue(has(got, "attest-image job 'attest' has the if:"), (cond, got))

    def test_an_attest_job_that_does_not_need_the_push_job_is_refused(self):
        for needs in (None, "[other]"):
            got = check({"i.yml": self.two_jobs(needs=needs)})
            self.assertTrue(has(got, "can run without the push job(s) push"), (needs, got))

    def test_a_push_job_without_the_gate_is_refused(self):
        for cond in (None, "github.event_name != 'pull_request'",
                     "github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/tags/') && github.event_name != 'pull_request'",
                     "%s && github.event_name != 'pull_request' || github.event_name == 'workflow_dispatch'" % G):
            got = check({"i.yml": self.two_jobs(push_if=cond)})
            self.assertTrue(has(got, "job 'push' pushes in"), (cond, got))
        self.assertEqual(check({"i.yml": self.two_jobs(push_if="%s && github.event_name != 'pull_request'" % G)}), [])

    def test_the_gate_as_any_top_level_and_term_passes(self):
        for cond in ("(github.event_name != 'pull_request' && %s)" % G,
                     "github.event_name != 'pull_request' && %s" % G,
                     "${{ (github.event_name != 'pull_request' && %s) && github.event_name == 'push' }}" % G,
                     "(needs.other.outputs.x == 'true' || github.event_name == 'workflow_dispatch') && (github.event_name != 'pull_request' && %s)" % G):
            self.assertEqual(check({"i.yml": self.two_jobs(push_if=cond)}), [], cond)
        step = step_if(self.PUSH, "steps.p.outcome == 'success' && %s" % G)
        self.assertEqual(check({"i.yml": self.two_jobs(push_if=None, push=step)}), [])
        self.assertEqual(check({"i.yml": self.two_jobs(attest_if="${{ needs.push.outputs.digest != '' && %s }}" % G)}), [])

    def test_the_gate_under_a_top_level_or_or_a_negation_is_refused(self):
        for cond in ("github.event_name == 'workflow_dispatch' || (github.event_name != 'pull_request' && %s)" % G,
                     "github.event_name != 'pull_request' && !%s" % G,
                     "github.event_name != 'pull_request' && (%s || github.event_name == 'workflow_dispatch')" % G,
                     "(github.event_name != 'pull_request' || %s)" % G):
            got = check({"i.yml": self.two_jobs(push_if=cond)})
            self.assertTrue(has(got, "job 'push' pushes in"), (cond, got))

    def test_a_condition_written_as_more_than_one_expression_is_refused(self):
        split = "${{ %s && github.event_name != 'pull_request' }} && ${{ github.event_name == 'push' }}" % G
        got = check({"i.yml": self.two_jobs(push_if=split)})
        self.assertTrue(has(got, "job 'push' pushes in"), got)
        got = check({"i.yml": self.two_jobs(attest_if="${{ %s }} && ${{ needs.push.outputs.digest != '' }}" % G)})
        self.assertTrue(has(got, "attest-image job 'attest' has the if:"), got)
        step = step_if(self.PUSH, split)
        self.assertTrue(has(check({"i.yml": self.two_jobs(push_if=None, push=step)}), "job 'push' pushes in"))

    def test_the_step_form_passes(self):
        step = step_if(self.PUSH, "%s && github.event_name != 'pull_request'" % G)
        self.assertEqual(check({"i.yml": self.two_jobs(push_if=None, push=step)}), [])
        bp = build_push(push="${{ %s && github.event_name != 'pull_request' }}" % G, provenance="false",
                        tags="ghcr.io/example-org/tool:1")
        self.assertEqual(check({"i.yml": self.two_jobs(push_if=None, push=bp)}), [])

    def test_a_push_step_without_the_gate_is_refused(self):
        step = step_if(self.PUSH, "github.event_name != 'pull_request'")
        got = check({"i.yml": self.two_jobs(push_if=None, push=step)})
        self.assertTrue(has(got, "job 'push' pushes in", "its if: is not the main-or-tag condition"), got)

    def test_a_build_push_action_push_true_without_the_gate_is_refused(self):
        bp = build_push(push="true", provenance="false", tags="ghcr.io/example-org/tool:1")
        got = check({"i.yml": self.two_jobs(push_if=None, push=bp)})
        self.assertTrue(has(got, "neither its if: nor its push: is the main-or-tag condition"), got)
        self.assertEqual(check({"i.yml": self.two_jobs(push_if=None, push=step_if(bp, G))}), [])

    def test_a_build_push_action_pushing_through_outputs_needs_the_gate_on_its_step(self):
        out = "type=image,name=ghcr.io/example-org/tool,push-by-digest=true,push=true"
        for bp in (build_push(provenance="false", outputs=out),
                   build_push(push="${{ %s }}" % G, provenance="false", outputs=out)):
            got = check({"i.yml": self.two_jobs(push_if=None, push=bp)})
            self.assertTrue(has(got, "its outputs push and its if: is not the main-or-tag condition"), got)
        bp = step_if(build_push(provenance="false", outputs=out), "%s && github.event_name != 'pull_request'" % G)
        self.assertEqual(check({"i.yml": self.two_jobs(push_if=None, push=bp)}), [])


class Pins(unittest.TestCase):
    CALLER = textwrap.dedent("""\
        name: tool-image
        on: push
        permissions:
          contents: read
        jobs:
          build:
            uses: ./.github/workflows/_image-build.yml
            with:
              image_name: tool
        """)
    OWN = textwrap.dedent("""\
        name: own
        on: push
        permissions:
          contents: read
        env:
          IMAGE_NAME: own-tool
        jobs:
          j:
            if: github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/tags/')
            runs-on: ubuntu-24.04
            steps:
              - run: echo "REGISTRY_IMAGE=ghcr.io/${GITHUB_REPOSITORY_OWNER,,}/${IMAGE_NAME}" >> "$GITHUB_ENV"
              - run: docker buildx imagetools create -t "$REGISTRY_IMAGE:1" a b
              - uses: ./.github/actions/attest-image
        """)

    def pins(self, name, workflow_file):
        return {"components": {"tool": {"image_workflow": workflow_file, "fleet": f"ghcr.io/{{{{ ghcr_org }}}}/{name}@sha256:{'0' * 64}"}}}

    def test_a_null_workflow_row_on_a_pushed_image_is_refused(self):
        got = check({"tool-image.yml": self.CALLER}, self.pins("tool", None))
        self.assertEqual(len(got), 1, got)
        self.assertIn("tool-image.yml", got[0])
        got = check({"own.yml": self.OWN}, self.pins("own-tool", None))
        self.assertEqual(len(got), 1, got)

    def test_a_row_naming_its_workflow_or_an_image_not_pushed_here_passes(self):
        self.assertEqual(check({"tool-image.yml": self.CALLER}, self.pins("tool", "tool-image.yml")), [])
        self.assertEqual(check({"tool-image.yml": self.CALLER}, self.pins("elsewhere", None)), [])


class ThisTree(unittest.TestCase):
    def test_the_checker_passes_on_this_tree(self):
        r = subprocess.run([sys.executable, str(CHECK)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)


if __name__ == "__main__":
    unittest.main()
