#!/usr/bin/env python3
"""Each role that carries a container service profile, rendered from its own compose
template through the profile filters (ops/ansible/filter_plugins/container_service_profile.py).

With the role's switch off the file is byte-identical to the template rendered with
its profile blocks removed; with it on, every service carries every setting of
docs/design/container-service-profiles.md and its process limit.

    python3 -m pytest -q tests/test_service_profile_roles.py
"""

import importlib.util
import re
import unittest
from pathlib import Path

import jinja2
import yaml

ROOT = Path(__file__).resolve().parents[1]
ROLES = ROOT / "ops" / "ansible" / "roles"
FILTERS = ROOT / "ops" / "ansible" / "filter_plugins" / "container_service_profile.py"

# role -> (compose template, vars the template needs beyond the role's defaults)
CONVERTED = {
    "time-health": ("docker-compose.yml.j2", {
        "ansible_managed": "managed",
        "site_id": "test",
        "time_health_image": "registry.example/time-health@sha256:" + "1" * 64,
    }),
}


def _filters():
    spec = importlib.util.spec_from_file_location("container_service_profile", FILTERS)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.FilterModule().filters()


def _defaults(role):
    return yaml.safe_load((ROLES / role / "defaults" / "main.yml").read_text()) or {}


def _render(text, values):
    env = jinja2.Environment(trim_blocks=True, undefined=jinja2.StrictUndefined)
    env.filters.update(_filters())
    env.filters["bool"] = lambda v: v if isinstance(v, bool) else str(v).lower() in ("1", "true", "yes", "on")
    # Role defaults refer to other variables; resolve them as Ansible would.
    resolved = dict(values)
    for _ in range(5):
        resolved = {k: env.from_string(v).render(resolved) if isinstance(v, str) else v
                    for k, v in resolved.items()}
    return env.from_string(text).render(resolved)


def _without_profile(text, switch):
    block = re.compile(r"\{% if " + re.escape(switch) + r" \| bool %\}\n.*?\{% endif %\}\n", re.S)
    return block.sub("", text)


class ServiceProfileRoles(unittest.TestCase):
    def test_each_converted_role(self):
        for role, (template, extra) in CONVERTED.items():
            with self.subTest(role=role):
                prefix = role.replace("-", "_")
                switch = f"{prefix}_service_profile"
                text = (ROLES / role / "templates" / template).read_text()
                values = {**_defaults(role), **extra}
                self.assertIs(values[switch], False, f"{switch} must default to false")
                pids = values[f"{switch}_pids_limit"]

                off = _render(text, {**values, switch: False})
                self.assertEqual(off, _render(_without_profile(text, switch), values))

                on = yaml.safe_load(_render(text, {**values, switch: True}))
                self.assertEqual(sorted(on["services"]), sorted(pids), "one pids entry per service")
                for name, service in on["services"].items():
                    self.assertEqual(service["cap_drop"], ["ALL"], name)
                    self.assertEqual(service["security_opt"], ["no-new-privileges:true"], name)
                    self.assertIs(service["read_only"], True, name)
                    self.assertEqual(service["tmpfs"][0], "/tmp", name)
                    self.assertNotIn("pids_limit", service, name)
                    self.assertEqual(service["deploy"]["resources"]["limits"]["pids"], pids[name], name)


if __name__ == "__main__":
    unittest.main()
