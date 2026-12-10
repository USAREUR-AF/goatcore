"""A goatnet names its public certificate authority from a reviewed list (ADR 1278).

`acme_authority` in a goatnet's group vars is a name in ops/acme/authorities.yaml;
unset, it is the default there, Let's Encrypt production, and the overlay renders
exactly as it did before the setting existed. Each authority keeps its own store
file. A name that is not on the list, a staging authority on a production goatnet,
and an authority that needs external account binding with empty references are
each refused before Traefik is touched. The acceptance gate says which authority
a goatnet declared.
"""
import importlib.util
import pathlib
import re
import subprocess
import sys
import tempfile
import unittest

import jinja2
import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
PLAY = ROOT / "ops/ansible/traefik-acme.yml"
TEMPLATE = ROOT / "ops/ansible/templates/traefik-acme/docker-compose.acme.yml.j2"
AUTHORITIES = ROOT / "ops/acme/authorities.yaml"
ICAM_DEFAULTS = ROOT / "ops/ansible/roles/icam-mtls-proxy/defaults/main.yml"
ROWS = ROOT / "ops/validation/acceptance-tests.yaml"
CATALOG = ROOT / "ops/errors/catalog.yaml"
# The overlay as the template rendered it before this setting existed.
BEFORE = ROOT / "tests/fixtures/traefik-acme/docker-compose.acme.default.yml"

LISTED = yaml.safe_load(AUTHORITIES.read_text())
NAMES = sorted(LISTED["acme_authorities"])
SITE = {"acme_email": "ops@zagros.example", "le_dir": "/opt/mgmt-host/letsencrypt",
        "dynamic_dir": "/etc/traefik/dynamic", "inventory_hostname": "zagros-a"}
DERIVED = ("acme_declared_name", "acme_fallback_name", "acme_in_use_file", "acme_authority_name", "acme_authority_entry", "acme_ca_server", "acme_store_file",
           "acme_is_staging", "acme_needs_eab", "acme_any_needs_eab", "acme_eab_kid_value", "acme_eab_hmac_value")
PREFIX = "--certificatesresolvers.le.acme."


def env():
    """Jinja the way Ansible sets it up for a template: block lines leave no blank line."""
    e = jinja2.Environment(autoescape=True, undefined=jinja2.StrictUndefined,
                           trim_blocks=True, keep_trailing_newline=True)
    e.filters["bool"] = lambda v: str(v).lower() in ("1", "true", "yes", "on")
    e.tests["string"] = lambda v: isinstance(v, str)
    return e


def play():
    return yaml.safe_load(PLAY.read_text())[0]


def value_of(template, variables):
    """A play var that is one `{{ expression }}`, as the value Ansible gives it:
    the expression's own type (a mapping, a boolean), not its text."""
    one = re.fullmatch(r"\{\{((?:(?!\}\}).)*)\}\}", template.strip(), re.S)
    if one is None:
        return env().from_string(template).render(**variables)
    return env().compile_expression(one.group(1), undefined_to_none=False)(**variables)


def scope(**group_vars):
    """The play's variables as Ansible resolves them: the list from vars_files, the
    group's vars, then each derived play var, a template over the ones before it."""
    declared = play()["vars"]
    s = dict(SITE, **LISTED)
    s.update(group_vars)
    for name in DERIVED:
        # A name the caller gives stands for a set_fact, which outranks the play var.
        if name not in group_vars:
            s[name] = value_of(declared[name], s)
    return s


def overlay(**group_vars):
    return env().from_string(TEMPLATE.read_text()).render(**scope(**group_vars))


def acme_flags(**group_vars):
    """The overlay's ACME flags that carry the authority: directory, binding, store."""
    lines = [ln.strip()[2:] for ln in overlay(**group_vars).splitlines() if ln.strip().startswith("- " + PREFIX)]
    return [ln[len(PREFIX):] for ln in lines if ln[len(PREFIX):].split("=")[0] in
            ("caserver", "eab.kid", "eab.hmacencoded", "storage")]


def pre_task(prefix):
    return next(t for t in play()["pre_tasks"] if t["name"].startswith("Pre-flight | " + prefix))


