"""A relay moves onto each renewed certificate, and a deploy proves it did.

netbird-relay reads its TLS certificate once, when it starts. certbot renews the
files on disk 30 days before they expire, so a relay that is never restarted
serves the old certificate from memory until it expires and every client
refuses it. relay-server.yml answers that twice:

- a certbot deploy hook restarts the relay after every renewal, and a restart
  that fails fails the hook;
- the deploy compares the certificate the relay serves with the one on disk and
  fails when they differ, or when nothing answers.

Each case runs the real task from relay-server.yml on localhost, with its /etc
paths moved into the test's directory, a stand-in docker on PATH, and a local
`openssl s_server` in place of the relay on a free port.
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
PLAY = ROOT / 'ops/ansible/relay-server.yml'
HOOK_TASK = 'Restart the relay after every certificate renewal (certbot deploy hook)'
CHECK_TASK = 'Prove the relay serves the certificate on disk'
NAME = 'relay.zagros.example.org'

# Stand-in docker: records its command line; exits with FAKE_DOCKER_RC.
FAKE_DOCKER = '''#!/bin/sh
printf '%s\\n' "$*" >> "$FAKE_LOG"
exit "${FAKE_DOCKER_RC:-0}"
'''


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


def make_cert(directory, stem):
    """A self-signed certificate and key for NAME, written as <stem>.pem and <stem>.key."""
    cert, key = directory / f'{stem}.pem', directory / f'{stem}.key'
    subprocess.run(['openssl', 'req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256',
                    '-nodes', '-days', '2', '-subj', f'/CN={NAME}',
                    '-keyout', str(key), '-out', str(cert)],
                   check=True, capture_output=True)
    return cert, key


def run_play(tmp, tasks, env_extra=None):
    play = [{'name': 'relay reload', 'hosts': 'localhost', 'connection': 'local',
             'gather_facts': False, 'vars': {'relay_dns_name': NAME}, 'tasks': tasks}]
    (tmp / 'play.yml').write_text(yaml.safe_dump(play, sort_keys=False))
    env = dict(os.environ, ANSIBLE_BECOME='False', ANSIBLE_NOCOLOR='1',
               ANSIBLE_RETRY_FILES_ENABLED='False', ANSIBLE_LOCALHOST_WARNING='False',
               ANSIBLE_INVENTORY_UNPARSED_WARNING='False', **(env_extra or {}))
    env.pop('ANSIBLE_CONFIG', None)
    return subprocess.run(['ansible-playbook', '-i', 'localhost,', 'play.yml'],
                          cwd=tmp, env=env, capture_output=True, text=True, timeout=300)


class RenewalHookRestartsTheRelay(unittest.TestCase):

    def setUp(self):
        require_ansible_playbook(self)
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        tasks = extract(PLAY, [HOOK_TASK])
        redirect_etc(tasks, self.tmp)
        r = run_play(self.tmp, tasks)
        self.assertEqual(r.returncode, 0, r.stdout[-3000:] + r.stderr[-3000:])
        self.hook = self.tmp / 'netbird-relay-restart.sh'
        bindir = self.tmp / 'bin'
        bindir.mkdir()
        (bindir / 'docker').write_text(FAKE_DOCKER)
        (bindir / 'docker').chmod(0o755)
        self.log = self.tmp / 'docker.log'
        self.env = dict(os.environ, PATH=f'{bindir}:{os.environ["PATH"]}', FAKE_LOG=str(self.log))

    def test_the_hook_is_executable_and_restarts_netbird_relay(self):
        self.assertEqual(oct(self.hook.stat().st_mode & 0o777), '0o755')
        r = subprocess.run([str(self.hook)], env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.log.read_text().split('\n')[0], 'restart netbird-relay')

    def test_a_failed_restart_fails_the_hook(self):
        r = subprocess.run([str(self.hook)], env=dict(self.env, FAKE_DOCKER_RC='1'),
                           capture_output=True, text=True)
        self.assertNotEqual(r.returncode, 0, 'a restart that failed was reported as success')


class DeployProvesTheRelayServesTheCertificateOnDisk(unittest.TestCase):

    def setUp(self):
        require_ansible_playbook(self)
        for tool in ('openssl', 'timeout'):
            if not shutil.which(tool):
                self.skipTest(f'{tool} is required')
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        self.live = self.tmp / 'live' / NAME
        self.live.mkdir(parents=True)
        self.port = free_port()
        tasks = extract(PLAY, [CHECK_TASK])
        rename(tasks, {'/etc/letsencrypt/live/': f'{self.tmp}/live/',
                       '127.0.0.1:33073': f'127.0.0.1:{self.port}'})
        tasks[0]['retries'], tasks[0]['delay'] = 1, 1
        self.tasks = tasks

    def serve(self, cert, key):
        """A TLS server in the relay's place, presenting cert until the test ends."""
        p = subprocess.Popen(['openssl', 's_server', '-quiet', '-accept', str(self.port),
                              '-cert', str(cert), '-key', str(key)],
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL)
        self.addCleanup(p.wait)
        self.addCleanup(p.terminate)
        for _ in range(50):
            with socket.socket() as s:
                if s.connect_ex(('127.0.0.1', self.port)) == 0:
                    return
            time.sleep(0.1)
        self.fail('openssl s_server never listened')

    def test_passes_when_the_relay_serves_the_certificate_on_disk(self):
        cert, key = make_cert(self.tmp, 'renewed')
        shutil.copy(cert, self.live / 'fullchain.pem')
        self.serve(cert, key)
        r = run_play(self.tmp, self.tasks)
        self.assertEqual(r.returncode, 0, r.stdout[-3000:] + r.stderr[-3000:])

    def test_fails_when_the_relay_still_serves_the_old_certificate(self):
        old, old_key = make_cert(self.tmp, 'old')
        renewed, _ = make_cert(self.tmp, 'renewed')
        shutil.copy(renewed, self.live / 'fullchain.pem')
        self.serve(old, old_key)
        r = run_play(self.tmp, self.tasks)
        self.assertNotEqual(r.returncode, 0, 'a relay serving the old certificate passed')
        self.assertIn('the relay on 33073 serves', r.stdout + r.stderr)

    def test_fails_when_nothing_answers(self):
        renewed, _ = make_cert(self.tmp, 'renewed')
        shutil.copy(renewed, self.live / 'fullchain.pem')
        r = run_play(self.tmp, self.tasks)
        self.assertNotEqual(r.returncode, 0, 'a relay that answered nothing passed')
        self.assertIn('no certificate', r.stdout + r.stderr)


if __name__ == '__main__':
    unittest.main()
