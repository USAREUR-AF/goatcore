"""ory_kratos_passwordless and ory_self_service_recovery render as ADR 1319
decision 11 says: off by default, nothing changes; on, WebAuthn runs
passwordless, the recovery flow runs with the code strategy (admin-minted codes),
and the identity schema holds no recovery address.

Run: python3 -m unittest ops/ansible/roles/ory/tests/test_passwordless_render.py
"""
import json
import os
import sys
import tempfile
import unittest

import yaml

sys.path.insert(0, os.path.dirname(__file__))
from passwordless_probe import render  # noqa: E402


def rendered(**overrides):
    with tempfile.TemporaryDirectory() as d:
        render(overrides, d)
        cfg = yaml.safe_load(open(os.path.join(d, "kratos.yaml")))
        schema = json.load(open(os.path.join(d, "identity-schema.json")))
    email = schema["properties"]["traits"]["properties"]["email"]["ory.sh/kratos"]
    return cfg, email


class Passwordless(unittest.TestCase):
    def test_default_changes_nothing(self):
        cfg, email = rendered()
        self.assertIs(cfg["selfservice"]["methods"]["webauthn"]["config"]["passwordless"], False)
        self.assertIs(cfg["selfservice"]["flows"]["recovery"]["enabled"], False)
        self.assertNotIn("code", cfg["selfservice"]["methods"])
        self.assertEqual(email["recovery"], {"via": "email"})
        self.assertIs(cfg["selfservice"]["methods"]["password"]["enabled"], True)

    def test_on_runs_webauthn_passwordless_with_admin_codes_and_no_recovery_address(self):
        cfg, email = rendered(ory_kratos_passwordless=True)
        self.assertIs(cfg["selfservice"]["methods"]["webauthn"]["config"]["passwordless"], True)
        self.assertIs(cfg["selfservice"]["flows"]["recovery"]["enabled"], True)
        self.assertEqual(cfg["selfservice"]["flows"]["recovery"]["use"], "code")
        self.assertIs(cfg["selfservice"]["methods"]["code"]["enabled"], True)
        self.assertNotIn("recovery", email)
        # Passwords keep working until they are turned off separately.
        self.assertIs(cfg["selfservice"]["methods"]["password"]["enabled"], True)

    def test_on_overrides_self_service_recovery(self):
        _, email = rendered(ory_kratos_passwordless=True, ory_self_service_recovery=True)
        self.assertNotIn("recovery", email)

    def test_self_service_recovery_off_alone_drops_the_address(self):
        cfg, email = rendered(ory_self_service_recovery=False)
        self.assertNotIn("recovery", email)
        self.assertIs(cfg["selfservice"]["methods"]["webauthn"]["config"]["passwordless"], False)

    def test_recovery_enabled_alone_is_unchanged(self):
        cfg, email = rendered(ory_recovery_enabled=True)
        self.assertIs(cfg["selfservice"]["flows"]["recovery"]["enabled"], True)
        self.assertEqual(email["recovery"], {"via": "email"})

    def test_password_off_renders_the_password_method_off(self):
        cfg, _ = rendered(ory_kratos_passwordless=True, ory_kratos_password_enabled=False)
        self.assertIs(cfg["selfservice"]["methods"]["password"]["enabled"], False)
        self.assertIs(cfg["selfservice"]["methods"]["webauthn"]["config"]["passwordless"], True)


if __name__ == "__main__":
    unittest.main()
