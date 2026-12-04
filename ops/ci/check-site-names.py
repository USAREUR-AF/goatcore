#!/usr/bin/env python3
"""Every site name comes from the one derivation (ADR 1293).

    check-site-names.py                         code: no new hand-built site name
    check-site-names.py --group-vars <dir>      configuration: every site's names derive
    check-site-names.py --update-baseline       write the code baseline from the tree (only to shrink it)
    check-site-names.py --self-test

Code. A role, play, template, script or crate that builds a site name by hand
(site_id with '-' made '_', '_a' for intra_site_pair, site_id upper-cased,
the founder pattern mgmt-<site>-01, the ory_sub_ prefix, and their Rust,
Python and shell forms) is refused outside the two implementations
(ops/ansible/filter_plugins/goat_names.py, crates/goatbuilder/src/names.rs).
The copies that remain are counted per file and pattern in
ops/naming/hand-built-baseline.txt: a count may fall, never rise, and a file
not listed may hold none. Each change that converts a copy lowers its count
with --update-baseline.

Configuration. For each group of a group_vars directory that is a site (it
declares site_place or site_id), the names must derive (the filter's
refusals: grammar, a declared name that disagrees, site_name_code beside
site_place); a place is used once per goatnet; every site of a goatnet that
declares goatnet_hub_place names the same hub.
"""

import argparse
import importlib.util
import os
import re
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASELINE = ROOT / "ops" / "naming" / "hand-built-baseline.txt"

# The implementations, the data, and this check: the only places a form may appear.
ALLOWED = {
    "ops/ansible/filter_plugins/goat_names.py",
    "crates/goatbuilder/src/names.rs",
    "ops/naming/site-names.yaml",
    "ops/naming/vectors.yaml",
    "ops/ci/check-site-names.py",
    "tests/ansible_filter_plugins/test_goat_names.py",
}
SCANNED_SUFFIXES = (".yml", ".yaml", ".j2", ".py", ".sh", ".rs", ".go", ".sql")
SKIPPED_PREFIXES = ("docs/", "ops/naming/", ".github/")

PATTERNS = {
    # Jinja and Ansible
    "jinja-site-underscore": re.compile(r"site_id\s*(\|\s*default\([^)]*\)\s*)?\|\s*replace\(\s*['\"]-['\"]\s*,\s*['\"]_['\"]\s*\)"),
    "jinja-pair-suffix": re.compile(r"['\"]_a['\"]\s*if\s*\(?\s*[\w.\[\]']*intra_site_pair|\{%-?\s*if\s+[\w.\[\]']*intra_site_pair[^%]*%\}\s*_a"),
    "jinja-site-upper": re.compile(r"site_id\s*(\|\s*default\([^)]*\)\s*)?\|\s*upper"),
    # Python, Rust, Go, shell
    "code-site-underscore": re.compile(r"\b(site_id|site|sid|peer_site|site_us)\w*\s*\.\s*replace\(\s*['\"]-['\"]\s*,\s*['\"]_['\"]\s*\)|\$\{(SITE|SITE_ID)//-/_\}"),
    "code-pair-suffix": re.compile(r"['\"]_a['\"]\s*(if|\})\s*[^\n]{0,40}(intra|pair)|intra_pair\s*\{\s*\"_a\""),
    "founder-host-pattern": re.compile(r"mgmt-(\{site\}|\$\{?SITE\}?|['\"]\s*~\s*site_id|\{n\}|\{id\})-01"),
    "ory-sub-prefix": re.compile(r"ory_sub_"),
}


def tracked_files():
    out = subprocess.run(["git", "-C", str(ROOT), "ls-files"], capture_output=True, text=True, check=True).stdout
    for rel in out.splitlines():
        if rel in ALLOWED or rel.startswith(SKIPPED_PREFIXES) or not rel.endswith(SCANNED_SUFFIXES):
            continue
        yield rel


def count(files, root=ROOT):
    c = Counter()
    for rel in files:
        try:
            text = (root / rel).read_text(errors="replace")
        except OSError:
            continue
        for name, rx in PATTERNS.items():
            n = len(rx.findall(text))
            if n:
                c[(rel, name)] = n
    return c


def read_baseline(path=BASELINE):
    c = Counter()
    if path.is_file():
        for line in path.read_text().splitlines():
            if line.strip() and not line.startswith("#"):
                rel, name, n = line.split("\t")
                c[(rel, name)] = int(n)
    return c


