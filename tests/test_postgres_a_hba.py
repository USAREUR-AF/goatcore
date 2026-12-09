"""goat's blocks in postgres-a's pg_hba.conf and pg_ident.conf (design row 5).

ops/ansible/files/postgres-a-hba.py keeps marked blocks in the server's
hba_file, edited in place: the local block above the first line matching
`local all all trust`, further blocks above their own anchors, and the ident
block at the end of the ident_file. Other tasks add their own lines to the
same file. tasks/postgres-a-hba.yml runs the script after
postgres-a is ready in mgmt-host.yml and site-bootstrap.yml.

Checked:
  - the local block sits above its anchor line, an extra block above its
    anchor, the ident block at the end of pg_ident.conf;
  - a rerun does not stack: the same input gives the same file, and the
    script writes nothing and does not reload;
  - lines other tasks add stay through a writer run, and a line added after
    the writer stays through the next run;
  - an emptied list takes its block out, giving back the file as it was;
  - refused before anything is written: trust, a local line for database all
    and user all, a line of another type, an ident line that is not three
    fields, an anchor no line matches, an unclosed block;
  - the loaded-rules check names a block line that is not a rule and a block
    that is not above its anchor;
  - the task, run by Ansible against a stand-in docker, passes the anchors
    intact and reports changed only when a file changed;
  - both playbooks include the task after they wait for postgres-a.

Run: python3 -m pytest tests/test_postgres_a_hba.py
"""
import base64
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[1]
ANSIBLE = ROOT / "ops/ansible"
SCRIPT = ANSIBLE / "files/postgres-a-hba.py"
IMAGE_HBA = (ROOT / "ops/postgres/spock/conf/pg_hba.conf").read_text()
LOCAL_ANCHOR = r"^\s*local\s+all\s+all\s+trust(\s|$)"
EXTRA_ANCHOR = r"^\s*host\s+all\s+monitoring\s"

spec = importlib.util.spec_from_file_location("postgres_a_hba", SCRIPT)
hba = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hba)

# Lines other tasks add (example addresses).
APPENDED = [
    "host all spire 192.0.2.0/24 scram-sha-256",
    "host all admit_audit 192.0.2.0/24 scram-sha-256",
    "host kratos goat_identity_revoker 192.0.2.0/24 scram-sha-256",
    "host id_console_onboard,id_console_orgs id_console 192.0.2.0/24 scram-sha-256",
    "host portal_registry portal 192.0.2.0/24 scram-sha-256",
]
LOCAL_LINES = ["local spire spire peer map=goat"]
IDENT_LINES = ["goat 1000 spire"]
IDENT_BASE = "# PostgreSQL User Name Maps\n# MAPNAME SYSTEM-USERNAME PG-USERNAME\n"


def local_block(lines):
    return {"name": "local", "anchor": LOCAL_ANCHOR, "types": ["local"], "lines": lines}


def extra_block(lines):
    return {"name": "extra", "anchor": EXTRA_ANCHOR, "types": ["host"], "lines": lines}


EXTRA_LINE = "host probe_db probe 192.0.2.10/32 scram-sha-256"


# An image whose pg_hba.conf predates the five lines (each role adds only a
# line it does not find).
OLD_IMAGE_HBA = "".join(l + "\n" for l in IMAGE_HBA.splitlines()
                        if l.split()[:3] not in [a.split()[:3] for a in APPENDED])


def with_appended(text):
    return text + "".join(line + "\n" for line in APPENDED)


