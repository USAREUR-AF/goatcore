"""
Every name goat derives from a site (ADR 1293), from ops/naming/site-names.yaml.

    {{ hostvars[h] | goat_site_names }}                 -> dict of names
    {{ hostvars[h] | goat_spock_node('kratos') }}       -> the site's Spock node in that database
    {{ hostvars[p] | goat_spock_subscription(hostvars[s], 'netbird') }}
                                                        -> the subscription from site p to site s

A site that declares `goatnet` and `site_place` is derived; one that declares
neither gets today's names from `site_id` and `intra_site_pair` (legacy), so a
role that calls this in place of its own copy changes no live name. The Rust
twin is crates/goatbuilder/src/names.rs; both are held to ops/naming/vectors.yaml.

This module is also imported by Python tools (ops/validation/generate-values.py):
`site_names(vars)`, `spock_node(vars, db)`, `spock_subscription(provider, subscriber, db)`.
"""

import os
import re

try:
    import yaml
except ImportError:  # a tool run where PyYAML is absent reads the spec with _read_spec
    yaml = None

_SPEC_PATH = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "naming", "site-names.yaml")
_SPEC = None


class SiteNameError(ValueError):
    pass


def _read_spec(text):
    """The spec without PyYAML: two levels of `key: value`, a value quoted, a number,
    or a flow list `[a, b]`. site-names.yaml keeps to that shape; the vector tests
    compare this reader with PyYAML's."""
    out, section = {}, None
    for raw in text.splitlines():
        line = raw.split(" #", 1)[0].rstrip() if not raw.lstrip().startswith("#") else ""
        if not line.strip():
            continue
        indent = len(line) - len(line.lstrip())
        key, _, val = line.strip().partition(":")
        val = val.strip()
        if val.startswith("'") and val.endswith("'"):
            val = val[1:-1]
        elif val.startswith("[") and val.endswith("]"):
            val = [x.strip() for x in val[1:-1].split(",") if x.strip()]
        elif val.isdigit():
            val = int(val)
        if indent == 0:
            if val == "":
                section = out.setdefault(key, {})
            else:
                out[key], section = val, None
        elif section is not None:
            section[key] = val
    return out


def _spec():
    global _SPEC
    if _SPEC is None:
        with open(_SPEC_PATH, encoding="utf-8") as f:
            text = f.read()
        _SPEC = yaml.safe_load(text) if yaml is not None else _read_spec(text)
    return _SPEC


def _truthy(v):
    # Ansible's `| bool`: true, 'true', 'yes', 'on', '1', 1 (any case) are true.
    if isinstance(v, bool):
        return v
    if v is None:
        return False
    return str(v).strip().lower() in ("true", "yes", "on", "1", "y", "t")


def _s(v):
    return "" if v is None else str(v).strip()


def _fill(form, **kw):
    return form.format(**kw)


def _check_grammar(goatnet, place):
    g = _spec()["grammar"]
    if not goatnet:
        raise SiteNameError("goatnet: a site that declares site_place must have its goatnet declared")
    if not re.fullmatch(g["goatnet"], goatnet) or len(goatnet) > g["goatnet_max"]:
        raise SiteNameError(
            "goatnet: %r is not lower-case letters and digits in words joined by '-', at most %d characters (ADR 1293 §1)"
            % (goatnet, g["goatnet_max"]))
    if not re.fullmatch(g["place"], place):
        raise SiteNameError(
            "site_place: %r is not 2 to 12 lower-case letters and digits starting with a letter (ADR 1293 §1)" % place)


def _mode(v):
    return "derived" if _s(v.get("site_place")) else "legacy"


def _keys(key):
    key_us = key.replace("-", "_")
    return {"key": key, "key_us": key_us, "KEY_US": key_us.upper(), "KEY": key.upper()}


def site_names(v):
    """The names of the site whose variables are `v` (a host's vars or a site's group_vars)."""
    v = dict(v or {})
    spec = _spec()
    out = {}
    if _mode(v) == "derived":
        goatnet, place = _s(v.get("goatnet")), _s(v.get("site_place"))
        _check_grammar(goatnet, place)
        k = _keys(goatnet + "-" + place)
        k["place"] = place
        out["mode"] = "derived"
        for name, form in spec["common"].items():
            out[name] = _fill(form, **k)
        d = spec["derived"]
        for name in ("spock_node", "goatnet_site", "machine_site", "standby_app_name_a", "standby_app_name_b"):
            out[name] = _fill(d[name], **k)
        hub = _s(v.get("goatnet_hub_place"))
        if hub and not re.fullmatch(spec["grammar"]["place"], hub):
            raise SiteNameError("goatnet_hub_place: %r is not a place (ADR 1293 §1)" % hub)
        out["hub_site"] = hub
        # A derived site may still carry a declared value during the move; it must agree.
        for var, want in (("site_id", out["site_id"]), ("goatnet_site", out["goatnet_site"]),
                          ("goatnet_hub_site", out["hub_site"])):
            got = _s(v.get(var))
            if got and got != want:
                raise SiteNameError(
                    "%s: declared %r, but the site's goatnet and place give %r; remove the declaration (ADR 1293 §2)"
                    % (var, got, want))
        return out

    site_id = _s(v.get("site_id"))
    if not site_id:
        raise SiteNameError("site_id: a site with no site_place must declare site_id (legacy), or declare goatnet and site_place")
    k = _keys(site_id)
    k["pair"] = "_a" if _truthy(v.get("intra_site_pair")) else ""
    out["mode"] = "legacy"
    for name, form in spec["common"].items():
        out[name] = _fill(form, **k)
    lg = spec["legacy"]
    out["spock_node"] = _fill(lg["spock_node"], **k)
    out["goatnet_site"] = _s(v.get("goatnet_site"))
    out["hub_site"] = _s(v.get("goatnet_hub_site"))
    out["machine_site"] = next((_s(v.get(n)) for n in lg["machine_site_from"] if _s(v.get(n))), "")
    out["standby_app_name_a"] = _s(v.get("postgres_primary_app_name"))
    out["standby_app_name_b"] = _s(v.get("postgres_standby_app_name"))
    return out


def spock_node(v, db):
    n = site_names(v)
    db = _s(db)
    spec = _spec()
    if n["mode"] == "derived":
        return _fill(spec["derived"]["spock_node_db"], place=n["spock_node"])
    lg = spec["legacy"]
    if db in lg["db_suffixed"]:
        return _fill(lg["spock_node_db_suffixed"], node=n["spock_node"], db=db)
    return n["spock_node"]


def spock_subscription(provider, subscriber, db):
    """The subscription by which `subscriber` receives `provider`'s changes in database `db`."""
    p, s = spock_node(provider, db), spock_node(subscriber, db)
    spec = _spec()
    if _mode(provider) == "derived" and _mode(subscriber) == "derived":
        form = spec["derived"]["spock_subscription"]
    elif _s(db) in spec["legacy"]["db_suffixed"]:
        form = spec["legacy"]["spock_subscription_db_suffixed"]
    else:
        form = spec["legacy"]["spock_subscription"]
    return _fill(form, provider=p, subscriber=s)


def _ansible(fn):
    def wrapped(*a):
        try:
            return fn(*a)
        except SiteNameError as e:
            try:
                from ansible.errors import AnsibleFilterError
            except ImportError:  # pragma: no cover - outside Ansible
                raise
            raise AnsibleFilterError(str(e))
    return wrapped


class FilterModule:
    def filters(self):
        return {
            "goat_site_names": _ansible(site_names),
            "goat_spock_node": _ansible(spock_node),
            "goat_spock_subscription": _ansible(spock_subscription),
        }