def write_baseline(c, path=BASELINE):
    lines = ["# ops/naming/hand-built-baseline.txt: the hand-built site names that remain (ADR 1293).",
             "# file<TAB>pattern<TAB>count, written by ops/ci/check-site-names.py --update-baseline.",
             "# A count may fall, never rise; a file not listed may hold none."]
    lines += ["%s\t%s\t%d" % (rel, name, n) for (rel, name), n in sorted(c.items())]
    path.write_text("\n".join(lines) + "\n")


def check_code(now, base):
    errs = []
    for key, n in sorted(now.items()):
        if n > base.get(key, 0):
            rel, name = key
            errs.append("%s: %d hand-built site name(s) of kind %s (baseline %d). Use the goat_names filter or "
                        "crate::names (ADR 1293), not a copy of the rule." % (rel, n, name, base.get(key, 0)))
    fell = sum(base[k] - now.get(k, 0) for k in base if now.get(k, 0) < base[k])
    return errs, fell


def load_filter():
    spec = importlib.util.spec_from_file_location("goat_names", ROOT / "ops/ansible/filter_plugins/goat_names.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def group_vars_of(d):
    import yaml
    out = {}
    files = sorted(p for p in d.iterdir() if p.suffix in (".yml", ".yaml")) if d.is_dir() else [d]
    for f in files:
        try:
            data = yaml.safe_load(f.read_text()) or {}
        except Exception as e:  # a file the check cannot read is named, not skipped
            raise SystemExit("check-site-names: %s does not parse: %s" % (f, e))
        if isinstance(data, dict):
            for k, v in data.items():
                if isinstance(v, (str, bool, int)):
                    if isinstance(v, str) and "{{" in v:
                        out.pop(k, None)
                    else:
                        out[k] = v
    return out


def check_config(gv_dir):
    gn = load_filter()
    errs, places, hubs, legacy = [], defaultdict(list), defaultdict(set), []
    for entry in sorted(Path(gv_dir).iterdir()):
        if entry.name.startswith((".", "_")) or not (entry.is_dir() or entry.suffix in (".yml", ".yaml")):
            continue
        group = entry.stem if entry.is_file() else entry.name
        v = group_vars_of(entry)
        if not v.get("site_place") and not v.get("site_id"):
            continue
        if v.get("site_place") and v.get("site_name_code"):
            errs.append("%s: declares site_name_code beside site_place; site_place replaces it (ADR 1293)" % group)
        try:
            n = gn.site_names(v)
        except gn.SiteNameError as e:
            errs.append("%s: %s" % (group, e))
            continue
        if n["mode"] == "legacy":
            legacy.append(group)
            continue
        places[(str(v["goatnet"]), n["spock_node"])].append(group)
        if n["hub_site"]:
            hubs[str(v["goatnet"])].add(n["hub_site"])
    for (goatnet, place), groups in sorted(places.items()):
        # A site's companion groups (<site>_obs_hosts, ...) declare the same place; the sites differ by goatnet and place.
        owners = sorted({g for g in groups if g == "%s_%s_hosts" % (goatnet.replace("-", "_"), place)})
        if len(owners) > 1:
            errs.append("goatnet %s: place %s is used by %s; a place is one site of its goatnet" % (goatnet, place, ", ".join(owners)))
    for goatnet, hs in sorted(hubs.items()):
        if len(hs) > 1:
            errs.append("goatnet %s: its sites name different hubs (%s); goatnet_hub_place is one place" % (goatnet, ", ".join(sorted(hs))))
    return errs, legacy


def self_test():
    gn_failures = []

    def expect(cond, what):
        if not cond:
            gn_failures.append(what)

    rx = PATTERNS
    expect(rx["jinja-site-underscore"].search("{{ site_id | replace('-', '_') }}"), "jinja underscore")
    expect(rx["jinja-site-underscore"].search("{{ (site_id | default('') | replace('-', '_')) }}"), "jinja underscore with default")
    expect(rx["jinja-pair-suffix"].search("('_a' if (intra_site_pair | default(false) | bool) else '')"), "jinja pair")
    expect(rx["jinja-pair-suffix"].search("{% if intra_site_pair | default(false) | bool %}_a{% endif %}"), "jinja pair block")
    expect(rx["code-site-underscore"].search('site_id.replace("-", "_")'), "python underscore")
    expect(rx["code-site-underscore"].search("id.replace('-', \"_\")") is None, "a bare id is not a site")
    expect(rx["founder-host-pattern"].search('format!("mgmt-{site}-01*")'), "rust founder")
    expect(rx["founder-host-pattern"].search('FOUNDER_LIMIT="mgmt-${SITE}-01*"'), "shell founder")
    expect(rx["jinja-site-upper"].search("{{ site_id | upper }}"), "upper")
    expect(not rx["jinja-site-upper"].search("{{ site_name | upper }}"), "other var not matched")

    base = Counter({("a.yml", "ory-sub-prefix"): 2})
    errs, fell = check_code(Counter({("a.yml", "ory-sub-prefix"): 1}), base)
    expect(not errs and fell == 1, "a fall passes")
    errs, _ = check_code(Counter({("a.yml", "ory-sub-prefix"): 3}), base)
    expect(errs, "a rise fails")
    errs, _ = check_code(Counter({("b.yml", "ory-sub-prefix"): 1}), base)
    expect(errs, "a new file fails")

    with tempfile.TemporaryDirectory() as d:
        gv = Path(d)

        def site(group, body):
            (gv / group).mkdir()
            (gv / group / "vars.yml").write_text(body)

        site("zagros_north_hosts", "goatnet: zagros\nsite_place: north\ngoatnet_hub_place: north\n")
        site("zagros_north_obs_hosts", "goatnet: zagros\nsite_place: north\n")
        site("zagros_south_hosts", "goatnet: zagros\nsite_place: south\ngoatnet_hub_place: north\n")
        site("zagros_dev_hosts", "site_id: zagros-dev\n")
        site("relay_hosts", "relay_count: 2\n")
        errs, legacy = check_config(gv)
        expect(not errs, "a clean tree passes: %s" % errs)
        expect(legacy == ["zagros_dev_hosts"], "legacy sites are listed: %s" % legacy)
        site("zagros_east_hosts", "goatnet: zagros\nsite_place: east\ngoatnet_hub_place: south\n")
        site("zagros_bad_hosts", "goatnet: zagros\nsite_place: Bad\n")
        site("zagros_west_hosts", "goatnet: zagros\nsite_place: west\nsite_name_code: west\nsite_id: zagros-w\n")
        errs, _ = check_config(gv)
        text = "\n".join(errs)
        expect("different hubs" in text, "two hubs refused")
        expect("zagros_bad_hosts: site_place" in text, "grammar refused")
        expect("site_name_code beside site_place" in text, "site_name_code refused")
        expect("zagros_west_hosts: site_id" in text, "a disagreeing site_id refused")

    if gn_failures:
        print("check-site-names --self-test FAILED:\n  " + "\n  ".join(gn_failures))
        return 1
    print("check-site-names --self-test: ok")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--group-vars", metavar="DIR")
    ap.add_argument("--update-baseline", action="store_true")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    if a.self_test:
        return self_test()
    if a.group_vars:
        errs, legacy = check_config(a.group_vars)
        for e in errs:
            print("check-site-names: " + e)
        print("check-site-names: %d legacy site group(s) not yet moved to goatnet + site_place: %s"
              % (len(legacy), ", ".join(legacy) or "none"))
        return 1 if errs else 0
    now = count(tracked_files())
    if a.update_baseline:
        base = read_baseline()
        rises = [k for k, n in now.items() if n > base.get(k, 0)] if base else []
        if rises:
            print("check-site-names: --update-baseline only lowers counts; these rose: %s" % rises)
            return 1
        write_baseline(now)
        print("check-site-names: baseline written, %d copies in %d files" % (sum(now.values()), len({k[0] for k in now})))
        return 0
    errs, fell = check_code(now, read_baseline())
    for e in errs:
        print("check-site-names: " + e)
    if fell:
        print("check-site-names: %d copies fewer than the baseline; lower it: python3 ops/ci/check-site-names.py --update-baseline" % fell)
        errs.append("baseline stale")
    if not errs:
        print("check-site-names: %d hand-built site names remain (ops/naming/hand-built-baseline.txt), none new" % sum(now.values()))
    return 1 if errs else 0


if __name__ == "__main__":
    sys.exit(main())