def passes(task, **group_vars):
    """Whether an assert pre-task lets this declaration through. A task whose `when`
    is false does not run, which lets it through."""
    s = scope(**group_vars)
    truth = lambda expr: env().from_string("{{ (" + expr + ") | string }}").render(**s) == "True"  # noqa: E731
    when = task.get("when", [])
    if not all(truth(w) for w in ([when] if isinstance(when, str) else when)):
        return True
    return all(truth(cond) for cond in task["ansible.builtin.assert"]["that"])


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    module = importlib.util.module_from_spec(spec)
    sys.path.insert(0, str(ROOT / "ops/validation"))
    spec.loader.exec_module(module)
    return module


GENERATE = load("generate_values", "ops/validation/generate-values.py")
RUNNER = load("run_acceptance", "ops/validation/run-acceptance.py")


def values(extra=""):
    """generate-values for a synthetic ACME goatnet whose vars.yml carries `extra`."""
    with tempfile.TemporaryDirectory() as d:
        gv = pathlib.Path(d) / "zagros_hosts"
        gv.mkdir()
        (gv / "vars.yml").write_text(
            "site_dns_zone: netbird.zagros.example\n"
            "dashboard_cert_delivery_mode: acme\n" + extra)
        inv = pathlib.Path(d) / "mgmt-hosts.ini"
        inv.write_text("[zagros_hosts]\nzagros-a ansible_host=192.0.2.10\n")
        pins = pathlib.Path(d) / "fleet-pins.yaml"
        pins.write_text("{}\n")
        return GENERATE.generate("zagros", gv_dir=gv, inv_path=inv, pins_path=pins)


def row(row_id):
    return next(r for r in yaml.safe_load(ROWS.read_text())["tests"] if r["id"] == row_id)


class TheList(unittest.TestCase):
    def test_the_default_is_lets_encrypt_production_and_keeps_the_store_every_goatnet_has(self):
        default = LISTED["acme_authorities"][LISTED["acme_default_authority"]]
        self.assertEqual(LISTED["acme_default_authority"], "letsencrypt")
        self.assertEqual(default["directory"], "https://acme-v02.api.letsencrypt.org/directory")
        self.assertEqual(default["store_file"], "acme.json")
        self.assertFalse(default["staging"])
        self.assertFalse(default["external_account_binding"])

    def test_every_authority_states_the_four_facts_and_an_https_directory(self):
        for name, a in LISTED["acme_authorities"].items():
            with self.subTest(authority=name):
                self.assertRegex(name, r"^[a-z0-9]+(-[a-z0-9]+)*$")
                self.assertRegex(a["directory"], r"^https://[a-z0-9.-]+/[A-Za-z0-9/._-]*$")
                self.assertIsInstance(a["staging"], bool)
                self.assertIsInstance(a["external_account_binding"], bool)
                self.assertRegex(a["store_file"], r"^acme(-[a-z0-9-]+)?\.json$")

    def test_no_two_authorities_share_a_store_or_a_directory(self):
        entries = LISTED["acme_authorities"].values()
        self.assertEqual(len({a["store_file"] for a in entries}), len(NAMES))
        self.assertEqual(len({a["directory"] for a in entries}), len(NAMES))

    def test_a_staging_authority_says_so_in_its_name(self):
        for name, a in LISTED["acme_authorities"].items():
            with self.subTest(authority=name):
                self.assertEqual(a["staging"], name.endswith("-staging"))


