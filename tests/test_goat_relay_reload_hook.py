"""goat-relay's certbot deploy hook moves the relay onto a renewed certificate.

The hook in goat-relay-deploy.yml restages the renewed files, sends the
container SIGHUP so goat-relay reloads its certificate in place, and checks the
certificate the relay serves. An image built before the reload existed runs as
PID 1 with no SIGHUP handler and ignores it, so when the served certificate is
still the old one, or the container is not running, the hook restarts it; when even that does not help, the hook fails so certbot records
it. Before the container exists (first issuance) the hook only restages. It
refuses a renewal that is not for the relay's name or expires within 7 days,
and stages the private key owned by the container's uid with mode 0400.

Each case installs the real hook from the play on localhost, with its /etc
paths moved into the test's directory, and runs it against a stand-in docker
that plays the relay with `openssl s_server` on a free port: one that reloads
on SIGHUP, one that ignores it, one that is stopped, one that never serves the
renewal, and none.
"""
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
import unittest

import yaml

from test_ansible_secret_tasks import extract, redirect_etc, rename, require_ansible_playbook

ROOT = Path(__file__).resolve().parents[1]
PLAY = ROOT / 'ops/ansible/goat-relay-deploy.yml'
HOOK_TASK = 'LE — install certbot deploy-hook (restage cert + reload goat-relay)'
NAME = 'relay.zagros.example.org'

# Stand-in docker. FAKE_MODE says what kind of relay it plays:
#   reload  SIGHUP serves the staged certificate (a goat-relay with reload)
#   ignores SIGHUP changes nothing; restart serves the staged certificate
#   stopped the container is not running: kill fails; restart serves it
#   stuck   nothing ever serves the staged certificate
#   absent  no container: inspect fails
FAKE_DOCKER = r'''#!/bin/bash
printf '%s\n' "$*" >> "$FAKE_DIR/argv"
stop() { [ -f "$FAKE_DIR/pid" ] && kill "$(cat "$FAKE_DIR/pid")" 2>/dev/null; rm -f "$FAKE_DIR/pid"; sleep 0.2; }
serve() {
  stop
  nohup openssl s_server -quiet -accept "$FAKE_PORT" -cert "$1" -key "$2" \
    </dev/null >/dev/null 2>&1 &
  echo $! > "$FAKE_DIR/pid"
  for _ in $(seq 50); do (exec 3<>"/dev/tcp/127.0.0.1/$FAKE_PORT") 2>/dev/null && return; sleep 0.1; done
}
staged=("$FAKE_STAGED/cert.pem" "$FAKE_STAGED/key.pem")
case "$1 $FAKE_MODE" in
  "inspect absent") exit 1 ;;
  inspect*) exit 0 ;;
  "kill reload") serve "${staged[@]}" ;;
  "kill ignores") : ;;
  "kill stopped") exit 1 ;;
  "kill stuck") : ;;
  "restart ignores"|"restart stopped") serve "${staged[@]}" ;;
  "restart stuck") serve "$FAKE_DIR/old.pem" "$FAKE_DIR/old.key" ;;
esac
exit 0
'''


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


def make_cert(directory, stem, name=NAME, days=30):
    """A self-signed certificate for `name`, valid `days`, written as <stem>.pem and <stem>.key."""
    cert, key = directory / f'{stem}.pem', directory / f'{stem}.key'
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256',
                    '-nodes', '-days', str(days), '-subj', f'/CN={name}',
                    '-addext', f'subjectAltName=DNS:{name}',
                    '-keyout', str(key), '-out', str(cert)],
                   check=True, capture_output=True)
    return cert, key


