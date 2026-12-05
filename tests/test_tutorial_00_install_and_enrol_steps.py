#!/usr/bin/env python3
"""Tutorial 0 gives every command a reader needs before section 6's enrolment.

  * NetBird is installed with commands on the page, for Ubuntu and for macOS,
    like every other tool in section 1;
  * section 5 says that a run without a terminal needs --yes (GB-008);
  * section 6 says how to make the setup key in the dashboard, and that
    --show-setup-key needs a terminal (GB-434).
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PAGE = ROOT / "docs/tutorials/00-goatlite.md"


class InstallAndEnrolSteps(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.s = PAGE.read_text()

    def test_netbird_is_installed_by_a_command_on_both_systems(self):
        self.assertNotIn("install it from `https://docs.netbird.io", self.s)
        self.assertIn("sudo apt install -y netbird", self.s)
        self.assertIn("brew install netbirdio/tap/netbird", self.s)

    def test_a_run_without_a_terminal_is_told_to_pass_yes(self):
        self.assertRegex(self.s, r"GB-008: add `--yes`")

    def test_the_setup_key_steps_name_the_dashboard_and_the_terminal(self):
        self.assertIn("open Setup Keys, and create a key that can be used once", self.s)
        self.assertIn("GB-434", self.s)


if __name__ == "__main__":
    unittest.main()
