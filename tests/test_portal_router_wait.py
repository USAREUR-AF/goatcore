#!/usr/bin/env python3
"""The portal role waits for the router its start recreates.

At boot the portal renders the router's slot fragment into the router's
config.json5 (ops/goat-zenoh-portal/cmd/portal/main.go, GHSA-rr3p). On the
router's host a systemd path unit on that file starts
<zenoh_stack>-slot-fragment-reload.service, which recreates the router
(roles/goat-zenoh/templates/slot-fragment-reload.*.j2); with a thousand slot
storages the new router takes most of a minute to answer. The portal role
therefore ends only once the portal has rendered, the reload has run and the
router answers /@/local/router, and refuses with GB-576 when it never does
(roles/goat-zenoh-portal/tasks/router-wait.yml).

The task file runs under a stand-in docker and systemctl on PATH and a local
HTTP server standing in for the router's REST port."""
import http.server
import os
import re
import shutil
import subprocess
import tempfile
import threading
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
ROLE = ROOT / 'ops/ansible/roles/goat-zenoh-portal'
WAIT = ROLE / 'tasks/router-wait.yml'

FAKE_DOCKER = r'''#!/usr/bin/env bash
printf 'docker %s\n' "$*" >> "$FAKE_LOG"
case "$*" in
  inspect*StartedAt*) echo 2026-12-05T04:37:47.734777007Z ;;
  logs*)
    n=$(cat "$FAKE_DIR/logs-calls" 2>/dev/null || echo 0); n=$((n + 1)); echo $n > "$FAKE_DIR/logs-calls"
    if [ "$n" -ge "${FAKE_RENDER_AT:-1}" ]; then
      echo 'time=2026-12-05T04:37:48Z level=INFO msg="slot fragment rendered" digest=abc config_changed=true'
    else
      echo 'time=2026-12-05T04:37:48Z level=INFO msg="listening"'
    fi ;;
esac
exit 0
'''

FAKE_SYSTEMCTL = r'''#!/usr/bin/env bash
printf 'systemctl %s\n' "$*" >> "$FAKE_LOG"
case "$1" in
  cat) [ "${FAKE_UNIT:-present}" = present ] && { echo "[Service]"; exit 0; } || { echo "No files found for $2." >&2; exit 1; } ;;
  start) exit "${FAKE_START_RC:-0}" ;;
esac
exit 0
'''


class Router(http.server.BaseHTTPRequestHandler):
    """Answers 503 until `ready_after` requests have arrived, then 200;
    never 200 when ready_after is None."""
    ready_after = 0
    hits = 0

    def do_GET(self):
        type(self).hits += 1
        ok = self.ready_after is not None and self.hits > self.ready_after
        self.send_response(200 if ok and self.path == '/@/local/router' else 503)
        self.end_headers()
        self.wfile.write(b'[]')

    def log_message(self, *a):
        pass


def run(case, extra, ready_after=0, env_extra=None):
    """Runs tasks/router-wait.yml; returns (rc, output, stand-in log, router hits)."""
    Router.ready_after, Router.hits = ready_after, 0
    srv = http.server.HTTPServer(('127.0.0.1', 0), Router)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory() as d:
            tmp = Path(d)
            (tmp / 'bin').mkdir()
            for name, text in (('docker', FAKE_DOCKER), ('systemctl', FAKE_SYSTEMCTL)):
                (tmp / 'bin' / name).write_text(text)
                (tmp / 'bin' / name).chmod(0o755)
            v = {'portal_identity_model': 'per-uuid-slot-pool', 'zenoh_stack': 'zagros-zenoh',
                 'portal_router_rest_url': f'http://127.0.0.1:{srv.server_port}',
                 'portal_router_wait_delay': 0, 'portal_router_render_delay': 0}
            v.update(extra)
            play = [{'name': case, 'hosts': 'localhost', 'connection': 'local', 'gather_facts': False,
                     'vars_files': [str(ROLE / 'defaults/main.yml')],
                     'tasks': [{'name': 'the wait, as the role runs it',
                                'ansible.builtin.include_tasks': str(WAIT)}]}]
            (tmp / 'play.yml').write_text(yaml.safe_dump(play, sort_keys=False))
            # Extra vars: the case's values outrank the role defaults the play loads.
            (tmp / 'case.yml').write_text(yaml.safe_dump(v))
            env = dict(os.environ, PATH=f"{tmp / 'bin'}:{os.environ['PATH']}", FAKE_LOG=str(tmp / 'log'),
                       FAKE_DIR=str(tmp), ANSIBLE_NOCOLOR='1', ANSIBLE_BECOME='False',
                       ANSIBLE_RETRY_FILES_ENABLED='False', ANSIBLE_LOCALHOST_WARNING='False',
                       ANSIBLE_INVENTORY_UNPARSED_WARNING='False', **(env_extra or {}))
            env.pop('ANSIBLE_CONFIG', None)
            r = subprocess.run(['ansible-playbook', '-i', 'localhost,', '-e', '@case.yml', 'play.yml'], cwd=tmp, env=env,
                               capture_output=True, text=True, timeout=600)
            log = (tmp / 'log').read_text() if (tmp / 'log').exists() else ''
            return r.returncode, r.stdout + r.stderr, log, Router.hits
    finally:
        srv.shutdown()


