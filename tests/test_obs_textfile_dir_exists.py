"""obs.yml makes the node-exporter textfile directory before anything writes to it.

The compose tree obs.yml copies carries no expected-vendors/textfile directory
(only expected-vendors/README.md and generate.py are in the repository), so on a
host where nothing else made it, the textfile script's mktemp failed and the
play stopped. A joining site's core node that runs obs.yml is such a host.
"""

import json
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
DIR = "{{ compose_dest_dir }}/expected-vendors/textfile"


def tasks(node):
    """Every task in the play, in order, blocks flattened."""
    for t in node or []:
        if not isinstance(t, dict):
            continue
        if "block" in t:
            yield from tasks(t["block"])
            yield from tasks(t.get("rescue"))
            yield from tasks(t.get("always"))
        else:
            yield t


def makes_dir(t):
    f = t.get("ansible.builtin.file") or t.get("file")
    return isinstance(f, dict) and f.get("path") == DIR and f.get("state") == "directory"


class TextfileDir(unittest.TestCase):
    def test_the_textfile_dir_is_made_before_its_first_writer(self):
        plays = yaml.safe_load((ROOT / "ops/ansible/obs.yml").read_text())
        seq = [t for p in plays for t in tasks(p.get("tasks"))]
        writers = [i for i, t in enumerate(seq) if "expected-vendors/textfile" in json.dumps(t) and not makes_dir(t)]
        self.assertTrue(writers, "obs.yml no longer writes to the textfile dir; drop this test")
        made = [i for i, t in enumerate(seq) if makes_dir(t)]
        self.assertTrue(made and made[0] < writers[0],
                        f"no 'file: path={DIR} state=directory' task before task {writers[0]}: {seq[writers[0]].get('name')}")


if __name__ == "__main__":
    unittest.main()
