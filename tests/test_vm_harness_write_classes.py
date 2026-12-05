#!/usr/bin/env python3
"""ops/e2e/vm/founder.sh --write-classes: the harness goatnet opens write classes.

A joining site's admin surfaces (the portal, the id console, the onboard runner)
are built by join-node only once the goatnet opens a write class
(island_write_classes; gate rows I3 and I4), and their admin-write guard refuses
a play whose hosts carry different lists
(ops/ansible/tasks/assert-admin-write-host.yml). So --write-classes N[,N...]
writes the same island_write_classes into both sites' group_vars, as the
harness writes goatnet_hub_site. Whether a class may be opened stays the gate G3
record's: join-node refuses a class G3 has not passed (GB-475), and the harness
does not touch that record. The step is run here as the harness writes it."""
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "ops/e2e/vm" / ("found" + "er.sh")


def lines():
    return SCRIPT.read_text().splitlines()


def classes_step(net="zagros", jsite="beta", classes="2"):
    line = next(l for l in lines() if "zz-vm-write-classes.yml" in l and "on_laptop" in l)
    cmd = re.search(r'on_laptop "cd ~/goatcore/ops/ansible/group_vars && (.*)"$', line).group(1)
    jg = jsite.replace("-", "_") + "_hosts"
    for k, v in (("$JG", jg), ("${NET}", net), ("$NET", net), ("$WRITE_CLASSES", classes)):
        cmd = cmd.replace(k, v)
    return cmd.replace("\\$", "$").replace('\\"', '"')


def run_step(d, classes="2"):
    for g in ("zagros_hosts", "beta_hosts"):
        (Path(d) / g).mkdir(exist_ok=True)
    return subprocess.run(["bash", "-c", classes_step(classes=classes)], cwd=d, capture_output=True, text=True, timeout=30)


def usage(*args):
    return subprocess.run(["bash", str(SCRIPT), *args], capture_output=True, text=True, timeout=30)


class WriteClasses(unittest.TestCase):
    def test_both_sites_carry_the_same_list(self):
        with tempfile.TemporaryDirectory() as d:
            p = run_step(d, "2")
            self.assertEqual(p.returncode, 0, p.stderr)
            got = [yaml.safe_load((Path(d) / g / "zz-vm-write-classes.yml").read_text()) for g in ("zagros_hosts", "beta_hosts")]
            self.assertEqual(got, [{"island_write_classes": [2]}] * 2)

    def test_several_classes_and_a_second_run(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(run_step(d, "1,2").returncode, 0)
            self.assertEqual(run_step(d, "1,2").returncode, 0)
            for g in ("zagros_hosts", "beta_hosts"):
                self.assertEqual(yaml.safe_load((Path(d) / g / "zz-vm-write-classes.yml").read_text()),
                                 {"island_write_classes": [1, 2]}, g)

    def test_the_step_runs_after_the_hub_step(self):
        ls = lines()
        hub = next(i for i, l in enumerate(ls) if "zz-vm-hub.yml" in l and "on_laptop" in l)
        wc = next(i for i, l in enumerate(ls) if "zz-vm-write-classes.yml" in l and "on_laptop" in l)
        self.assertGreater(wc, hub)

    def test_a_class_outside_1_to_5_is_refused(self):
        p = usage("--write-classes", "6", "--joiner-site", "beta")
        self.assertEqual(p.returncode, 2, p.stderr)
        self.assertIn("--write-classes", p.stderr)

    def test_write_classes_needs_a_joining_site(self):
        p = usage("--write-classes", "2")
        self.assertEqual(p.returncode, 2, p.stderr)
        self.assertIn("--joiner-site", p.stderr)

    def test_the_harness_never_writes_the_g3_record(self):
        code = [l for l in lines() if not l.lstrip().startswith("#")]
        self.assertFalse([l for l in code if "island-write-class-g3" in l])

    def test_help_prints_the_option(self):
        p = usage("--help")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("--write-classes N[,N...]", p.stdout)
        self.assertIn("GB-475", p.stdout)


if __name__ == "__main__":
    unittest.main()