class TheRoleIncludesTheWait(unittest.TestCase):

    def test_the_wait_follows_the_portal_start(self):
        tasks = yaml.safe_load((ROLE / 'tasks/main.yml').read_text())
        names = [t.get('name', '') for t in tasks]
        start = names.index('Bring up portal')
        waits = [i for i, t in enumerate(tasks)
                 if str(t.get('ansible.builtin.include_tasks', t.get('include_tasks', ''))) == 'router-wait.yml']
        self.assertEqual(len(waits), 1, 'tasks/main.yml includes tasks/router-wait.yml once')
        self.assertGreater(waits[0], start, "the wait comes after 'Bring up portal'")
        settle = names.index('Fail if container restarted during the settle window')
        self.assertGreater(waits[0], settle, 'and after the settle window, so a crash-looping portal fails first')


@unittest.skipUnless(shutil.which('ansible-playbook') or os.environ.get('GOAT_TEST_REQUIRE_ANSIBLE') == '1',
                     'ansible-playbook is required')
class TheWait(unittest.TestCase):

    def test_waits_for_the_render_the_reload_and_the_router(self):
        rc, out, log, hits = run('router late', {}, ready_after=3, env_extra={'FAKE_RENDER_AT': '2'})
        self.assertEqual(rc, 0, out[-3000:])
        self.assertIn('systemctl start zagros-zenoh-slot-fragment-reload.service', log)
        self.assertGreaterEqual(hits, 4, 'polled until the router answered')
        self.assertGreaterEqual(log.count('docker logs'), 2, 'waited for the render line')
        # the reload runs only after the portal has rendered
        self.assertLess(log.rindex('docker logs'), log.index('systemctl start'))

    def test_a_router_that_never_answers_is_refused_with_gb_576(self):
        rc, out, _, hits = run('router never', {'portal_router_wait_retries': 3}, ready_after=None)
        self.assertNotEqual(rc, 0)
        self.assertIn('GB-576: ', out)
        self.assertIn('/@/local/router', out)
        self.assertGreaterEqual(hits, 3)

    def test_a_failed_reload_is_refused_with_gb_576(self):
        rc, out, _, _ = run('reload fails', {}, env_extra={'FAKE_START_RC': '1'})
        self.assertNotEqual(rc, 0)
        self.assertIn('GB-576: ', out)
        self.assertIn('slot-fragment-reload', out)

    def test_no_reload_unit_on_this_host_waits_for_nothing(self):
        rc, out, log, hits = run('router elsewhere', {}, env_extra={'FAKE_UNIT': 'absent'})
        self.assertEqual(rc, 0, out[-3000:])
        self.assertNotIn('systemctl start', log)
        self.assertEqual(hits, 0)

    def test_a_portal_that_renders_no_fragment_waits_for_nothing(self):
        rc, out, log, hits = run('per vendor', {'portal_identity_model': 'per-vendor'})
        self.assertEqual(rc, 0, out[-3000:])
        self.assertEqual(log, '')
        self.assertEqual(hits, 0)

    def test_the_default_budget_covers_a_slow_router(self):
        d = yaml.safe_load((ROLE / 'defaults/main.yml').read_text())
        budget = int(d['portal_router_wait_retries']) * int(d['portal_router_wait_delay'])
        # A router with 1005 slot storages answered 44 s after its recreate;
        # the budget is several times that.
        self.assertGreaterEqual(budget, 240)


if __name__ == '__main__':
    unittest.main()
