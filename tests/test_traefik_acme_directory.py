"""The certificate authority directory of the Traefik overlay is a per-goatnet setting.

`traefik_acme_directory` is `production` (the default) or `staging`. A goatnet that
is rebuilt often spends one production certificate per stand-up and meets the
production authority's weekly limit per exact name; staging has far higher limits
and its certificates are not publicly trusted. So: the default must stay
production, each directory must keep its own store file, any other value must be
refused, and the acceptance gate must say which authority a goatnet declared.
"""
import importlib.util
import pathlib
import sys
import tempfile
import unittest

import jinja2
import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
PLAY = ROOT / "ops/ansible/traefik-acme.yml"
TEMPLATE = ROOT / "ops/ansible/templates/traefik-acme/docker-compose.acme.yml.j2"
ICAM_DEFAULTS = ROOT / "ops/ansible/roles/icam-mtls-proxy/defaults/main.yml"
ROWS = ROOT / "ops/validation/acceptance-tests.yaml"

PRODUCTION_URL = "https://acme-v02.api.letsencrypt.org/directory"
STAGING_URL = "https://acme-staging-v02.api.letsencrypt.org/directory"
DERIVED = ("acme_directory_name", "acme_ca_server", "acme_store_file")


def env():
    e = jinja2.Environment(autoescape=True, undefined=jinja2.StrictUndefined, trim_blocks=True)
    e.filters["bool"] = lambda v: str(v).lower() in ("1", "true", "yes", "on")
    return e


def play():
    return yaml.safe_load(PLAY.read_text())[0]


def play_vars(**group_vars):
    """The play's derived directory vars, resolved the way Ansible resolves them:
    each is a template over the group's vars and the play vars before it."""
    declared = play()["vars"]
    scope = dict(group_vars, acme_directories=declared["acme_directories"])
    for name in DERIVED:
        scope[name] = env().from_string(declared[name]).render(**scope)
    return scope


def overlay_flags(**group_vars):
    """The ACME flags of the overlay, from the directory lines to the DNS-01 lines."""
    text = TEMPLATE.read_text()
    start = text.index("      - --certificatesresolvers.le.acme.caserver=")
    end = text.index("      - --certificatesresolvers.le.acme.dnschallenge=true", start)
    rendered = env().from_string(text[start:end]).render(**play_vars(**group_vars))
    return [line.strip()[2:] for line in rendered.splitlines() if line.strip().startswith("- --")]


def directory_assert():
    task = play()["pre_tasks"][0]
    return task, task["ansible.builtin.assert"]


def accepted(**group_vars):
    """Whether the play's first pre-task lets this declaration through."""
    declared = play()["vars"]
    scope = dict(group_vars)
    scope["acme_directory_name"] = env().from_string(declared["acme_directory_name"]).render(**scope)
    e = env()
    e.tests["string"] = lambda v: isinstance(v, str)
    return all(e.from_string("{{ (" + cond + ") | string }}").render(**scope) == "True"
               for cond in directory_assert()[1]["that"])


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


class TheOverlay(unittest.TestCase):
    def test_the_default_is_the_production_directory_and_the_production_store(self):
        self.assertEqual(overlay_flags(), [
            f"--certificatesresolvers.le.acme.caserver={PRODUCTION_URL}",
            "--certificatesresolvers.le.acme.storage=/letsencrypt/acme.json",
        ])

    def test_production_declared_is_the_same_as_the_default(self):
        self.assertEqual(overlay_flags(traefik_acme_directory="production"), overlay_flags())

    def test_staging_is_the_staging_directory_and_a_separate_store(self):
        self.assertEqual(overlay_flags(traefik_acme_directory="staging"), [
            f"--certificatesresolvers.le.acme.caserver={STAGING_URL}",
            "--certificatesresolvers.le.acme.storage=/letsencrypt/acme-staging.json",
        ])

    def test_the_two_directories_never_share_a_store_file(self):
        stores = {name: d["store_file"] for name, d in play()["vars"]["acme_directories"].items()}
        self.assertEqual(sorted(stores), ["production", "staging"])
        self.assertEqual(len(set(stores.values())), 2)

    def test_no_directory_or_store_is_written_outside_the_variables(self):
        text = TEMPLATE.read_text()
        flags = [ln for ln in text.splitlines() if ln.strip().startswith("- --certificatesresolvers.le.acme.")]
        self.assertEqual([f for f in flags if "letsencrypt.org" in f or ".json" in f], [])

    def test_an_unknown_directory_cannot_render(self):
        with self.assertRaises(jinja2.UndefinedError):
            overlay_flags(traefik_acme_directory="https://ca.example/directory")