class TheOverlay(unittest.TestCase):
    def test_a_goatnet_that_declares_nothing_renders_the_overlay_byte_for_byte_as_before(self):
        self.assertEqual(overlay(), BEFORE.read_text())

    def test_the_default_named_outright_renders_the_same(self):
        self.assertEqual(overlay(acme_authority="letsencrypt"), BEFORE.read_text())

    def test_each_named_authority_renders_its_directory_and_its_own_store(self):
        for name in NAMES:
            if name == LISTED["acme_default_authority"]:
                continue
            a = LISTED["acme_authorities"][name]
            with self.subTest(authority=name):
                got = acme_flags(acme_authority=name, acme_eab_kid="kid-1", acme_eab_hmac="aGVsbG8")
                self.assertEqual(got[0], "caserver=" + a["directory"])
                self.assertEqual(got[-1], "storage=/letsencrypt/" + a["store_file"])

    def test_the_default_writes_no_directory_and_no_binding(self):
        self.assertEqual(acme_flags(), ["storage=/letsencrypt/acme.json"])

    def test_binding_is_rendered_only_for_an_authority_that_needs_it(self):
        for name in NAMES:
            needs = LISTED["acme_authorities"][name]["external_account_binding"]
            with self.subTest(authority=name):
                got = acme_flags(acme_authority=name, acme_eab_kid="kid-1", acme_eab_hmac="aGVsbG8")
                self.assertEqual(sum(f.startswith("eab.") for f in got), 2 if needs else 0)

    def test_the_binding_values_are_never_in_the_rendered_file(self):
        text = overlay(acme_authority="google-trust-services", acme_eab_kid="kid-1", acme_eab_hmac="aGVsbG8")
        self.assertNotIn("kid-1", text)
        self.assertNotIn("aGVsbG8", text)
        self.assertIn("eab.kid=${ACME_EAB_KID:?", text)
        self.assertIn("eab.hmacencoded=${ACME_EAB_HMAC:?", text)

    def test_the_template_writes_no_directory_or_store_outside_the_variables(self):
        flags = re.findall(r"^\s+- --certificatesresolvers\.le\.acme\.(caserver|storage)=(.*)$",
                           TEMPLATE.read_text(), re.M)
        self.assertEqual(flags, [("caserver", "{{ acme_ca_server }}"),
                                 ("storage", "/letsencrypt/{{ acme_store_file }}")])

    def test_a_name_that_is_not_on_the_list_cannot_render(self):
        with self.assertRaises(jinja2.UndefinedError):
            overlay(acme_authority="https://ca.example/directory")


