"""The relay plays do not wait for the certbot renewal proof.

`certbot renew --dry-run` takes minutes. The relay plays start it detached on
the relay, check that certbot.timer is enabled, and join it later: at the end
of a play run by hand, and in the stand-up's last phase-12 gate, before the
acceptance gate. The join fails on a failed proof and on a proof with no result
at the bound. The Traefik play polls for its first certificate at a short
interval over an unchanged total budget.
"""
import pathlib
import re
import subprocess
import unittest

import yaml
from jinja2 import Environment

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

    def test_the_start_is_conditional_on_dns01_and_the_join_on_the_start(self):
        for name in RELAY_PLAYS:
            for task in play_tasks(name):
                if task.get("ansible.builtin.import_tasks") == START:
                    self.assertIn("dns01", str(task.get("when")), name)
                if task.get("ansible.builtin.import_tasks") == CHECK:
                    self.assertIn("relay_renewal_proof_start is not skipped", " ".join(task.get("when", [])), name)

    def test_a_play_run_by_hand_waits_for_the_proof(self):
        # No relay play lowers the bound itself: the default of the check file
        # (600 s) applies unless the caller passes a value.
        for name in RELAY_PLAYS:
            self.assertNotIn("relay_renewal_proof_wait_seconds:", (ANSIBLE / name).read_text(), name)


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


def verdict(tasks, rc, stdout, wait=None):
    """What the check file's asserts decide for one result of the wait task:
    the name of the first assert that fails, or "pass"."""
    env = Environment(autoescape=True)
    variables = {"relay_renewal_proof_result": {"rc": rc, "stdout": stdout}}
    if wait is not None:
        variables["relay_renewal_proof_wait_seconds"] = wait
    for task in tasks:
        spec = task.get("ansible.builtin.assert")
        if spec is None:
            continue
        for expression in spec["that"]:
            if not env.compile_expression(expression)(**variables):
                return task["name"]
    return "pass"


class TheCheckFile(unittest.TestCase):
    FAILED = "Renewal | fail when the proof finished and renewal does not work"
    UNFINISHED = "Renewal | fail when the proof did not finish"

    def setUp(self):
        self.tasks = load(CHECK)
        self.wait = [t for t in self.tasks if t.get("until")][0]

    def test_the_wait_is_600_seconds_by_default_polled_every_5(self):
        self.assertEqual(self.wait["delay"], 5)
        retries = Environment(autoescape=True).compile_expression(self.wait["retries"].strip("{} "))
        self.assertEqual(retries(), 120)
        self.assertEqual(retries(relay_renewal_proof_wait_seconds=0), 0)
        self.assertEqual(self.wait["until"], "relay_renewal_proof_result.rc == 0")

    def test_only_a_running_unit_makes_the_poll_repeat(self):
        text = command_text(self.wait)
        self.assertEqual(text.count("exit 3"), 1)
        self.assertLess(text.index("is-active"), text.index("/var/lib/goat-relay-renewal-proof/rc"))
        self.assertLess(text.index("echo running"), text.index("exit 3"))

    def test_a_result_of_1_fails_the_join(self):
        for wait in (None, 600, 0):
            self.assertEqual(verdict(self.tasks, 0, "1\n", wait), self.FAILED)

    def test_no_result_at_the_bound_fails_the_join(self):
        self.assertEqual(verdict(self.tasks, 3, "running\n"), self.UNFINISHED)
        self.assertEqual(verdict(self.tasks, 3, "running\n", 600), self.UNFINISHED)

    def test_no_result_and_no_running_unit_fails_in_every_mode(self):
        for wait in (None, 600, 0):
            self.assertEqual(verdict(self.tasks, 0, "none\n", wait), self.UNFINISHED)

    def test_a_result_of_0_passes(self):
        for wait in (None, 600, 0):
            self.assertEqual(verdict(self.tasks, 0, "0\n", wait), "pass")

    def test_a_running_proof_passes_only_where_the_caller_does_not_wait(self):
        self.assertEqual(verdict(self.tasks, 3, "running\n", 0), "pass")

    def test_each_failure_names_the_unit_and_the_log_and_is_catalogued(self):
        catalog = yaml.safe_load((ROOT / "ops/errors/catalog.yaml").read_text())["entries"]
        patterns = {e["code"]: e["matches"] for e in catalog if e["code"].startswith("X-CERTBOT-")}
        self.assertEqual(sorted(patterns), ["X-CERTBOT-001", "X-CERTBOT-002"])
        by_name = {t["name"]: t["ansible.builtin.assert"] for t in self.tasks if "ansible.builtin.assert" in t}
        for name, code in ((self.FAILED, "X-CERTBOT-001"), (self.UNFINISHED, "X-CERTBOT-002")):
            message = by_name[name]["fail_msg"]
            self.assertIn("goat-relay-renewal-proof.service", message)
            self.assertIn("/var/lib/goat-relay-renewal-proof/log", message)
            self.assertTrue(any(re.search(p, message) for p in patterns[code]), code)
            self.assertNotIn("failed_when", by_name[name])
            self.assertNotIn("ignore_errors", by_name[name])


