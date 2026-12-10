"""spire-server's datastore over postgres-a's Unix socket (design row 5).

docs/design/validated-encryption-every-hop.md row 5: spire-server shares a host
with postgres-a, so with spire_datastore_socket true it connects over
postgres-a's socket, in the postgres-a-run volume both containers mount, and
Postgres authenticates it by its uid. roles/spire/tasks/datastore-socket.yml
checks postgres-a's mount, the volume's owner and the image's passwd entry
before it writes the socket-peer block (tasks/postgres-a-hba.yml), and
datastore-socket-off.yml takes the block out when the switch is off.

Checked:
  - compose: postgres-a keeps its socket in the postgres-a-run volume;
    spire-server mounts the volume .env.spire names, or an empty one of its own,
    and starts after postgres-a is healthy; `docker compose config` both ways;
  - server.conf: off renders the TCP connection string as before, on the socket
    one with no password; .env.spire names postgres-a-run only when on;
  - the tasks on: the socket-peer block with spire-server's passwd name, after
    the mount, owner and passwd checks; each check refuses before anything is
    written (no mount, another volume, a root-owned or missing volume
    directory, read on the host, no passwd entry);
  - a non-boolean switch is refused; off runs no docker command;
  - a connection string of the deployment's own: refused with the switch on,
    and refused for another host unless it carries sslmode=verify-full;
  - off: the block is taken out, after spire-server is up again;
  - main.yml runs the checks before server.conf, .env.spire and the server's
    start.
The logins themselves run against the image in
ops/postgres/spock/tests/spire-socket/run.sh.

Run: python3 -m pytest tests/test_spire_datastore_socket.py
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import textwrap
import unittest

import jinja2
import yaml

ROOT = Path(__file__).resolve().parents[1]
ROLE = ROOT / "ops/ansible/roles/spire"
COMPOSE = ROOT / "ops/compose/mgmt-host/docker-compose.yml"
SPIRE_COMPOSE = ROOT / "ops/compose/mgmt-host/docker-compose.spire.yml"
TCP_DSN = "dbname=spire user=spire password=${SPIRE_DB_PASSWORD} host=postgres-a port=5432 sslmode=disable"
SOCKET_DSN = "dbname=spire user=spire host=/run/postgresql sslmode=disable"
PASSWD = "spire-server:x:1000:61000::/nonexistent:/usr/sbin/nologin"
BLOCK = {
    "name": "socket-peer",
    "anchor": r"^\s*local\s+all\s+all\s+trust(\s|$)",
    "types": ["local"],
    "lines": ["local all all peer map=postgres-a-local"],
    "ident_lines": ["postgres-a-local postgres all", "postgres-a-local root all",
                    "postgres-a-local spire-server spire"],
}

# Stand-in docker: records argv, answers the three questions the tasks ask.
FAKE_DOCKER = textwrap.dedent("""\
    #!/usr/bin/env python3
    import json, os, sys
    a = sys.argv[1:]
    with open(os.environ["FAKE_DOCKER_LOG"], "a") as log:
        log.write(json.dumps(a) + "\\n")
    if a[:1] == ["inspect"]:
        print(os.environ.get("FAKE_MOUNT", ""))
    elif a[:2] == ["volume", "inspect"]:
        print(os.environ["FAKE_MOUNTPOINT"])
    elif a[:4] == ["exec", "postgres-a", "getent", "passwd"]:
        if not os.environ.get("FAKE_PASSWD"):
            sys.exit(2)
        print(os.environ["FAKE_PASSWD"])
    """)

# Stand-in for tasks/postgres-a-hba.yml: records the blocks it was given.
FAKE_WRITER = textwrap.dedent("""\
    - name: record the blocks
      ansible.builtin.copy:
        content: "{{ postgres_a_hba_blocks | to_json }}"
        dest: "{{ writer_record }}"
    """)


def require_ansible_playbook(case):
    if shutil.which("ansible-playbook"):
        return
    if os.environ.get("GOAT_TEST_REQUIRE_ANSIBLE") == "1":
        case.fail("GOAT_TEST_REQUIRE_ANSIBLE=1 but ansible-playbook is not on PATH")
    case.skipTest("ansible-playbook is required")


def names(tasks):
    return [t.get("name") for t in tasks]


class Compose(unittest.TestCase):
    def test_postgres_a_keeps_its_socket_in_the_named_volume(self):
        cfg = yaml.safe_load(COMPOSE.read_text())
        self.assertIn("postgres-a-run:/run/postgresql", cfg["services"]["postgres-a"]["volumes"])
        self.assertIn("postgres-a-run", cfg["volumes"])

    def test_spire_server_mounts_the_volume_env_spire_names_and_starts_after_postgres_a(self):
        cfg = yaml.safe_load(SPIRE_COMPOSE.read_text())
        srv = cfg["services"]["spire-server"]
        self.assertIn("${SPIRE_DATASTORE_SOCKET_VOLUME:-spire-server-run}:/run/postgresql", srv["volumes"])
        self.assertIn("spire-server-run", cfg["volumes"])
        # The volume takes the owner of the first container that mounts it.
        self.assertEqual(srv["depends_on"]["postgres-a"]["condition"], "service_healthy")
        # Only spire-server shares postgres-a's socket (some compose files are
        # templates, so this reads them as text).
        users = sorted(str(f.relative_to(ROOT)) for f in (ROOT / "ops/compose").rglob("docker-compose*.yml")
                       if "postgres-a-run" in f.read_text())
        self.assertEqual(users, ["ops/compose/mgmt-host/docker-compose.spire.yml",
                                 "ops/compose/mgmt-host/docker-compose.yml"])

    def test_compose_config_off_and_on(self):
        if not shutil.which("docker") or subprocess.run(["docker", "compose", "version"],
                                                        capture_output=True).returncode != 0:
            self.skipTest("docker compose is required")
        image = "registry.example/x@sha256:" + "a" * 64
        env = {"PATH": os.environ["PATH"], "HOME": os.environ.get("HOME", "/tmp"),
               "POSTGRES_SUPERUSER_PASSWORD": "p" * 16, "POSTGRES_SPOCK_IMAGE": image,
               "SIGNAL_SERVER_IMAGE": image, "MGMT_HOST_BOOTSTRAP_IMAGE": image,
               "SPIRE_DB_PASSWORD": "p" * 16}
        required = set(re.findall(r"\$\{([A-Z0-9_]+):\?", COMPOSE.read_text() + SPIRE_COMPOSE.read_text()))
        self.assertLessEqual(required, set(env))
        with tempfile.TemporaryDirectory() as d:
            for value, want in (("", "spire-server-run"), ("postgres-a-run", "postgres-a-run")):
                with self.subTest(value or "unset"):
                    r = subprocess.run(["docker", "compose", "--project-directory", d, "-f", str(COMPOSE),
                                        "-f", str(SPIRE_COMPOSE), "config", "--format", "json"],
                                       env=dict(env, SPIRE_DATASTORE_SOCKET_VOLUME=value),
                                       capture_output=True, text=True)
                    self.assertEqual(r.returncode, 0, r.stderr)
                    cfg = json.loads(r.stdout)

                    def socket(svc):
                        return [(v["type"], v["source"]) for v in cfg["services"][svc]["volumes"]
                                if v["target"] == "/run/postgresql"]
                    self.assertEqual(socket("postgres-a"), [("volume", "postgres-a-run")])
                    self.assertEqual(socket("spire-server"), [("volume", want)])


class Templates(unittest.TestCase):
    def render(self, name, **vars_):
        env = jinja2.Environment(trim_blocks=True, undefined=jinja2.StrictUndefined)
        return env.from_string((ROLE / "templates" / name).read_text())

    def connection_string(self, **vars_):
        src = (ROLE / "templates/server.conf.j2").read_text()
        part = src[src.index("plugins {"):src.index("NodeAttestor")]
        env = jinja2.Environment(trim_blocks=True)
        out = env.from_string(part).render(spire_db_name="spire", spire_db_user="spire", **vars_)
        return re.findall(r'connection_string = "([^"]*)"', out)

    def test_server_conf_off_is_tcp_as_before_and_on_is_the_socket(self):
        self.assertEqual(self.connection_string(), [TCP_DSN])
        self.assertEqual(self.connection_string(spire_datastore_socket=False), [TCP_DSN])
        self.assertEqual(self.connection_string(spire_datastore_socket=True), [SOCKET_DSN])
        own = "dbname=spire host=postgres-a sslmode=disable"
        self.assertEqual(self.connection_string(spire_datastore_connection_string=own), [own])

    def test_env_spire_names_the_shared_volume_only_when_on(self):
        src = (ROLE / "templates/env.spire.j2").read_text()
        line = next(l for l in src.splitlines() if l.startswith("SPIRE_DATASTORE_SOCKET_VOLUME="))
        env = jinja2.Environment()
        self.assertEqual(env.from_string(line).render(spire_datastore_socket=True),
                         "SPIRE_DATASTORE_SOCKET_VOLUME=postgres-a-run")
        self.assertEqual(env.from_string(line).render(spire_datastore_socket=False),
                         "SPIRE_DATASTORE_SOCKET_VOLUME=")
        self.assertEqual(env.from_string(line).render(), "SPIRE_DATASTORE_SOCKET_VOLUME=")

    def test_default_is_off(self):
        defaults = yaml.safe_load((ROLE / "defaults/main.yml").read_text())
        self.assertIs(defaults["spire_datastore_socket"], False)
        self.assertEqual(defaults["spire_container_uid"], 1000)


class Order(unittest.TestCase):
    def test_checks_before_render_and_start_and_off_after_the_server_is_up(self):
        tasks = names(yaml.safe_load((ROLE / "tasks/main.yml").read_text()))
        at = tasks.index("spire | the datastore connection")
        self.assertLess(at, tasks.index("spire | render server.conf"))
        self.assertLess(at, tasks.index("spire | render overlay env file (images + db pass; token filled later)"))
        self.assertLess(at, tasks.index("spire | up spire-server"))
        self.assertGreater(tasks.index("spire | ensure pg_hba.conf admits the spire DB user"), 0)
        self.assertLess(tasks.index("spire | datastore role and database on postgres-a"), at)
        off = tasks.index("spire | the socket-peer block, when the datastore is not on the socket")
        self.assertGreater(off, tasks.index("spire | up spire-agent with the healthy spire-server"))


class PlayCase(unittest.TestCase):
    def setUp(self):
        require_ansible_playbook(self)
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        (self.tmp / "bin").mkdir()
        tool = self.tmp / "bin" / "docker"
        tool.write_text(FAKE_DOCKER)
        tool.chmod(0o755)
        # role_path/../../tasks/postgres-a-hba.yml resolves to the stand-in writer.
        self.role = self.tmp / "roles" / "spire"
        self.role.mkdir(parents=True)
        (self.tmp / "tasks").mkdir()
        (self.tmp / "tasks" / "postgres-a-hba.yml").write_text(FAKE_WRITER)
        self.record = self.tmp / "writer.json"
        self.log = self.tmp / "docker.log"
        self.log.write_text("")

    def play(self, vars_, task_file, ok=True, **fake):
        # The volume's owner is read on the host; here a directory the test
        # user owns stands for one postgres owns.
        v = {"role_path": str(self.role), "writer_record": str(self.record),
             "spire_container_uid": 1000, "spire_db_user": "spire", "postgres_a_uid": os.getuid(), **vars_}
        (self.tmp / "play.yml").write_text(textwrap.dedent(f"""\
            - hosts: localhost
              connection: local
              gather_facts: false
              vars: {json.dumps(v)}
              tasks:
                - ansible.builtin.include_tasks: {ROLE / 'tasks' / task_file}
            """))
        env = dict(os.environ, PATH=f"{self.tmp / 'bin'}:{os.environ['PATH']}",
                   FAKE_DOCKER_LOG=str(self.log), ANSIBLE_NOCOLOR="1",
                   FAKE_MOUNT=fake.get("mount", "volume mgmt-host_postgres-a-run"),
                   FAKE_MOUNTPOINT=fake.get("mountpoint", str(self.tmp)), FAKE_PASSWD=fake.get("passwd", PASSWD))
        r = subprocess.run(["ansible-playbook", "-i", "localhost,", str(self.tmp / "play.yml")],
                           env=env, capture_output=True, text=True)
        if ok:
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        else:
            self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        return r.stdout

    def calls(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()]

    def blocks(self):
        return json.loads(self.record.read_text()) if self.record.exists() else None


class SocketOn(PlayCase):
    def test_writes_the_block_with_the_passwd_name_after_the_checks(self):
        self.play({"spire_datastore_socket": True}, "datastore-socket.yml")
        self.assertEqual(self.blocks(), [BLOCK])
        self.assertEqual([c[:2] for c in self.calls()],
                         [["inspect", "-f"], ["volume", "inspect"], ["exec", "postgres-a"]])
        self.assertEqual(self.calls()[0][-1], "postgres-a")
        self.assertEqual(self.calls()[1][-1], "mgmt-host_postgres-a-run")
        self.assertEqual(self.calls()[2], ["exec", "postgres-a", "getent", "passwd", "1000"])

    def test_the_block_names_the_user_the_image_gives_the_uid(self):
        self.play({"spire_datastore_socket": True}, "datastore-socket.yml",
                  passwd="spiresrv:x:1000:61000::/nonexistent:/usr/sbin/nologin")
        self.assertEqual(self.blocks()[0]["ident_lines"][2], "postgres-a-local spiresrv spire")

    def test_each_check_refuses_before_anything_is_written(self):
        cases = {
            "no mount": {"mount": ""},
            "a bind mount": {"mount": "bind "},
            "another volume": {"mount": "volume mgmt-host_spire-server-run"},
            "root owns the volume": {"mountpoint": "/"},
            "the volume's directory is missing": {"mountpoint": "/nonexistent/postgres-a-run"},
            "no passwd entry": {"passwd": ""},
            "a passwd entry for another uid": {"passwd": "other:x:1001:1001::/:/sbin/nologin"},
        }
        for what, fake in cases.items():
            with self.subTest(what):
                self.record.unlink(missing_ok=True)
                out = self.play({"spire_datastore_socket": True}, "datastore-socket.yml", ok=False, **fake)
                self.assertIsNone(self.blocks())
                self.assertIn("localhost", out)

    def test_a_root_owned_volume_is_refused_by_the_owner_check_naming_it(self):
        out = self.play({"spire_datastore_socket": True}, "datastore-socket.yml", ok=False, mountpoint="/")
        self.assertIn("is owned by uid 0", out)
        self.assertIn("spire-server was not started with it", out)
        # Refused before postgres-a is asked anything.
        self.assertNotIn("getent", json.dumps(self.calls()))

    def test_no_passwd_entry_names_the_image_requirement(self):
        out = self.play({"spire_datastore_socket": True}, "datastore-socket.yml", ok=False, passwd="")
        self.assertIn("has no passwd entry for uid 1000", out)
        self.assertIn("Nothing was changed", out)


class SocketOff(PlayCase):
    def test_off_runs_no_docker_command_and_writes_nothing(self):
        self.play({"spire_datastore_socket": False}, "datastore-socket.yml")
        self.assertEqual(self.calls(), [])
        self.assertIsNone(self.blocks())

    def test_a_non_boolean_switch_is_refused(self):
        for value in ("yes", "true", 1, ""):
            with self.subTest(repr(value)):
                out = self.play({"spire_datastore_socket": value}, "datastore-socket.yml", ok=False)
                self.assertIn("must be true or false", out)
                self.assertEqual(self.calls(), [])

    def test_off_takes_the_block_out(self):
        self.play({"spire_datastore_socket": False}, "datastore-socket-off.yml")
        self.assertEqual(self.blocks(), [{"name": "socket-peer"}])

    def test_on_leaves_the_block_to_datastore_socket(self):
        self.play({"spire_datastore_socket": True}, "datastore-socket-off.yml")
        self.assertIsNone(self.blocks())


class OwnConnectionString(PlayCase):
    def test_another_host_needs_verify_full(self):
        refused = [
            "dbname=spire user=spire host=db.zagros.example.org sslmode=require",
            "host=192.0.2.10 dbname=spire user=spire",
            "postgres://spire@192.0.2.10:5432/spire?sslmode=disable",
            "postgresql://spire:x@[2001:db8::5]/spire",
        ]
        kept = [
            "dbname=spire user=spire host=postgres-a sslmode=disable",
            "dbname=spire user=spire host=/run/postgresql sslmode=disable",
            "dbname=spire user=spire sslmode=disable",
            "dbname=spire host=db.zagros.example.org sslmode=verify-full sslrootcert=/x",
            "postgres://spire@postgres-a:5432/spire",
            "postgres://spire@db.zagros.example.org/spire?sslmode=verify-full",
        ]
        for dsn in refused:
            with self.subTest(dsn):
                out = self.play({"spire_datastore_socket": False, "spire_datastore_connection_string": dsn},
                                "datastore-socket.yml", ok=False)
                self.assertIn("needs TLS", out)
        for dsn in kept:
            with self.subTest(dsn):
                self.play({"spire_datastore_socket": False, "spire_datastore_connection_string": dsn},
                          "datastore-socket.yml")

    def test_refused_with_the_socket(self):
        out = self.play({"spire_datastore_socket": True,
                         "spire_datastore_connection_string": "dbname=spire host=postgres-a"},
                        "datastore-socket.yml", ok=False)
        self.assertIn("builds its own", out)
        self.assertIsNone(self.blocks())


if __name__ == "__main__":
    unittest.main()