class ThePlay(unittest.TestCase):
    def test_the_list_is_read_from_the_repo_file(self):
        self.assertEqual(play()["vars_files"], ["../acme/authorities.yaml"])
        self.assertEqual((PLAY.parent / play()["vars_files"][0]).resolve(), AUTHORITIES)

    def test_the_three_refusals_come_first_in_order(self):
        names = [t["name"] for t in play()["pre_tasks"][:3]]
        self.assertEqual(names, [
            "Pre-flight | acme_authority names an authority on the list",
            "Pre-flight | a staging authority is refused on a production goatnet",
            "Pre-flight | the external account binding references resolve",
        ])

    def test_every_listed_name_and_the_default_pass_the_first_check(self):
        task = pre_task("acme_authority names")
        self.assertTrue(passes(task))
        for name in NAMES:
            with self.subTest(authority=name):
                self.assertTrue(passes(task, acme_authority=name))

    def test_any_other_name_is_refused(self):
        task = play()["pre_tasks"][0]
        declared = play()["vars"]["acme_declared_name"]
        for bad in ("LetsEncrypt", "staging", "", "zerossl", "https://acme-v02.api.letsencrypt.org/directory",
                    "letsencrypt ", None, True, ["letsencrypt"]):
            with self.subTest(value=bad):
                s = dict(LISTED, acme_authority=bad)
                s["acme_declared_name"] = value_of(declared, s)
                ok = all(env().from_string("{{ (" + c + ") | string }}").render(**s) == "True"
                         for c in task["ansible.builtin.assert"]["that"])
                self.assertFalse(ok)

    def test_staging_is_refused_on_a_production_goatnet_and_unset_means_production(self):
        task = pre_task("a staging authority")
        for name in NAMES:
            staging = LISTED["acme_authorities"][name]["staging"]
            with self.subTest(authority=name):
                self.assertEqual(passes(task, acme_authority=name), not staging)
                self.assertEqual(passes(task, acme_authority=name, goatnet_production=True), not staging)
                self.assertTrue(passes(task, acme_authority=name, goatnet_production=False))

    def test_binding_with_an_empty_reference_is_refused(self):
        task = pre_task("the external account binding")
        need = "google-trust-services"
        self.assertTrue(passes(task, acme_authority=need, acme_eab_kid="kid-1", acme_eab_hmac="aGVsbG8"))
        for kid, hmac in (("", ""), ("kid-1", ""), ("", "aGVsbG8"), (None, None)):
            with self.subTest(kid=kid, hmac=hmac):
                self.assertFalse(passes(task, acme_authority=need, acme_eab_kid=kid, acme_eab_hmac=hmac))
        self.assertFalse(passes(task, acme_authority=need))

    def test_an_authority_without_binding_needs_no_references(self):
        self.assertTrue(passes(pre_task("the external account binding")))
        self.assertTrue(passes(pre_task("the external account binding"), acme_authority="letsencrypt-staging"))

    def test_the_refusals_run_before_traefik_is_touched(self):
        """All three are pre-tasks; the overlay render and the recreate are tasks."""
        tasks = [t["name"] for t in play()["tasks"]]
        self.assertIn("Render docker-compose.acme.yml overlay", tasks)
        self.assertIn("Recreate Traefik with the ACME overlay", tasks)
        self.assertFalse([n for n in tasks if n.startswith("Pre-flight")])

    def test_each_refusal_cites_its_catalog_code(self):
        sys.path.insert(0, str(ROOT / "ops/errors"))
        import catalog_files  # the catalog as the tooling reads it: catalog.yaml and catalog.d/
        codes = {e["code"]: e for e in catalog_files.load(str(ROOT))["entries"]}
        for task, code in zip(play()["pre_tasks"][:3], ("GB-448", "GB-449", "GB-450")):
            with self.subTest(code=code):
                self.assertIn(code + ": ", task["ansible.builtin.assert"]["fail_msg"])
                self.assertIn(code + ": ", codes[code]["matches"])
                self.assertTrue((ROOT / codes[code]["read"]).is_file())

    def test_the_binding_values_are_written_without_logging(self):
        task = next(t for t in play()["tasks"] if t["name"].startswith("Write the external account binding"))
        self.assertIs(task["no_log"], True)
        self.assertIs(task["diff"], False)  # .env holds the HMAC key; --diff must not print it
        self.assertEqual(task["when"], "acme_any_needs_eab | bool")
        self.assertEqual([i["key"] for i in task["loop"]], ["ACME_EAB_KID", "ACME_EAB_HMAC"])
        self.assertEqual(task["loop_control"]["label"], "{{ item.key }}")
        recreate = [t["name"] for t in play()["tasks"]]
        self.assertLess(recreate.index(task["name"]), recreate.index("Recreate Traefik with the ACME overlay"))

    def test_the_play_reads_and_waits_on_the_store_of_the_declared_authority(self):
        text = PLAY.read_text()
        tasks = text[text.index("\n  tasks:\n"):]
        self.assertNotIn("{{ le_dir }}/acme.json", tasks)
        self.assertEqual(tasks.count("{{ le_dir }}/{{ acme_store_file }}"), 3)

    def test_another_authority_is_announced_at_the_start_and_as_the_last_task(self):
        p = play()
        for task in (pre_task("say which authority"), p["tasks"][-1]):
            self.assertEqual(task["ansible.builtin.debug"]["msg"], "{{ acme_authority_notice }}")
            self.assertEqual(task["when"], "acme_authority_name != acme_default_authority"
                                           " or acme_authority_name != acme_declared_name")

    def test_the_line_says_staging_and_untrusted_only_for_a_staging_authority(self):
        notice = play()["vars"]["acme_authority_notice"]
        say = lambda name: " ".join(env().from_string(notice).render(  # noqa: E731
            **scope(acme_authority=name, acme_eab_kid="kid-1", acme_eab_hmac="aGVsbG8")).split())
        staging = say("letsencrypt-staging")
        self.assertTrue(staging.startswith("STAGING CERTIFICATE: zagros-a"))
        self.assertIn("do not trust it", staging)
        self.assertIn("/opt/mgmt-host/letsencrypt/acme-letsencrypt-staging.json", staging)
        trusted = say("google-trust-services")
        self.assertTrue(trusted.startswith("PUBLIC CERTIFICATE AUTHORITY: zagros-a"))
        self.assertNotIn("do not trust", trusted)
        self.assertNotIn("kid-1", trusted)
        self.assertNotIn("aGVsbG8", trusted)

    def test_the_card_proxy_copies_from_the_store_traefik_uses(self):
        d = yaml.safe_load(ICAM_DEFAULTS.read_text())
        self.assertIn("/../acme/authorities.yaml", d["icam_mtls_proxy_acme_authorities"])
        def render(**v):
            v["icam_mtls_proxy_acme_authorities"] = LISTED
            v["icam_mtls_proxy_acme_authority"] = value_of(d["icam_mtls_proxy_acme_authority"], v)
            return env().from_string(d["icam_mtls_proxy_acme_json"]).render(**v)

        self.assertEqual(render(), "/opt/mgmt-host/letsencrypt/acme.json")
        for name in NAMES:
            with self.subTest(authority=name):
                self.assertEqual(render(acme_authority=name),
                                 "/opt/mgmt-host/letsencrypt/" + LISTED["acme_authorities"][name]["store_file"])


