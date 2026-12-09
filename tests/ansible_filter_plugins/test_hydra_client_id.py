"""hydra_client_id.py: a Hydra OAuth2 client id shaped like a UUID is refused,
so no client can carry a Kratos identity id or a NetBird service-user id.

Run directly: `python3 tests/ansible_filter_plugins/test_hydra_client_id.py`.
"""

import importlib.util
import unittest
from pathlib import Path

FILTERS = Path(__file__).resolve().parents[2] / "ops" / "ansible" / "filter_plugins"
SPEC = importlib.util.spec_from_file_location("hydra_client_id", FILTERS / "hydra_client_id.py")
hydra_client_id = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(hydra_client_id)
shaped = hydra_client_id.hydra_client_id_uuid_shaped


class UuidShapedTest(unittest.TestCase):
    def test_uuid_forms_are_shaped(self):
        for cid in (
            "11111111-1111-4111-8111-111111111111",
            "0F9E8D7C-6B5A-4321-8FED-CBA987654321",
            "0f9e8d7c6b5a43218fedcba987654321",
            "{0f9e8d7c-6b5a-4321-8fed-cba987654321}",
            "urn:uuid:0f9e8d7c-6b5a-4321-8fed-cba987654321",
            " 0f9e8d7c-6b5a-4321-8fed-cba987654321 ",
        ):
            with self.subTest(cid=cid):
                self.assertTrue(shaped(cid))

    def test_names_the_repo_uses_are_not(self):
        for cid in (
            "netbird-dashboard",
            "netbird-dashboard-zagros",
            "oauth2-proxy-compliance",
            "ext-ledger",
            "grafana-beta",
            "0f9e8d7c-6b5a-4321-8fed-cba987654321-zagros",
            "0f9e8d7c-6b5a-4321-8fed-cba98765432",
            "",
            None,
        ):
            with self.subTest(cid=cid):
                self.assertFalse(shaped(cid))

    def test_registered_as_a_filter(self):
        filters = hydra_client_id.FilterModule().filters()
        self.assertIs(filters["hydra_client_id_uuid_shaped"], shaped)


if __name__ == "__main__":
    unittest.main()
