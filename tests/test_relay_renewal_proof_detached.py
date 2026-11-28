"""The relay plays do not wait for the certbot renewal proof.

`certbot renew --dry-run` takes minutes. The relay plays start it detached on
the relay, check that certbot.timer is enabled, and read the result at the end
without waiting. The Traefik play polls for its first certificate at a short
interval over an unchanged total budget.
"""
import pathlib
import unittest

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
ANSIBLE = ROOT / "ops/ansible"
START = "tasks/relay-renewal-proof-start.yml"
CHECK = "tasks/relay-renewal-proof-check.yml"
RELAY_PLAYS = ("relay-server.yml", "goat-relay-deploy.yml")
MODULES = ("ansible.builtin.shell", "ansible.builtin.command")


def load(name):
    return yaml.safe_load((ANSIBLE / name).read_text())


def flatten(tasks):
    """Every task of a list, in order, with the tasks of each block inlined."""
    out = []
    for task in tasks or []:
        if "block" in task:
            out.extend(flatten(task["block"]))
        else:
            out.append(task)
    return out


def play_tasks(name):
    out = []
    for play in load(name):
        for section in ("pre_tasks", "tasks", "post_tasks"):
            out.extend(flatten(play.get(section)))
    return out


def command_text(task):
    for module in MODULES:
        value = task.get(module)
        if isinstance(value, dict):
            return str(value.get("cmd", ""))
        if value is not None:
            return str(value)
    return ""


def imports(tasks):
    return [t.get("ansible.builtin.import_tasks") for t in tasks]


class RelayPlaysDoNotWaitForTheProof(unittest.TestCase):
    def test_no_relay_play_runs_the_dry_run_as_a_blocking_task(self):
        for name in RELAY_PLAYS:
            for task in play_tasks(name):
                self.assertNotIn("--dry-run", command_text(task), f"{name}: {task.get('name')}")

    def test_each_relay_play_starts_the_proof_after_issuance_and_reads_it_later(self):
        for name in RELAY_PLAYS:
            tasks = play_tasks(name)
            order = imports(tasks)
            self.assertEqual(order.count(START), 1, name)
            self.assertEqual(order.count(CHECK), 1, name)
            self.assertLess(order.index(START), order.index(CHECK), name)
            issue = [i for i, t in enumerate(tasks) if "certbot certonly --dns-cloudflare" in command_text(t)]
            self.assertEqual(len(issue), 1, name)
            self.assertLess(issue[0], order.index(START), name)

    def test_the_start_is_conditional_on_dns01_and_the_check_is_not(self):
        for name in RELAY_PLAYS:
            for task in play_tasks(name):
                if task.get("ansible.builtin.import_tasks") == START:
                    self.assertIn("dns01", str(task.get("when")), name)
                if task.get("ansible.builtin.import_tasks") == CHECK:
                    self.assertNotIn("when", task, name)


class TheStartFile(unittest.TestCase):
    def setUp(self):
        self.tasks = load(START)

    def test_the_renewal_timer_is_checked_enabled_and_running(self):
        timers = [t["ansible.builtin.systemd"] for t in self.tasks if "ansible.builtin.systemd" in t]
        self.assertEqual(timers, [{"name": "certbot.timer", "enabled": True, "state": "started"}])

    def test_the_dry_run_is_started_as_a_transient_unit_and_not_awaited(self):
        runs = [t for t in self.tasks if "certbot renew --dry-run" in command_text(t)]
        self.assertEqual(len(runs), 1)
        task, text = runs[0], command_text(runs[0])
        self.assertIn("systemd-run", text)
        self.assertIn("--unit=goat-relay-renewal-proof", text)
        self.assertNotIn("--wait", text)
        self.assertIn("/var/lib/goat-relay-renewal-proof/rc", text)
        for key in ("async", "poll", "retries", "until"):
            self.assertNotIn(key, task)
        self.assertEqual(task.get("register"), "relay_renewal_proof_start")

    def test_the_unit_command_holds_no_dollar_sign(self):
        # systemd expands variables in the command of a unit.
        text = command_text([t for t in self.tasks if "systemd-run" in command_text(t)][0])
        unit_command = text[text.index("/bin/sh -c"):].splitlines()[0]
        self.assertNotIn("$", unit_command)


class TheCheckFile(unittest.TestCase):
    def setUp(self):
        self.tasks = load(CHECK)

    def test_no_task_waits(self):
        for task in self.tasks:
            for key in ("async", "poll", "retries", "until", "ansible.builtin.wait_for", "ansible.builtin.pause"):
                self.assertNotIn(key, task, task.get("name"))

    def test_a_finished_failed_proof_fails_the_play(self):
        asserts = [t for t in self.tasks if "ansible.builtin.assert" in t]
        self.assertEqual(len(asserts), 1)
        self.assertIn("== '0'", " ".join(asserts[0]["ansible.builtin.assert"]["that"]))
        self.assertNotIn("failed_when", asserts[0])
        self.assertNotIn("ignore_errors", asserts[0])

    def test_every_task_runs_only_where_the_proof_was_started(self):
        for task in self.tasks:
            self.assertIn("relay_renewal_proof_start is not skipped", task.get("when", []), task.get("name"))


class TheTraefikCertificateWait(unittest.TestCase):
    def setUp(self):
        tasks = play_tasks("traefik-acme.yml")
        self.task = [t for t in tasks if t.get("name") == "Wait for acme.json to have a cert for the public mgmt FQDN"][0]

    def test_it_polls_every_two_seconds_or_faster(self):
        self.assertLessEqual(self.task["delay"], 2)

    def test_the_total_budget_is_at_least_300_seconds(self):
        self.assertGreaterEqual(self.task["retries"] * self.task["delay"], 300)


if __name__ == "__main__":
    unittest.main()