def install_hook(tmp, port):
    """Run the play's hook task on localhost; return ansible-playbook's result."""
    tasks = extract(PLAY, [HOOK_TASK])
    redirect_etc(tasks, tmp)
    rename(tasks, {'/etc/goat-relay/': f'{tmp}/goat-relay/',
                   '/etc/letsencrypt/live/': f'{tmp}/live/',
                   'sleep 2': 'sleep 0.1'})
    play = [{'name': 'goat-relay hook', 'hosts': 'localhost', 'connection': 'local',
             'gather_facts': False,
             'vars': {'relay_dns_name': NAME, 'goat_relay_le_dns01': True,
                      'goat_relay_bind_addr': f'127.0.0.1:{port}',
                      # The test cannot give a file to another user; on a
                      # relay this is the container's uid, 65532.
                      'goat_relay_container_uid': os.getuid()},
             'tasks': tasks}]
    (tmp / 'play.yml').write_text(yaml.safe_dump(play, allow_unicode=True, sort_keys=False))
    env = dict(os.environ, ANSIBLE_BECOME='False', ANSIBLE_NOCOLOR='1',
               ANSIBLE_RETRY_FILES_ENABLED='False', ANSIBLE_LOCALHOST_WARNING='False',
               ANSIBLE_INVENTORY_UNPARSED_WARNING='False')
    env.pop('ANSIBLE_CONFIG', None)
    return subprocess.run(['ansible-playbook', '-i', 'localhost,', 'play.yml'],
                          cwd=tmp, env=env, capture_output=True, text=True, timeout=300)