class Render(unittest.TestCase):
    def test_local_block_sits_above_the_first_local_all_all_trust(self):
        out, where = hba.render_hba(IMAGE_HBA, [local_block(LOCAL_LINES)])
        lines = out.splitlines()
        trust = next(i for i, l in enumerate(lines) if l.startswith("local") and l.split()[3] == "trust")
        self.assertEqual(lines[trust - 3:trust],
                         ["# --- BEGIN goat local ---", LOCAL_LINES[0], "# --- END goat local ---"])
        first, last, anchor_at = where["local"]
        self.assertEqual((first, last, anchor_at), (trust - 1, trust - 1, trust + 1))

    def test_extra_block_sits_above_its_anchor(self):
        out, _ = hba.render_hba(IMAGE_HBA, [local_block([]), extra_block([EXTRA_LINE])])
        lines = out.splitlines()
        at = next(i for i, l in enumerate(lines) if l.split()[:3] == ["host", "all", "monitoring"])
        self.assertEqual(lines[at - 2], EXTRA_LINE)

    def test_a_rerun_does_not_stack(self):
        blocks = [local_block(LOCAL_LINES), extra_block([EXTRA_LINE])]
        once, _ = hba.render_hba(with_appended(OLD_IMAGE_HBA), blocks)
        twice, _ = hba.render_hba(once, blocks)
        self.assertEqual(once, twice)
        self.assertEqual(once.count("BEGIN goat local"), 1)
        ident_once = hba.render_ident(IDENT_BASE, IDENT_LINES)
        self.assertEqual(hba.render_ident(ident_once, IDENT_LINES), ident_once)

    def test_the_appenders_lines_survive_a_writer_run(self):
        before = with_appended(OLD_IMAGE_HBA)
        out, _ = hba.render_hba(before, [local_block(LOCAL_LINES)])
        for line in APPENDED:
            self.assertEqual(out.splitlines().count(line), 1, line)
        # Every line outside the block is kept, in order.
        self.assertEqual([l for l in out.splitlines() if l not in
                          ("# --- BEGIN goat local ---", LOCAL_LINES[0], "# --- END goat local ---")],
                         before.splitlines())

    def test_an_appender_after_a_writer_run_finds_its_line_and_the_next_run_keeps_a_new_one(self):
        out, _ = hba.render_hba(IMAGE_HBA, [local_block(LOCAL_LINES)])
        new = "host goat_admin admit_audit 192.0.2.0/24 scram-sha-256"
        out += new + "\n"                      # a role adds a line after the writer
        again, _ = hba.render_hba(out, [local_block(LOCAL_LINES)])
        self.assertEqual(again, out)
        self.assertEqual(again.splitlines()[-1], new)

    def test_an_emptied_list_takes_its_block_out(self):
        base = with_appended(OLD_IMAGE_HBA)
        out, _ = hba.render_hba(base, [local_block(LOCAL_LINES), extra_block([EXTRA_LINE])])
        back, where = hba.render_hba(out, [local_block([])])
        self.assertEqual(back, base)
        self.assertEqual(where, {})
        self.assertEqual(hba.render_ident(hba.render_ident(IDENT_BASE, IDENT_LINES), []), IDENT_BASE)

    def test_the_ident_block_goes_at_the_end(self):
        out = hba.render_ident(IDENT_BASE, IDENT_LINES)
        self.assertTrue(out.endswith("# --- BEGIN goat ident ---\ngoat 1000 spire\n# --- END goat ident ---\n"))
        self.assertTrue(out.startswith(IDENT_BASE))


class Refusals(unittest.TestCase):
    def refused(self, spec_):
        with self.assertRaises(hba.Refused):
            hba.check_spec(spec_)

    def test_trust_is_refused(self):
        self.refused({"hba_blocks": [local_block(["local spire spire trust"])]})
        self.refused({"hba_blocks": [extra_block(["host probe_db probe 192.0.2.10/32 trust"])]})

    def test_a_local_line_for_all_databases_and_users_is_refused(self):
        self.refused({"hba_blocks": [local_block(["local all all peer"])]})

    def test_a_line_of_another_type_is_refused(self):
        self.refused({"hba_blocks": [local_block(["host spire spire 192.0.2.0/24 scram-sha-256"])]})

    def test_a_short_line_is_refused(self):
        self.refused({"hba_blocks": [local_block(["local spire peer"])]})

    def test_an_ident_line_that_is_not_three_fields_is_refused(self):
        self.refused({"hba_blocks": [], "ident_lines": ["goat 1000"]})

    def test_duplicate_or_reserved_block_names_are_refused(self):
        self.refused({"hba_blocks": [local_block([]), local_block([])]})
        self.refused({"hba_blocks": [dict(local_block([]), name="ident")]})

    def test_an_anchor_no_line_matches_is_refused(self):
        with self.assertRaises(hba.Refused):
            hba.render_hba("host all all 127.0.0.1/32 scram-sha-256\n", [local_block(LOCAL_LINES)])

    def test_an_unclosed_block_is_refused(self):
        with self.assertRaises(hba.Refused):
            hba.render_hba("# --- BEGIN goat local ---\n" + IMAGE_HBA, [local_block(LOCAL_LINES)])


