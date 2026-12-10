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
DERIVED = ("acme_authority_name", "acme_authority_entry", "acme_ca_server", "acme_store_file",
           "acme_is_staging", "acme_needs_eab", "acme_eab_kid_value", "acme_eab_hmac_value")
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
    expression = re.fullmatch(r"\{\{(.*)\}\}", template.strip(), re.S).group(1)
    return env().compile_expression(expression, undefined_to_none=False)(**variables)


def scope(**group_vars):
    """The play's variables as Ansible resolves them: the list from vars_files, the
    group's vars, then each derived play var, a template over the ones before it."""
    declared = play()["vars"]
    s = dict(SITE, **LISTED)
    s.update(group_vars)
    for name in DERIVED:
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
    if "when" in task and not truth(task["when"]):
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
        declared = play()["vars"]["acme_authority_name"]
        for bad in ("LetsEncrypt", "staging", "", "zerossl", "https://acme-v02.api.letsencrypt.org/directory",
                    "letsencrypt ", None, True, ["letsencrypt"]):
            with self.subTest(value=bad):
                s = dict(LISTED, acme_authority=bad)
                s["acme_authority_name"] = value_of(declared, s)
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
        self.assertEqual(task["when"], "acme_needs_eab | bool")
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
        for task in (p["pre_tasks"][3], p["tasks"][-1]):
            self.assertEqual(task["ansible.builtin.debug"]["msg"], "{{ acme_authority_notice }}")
            self.assertEqual(task["when"], "acme_authority_name != acme_default_authority")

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