def tasks_in(block):
    """Every task under a block, in order, nested blocks included."""
    out = []
    for task in block:
        out.append(task)
        out.extend(tasks_in(task.get("block", [])))
    return out


def truth_of(expression, **variables):
    return bool(env().compile_expression(expression, undefined_to_none=False)(**variables))


class TheFallback(unittest.TestCase):
    """ADR 1278 decision 5: a declared second authority the play moves to once."""

    FALLBACK = {"acme_fallback_authority": "google-trust-services", "acme_eab_kid": "kid-1", "acme_eab_hmac": "aGVsbG8"}

    def switch(self):
        return next(t for t in play()["tasks"] if t["name"] == "Fallback | move to the declared fallback authority once")

    def may_switch(self, **group_vars):
        fact = next(t for t in play()["tasks"] if t["name"].startswith("Fallback | whether this run may move"))
        return value_of(fact["ansible.builtin.set_fact"]["_acme_may_switch"], scope(**group_vars))

    def test_a_goatnet_with_no_fallback_never_switches_and_renders_as_before(self):
        self.assertFalse(self.may_switch())
        self.assertEqual(overlay(), BEFORE.read_text())
        self.assertTrue(passes(pre_task("acme_fallback_authority is a second authority")))

    def test_a_declared_fallback_may_be_moved_to_from_the_declared_authority_only(self):
        self.assertTrue(self.may_switch(**self.FALLBACK))
        self.assertFalse(self.may_switch(acme_authority_name="google-trust-services", **self.FALLBACK))

    def test_the_fallback_must_be_another_listed_authority_of_the_same_trust(self):
        task = pre_task("acme_fallback_authority is a second authority")
        self.assertTrue(passes(task, **self.FALLBACK))
        self.assertTrue(passes(task, acme_authority="google-trust-services", acme_fallback_authority="letsencrypt"))
        self.assertTrue(passes(task, acme_authority="letsencrypt-staging", goatnet_production=False,
                               acme_fallback_authority="google-trust-services-staging"))
        for declared, fallback in (("letsencrypt", "letsencrypt"), ("letsencrypt", "zerossl"),
                                   ("letsencrypt", "https://ca.example/directory"),
                                   ("letsencrypt", "letsencrypt-staging"),
                                   ("google-trust-services", "google-trust-services-staging")):
            with self.subTest(declared=declared, fallback=fallback):
                self.assertFalse(passes(task, acme_authority=declared, acme_fallback_authority=fallback))
        self.assertIn("GB-451: ", task["ansible.builtin.assert"]["fail_msg"])

    def test_a_fallback_that_needs_binding_needs_the_references_before_traefik_is_touched(self):
        task = pre_task("the external account binding")
        self.assertTrue(passes(task, **self.FALLBACK))
        self.assertFalse(passes(task, acme_fallback_authority="google-trust-services"))

    def test_the_conditions_of_the_switch_are_facts_set_before_it(self):
        """The switch changes acme_authority_name; a condition reading it live would
        turn false inside the block and skip the recreate."""
        block = self.switch()
        self.assertEqual(block["when"], ["_acme_unserved | length > 0", "_acme_may_switch | bool"])
        for task in tasks_in(block["block"]):
            self.assertNotIn("acme_authority_name ==", str(task.get("when", "")))

    def test_the_cause_is_a_rate_limit_or_an_unreachable_directory_and_nothing_else(self):
        cause = next(t for t in tasks_in(self.switch()["block"]) if t["name"].startswith("Fallback | the cause"))
        expr = cause["ansible.builtin.set_fact"]["_acme_switch_cause"]
        say = lambda **v: value_of(expr, v).strip()  # noqa: E731
        self.assertIn("rate limit", say(_acme_refused=True, _acme_directory={"status": 200}))
        self.assertIn("directory did not answer", say(_acme_refused=False, _acme_directory={"status": -1}))
        self.assertEqual(say(_acme_refused=False, _acme_directory={"status": 200}), "")
        inner = next(t for t in self.switch()["block"] if t["name"].startswith("Fallback | switch, record it"))
        self.assertEqual(inner["when"], "_acme_switch_cause | length > 0")

    def test_one_switch_renders_recreates_records_and_says_so_once(self):
        inner = next(t for t in self.switch()["block"] if t["name"].startswith("Fallback | switch, record it"))["block"]
        self.assertEqual([t["name"] for t in inner], [
            "Fallback | this run now uses the fallback authority",
            "Fallback | render docker-compose.acme.yml for the fallback authority",
            "Fallback | recreate Traefik once on the fallback authority",
            "Fallback | record the authority in use on the host",
            "Fallback | say that this host switched",
            "Fallback | read each name's certificate from the fallback authority",
        ])
        moved = inner[0]["ansible.builtin.set_fact"]
        self.assertEqual(moved["acme_authority_name"], "{{ acme_fallback_name }}")
        self.assertIs(moved["_acme_switched"], True)
        record = inner[3]["ansible.builtin.copy"]
        self.assertEqual(record["dest"], "{{ acme_in_use_file }}")
        self.assertEqual(record["content"], "{{ acme_fallback_name }}\n")
        self.assertIn("SWITCHED CERTIFICATE AUTHORITY", inner[4]["ansible.builtin.debug"]["msg"])
        # Traefik is recreated in two places in the whole play: the ordinary one and this one.
        recreates = [t["name"] for t in tasks_in(play()["tasks"])
                     if "--force-recreate traefik" in str(t.get("ansible.builtin.command", ""))]
        self.assertEqual(recreates, ["Recreate Traefik with the ACME overlay",
                                     "Fallback | recreate Traefik once on the fallback authority"])
        self.assertNotIn("loop", self.switch())
        self.assertNotIn("retries", self.switch())

    def test_nothing_moves_back_to_the_declared_authority_by_itself(self):
        """The only tasks that set the authority in use set it to the fallback."""
        p = play()
        sets = [t["ansible.builtin.set_fact"]["acme_authority_name"]
                for t in tasks_in(p["pre_tasks"] + p["tasks"])
                if "acme_authority_name" in (t.get("ansible.builtin.set_fact") or {})]
        self.assertEqual(sets, ["{{ acme_fallback_name }}", "{{ acme_fallback_name }}"])
        back = pre_task("going back to the declared authority")
        self.assertEqual(back["when"], "acme_return_to_declared_authority | default(false) | bool")
        self.assertEqual(back["ansible.builtin.file"], {"path": "{{ acme_in_use_file }}", "state": "absent"})

    def test_a_later_run_starts_on_the_recorded_fallback_and_ignores_any_other_record(self):
        task = pre_task("start on the fallback")
        starts = lambda recorded, **v: all(  # noqa: E731
            truth_of(w, _acme_recorded={"stdout": recorded}, **scope(**v)) for w in task["when"])
        self.assertTrue(starts("google-trust-services\n", **self.FALLBACK))
        self.assertFalse(starts("", **self.FALLBACK))
        self.assertFalse(starts("letsencrypt-staging\n", **self.FALLBACK))
        self.assertFalse(starts("google-trust-services\n"))

    def test_on_the_fallback_the_overlay_and_the_line_are_the_fallbacks(self):
        on = dict(self.FALLBACK, acme_authority_name="google-trust-services")
        self.assertEqual(acme_flags(**on)[0], "caserver=https://dv.acme-v02.api.pki.goog/directory")
        self.assertEqual(acme_flags(**on)[-1], "storage=/letsencrypt/acme-google-trust-services.json")
        line = " ".join(env().from_string(play()["vars"]["acme_authority_notice"]).render(**scope(**on)).split())
        self.assertIn("the declared fallback of letsencrypt", line)

    def test_a_refused_order_goes_to_the_switch_only_when_a_fallback_is_declared(self):
        fail = next(t for t in play()["tasks"] if t["name"].startswith("Fail when the certificate authority refused"))
        fails = lambda **v: all(truth_of(w, **v) for w in fail["when"])  # noqa: E731
        on_declared = dict(acme_authority_name="letsencrypt", acme_declared_name="letsencrypt")
        self.assertTrue(fails(_acme_ready={"rc": 3}, acme_fallback_name="", **on_declared))
        self.assertFalse(fails(_acme_ready={"rc": 3}, acme_fallback_name="google-trust-services", **on_declared))
        self.assertTrue(fails(_acme_ready={"rc": 3}, acme_fallback_name="google-trust-services",
                              acme_authority_name="google-trust-services", acme_declared_name="letsencrypt"))
        self.assertFalse(fails(_acme_ready={"rc": 0}, acme_fallback_name="", **on_declared))
        repair = next(t for t in play()["tasks"] if t["name"] == "Served certificate | repair a stale DNS-01 record once")
        repairs = lambda **v: all(truth_of(w, **v) for w in repair["when"])  # noqa: E731
        self.assertTrue(repairs(_acme_default=["n"], _acme_refused=False, _acme_may_switch=True))
        self.assertTrue(repairs(_acme_default=["n"], _acme_refused=True, _acme_may_switch=False))
        self.assertFalse(repairs(_acme_default=["n"], _acme_refused=True, _acme_may_switch=True))

    def test_the_acceptance_values_name_the_fallback_or_none(self):
        self.assertEqual(values()["public_certificate_fallback_authority"], "none")
        self.assertEqual(values()["entrypoint_cert_fallback_issuer"], "")
        v = values("acme_fallback_authority: google-trust-services\n")
        self.assertEqual(v["public_certificate_fallback_authority"], "google-trust-services")
        self.assertEqual(v["entrypoint_cert_fallback_issuer"], "Google Trust Services")
        with self.assertRaises(SystemExit):
            values("acme_fallback_authority: zerossl\n")

    def test_the_issuer_row_accepts_the_fallbacks_issuer_and_names_the_one_that_matched(self):
        import probes
        with tempfile.TemporaryDirectory() as d:
            pem = pathlib.Path(d) / "c.pem"
            made = subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                                   "-keyout", str(pathlib.Path(d) / "c.key"), "-out", str(pem),
                                   "-subj", "/O=Second Authority/CN=netbird.zagros.example"],
                                  capture_output=True, check=False)
            if made.returncode != 0:
                self.skipTest("openssl is not available")
            ask = lambda **p: probes.tls_identity(dict(p, pem_file=str(pem)))  # noqa: E731
            both = ask(expect_issuer="First Authority", expect_issuer_or="Second Authority")
            self.assertEqual((both.status, both.evidence), (probes.PASS, "matched: issuer~Second Authority"))
            self.assertEqual(ask(expect_issuer="First Authority").status, probes.FAIL)
            self.assertEqual(ask(expect_issuer="First Authority", expect_issuer_or="").status, probes.FAIL)
            self.assertEqual(ask(expect_issuer="Second Authority", expect_issuer_or="").evidence,
                             "matched: issuer~Second Authority")
        params = row("enrollment-entrypoint-cert-identity")["params"]
        self.assertEqual(params["expect_issuer_or"], "{{ entrypoint_cert_fallback_issuer }}")

    def in_use(self, recorded, extra=""):
        """The in-use row's command as written, with the host's record in a file the test writes."""
        params = RUNNER.resolve(row("public-certificate-authority-in-use")["params"], dict(values(extra), orin_a="h"))
        with tempfile.TemporaryDirectory() as d:
            record = pathlib.Path(d) / "authority-in-use"
            if recorded is not None:
                record.write_text(recorded + "\n")
            cmd = params["cmd"].replace("/opt/mgmt-host/letsencrypt/authority-in-use", str(record))
            self.assertNotIn("<UNRESOLVED", cmd)
            out = subprocess.run(["bash", "-c", cmd], capture_output=True, text=True, check=False)
        return out.returncode, out.stdout.strip(), str(params["expect"])

    def test_the_in_use_row_names_the_authority_and_fails_on_one_the_goatnet_does_not_declare(self):
        declared = "acme_fallback_authority: google-trust-services\n"
        rc, out, expect = self.in_use(None)
        self.assertEqual((rc, out), (0, "authority in use: letsencrypt, declared letsencrypt, fallback none"))
        self.assertIn(expect, out)
        rc, out, _ = self.in_use("google-trust-services", declared)
        self.assertEqual((rc, out), (0, "authority in use: google-trust-services, declared letsencrypt,"
                                        " fallback google-trust-services"))
        rc, out, _ = self.in_use("letsencrypt-staging", declared)
        self.assertEqual(rc, 1)
        self.assertIn("does not declare", out)
        rc, _, _ = self.in_use("google-trust-services")
        self.assertEqual(rc, 1)

    def test_the_in_use_row_applies_on_an_acme_goatnet_only(self):
        when = row("public-certificate-authority-in-use")["applies_when"]
        self.assertTrue(RUNNER.truthy_applies(when, dict(values(), goatlite=False)))
        self.assertFalse(RUNNER.truthy_applies(when, {"goatlite": False}))