class LoadedCheck(unittest.TestCase):
    def rules_of(self, text, broken=()):
        return [(i, "invalid" if i in broken else "") for i, l in enumerate(text.splitlines(), 1) if hba.is_rule(l)]

    def test_a_good_file_passes(self):
        out, where = hba.render_hba(IMAGE_HBA, [local_block(LOCAL_LINES)])
        self.assertEqual(hba.check_loaded(self.rules_of(out), [], where, {"local": LOCAL_LINES}), [])

    def test_a_block_line_with_an_error_is_named(self):
        out, where = hba.render_hba(IMAGE_HBA, [local_block(LOCAL_LINES)])
        n = where["local"][0]
        problems = hba.check_loaded(self.rules_of(out, broken={n}), [], where, {"local": LOCAL_LINES})
        self.assertTrue(any(f"line {n}" in p for p in problems), problems)
        self.assertTrue(any("not loaded" in p for p in problems), problems)

    def test_an_ident_error_is_named(self):
        out, where = hba.render_hba(IMAGE_HBA, [local_block(LOCAL_LINES)])
        self.assertEqual(hba.check_loaded(self.rules_of(out), ["bad map"], where, {"local": LOCAL_LINES}),
                         ["pg_ident.conf: bad map"])

    def test_a_block_below_its_anchor_is_named(self):
        problems = hba.check_loaded([(5, ""), (9, "")], [], {"local": (9, 9, 5)}, {"local": LOCAL_LINES})
        self.assertTrue(any("not above its anchor" in p for p in problems), problems)


# --- the script against a stand-in container -----------------------------------

FAKE_DOCKER = textwrap.dedent("""\
    #!/usr/bin/env python3
    # Stand-in docker for postgres-a-hba.py: the container's files live under
    # FAKE_ROOT; psql answers SHOW, the reload and the two rule views.
    import json, os, sys
    root = os.environ["FAKE_ROOT"]
    a = sys.argv[1:]
    with open(os.environ["FAKE_DOCKER_LOG"], "a") as log:
        log.write(json.dumps(a) + "\\n")
    def path(p):
        return root + p
    if "psql" in a:
        sql = a[a.index("-c") + 1]
        if sql == "SHOW hba_file":
            print("/srv/hba/pg_hba.conf")
        elif sql == "SHOW ident_file":
            print("/srv/ident/pg_ident.conf")
        elif "pg_hba_file_rules" in sql:
            for i, l in enumerate(open(path("/srv/hba/pg_hba.conf")).read().splitlines(), 1):
                s = l.strip()
                if s and not s.startswith("#"):
                    print(f"{i}\\t" + ("" if len(s.split()) >= 4 else "invalid"))
        sys.exit(0)
    if "cat > \\"$1\\"" in a:
        open(path(a[-1]), "w").write(sys.stdin.read())
    elif "sh" in a:
        p = path(a[-1])
        if os.path.exists(p):
            sys.stdout.write(open(p).read())
    """)


