#!/usr/bin/env python3
"""Every artifact a goatcore workflow publishes carries provenance and an SBOM.

ops/ci/check-release-attestations.py refuses a workflow that attaches release
files without a provenance step and an SBOM step, one that pushes a ghcr.io image
without the attest-image action, a registry-bound image build that leaves
BuildKit's attestations on, and a fleet-pins row with image_workflow: null whose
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


def workflow(*steps):
    """A one-job workflow; each step is YAML already indented as a step of `steps:`."""
    body = "".join(s.lstrip("\n") + "\n" for s in steps)
    return "name: t\non: push\npermissions:\n  contents: read\njobs:\n  j:\n    runs-on: ubuntu-24.04\n    steps:\n" + body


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


def check(workflows, pins=None):
    return mod.problems(workflows, pins or {})


class ReleaseFiles(unittest.TestCase):
    def test_release_files_need_provenance_and_an_sbom(self):
        got = check({"r.yml": workflow(release())})
        self.assertEqual(len(got), 2, got)
        self.assertIn("attest-build-provenance", got[0])
        self.assertIn("SBOM step", got[1])

    def test_provenance_without_an_sbom_is_refused(self):
        got = check({"r.yml": workflow(release(), PROVENANCE)})
        self.assertEqual(len(got), 1, got)
        self.assertIn("SBOM step", got[0])

    def test_provenance_and_either_sbom_step_pass(self):
        self.assertEqual(check({"r.yml": workflow(release(), PROVENANCE, ASSET_SBOM)}), [])
        self.assertEqual(check({"r.yml": workflow(release(), PROVENANCE, ATTEST_SBOM)}), [])

    def test_a_release_page_without_files_is_not_an_asset(self):
        no_files = """
      - uses: softprops/action-gh-release@0000000000000000000000000000000000000000 # v2
        with:
          tag_name: v1"""
        self.assertEqual(check({"r.yml": workflow(no_files)}), [])
        page = run('gh release create "$TAG" --verify-tag --latest=false --title "goat ${TAG#goatcore/v}" --notes-file "$RUNNER_TEMP/notes.md"')
        self.assertEqual(check({"s.yml": workflow(page)}), [])

    def test_gh_release_create_with_files_and_upload_are_assets(self):
        create = run('gh release create "$TAG" --title "t" \\\n  dist/tool SHA256SUMS')
        self.assertEqual(len(check({"c.yml": workflow(create)})), 2)
        upload = run('gh release upload "$TAG" dist/tool --clobber')
        self.assertEqual(len(check({"u.yml": workflow(upload)})), 2)


class Images(unittest.TestCase):
    def test_a_ghcr_push_needs_attest_image(self):
        push = run("docker push ghcr.io/example-org/tool:sha-abc")
        got = check({"i.yml": workflow(push)})
        self.assertEqual(len(got), 1, got)
        self.assertIn("attest-image", got[0])
        self.assertEqual(check({"i.yml": workflow(push, ATTEST_IMAGE)}), [])

    def test_a_push_elsewhere_is_not_a_ghcr_push(self):
        self.assertEqual(check({"i.yml": workflow(run("docker push registry.example.org/tool:1"))}), [])

    def test_a_registry_bound_build_must_turn_provenance_off(self):
        on = build_push(push="true", tags="ghcr.io/example-org/tool:1")
        got = check({"i.yml": workflow(on, ATTEST_IMAGE)})
        self.assertEqual(len(got), 1, got)
        self.assertIn("provenance: false", got[0])
        off = build_push(push="true", provenance="false", sbom="false", tags="ghcr.io/example-org/tool:1")
        self.assertEqual(check({"i.yml": workflow(off, ATTEST_IMAGE)}), [])

    def test_an_expression_push_and_a_registry_output_are_registry_bound(self):
        expr = build_push(push="${{ github.event_name != 'pull_request' }}", tags="ghcr.io/example-org/tool:1")
        self.assertEqual(len(check({"i.yml": workflow(expr, ATTEST_IMAGE)})), 1)
        out = build_push(outputs="type=image,name=ghcr.io/example-org/tool,push-by-digest=true,push=true")
        self.assertEqual(len(check({"i.yml": workflow(out, ATTEST_IMAGE)})), 1)

    def test_sbom_on_is_refused(self):
        on = build_push(push="true", provenance="false", sbom="true", tags="ghcr.io/example-org/tool:1")
        got = check({"i.yml": workflow(on, ATTEST_IMAGE)})
        self.assertEqual(len(got), 1, got)
        self.assertIn("sbom", got[0])

    def test_a_local_or_file_build_is_not_registry_bound(self):
        load = build_push(load="true", tags="tool:smoke")
        self.assertEqual(check({"i.yml": workflow(load)}), [])
        tar = build_push(outputs="type=docker,dest=/tmp/image/tool.tar")
        self.assertEqual(check({"i.yml": workflow(tar)}), [])

    def test_buildx_build_push_must_turn_provenance_off(self):
        on = run("docker buildx build --platform linux/amd64 \\\n  --push -t ghcr.io/example-org/tool:1 .")
        got = check({"i.yml": workflow(on, ATTEST_IMAGE)})
        self.assertEqual(len(got), 1, got)
        self.assertIn("--provenance=false", got[0])
        off = run("docker buildx build --provenance=false --sbom=false \\\n  --push -t ghcr.io/example-org/tool:1 .")
        self.assertEqual(check({"i.yml": workflow(off, ATTEST_IMAGE)}), [])

    def test_ci_fixture_workflows_are_outside(self):
        push = run("docker push ghcr.io/example-org/peering-fixture-a:1")
        self.assertEqual(check({"peering-fixtures.yml": workflow(push)}), [])
        self.assertEqual(len(check({"other.yml": workflow(push)})), 1)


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
