"""luks-unlock starts each service that requires a LUKS volume's mount
(`systemd_requires`) once the volume is mounted. A reboot leaves a volume with no
boot-time unlock (passphrase) locked, so Docker and containerd fail their
RequiresMountsFor dependency at boot. When the LUKS play runs again after the
baseline's reboot, it reopens and mounts the volume, and must then start them, so
the phase ends with them active.

- A service installed on the host and not active is started (a change).
- A service already active is left alone (no change).
- A service not installed yet (the LUKS run before the baseline installs Docker)
  is skipped, saying so (no change).

The test runs the role's tasks/start-mount-consumers.yml on localhost only
(connection local, no privilege) with systemctl and mountpoint as stand-ins on
PATH that log every call. It also checks that main.yml runs those tasks after it
mounts each volume, with systemd's units reloaded first.

Skipped, and saying so, when ansible-playbook is not on PATH.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

import yaml

HERE = Path(__file__).resolve().parent
TASKS = HERE.parent / "tasks"
START = TASKS / "start-mount-consumers.yml"


def run(units):
    """units: {unit: 'active' | 'inactive' | 'absent'}, all required by one
    volume mounted at a temporary directory. Returns (rc, output, calls)."""
    with tempfile.TemporaryDirectory() as tmp:
        mp = Path(tmp) / "docker-data"
        mp.mkdir()
        vols = [{"name": "docker-data", "mount_point": str(mp), "systemd_requires": list(units)}]
        b = Path(tmp) / "bin"
        b.mkdir()
        log = Path(tmp) / "calls.log"
        cases = "".join(f'  *" {u}") state={s};;\n' for u, s in units.items())
        (b / "systemctl").write_text(
            '#!/bin/bash\necho "systemctl $*" >> "$STUB_LOG"\n'
            f'case " $*" in\n{cases}esac\n'
            'case "$1" in\n'
            '  cat) [ "$state" != absent ];;\n'
            '  is-active) [ "$state" = active ];;\n'
            '  start) exit 0;;\n'
            '  *) exit 0;;\n'
            'esac\n')
        (b / "mountpoint").write_text('#!/bin/bash\necho "mountpoint $*" >> "$STUB_LOG"\nexit 0\n')
        for f in b.iterdir():
            f.chmod(0o755)
        play = [{"hosts": "localhost", "gather_facts": False, "vars": {"luks_volumes": vols},
                 "tasks": yaml.safe_load(START.read_text())}]
        (Path(tmp) / "play.yml").write_text(yaml.safe_dump(play, sort_keys=False))
        env = dict(os.environ, PATH=f"{b}:{os.environ['PATH']}", STUB_LOG=str(log), ANSIBLE_NOCOLOR="1",
                   ANSIBLE_RETRY_FILES_ENABLED="0", ANSIBLE_LOCALHOST_WARNING="False")
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", "-c", "local",
                            "-e", json.dumps({"ansible_python_interpreter": sys.executable}),
                            f"{tmp}/play.yml"], env=env, capture_output=True, text=True)
        return r.returncode, r.stdout + r.stderr, log.read_text() if log.exists() else ""


def recap_changed(out):
    line = [ln for ln in out.splitlines() if ln.startswith("localhost") and "changed=" in ln][-1]
    return int(line.split("changed=")[1].split()[0])


@unittest.skipUnless(shutil.which("ansible-playbook"), "ansible-playbook is not on PATH")
class StartsMountConsumers(unittest.TestCase):
    def test_main_starts_them_after_mounting_with_units_reloaded(self):
        main = yaml.safe_load((TASKS / "main.yml").read_text())
        names = [t.get("name", "") for t in main]
        mount = next(i for i, n in enumerate(names) if n.startswith("Mount each LUKS volume now"))
        start = next(i for i, t in enumerate(main) if t.get("ansible.builtin.include_tasks") == "start-mount-consumers.yml")
        self.assertGreater(start, mount)
        between = main[mount + 1:start]
        self.assertTrue(any(t.get("ansible.builtin.meta") == "flush_handlers" for t in between),
                        "the RequiresMountsFor drop-ins are loaded (reload systemd) before a service starts")

    def test_an_inactive_installed_service_is_started(self):
        rc, out, calls = run({"docker.service": "inactive", "containerd.service": "inactive"})
        self.assertEqual(rc, 0, out)
        self.assertIn("systemctl start docker.service", calls)
        self.assertIn("systemctl start containerd.service", calls)
        # The recap counts a changed task once, whatever its loop started.
        self.assertEqual(recap_changed(out), 1, out)

    def test_an_active_service_is_left_alone(self):
        rc, out, calls = run({"docker.service": "active"})
        self.assertEqual(rc, 0, out)
        self.assertNotIn("systemctl start", calls)
        self.assertEqual(recap_changed(out), 0, out)

    def test_a_service_not_installed_yet_is_skipped_saying_so(self):
        rc, out, calls = run({"docker.service": "absent"})
        self.assertEqual(rc, 0, out)
        self.assertNotIn("systemctl start", calls)
        self.assertIn("docker.service is not installed", out)
        self.assertEqual(recap_changed(out), 0, out)


if __name__ == "__main__":
    unittest.main(verbosity=2)