class StandIn(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        (self.tmp / "bin").mkdir()
        tool = self.tmp / "bin/docker"
        tool.write_text(FAKE_DOCKER)
        tool.chmod(0o755)
        self.root = self.tmp / "root"
        (self.root / "srv/hba").mkdir(parents=True)
        (self.root / "srv/ident").mkdir(parents=True)
        self.hba = self.root / "srv/hba/pg_hba.conf"
        self.ident = self.root / "srv/ident/pg_ident.conf"
        self.hba.write_text(with_appended(OLD_IMAGE_HBA))
        self.ident.write_text(IDENT_BASE)
        self.log = self.tmp / "docker.log"
        self.log.write_text("")
        self.env = dict(os.environ, PATH=f"{self.tmp / 'bin'}:{os.environ['PATH']}",
                        FAKE_ROOT=str(self.root), FAKE_DOCKER_LOG=str(self.log), ANSIBLE_NOCOLOR="1")

    def calls(self):
        return [json.loads(l) for l in self.log.read_text().splitlines()]

    def writes(self):
        return [c for c in self.calls() if 'cat > "$1"' in c]

    def reloads(self):
        return [c for c in self.calls() if "SELECT pg_reload_conf()" in c]


class Script(StandIn):
    def run_script(self, spec_, ok=True):
        r = subprocess.run([sys.executable, str(SCRIPT), "postgres-a",
                            base64.b64encode(json.dumps(spec_).encode()).decode()],
                           env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode == 0, ok, r.stdout + r.stderr)
        return json.loads(r.stdout.splitlines()[-1]) if ok else r.stderr

    def test_writes_once_then_a_rerun_changes_nothing(self):
        spec_ = {"hba_blocks": [local_block(LOCAL_LINES)], "ident_lines": IDENT_LINES}
        self.assertEqual(self.run_script(spec_), {"hba_changed": True, "ident_changed": True})
        self.assertEqual((len(self.writes()), len(self.reloads())), (2, 1))
        written = self.hba.read_text()
        self.assertEqual(self.run_script(spec_), {"hba_changed": False, "ident_changed": False})
        self.assertEqual((len(self.writes()), len(self.reloads())), (2, 1))
        self.assertEqual(self.hba.read_text(), written)
        for line in APPENDED:
            self.assertEqual(written.splitlines().count(line), 1, line)

    def test_nothing_set_and_no_block_reads_and_checks_nothing_more(self):
        before = self.hba.read_text()
        self.assertEqual(self.run_script({"hba_blocks": [local_block([])], "ident_lines": []}),
                         {"hba_changed": False, "ident_changed": False})
        self.assertEqual(self.writes(), [])
        self.assertFalse(any("pg_hba_file_rules" in " ".join(c) for c in self.calls()))
        self.assertEqual(self.hba.read_text(), before)

    def test_a_refused_line_writes_nothing(self):
        err = self.run_script({"hba_blocks": [local_block(["local spire spire trust"])]}, ok=False)
        self.assertIn("names trust", err)
        self.assertEqual(self.calls(), [])

    def test_a_block_line_the_server_rejects_fails_after_the_write(self):
        # 'local spire spire' passes the field-count refusal only with a
        # fourth field; the stand-in rejects nothing that has four, so make the
        # anchor's own line short to see the check fire.
        self.hba.write_text(IMAGE_HBA.replace("local    all              all                          trust",
                                              "local    all              all                          trust\nlocal broken"))
        err = self.run_script({"hba_blocks": [local_block(LOCAL_LINES)]}, ok=False)
        self.assertIn("invalid", err)


class Task(StandIn):
    def setUp(self):
        super().setUp()
        if not shutil.which("ansible-playbook"):
            if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
                self.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
            self.skipTest("ansible-playbook is required")

    def play(self, vars_):
        play = self.tmp / "play" / "play.yml"
        play.parent.mkdir(exist_ok=True)
        (play.parent / "files").mkdir(exist_ok=True)
        shutil.copy(SCRIPT, play.parent / "files" / SCRIPT.name)
        play.write_text(textwrap.dedent(f"""\
            - hosts: localhost
              connection: local
              gather_facts: false
              vars: {json.dumps(vars_)}
              tasks:
                - ansible.builtin.include_tasks: {ANSIBLE / 'tasks/postgres-a-hba.yml'}
            """))
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", str(play)],
                           env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r.stdout

    def test_the_task_places_the_blocks_and_a_rerun_is_ok_not_changed(self):
        vars_ = {"postgres_a_hba_local_lines": LOCAL_LINES, "postgres_a_ident_lines": IDENT_LINES,
                 "postgres_a_hba_extra_blocks": [extra_block([EXTRA_LINE])],
                 "ansible_python_interpreter": sys.executable}
        self.assertIn("changed=1", self.play(vars_))
        lines = self.hba.read_text().splitlines()
        trust = next(i for i, l in enumerate(lines) if l.split()[:4] == ["local", "all", "all", "trust"])
        self.assertEqual(lines[trust - 2], LOCAL_LINES[0])
        at = next(i for i, l in enumerate(lines) if l.split()[:3] == ["host", "all", "monitoring"])
        self.assertEqual(lines[at - 2], EXTRA_LINE)
        self.assertIn("goat 1000 spire", self.ident.read_text())
        self.assertIn("changed=0", self.play(vars_))

    def test_the_task_with_nothing_set_changes_nothing(self):
        before = self.hba.read_text()
        self.assertIn("changed=0", self.play({"ansible_python_interpreter": sys.executable}))
        self.assertEqual(self.hba.read_text(), before)


class Playbooks(unittest.TestCase):
    def tasks_named(self, playbook):
        names = []

        def walk(items):
            for t in items or []:
                if isinstance(t, dict):
                    names.append((t.get("name", ""), t))
                    for key in ("block", "rescue", "always", "tasks"):
                        walk(t.get(key))
        walk(yaml.safe_load((ANSIBLE / playbook).read_text()))
        return names

    def check(self, playbook, wait_name):
        names = [n for n, _ in self.tasks_named(playbook)]
        include = [i for i, (n, t) in enumerate(self.tasks_named(playbook))
                   if t.get("ansible.builtin.include_tasks") == "tasks/postgres-a-hba.yml"]
        self.assertEqual(len(include), 1, playbook)
        self.assertEqual(names.index(wait_name) + 1, include[0], playbook)

    def test_mgmt_host_runs_the_writer_after_postgres_a_is_ready(self):
        self.check("mgmt-host.yml", "Wait for postgres-a ready")

    def test_site_bootstrap_spock_only_runs_the_writer_after_postgres_a_is_ready(self):
        self.check("site-bootstrap.yml", "wait for postgres-a ready")


if __name__ == "__main__":
    unittest.main()
