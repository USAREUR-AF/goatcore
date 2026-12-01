#!/usr/bin/env python3
"""ops/e2e/vm/founder.sh: a joining site's copied group_vars carry no SPIRE trust domain.

The harness gives the joining site every group_vars file of the founder but its
vars.yml. goatlite's spire.yml pins the founder's SPIRE trust domain, and join-node
refuses a joining site under the founder's name (GB-464): every site runs its own
(ADR 1164). The copy step drops that line, so the joining site derives
<site_id>.<site_dns_zone> as the spire role does. The step is run here, as the
harness writes it, against a founder's group_vars."""
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "ops/e2e/vm" / ("found" + "er.sh")

SPIRE_YML = (
    "---\n"
    "spire_trust_domain: \"zagros.zagros.lan\"\n"
    "goat_zenoh_extra_ca_paths:\n"
    "  - \"/opt/spire/data/server/spire-ca.pem\"\n"
    "spire_federation_enabled: false\n"
)


class JoinerSpireName(unittest.TestCase):
    def copy_step(self):
        line = next(l for l in SCRIPT.read_text().splitlines()
                    if "for f in ${NET}_hosts/*.yml" in l and "cp " in l)
        cmd = re.search(r'on_laptop "cd ~/goatcore/ops/ansible/group_vars && (.*?) && cat > /tmp/joiner\.yml"', line).group(1)
        return (cmd.replace("${NET}", "zagros").replace("$JG", "beta_hosts").replace("${JUP}", "BETA")
                .replace('\\"', '"').replace("\\$", "$"))

    def test_the_copy_drops_the_founders_trust_domain_and_keeps_the_rest(self):
        with tempfile.TemporaryDirectory() as d:
            founder = Path(d) / "zagros_hosts"
            founder.mkdir()
            (founder / "vars.yml").write_text("site_id: zagros\n")
            (founder / "spire.yml").write_text(SPIRE_YML)
            (founder / "pins.yml").write_text("spire_server_image: example\n")
            p = subprocess.run(["bash", "-c", self.copy_step()], cwd=d, capture_output=True, text=True, timeout=30)
            self.assertEqual(p.returncode, 0, p.stderr)
            joiner = Path(d) / "beta_hosts"
            self.assertFalse((joiner / "vars.yml").exists(), "vars.yml is the joining site's own")
            spire = (joiner / "spire.yml").read_text()
            self.assertNotIn("spire_trust_domain", spire)
            self.assertEqual(spire, SPIRE_YML.replace("spire_trust_domain: \"zagros.zagros.lan\"\n", ""))
            self.assertEqual((joiner / "pins.yml").read_text(), "spire_server_image: example\n")
            self.assertIn("spire_trust_domain", (founder / "spire.yml").read_text(), "the founder keeps its name")


    def test_both_sites_declare_spire_federation_with_each_other(self):
        # ADR 1164 D2: join-node refuses a joining site and founder that do not
        # federate (GB-467). The step writes one file per site, after spire.yml.
        import yaml
        line = next(l for l in SCRIPT.read_text().splitlines() if "zz-vm-spire-federation.yml" in l and "on_laptop" in l)
        cmd = re.search(r'on_laptop "cd ~/goatcore/ops/ansible/group_vars && (.*)"$', line).group(1)
        cmd = (cmd.replace("${NET}", "zagros").replace("$NET", "zagros").replace("$JSITE", "beta").replace("$JG", "beta_hosts")
               .replace("$NODE", "beta-core-1").replace("$zone", "zagros.lan").replace('\\"', '"'))
        with tempfile.TemporaryDirectory() as d:
            for g in ("zagros_hosts", "beta_hosts"):
                (Path(d) / g).mkdir()
            p = subprocess.run(["bash", "-c", cmd], cwd=d, capture_output=True, text=True, timeout=30)
            self.assertEqual(p.returncode, 0, p.stderr)
            for group, td, host in (("beta_hosts", "zagros.zagros.lan", "mgmt-zagros-01"), ("zagros_hosts", "beta.zagros.lan", "beta-core-1")):
                doc = yaml.safe_load((Path(d) / group / "zz-vm-spire-federation.yml").read_text())
                self.assertEqual(doc["spire_federation_enabled"], True)
                self.assertEqual(doc["spire_federation_publish_bundle_endpoint"], True)
                self.assertEqual(doc["spire_federation_bundle_host_bind"], "{{ mesh_ip_a }}")
                self.assertEqual(doc["spire_federates_with"], [{
                    "trust_domain": td,
                    "endpoint_spiffe_id": f"spiffe://{td}/spire/server",
                    "bundle_endpoint_url": f"https://{{{{ hostvars['{host}'].mesh_ip_a }}}}:8443",
                    "bootstrap_from": host,
                }], group)


if __name__ == "__main__":
    unittest.main()