class TheAcceptance(unittest.TestCase):
    def test_the_authority_is_the_default_when_the_goatnet_declares_nothing(self):
        v = values()
        self.assertEqual(v["public_certificate_authority"], "letsencrypt")
        self.assertIs(v["staging_certificate"], False)
        self.assertIs(v["goatnet_production"], True)
        self.assertEqual(v["entrypoint_cert_issuer"], "Let's Encrypt")

    def test_a_staging_authority_is_reported_as_a_staging_certificate(self):
        v = values("acme_authority: letsencrypt-staging\ngoatnet_production: false\n")
        self.assertEqual(v["public_certificate_authority"], "letsencrypt-staging")
        self.assertIs(v["staging_certificate"], True)
        self.assertIs(v["goatnet_production"], False)
        self.assertEqual(v["entrypoint_cert_issuer"], "(STAGING)")

    def test_a_second_trusted_authority_is_reported_by_name_and_is_not_staging(self):
        v = values("acme_authority: google-trust-services\n")
        self.assertEqual(v["public_certificate_authority"], "google-trust-services")
        self.assertIs(v["staging_certificate"], False)
        self.assertEqual(v["entrypoint_cert_issuer"], "Google Trust Services")

    def test_an_authority_with_no_recorded_issuer_leaves_the_issuer_unresolved(self):
        v = values("acme_authority: google-trust-services-staging\ngoatnet_production: false\n")
        self.assertNotIn("entrypoint_cert_issuer", v)

    def test_the_values_file_carries_it(self):
        text = GENERATE.render(values("acme_authority: letsencrypt-staging\ngoatnet_production: false\n"))
        self.assertIn('public_certificate_authority: "letsencrypt-staging"\n', text)
        self.assertIn("staging_certificate: true\n", text)
        self.assertIn("goatnet_production: false\n", text)

    def test_a_name_that_is_not_on_the_list_is_refused_naming_the_list(self):
        with self.assertRaises(SystemExit) as refused:
            values("acme_authority: zerossl\n")
        self.assertIn(", ".join(NAMES), str(refused.exception))

    def test_the_public_trust_row_applies_on_a_trusted_authority_and_without_the_value(self):
        when = row("relay-cert-system-trust")["applies_when"]
        founder = {"goatnet_founder": True}
        self.assertTrue(RUNNER.truthy_applies(when, dict(values(), **founder)))
        self.assertTrue(RUNNER.truthy_applies(when, dict(values("acme_authority: google-trust-services\n"), **founder)))
        self.assertTrue(RUNNER.truthy_applies(when, founder))
        self.assertFalse(RUNNER.truthy_applies(when, {"goatnet_founder": False}))

    def test_the_public_trust_row_is_not_applicable_under_staging_and_says_why(self):
        when = row("relay-cert-system-trust")["applies_when"]
        v = dict(values("acme_authority: letsencrypt-staging\ngoatnet_production: false\n"), goatnet_founder=True)
        self.assertFalse(RUNNER.truthy_applies(when, v))
        self.assertEqual(RUNNER.unmet_detail(when, v), " (staging_certificate=true)")

    def test_every_row_that_asserts_public_trust_of_the_traefik_certificate_is_marked(self):
        """A row asserting system trust on the public name's 443 or 8443 reads the
        certificate Traefik holds; under staging it must be N/A, not a failure
        nobody can act on. The relay's own 33073 certificate is not Traefik's."""
        for r in yaml.safe_load(ROWS.read_text())["tests"]:
            params = r.get("params") or {}
            if params.get("expect_system_trust") and params.get("port", 443) in (443, 8443):
                with self.subTest(row=r["id"]):
                    self.assertEqual((r.get("applies_when") or {}).get("staging_certificate"), False)

    def test_the_relay_protocol_rows_still_apply_under_staging(self):
        v = dict(values("acme_authority: letsencrypt-staging\ngoatnet_production: false\n"),
                 goatnet_founder=True, relay_public_ips=["192.0.2.20"])
        for row_id in ("relay-fleet-answers-if-declared", "relay-protocol-cert-system-trust"):
            with self.subTest(row=row_id):
                self.assertTrue(RUNNER.truthy_applies(row(row_id)["applies_when"], v))

    def test_a_string_predicate_has_no_reason_suffix(self):
        self.assertEqual(RUNNER.unmet_detail("goatnet_founder", {"goatnet_founder": False}), "")
        self.assertEqual(RUNNER.unmet_detail({"goatlite": False}, {}), "")


if __name__ == "__main__":
    unittest.main()