class ThePlay(unittest.TestCase):
    def test_the_directory_assert_is_the_first_thing_the_play_does(self):
        task, check = directory_assert()
        self.assertIn("traefik_acme_directory", task["name"])
        self.assertIn("production", check["fail_msg"])
        self.assertIn("staging", check["fail_msg"])

    def test_the_two_legal_values_and_the_default_pass(self):
        self.assertTrue(accepted())
        self.assertTrue(accepted(traefik_acme_directory="production"))
        self.assertTrue(accepted(traefik_acme_directory="staging"))

    def test_any_other_value_is_refused(self):
        for bad in ("Staging", "prod", "", "letsencrypt", STAGING_URL, "production ", None, True, ["staging"]):
            with self.subTest(value=bad):
                self.assertFalse(accepted(traefik_acme_directory=bad))

    def test_the_play_reads_and_waits_on_the_store_of_the_declared_directory(self):
        text = PLAY.read_text()
        tasks = text[text.index("\n  tasks:\n"):]
        self.assertNotIn("{{ le_dir }}/acme.json", tasks)
        self.assertEqual(tasks.count("{{ le_dir }}/{{ acme_store_file }}"), 4)

    def test_staging_is_announced_at_the_start_and_as_the_last_task(self):
        p = play()
        notice = p["vars"]["acme_staging_notice"]
        self.assertIn("STAGING CERTIFICATE", notice)
        self.assertIn("do not trust it", notice)
        for task in (p["pre_tasks"][1], p["tasks"][-1]):
            self.assertEqual(task["ansible.builtin.debug"]["msg"], "{{ acme_staging_notice }}")
            self.assertEqual(task["when"], "acme_directory_name == 'staging'")

    def test_the_card_proxy_copies_from_the_store_traefik_uses(self):
        path = yaml.safe_load(ICAM_DEFAULTS.read_text())["icam_mtls_proxy_acme_json"]
        render = lambda **v: env().from_string(path).render(**v)  # noqa: E731
        self.assertEqual(render(), "/opt/mgmt-host/letsencrypt/acme.json")
        self.assertEqual(render(traefik_acme_directory="production"), "/opt/mgmt-host/letsencrypt/acme.json")
        self.assertEqual(render(traefik_acme_directory="staging"), "/opt/mgmt-host/letsencrypt/acme-staging.json")


class TheAcceptance(unittest.TestCase):
    def test_the_authority_is_production_by_default(self):
        v = values()
        self.assertEqual(v["public_certificate_authority"], "production")
        self.assertIs(v["staging_certificate"], False)
        self.assertEqual(v["entrypoint_cert_issuer"], "Let's Encrypt")

    def test_the_authority_is_staging_when_the_goatnet_declares_it(self):
        v = values("traefik_acme_directory: staging\n")
        self.assertEqual(v["public_certificate_authority"], "staging")
        self.assertIs(v["staging_certificate"], True)
        self.assertEqual(v["entrypoint_cert_issuer"], "(STAGING) Let's Encrypt")

    def test_the_values_file_carries_it(self):
        text = GENERATE.render(values("traefik_acme_directory: staging\n"))
        self.assertIn('public_certificate_authority: "staging"\n', text)
        self.assertIn("staging_certificate: true\n", text)

    def test_another_value_is_refused_naming_the_two(self):
        with self.assertRaises(SystemExit) as refused:
            values("traefik_acme_directory: letsencrypt\n")
        self.assertIn("production, staging", str(refused.exception))

    def test_the_public_trust_row_applies_on_production_and_without_the_value(self):
        when = row("relay-cert-system-trust")["applies_when"]
        founder = {"goatnet_founder": True}
        self.assertTrue(RUNNER.truthy_applies(when, dict(founder, **values())))
        self.assertTrue(RUNNER.truthy_applies(when, founder))
        self.assertFalse(RUNNER.truthy_applies(when, {"goatnet_founder": False}))

    def test_the_public_trust_row_is_not_applicable_under_staging_and_says_why(self):
        when = row("relay-cert-system-trust")["applies_when"]
        v = dict(values("traefik_acme_directory: staging\n"), goatnet_founder=True)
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
        v = dict(values("traefik_acme_directory: staging\n"), goatnet_founder=True, relay_public_ips=["192.0.2.20"])
        for row_id in ("relay-fleet-answers-if-declared", "relay-protocol-cert-system-trust"):
            with self.subTest(row=row_id):
                self.assertTrue(RUNNER.truthy_applies(row(row_id)["applies_when"], v))

    def test_a_string_predicate_has_no_reason_suffix(self):
        self.assertEqual(RUNNER.unmet_detail("goatnet_founder", {"goatnet_founder": False}), "")
        self.assertEqual(RUNNER.unmet_detail({"goatlite": False}, {}), "")


if __name__ == "__main__":
    unittest.main()