class TheJoinByTag(unittest.TestCase):
    def test_the_tag_selects_the_join_and_nothing_else(self):
        tagged = [t for t in play_tasks("relay-server.yml") if "tags" in t]
        self.assertEqual([t.get("ansible.builtin.import_tasks") for t in tagged], [CHECK])
        self.assertEqual(tagged[0]["tags"], ["renewal-proof-join"])

    def test_the_join_applies_in_a_run_limited_to_it(self):
        # In a run limited to the tag the start task is not part of the run, so
        # its result is undefined; the join must not depend on it being defined.
        when = [t for t in play_tasks("relay-server.yml") if "tags" in t][0]["when"]
        self.assertEqual(len(when), 2)
        self.assertIn("relay_cert_dns01", when[0])
        self.assertEqual(when[1], "relay_renewal_proof_start is not defined or relay_renewal_proof_start is not skipped")


def standup_plan(profile):
    """(phase, kind, label, command) of each step the script plans for a site."""
    out = subprocess.run(
        ["bash", str(ROOT / "ops/scripts/goat-standup.sh"), "zagros", "--plan", "--profile", profile],
        capture_output=True, text=True, check=True).stdout.splitlines()
    steps = []
    for i, line in enumerate(out):
        m = re.match(r"^=== Phase (\d+) \[(\w+)\] (.*) ===$", line)
        if m:
            steps.append((int(m.group(1)), m.group(2), m.group(3), out[i + 1].strip()))
    return steps


class TheStandUpJoinsTheProof(unittest.TestCase):
    def setUp(self):
        self.steps = standup_plan("internet")
        self.relay = [i for i, s in enumerate(self.steps) if " relay-server.yml -e " in s[3]]
        self.join = [i for i, s in enumerate(self.steps) if s[3].endswith(" relay-server.yml --tags renewal-proof-join")]
        self.gate = [i for i, s in enumerate(self.steps) if "run-acceptance.py" in s[3]]

    def test_the_join_is_after_the_relay_tier_and_before_the_acceptance(self):
        self.assertEqual((len(self.relay), len(self.join), len(self.gate)), (1, 1, 1))
        self.assertLess(self.relay[0], self.join[0])
        self.assertLess(self.join[0], self.gate[0])
        self.assertEqual(self.steps[self.join[0]][:2], (12, "GATE"))

    def test_the_relay_step_does_not_wait_and_the_join_does(self):
        self.assertIn("-e relay_renewal_proof_wait_seconds=0", self.steps[self.relay[0]][3])
        self.assertNotIn("relay_renewal_proof_wait_seconds", self.steps[self.join[0]][3])

    def test_the_join_reads_the_inventory_the_relay_step_used(self):
        inventory = re.search(r"-i (inventory/hosts-\S+)", self.steps[self.relay[0]][3]).group(1)
        self.assertIn(f"-i {inventory} ", self.steps[self.join[0]][3])

    def test_a_lan_site_has_neither_step(self):
        commands = " ".join(s[3] for s in standup_plan("lan"))
        self.assertNotIn("relay-server.yml", commands)

    def test_the_binary_plans_the_same_two_steps(self):
        # goatbuilder standup plans from crates/goatbuilder/src/standup.rs; its
        # recorded plans are the fixture the crate's own tests compare against.
        text = (ROOT / "crates/goatbuilder/src/standup.rs").read_text()
        relay = text.index("relay-server.yml -e 'nb_relay_auth_secret=")
        join = text.index("relay-server.yml --tags renewal-proof-join")
        gate = text.index('p(13, "GATE", acceptance.into()')
        self.assertLess(relay, join)
        self.assertLess(join, gate)
        self.assertIn("-e relay_renewal_proof_wait_seconds=0", text[relay:text.index("\n", relay)])
        label = self.steps[self.join[0]][2]
        self.assertIn(f'p(12, "GATE", "{label}"', text)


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