class GoatRelayRenewalHook(unittest.TestCase):

    def setUp(self):
        require_ansible_playbook(self)
        for tool in ('openssl', 'timeout'):
            if not shutil.which(tool):
                self.skipTest(f'{tool} is required')
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.port = free_port()
        self.staged = self.tmp / 'goat-relay'
        self.live = self.tmp / 'live' / NAME
        self.staged.mkdir()
        self.live.mkdir(parents=True)

        r = install_hook(self.tmp, self.port)
        self.assertEqual(r.returncode, 0, r.stdout[-3000:] + r.stderr[-3000:])
        self.hook = self.tmp / 'goat-relay-restage.sh'

        old, old_key = make_cert(self.tmp, 'old')
        renewed, renewed_key = make_cert(self.tmp, 'renewed')
        shutil.copy(old, self.staged / 'cert.pem')
        shutil.copy(old_key, self.staged / 'key.pem')
        shutil.copy(renewed, self.live / 'fullchain.pem')
        shutil.copy(renewed_key, self.live / 'privkey.pem')
        self.renewed = renewed
        self.old = old

        bindir = self.tmp / 'bin'
        bindir.mkdir()
        (bindir / 'docker').write_text(FAKE_DOCKER)
        (bindir / 'docker').chmod(0o755)
        self.env = dict(os.environ, PATH=f'{bindir}:{os.environ["PATH"]}', FAKE_DIR=str(self.tmp),
                        FAKE_PORT=str(self.port), FAKE_STAGED=str(self.staged))
        self.addCleanup(self.stop_relay)

    def start_relay_on_old_certificate(self):
        p = subprocess.Popen(['openssl', 's_server', '-quiet', '-accept', str(self.port),
                              '-cert', str(self.tmp / 'old.pem'), '-key', str(self.tmp / 'old.key')],
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL)
        (self.tmp / 'pid').write_text(str(p.pid))
        # The stand-in docker stops this server by its pid; reap it either way.
        self.addCleanup(p.wait)
        self.addCleanup(lambda: p.poll() is None and p.terminate())
        for _ in range(50):
            with socket.socket() as s:
                if s.connect_ex(('127.0.0.1', self.port)) == 0:
                    return
            time.sleep(0.1)
        self.fail('openssl s_server never listened')

    def stop_relay(self):
        pid = self.tmp / 'pid'
        if pid.exists():
            try:
                os.kill(int(pid.read_text()), 15)
            except (ProcessLookupError, ValueError):
                pass  # already gone, or never started: nothing to stop

    def run_hook(self, mode):
        return subprocess.run([str(self.hook)], env=dict(self.env, FAKE_MODE=mode),
                              capture_output=True, text=True, timeout=120)

    def argv(self):
        p = self.tmp / 'argv'
        return p.read_text().splitlines() if p.exists() else []

    def assert_staged_renewal(self):
        self.assertEqual((self.staged / 'cert.pem').read_bytes(), self.renewed.read_bytes())

    def renew_with(self, **cert_args):
        cert, key = make_cert(self.tmp, 'bad', **cert_args)
        shutil.copy(cert, self.live / 'fullchain.pem')
        shutil.copy(key, self.live / 'privkey.pem')

    def assert_refused(self, r, reason):
        self.assertNotEqual(r.returncode, 0, 'a renewal the hook should refuse was accepted')
        self.assertIn(reason, r.stderr)
        self.assertEqual((self.staged / 'cert.pem').read_bytes(), self.old.read_bytes(),
                         'the refused renewal replaced the staged certificate')
        self.assertEqual(self.argv(), [], 'the relay was touched for a refused renewal')

    def test_the_key_is_staged_readable_by_the_relay_alone(self):
        r = self.run_hook('absent')
        self.assertEqual(r.returncode, 0, r.stderr)
        st = (self.staged / 'key.pem').stat()
        self.assertEqual(oct(st.st_mode & 0o777), '0o400')
        self.assertEqual(st.st_uid, os.getuid())
        self.assertEqual(oct((self.staged / 'cert.pem').stat().st_mode & 0o777), '0o644')

    def test_a_renewal_for_another_name_is_refused(self):
        self.start_relay_on_old_certificate()
        self.renew_with(name='relay.other.example.org')
        self.assert_refused(self.run_hook('reload'), f'is not for {NAME}; not staged')

    def test_a_renewal_that_expires_within_seven_days_is_refused(self):
        self.start_relay_on_old_certificate()
        self.renew_with(days=3)
        self.assert_refused(self.run_hook('reload'), 'expires within 7 days; not staged')

    def test_a_relay_that_reloads_gets_sighup_and_is_not_restarted(self):
        self.start_relay_on_old_certificate()
        r = self.run_hook('reload')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn('kill -s HUP goat-relay', self.argv())
        self.assertFalse(any(a.startswith('restart') for a in self.argv()), self.argv())
        self.assertIn('reloaded the renewed certificate', r.stderr)
        self.assert_staged_renewal()

    def test_an_older_image_that_ignores_sighup_is_restarted_onto_the_renewal(self):
        self.start_relay_on_old_certificate()
        r = self.run_hook('ignores')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual([a for a in self.argv() if not a.startswith('inspect')],
                         ['kill -s HUP goat-relay', 'restart goat-relay'])
        self.assertIn('did not reload on SIGHUP; restarting it', r.stderr)

    def test_a_stopped_container_is_started_onto_the_renewal(self):
        # set -e must not end the hook at the failed SIGHUP.
        r = self.run_hook('stopped')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual([a for a in self.argv() if not a.startswith('inspect')],
                         ['kill -s HUP goat-relay', 'restart goat-relay'])
        self.assertIn('is not running; starting it', r.stderr)

    def test_files_are_renamed_into_place_and_no_temporary_is_left(self):
        before = (self.staged / 'cert.pem').stat().st_ino
        r = self.run_hook('absent')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotEqual((self.staged / 'cert.pem').stat().st_ino, before)
        self.assertEqual(sorted(p.name for p in self.staged.iterdir()), ['cert.pem', 'key.pem'])

    def test_a_relay_that_never_serves_the_renewal_fails_the_hook(self):
        self.start_relay_on_old_certificate()
        r = self.run_hook('stuck')
        self.assertNotEqual(r.returncode, 0, 'a relay still serving the old certificate passed')
        self.assertIn('does not serve the renewed certificate', r.stderr)

    def test_before_the_container_exists_the_hook_only_restages(self):
        r = self.run_hook('absent')
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.argv(), ['inspect goat-relay'])
        self.assert_staged_renewal()


class TheDeployProvesTheHook(unittest.TestCase):
    """The role starts goat-relay on the staged files, so the deploy's other
    checks pass whether or not a renewal can reach the running relay. The
    play runs the installed hook after the relay is up, as certbot would."""

    def test_the_play_runs_the_installed_hook_after_the_relay_starts(self):
        plays = yaml.safe_load(PLAY.read_text())
        dest = extract(PLAY, [HOOK_TASK])[0]['ansible.builtin.copy']['dest']
        proof = [t for play in plays for t in play.get('post_tasks') or []
                 if t.get('ansible.builtin.command') == dest]
        self.assertEqual(len(proof), 1, f'post_tasks never run {dest}')
        self.assertIn('goat_relay_le_dns01', str(proof[0].get('when')))
        self.assertIsNone(proof[0].get('ignore_errors'), 'a failed hook must fail the deploy')
        self.assertIsNone(proof[0].get('failed_when'), 'a failed hook must fail the deploy')


if __name__ == '__main__':
    unittest.main()
