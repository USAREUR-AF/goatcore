"""Regression tests for editing Warrant membership fragments in place."""

import runpy
from pathlib import Path


def test_upsert_resolves_fragment_alias_and_preserves_existing_peer_id(tmp_path):
    writer = runpy.run_path(str(Path(__file__).resolve().parents[1] / "ops/warrant/membership.py"))
    (tmp_path / "_scope.yaml").write_text("version: 1\nscope: zagros\nconverge: enforce\n")
    path = tmp_path / "people.yaml"
    path.write_text(
        "version: 1\nentries:\n"
        "  - peer: fixture-a\n    owner: &operator fixture-operator\n"
        "    reason: fixture\n    grant: [ZAGROS-OBSERVER]\n"
        "  - peer: fixture-b\n    peer_id: peer-b-id\n    owner: *operator\n"
        "    reason: fixture\n    grant: [ZAGROS-OBSERVER]\n"
    )

    entry = {"peer": "fixture-b", "owner": "fixture-operator", "reason": "updated", "grant": ["ZAGROS-OBSERVER"]}
    assert writer["upsert_scope_entry"](tmp_path, entry, "services.yaml") == (path, "replaced")
    assert "&operator fixture-operator" in path.read_text()
    assert writer["load"](path)["entries"][1] == {**entry, "peer_id": "peer-b-id"}
