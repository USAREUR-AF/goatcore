"""replace-single-use-setup-keys.sh mints reusable keys only with a usage bound of
2 to 100 and an expiry of 1 to 365 days: to NetBird a limit of 0 is unlimited and an
expiry of 0 never expires. Each bad value is refused before anything is read."""
import os
import subprocess
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "ops/scripts/replace-single-use-setup-keys.sh"


def run(*args, **env):
    e = {k: v for k, v in os.environ.items() if not k.startswith("GOAT_REPLACEMENT_")}
    e.update(env)
    return subprocess.run(["bash", str(SCRIPT), "zagros", *args], capture_output=True, text=True, env=e, timeout=30)


class Bounds(unittest.TestCase):
    def test_a_limit_outside_2_to_100_is_refused(self):
        for limit in ("0", "1", "101", "x", "", "05"):
            r = run("--limit", limit)
            self.assertEqual(r.returncode, 2, limit)
            self.assertIn("GOAT_REPLACEMENT_USAGE_LIMIT must be", r.stderr, limit)

    def test_an_expiry_outside_1_to_365_days_is_refused(self):
        for days in ("0", "366", "-1"):
            r = run(GOAT_REPLACEMENT_TTL_DAYS=days)
            self.assertEqual(r.returncode, 2, days)
            self.assertIn("GOAT_REPLACEMENT_TTL_DAYS must be", r.stderr, days)

    def test_bounded_values_pass_the_check(self):
        r = run("--limit", "5", GOAT_REPLACEMENT_TTL_DAYS="90")
        self.assertNotIn("must be", r.stderr)


if __name__ == "__main__":
    unittest.main()
