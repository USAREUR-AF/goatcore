"""generate-relays.sh names every relay host of an env in a group of that env's
own ([<env>_relay_hosts]), so a fleet-pins component can name one goatnet's
relays: relay_servers and goat_relay_hosts carry the same names in every
goatnet's inventory.

Hermetic: the generator runs from a copy, with terraform, aws and aws-vault
stubbed on PATH, for the example goatnet zagros-dev."""
import configparser
import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
INV = ROOT / "ops/ansible/inventory"

TERRAFORM = r"""#!/usr/bin/env bash
case "$*" in
  *"-json relays") echo '{"alpha":{"public_ip":"203.0.113.10","region":"eu-central-1","instance_id":"i-0aaa","ssh_key_secret_name":"stub/alpha/ssh","rathole_secret_name":"stub/alpha/rathole","relay_url":"relay-alpha.example.org"},"bravo":{"public_ip":"203.0.113.11","region":"eu-west-1","instance_id":"i-0bbb","ssh_key_secret_name":"stub/bravo/ssh","rathole_secret_name":"stub/bravo/rathole","relay_url":"relay-bravo.example.org"}}' ;;
  *"-json ansible_ssm_bucket") echo '"stub-ssm-bucket"' ;;
  *"-json goat_relays") echo "${STUB_GOAT_RELAYS:-{\}}" ;;
  *) exit 1 ;;
esac
"""
AWS = "#!/usr/bin/env bash\necho STUB-PRIVATE-KEY\n"
AWS_VAULT = '#!/usr/bin/env bash\nshift 3\n[[ "${1:-}" == "--" ]] && shift\nexec "$@"\n'


class GoatnetRelayGroup(unittest.TestCase):
    def generate(self, goat_relays="{}"):
        work = pathlib.Path(self.enterContext(tempfile.TemporaryDirectory()))
        bin_ = work / "bin"
        bin_.mkdir()
        for name, text in (("terraform", TERRAFORM), ("aws", AWS), ("aws-vault", AWS_VAULT)):
            (bin_ / name).write_text(text)
            (bin_ / name).chmod(0o755)
        repo = work / "repo"
        (repo / "ops/ansible/inventory").mkdir(parents=True)
        (repo / "terraform-zagros-dev").mkdir()
        for f in ("generate-relays.sh", "relay-tls-posture.sh"):
            shutil.copy(INV / f, repo / "ops/ansible/inventory" / f)
        env = dict(os.environ, PATH=f"{bin_}:{os.environ['PATH']}", HOME=str(work / "home"), AWS_VAULT="",
                   RELAY_TLS_POSTURE_ZAGROS_DEV="self-signed", RELAY_SSH_KEY_DIR=str(work / "keys"),
                   STUB_GOAT_RELAYS=goat_relays)
        r = subprocess.run(["bash", str(repo / "ops/ansible/inventory/generate-relays.sh"), "zagros-dev",
                            "terraform-zagros-dev", "aws-vault"], cwd=repo, env=env, capture_output=True, text=True,
                           timeout=120)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        cp = configparser.ConfigParser(allow_no_value=True, delimiters=(" ",), strict=False)
        cp.optionxform = str
        cp.read_string((repo / "ops/ansible/inventory/hosts-zagros-dev.ini").read_text())
        return cp

    def test_the_env_group_names_every_relay_server(self):
        inv = self.generate()
        self.assertEqual(sorted(inv["zagros_dev_relay_hosts"]), ["relay-alpha", "relay-bravo"])
        self.assertEqual(sorted(inv["relay_servers"]), ["relay-alpha", "relay-bravo"])

    def test_the_env_group_also_names_the_goat_relay_tier(self):
        inv = self.generate('{"charlie":{"public_ip":"203.0.113.12","region":"eu-central-1","instance_id":"i-0ccc","relay_url":"relay-charlie.example.org"}}')
        self.assertEqual(sorted(inv["zagros_dev_relay_hosts"]), ["goat-relay-charlie", "relay-alpha", "relay-bravo"])
        self.assertEqual(sorted(inv["goat_relay_hosts"]), ["goat-relay-charlie"])


if __name__ == "__main__":
    unittest.main()
