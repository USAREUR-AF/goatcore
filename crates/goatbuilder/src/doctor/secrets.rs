//! Which secrets a site needs and whether each is satisfied.

use super::*;

/// The same list, each name once, in reading order.
fn distinct(mut v: Vec<&str>) -> Vec<&str> {
    v.sort_unstable();
    v.dedup();
    v
}

/// The environment variables a component's deploy templates for an environment:
/// the `lookup('env', NAME)` bindings in the environment's group_vars, kept to
/// the variables the component's play and role actually reference. `None` when
/// the component has no playbook here or needs nothing; otherwise one check,
/// refused with every unset name and the one command that resolves them.
/// What `name`'s deploy templates from the environment in `env`; None when it
/// has no deploy play or templates nothing.
pub(super) fn component_secrets(
    repo: &Path,
    env: &config::Environment,
    name: &str,
    comp: &Component,
) -> Option<std::collections::BTreeMap<String, String>> {
    let ansible = repo.join("ops/ansible");
    let ledger = comp.ledger.as_deref().unwrap_or(name);
    let start = [
        ansible.join(format!("{ledger}-deploy.yml")),
        ansible.join(format!("{name}-deploy.yml")),
    ]
    .into_iter()
    .find(|p| p.is_file())?;
    let needed = secrets_needed(repo, &env.groups, name, ledger, &start);
    (!needed.is_empty()).then_some(needed)
}

/// The groups whose deploys the secrets rows of `env` are computed over: with
/// `--site`, only the site's own group when the environment holds it, so a
/// component the site declares absent or turns off is a declared skip there and
/// not a missing secret (no run of that site reaches it); otherwise every
/// group of the environment.
pub(super) fn secrets_groups(env: &config::Environment, only_site: Option<&str>) -> Vec<String> {
    let own = only_site.map(|s| format!("{}_hosts", s.replace('-', "_")));
    match own {
        Some(g) if env.groups.contains(&g) => vec![g],
        _ => env.groups.clone(),
    }
}

/// The variable that turns `component` off (the endstate catalog's
/// `present: {var: ...}`, ops/goatbuilder/endstate/catalog.yaml), when every
/// one of the groups' group_vars sets it false; None when any group leaves it
/// on (unset or true), or the component has no such flag or is not in the
/// catalog. Found by service name or ledger.
pub(super) fn declared_off(repo: &Path, groups: &[String], component: &str) -> Option<String> {
    let var = catalog_present(repo, component, "var")?;
    let off = |g: &String| {
        group_scalars(repo, std::slice::from_ref(g))
            .get(&var)
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "false" | "no" | "off"))
    };
    (!groups.is_empty() && groups.iter().all(off)).then_some(var)
}

/// One key of a service's `present:` in the endstate catalog
/// (ops/goatbuilder/endstate/catalog.yaml), found by service name or ledger.
pub(super) fn catalog_present(repo: &Path, component: &str, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(repo.join("ops/goatbuilder/endstate/catalog.yaml")).ok()?;
    let doc: serde_yaml::Value = serde_yaml::from_str(&text).ok()?;
    doc.get("services")?
        .as_mapping()?
        .iter()
        .find_map(|(name, svc)| {
            (name.as_str() == Some(component)
                || svc.get("ledger").and_then(|l| l.as_str()) == Some(component))
            .then(|| svc.get("present")?.get(key)?.as_str().map(String::from))
            .flatten()
        })
}

/// The goatnet(s) whose pin table leaves `component` off every one of the
/// groups: the catalog's `present: {pin: ...}` names its row in
/// ops/pins/fleet-pins.yaml, and that row is `absent: true` (or an opt-in not
/// taken) for each group's goatnet. None when any group runs it, or the
/// component has no pin row in the catalog.
pub(super) fn declared_absent(
    repo: &Path,
    table: Option<&crate::pins::Table>,
    groups: &[String],
    component: &str,
) -> Option<String> {
    let (table, pin) = (table?, catalog_present(repo, component, "pin")?);
    let mut goatnets = Vec::new();
    for g in groups {
        let gn = crate::pins::declared_absent(table, &pin, g)?;
        // A lite goatnet is declared, deviations and all, in the sidecar.
        let file = if table.lite.contains(&gn) {
            crate::pins::LITE_BASENAME
        } else {
            "fleet-pins.yaml"
        };
        let at = format!("{gn} in ops/pins/{file}");
        if !goatnets.contains(&at) {
            goatnets.push(at);
        }
    }
    (!goatnets.is_empty()).then(|| goatnets.join(", "))
}

/// The skipped secrets row of a component the pin table declares absent.
pub(super) fn declared_absent_row(env: &str, name: &str, goatnets: &str) -> Check {
    ok(&format!("secrets:{env}:{name}"), format!("{DECLARED_SKIP}{name} is absent for {goatnets}, so {name} deploys nothing and needs none of its secrets"))
}

/// The skipped secrets row of a component the environment turns off.
pub(super) fn declared_off_row(env: &str, groups: &[String], name: &str, var: &str) -> Check {
    ok(&format!("secrets:{env}:{name}"), format!("{DECLARED_SKIP}{var} is false for every group of {env} ({}), so {name} deploys nothing and needs none of its secrets", groups.join(", ")))
}

/// The row for one component's secrets in one environment.
pub(super) fn secrets_row(
    repo: &Path,
    state: &Path,
    env: &config::Environment,
    name: &str,
    needed: &std::collections::BTreeMap<String, String>,
    have: &std::collections::HashSet<String>,
) -> Check {
    // Secrets load for one command at a time, so "not in this environment" is the
    // normal state. The question here is whether this machine can supply them,
    // which the caller read once for the whole run.
    // Two declarations can template the same variable (a role and its play, a
    // group and its host). It is one variable to supply, so it is counted and
    // named once, and the count is a count of variables.
    let all = distinct(needed.values().map(|s| s.as_str()).collect());
    let missing = distinct(
        needed
            .values()
            .filter(|e| !satisfied(have, e))
            .map(|e| e.as_str())
            .collect(),
    );
    // A value the standup itself makes cannot be on this machine before that
    // phase has run, so its absence is named with the phase, not refused. Once
    // this machine's standup record shows the phase done, it is missing like
    // any other variable.
    // A joining site's own secrets are written by its phase 3, so they are such
    // values too.
    let joiners = joiner_phase3_names(repo, env);
    let sites = known_sites(repo, env);
    let made = |e: &str| {
        made_by_standup(e)
            .map(|(p, w)| {
                (
                    p,
                    w,
                    e.strip_suffix(NB_TOKEN_SUFFIX)
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .or_else(|| made_by_joiner_phase3(e, &joiners))
    };
    let (later, missing): (Vec<&str>, Vec<&str>) = missing.into_iter().partition(|e| {
        made(e).is_some_and(|(phase, _, site)| {
            site_phase_done(state, &site, phase, &sites) != Some(true)
        })
    });
    let later_text = later
        .iter()
        .map(|e| {
            let (phase, what, site) = made(e).unwrap_or_default();
            match site_phase_done(state, &site, phase, &sites) {
                // A second operator machine has no record of a standup run elsewhere.
                None => format!("no standup record on this machine ({}): before the first standup, {e} is made by phase {phase} ({what}); if this goatnet's standup ran on another machine, export {e} here", state.display()),
                Some(_) => format!("{e} is made by phase {phase} of the standup ({what}), and this machine's standup record in {} shows phase {phase} not yet done for its site; once it does, this row checks it", state.display()),
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    let check_name = format!("secrets:{}:{name}", env.name);
    if missing.is_empty() && later.is_empty() {
        ok(
            &check_name,
            format!(
                "{} variable(s) on this machine under the secrets posture: {}",
                all.len(),
                all.join(", ")
            ),
        )
    } else if missing.is_empty() {
        ok(&check_name, format!("{DECLARED_SKIP}{later_text}"))
    } else {
        let also = if later.is_empty() {
            String::new()
        } else {
            format!(". Not yet: {later_text}")
        };
        refused(
            &check_name,
            format!(
                "{} of {} not on this machine: {}{also}",
                missing.len(),
                all.len(),
                missing.join(", ")
            ),
            &crate::secrets::hint(
                repo,
                &missing.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            ),
        )
    }
}

/// The standup phase that makes a secret variable, and what it is: the site's
/// NetBird API token (`<SITE>_NB_API_TOKEN`) is created at phase 11, the first
/// login (`goatbuilder standup`'s phase 11 says how). None for every variable
/// a person or `goatbuilder secrets init` supplies before the standup.
pub fn made_by_standup(var: &str) -> Option<(u32, &'static str)> {
    var.ends_with(NB_TOKEN_SUFFIX)
        .then_some((11, "the NetBird API token, created at the first login"))
}

/// The site's NetBird API token is `<SITE>_NB_API_TOKEN` (standup.rs names it so).
const NB_TOKEN_SUFFIX: &str = "_NB_API_TOKEN";

/// What a joining site's phase 3 writes: for each site of `env` whose group_vars
/// declare `goatnet_founder: false`, its upper-cased name (`-` as `_`) and every
/// name of ops/scripts/newsite-secrets.sh's SPEC under it, less the optional
/// pair that needs --bootstrap-operator. join-site-secrets.py writes each of
/// them, the shared ones resolving to the founder's.
fn joiner_phase3_names(
    repo: &Path,
    env: &config::Environment,
) -> BTreeMap<String, std::collections::BTreeSet<String>> {
    let spec =
        std::fs::read_to_string(repo.join("ops/scripts/newsite-secrets.sh")).unwrap_or_default();
    let line = regex::Regex::new(r"^\$\{S\}_([A-Z0-9_]+)\|([^|]*)\|").unwrap();
    let suffixes: Vec<String> = spec
        .lines()
        .filter_map(|l| line.captures(l))
        .filter(|c| !c[2].starts_with("pair:"))
        .map(|c| c[1].to_string())
        .collect();
    let mut out = BTreeMap::new();
    for g in &env.groups {
        let vars = group_scalars(repo, std::slice::from_ref(g));
        if vars.get("goatnet_founder").map(String::as_str) != Some("false") {
            continue;
        }
        let Some(site) = vars.get("site_id") else {
            continue;
        };
        let upper = site.to_uppercase().replace('-', "_");
        let names = suffixes.iter().map(|s| format!("{upper}_{s}")).collect();
        out.insert(upper, names);
    }
    out
}

/// `var` as a value a joining site's phase 3 writes: the phase, what it is,
/// and the site whose record says whether that phase ran.
fn made_by_joiner_phase3(
    var: &str,
    joiners: &BTreeMap<String, std::collections::BTreeSet<String>>,
) -> Option<(u32, &'static str, String)> {
    joiners
        .iter()
        .find(|(_, names)| names.contains(var))
        .map(|(site, _)| (3, "a joining site's secrets, which join-site-secrets.py writes, the shared ones from its founder", site.clone()))
}

/// What this machine's standup record (`<state>/standup-<site>-timings.tsv`,
/// one row per step: ts, phase, label, seconds, rc, cause) says of `phase` for
/// the site `var` belongs to (`var` less its suffix is the site upper-cased,
/// `-` as `_`): None when there is no record for the site on this machine,
/// Some(true) when `phase` or a later one finished with exit 0, else Some(false).
#[cfg(test)]
fn standup_phase_done(state: &Path, var: &str, phase: u32) -> Option<bool> {
    site_phase_done(state, var.strip_suffix(NB_TOKEN_SUFFIX)?, phase, &[])
}

/// The upper-cased site names (`-` as `_`) the environment's groups declare.
fn known_sites(repo: &Path, env: &config::Environment) -> Vec<String> {
    env.groups
        .iter()
        .filter_map(|g| {
            group_scalars(repo, std::slice::from_ref(g))
                .get("site_id")
                .map(|s| s.to_uppercase().replace('-', "_"))
        })
        .collect()
}

/// Whether `rest`, the `<site>-<node>` of a join-node record's name, is the
/// site `site_upper`'s. Site and node names both may hold `-`, so the longest
/// prefix that names `site_upper` or another of the known `sites` decides.
fn join_record_site_is(rest: &str, site_upper: &str, sites: &[String]) -> bool {
    rest.match_indices('-')
        .map(|(i, _)| rest[..i].to_uppercase().replace('-', "_"))
        .rev()
        .find(|p| p == site_upper || sites.contains(p))
        .is_some_and(|p| p == site_upper)
}

/// [`standup_phase_done`] for the site whose upper-cased name is `site_upper`,
/// from standup's record of the site and join-node's records of its machines
/// (`join-node-<site>-<node>-timings.tsv`, the same columns): join-node runs a
/// joining site's phases. `sites` are the other known sites, which tell a
/// join-node record's site from its node.
fn site_phase_done(state: &Path, site_upper: &str, phase: u32, sites: &[String]) -> Option<bool> {
    let records: Vec<std::path::PathBuf> = std::fs::read_dir(state)
        .ok()?
        .flatten()
        .filter(|e| {
            let file = e.file_name().to_string_lossy().to_string();
            let Some(stem) = file.strip_suffix("-timings.tsv") else {
                return false;
            };
            if let Some(site) = stem.strip_prefix("standup-") {
                site.to_uppercase().replace('-', "_") == site_upper
            } else {
                stem.strip_prefix("join-node-")
                    .is_some_and(|rest| join_record_site_is(rest, site_upper, sites))
            }
        })
        .map(|e| e.path())
        .collect();
    if records.is_empty() {
        return None;
    }
    Some(records.iter().any(|p| {
        std::fs::read_to_string(p).is_ok_and(|t| {
            t.lines().any(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                f.len() >= 6 && f[1].parse::<u32>().is_ok_and(|n| n >= phase) && f[4] == "0"
            })
        })
    }))
}

/// The variable names this machine's local secret files declare. Only the name
/// left of `=` is read: a value or a reference never leaves the file.
pub(super) fn names_on_this_machine(repo: &Path) -> std::collections::HashSet<String> {
    // The value must be real: `NAME=` (empty) and `NAME="${NAME:-$OTHER}"`
    // (a fallback that may itself be unset) declare nothing this machine holds.
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r#"^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)=["']?[^"'$\s]"#).unwrap()
    });
    let mut files = vec![repo.join(".envrc")];
    let mut dirs = vec![repo.join(".envrc.local.d")];
    // The store in force, which is what the checkout declares unless the shell
    // overrode it (ADR 1204). Reading only the override meant a checkout that
    // declares openbao had its own refs directory skipped, and doctor then
    // reported secrets missing that were sitting right there.
    if crate::secrets::store(repo) == "openbao" {
        dirs.push(repo.join(".envrc.local.d/openbao"));
    }
    for d in dirs {
        if let Ok(rd) = std::fs::read_dir(d) {
            files.extend(
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "refs" || x == "envrc")),
            );
        }
    }
    let mut names = std::collections::HashSet::new();
    for f in files {
        if let Ok(text) = std::fs::read_to_string(f) {
            names.extend(
                text.lines()
                    .filter_map(|l| re.captures(l).map(|c| c[1].to_string())),
            );
        }
    }
    names
}

/// ansible variable → ENV NAME, for the lookups the play (through one alias
/// hop) and the roles named `name` / `ledger` reference. Mirrors
/// ops/scripts/deploy-secrets-needed.py, which the driver runs.
pub fn secrets_needed(
    repo: &Path,
    groups: &[String],
    name: &str,
    ledger: &str,
    play: &Path,
) -> BTreeMap<String, String> {
    fn words_of(text: &str, into: &mut std::collections::HashSet<String>) {
        let mut cur = String::new();
        for ch in text.chars() {
            if ch.is_ascii_lowercase() || ch == '_' || (ch.is_ascii_digit() && !cur.is_empty()) {
                cur.push(ch);
            } else {
                if cur.len() > 1 {
                    into.insert(std::mem::take(&mut cur));
                }
                cur.clear();
            }
        }
        if cur.len() > 1 {
            into.insert(cur);
        }
    }
    let mut words = std::collections::HashSet::new();
    let mut texts = Vec::new();
    if let Ok(t) = std::fs::read_to_string(play) {
        if let Some(i) = t.find("import_playbook:") {
            let imp = t[i + "import_playbook:".len()..]
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if let Ok(t2) = std::fs::read_to_string(play.parent().unwrap_or(repo).join(imp)) {
                texts.push(t2);
            }
        }
        texts.push(t);
    }
    let mut roles = vec![name.to_string()];
    if ledger != name {
        roles.push(ledger.to_string());
    }
    for r in roles {
        let dir = repo.join("ops/ansible/roles").join(r);
        let mut stack = vec![dir];
        while let Some(d) = stack.pop() {
            if let Ok(rd) = std::fs::read_dir(&d) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if let Ok(t) = std::fs::read_to_string(&p) {
                        texts.push(t);
                    }
                }
            }
        }
    }
    for t in &texts {
        words_of(t, &mut words);
    }
    // A value that falls back to a literal (`lookup('env', 'X') or 'value'`,
    // `| default('value'[, true])`) or only tests the name (`{% if lookup('env', 'X') %}`)
    // deploys without it: optional, as a role default with a literal fallback is.
    let optional =
        regex::Regex::new(r#"default\(\s*['"]|\)\s*or\s*['"]|\{%-?\s*if\s+lookup\("#).unwrap();
    let mut out = BTreeMap::new();
    for g in groups {
        for f in group_vars_files(repo, g) {
            let Ok(t) = std::fs::read_to_string(&f) else {
                continue;
            };
            for line in t.lines() {
                if optional.is_match(line) {
                    continue;
                }
                // A top-level key only, as the script reads it (`^name:`): an indented key is a
                // field inside a structure (a relay-health target can carry a `token:` lookup
                // of another goatnet's bearer), and the word `token` is in every role.
                let Some((var, rest)) = line.split_once(':') else {
                    continue;
                };
                if var.is_empty()
                    || !var.chars().next().unwrap().is_ascii_lowercase()
                    || var.contains(' ')
                {
                    continue;
                }
                let Some(i) = rest.find("lookup(") else {
                    continue;
                };
                let args = &rest[i + 7..];
                if !args.trim_start().starts_with("'env'")
                    && !args.trim_start().starts_with("\"env\"")
                {
                    continue;
                }
                let Some(j) = args.find(',') else { continue };
                let envname: String = args[j + 1..]
                    .trim_start()
                    .trim_start_matches(['\'', '"'])
                    .chars()
                    .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
                    .collect();
                if !envname.is_empty() && words.contains(var) {
                    out.insert(var.to_string(), envname);
                }
            }
        }
    }
    let mut roles = vec![name.to_string()];
    if ledger != name {
        roles.push(ledger.to_string());
    }
    for r in play_roles(play, 0) {
        if !roles.contains(&r) {
            roles.push(r);
        }
    }
    let roles = role_closure(repo, &roles);
    let play_text = std::fs::read_to_string(play).unwrap_or_default();
    for (var, alts) in role_default_bindings(repo, &roles, groups, &play_text) {
        out.entry(var).or_insert_with(|| alts.join("|"));
    }
    // The lookups the tasks make themselves (set_fact, an assert, a copy's content),
    // the asserts of a later phase included: a name already found above stays as found.
    let found: std::collections::HashSet<String> = out
        .values()
        .flat_map(|a| a.split('|').map(String::from))
        .collect();
    for (var, alts) in task_bindings(repo, play, &roles, &group_scalars(repo, groups)) {
        if !out.contains_key(&var) && !alts.iter().any(|a| found.contains(a)) {
            out.insert(var, alts.join("|"));
        }
    }
    // An outbound channel whose empty value turns it off is never a need
    // (ops/secrets/off-when-empty.txt; pluggable-dependencies.md row 16).
    let off = off_when_empty(repo);
    out.retain(|_, alts| !alts.split('|').all(|a| off.contains(a)));
    out
}

/// The names in ops/secrets/off-when-empty.txt (first word of each non-comment
/// line). Mirrors `off_when_empty` in ops/scripts/deploy-secrets-needed.py.
pub fn off_when_empty(repo: &Path) -> std::collections::HashSet<String> {
    std::fs::read_to_string(repo.join("ops/secrets/off-when-empty.txt"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            l.split('#')
                .next()
                .and_then(|w| w.split_whitespace().next())
                .map(String::from)
        })
        .collect()
}

/// True when any one of `alts` (`A|B|C`, as [`secrets_needed`] renders a role
/// default that reads the first of several names) is available.
pub fn satisfied(have: &std::collections::HashSet<String>, alts: &str) -> bool {
    alts.split('|').any(|e| have.contains(e))
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn a_role_default_secret_is_required() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(
            r,
            "ops/ansible/goat-get-deploy.yml",
            "- hosts: \"{{ target }}\"\n  roles: [goat-get]\n",
        );
        write(
            r,
            "ops/ansible/group_vars/dev_hosts/vars.yml",
            "site_id: dev-a\n",
        );
        // The env names are assembled here, not written as lookup('env', 'NAME') literals,
        // so .envrc.example's generator does not take the fixture's names for real ones.
        let env = |n: &str| format!("lookup('env', '{n}')");
        let defaults = [
            format!("goat_get_github_token: \"{{{{ {} | default({}, true) | default({}, true) }}}}\"", env("GOAT_CLI_RELEASE_TOKEN"), env("GH_TOKEN"), env("GHCR_READ_TOKEN")),
            format!("goat_get_cache: \"{{{{ {} }}}}/.cache\"", env("HOME")),
            format!("goat_get_optional: \"{{{{ {} | default('', true) }}}}\"", env("FIXTURE_OPTIONAL")),
            "goat_get_nb: \"{{ lookup('env', (site_id | mandatory | upper | replace('-', '_')) + '_NB_API_TOKEN') }}\"".to_string(),
            format!("goat_get_key: \"{{{{ {} }}}}\"  # or: FIXTURE_MANY", env("FIXTURE_ONE")),
            format!("goat_get_unused: \"{{{{ {} }}}}\"", env("FIXTURE_UNREAD")),
        ];
        write(
            r,
            "ops/ansible/roles/goat-get/defaults/main.yml",
            &(defaults.join("\n") + "\n"),
        );
        write(
            r,
            "ops/ansible/roles/goat-get/tasks/main.yml",
            "- debug: msg=\"{{ goat_get_github_token }} {{ goat_get_cache }} {{ goat_get_optional }} {{ goat_get_nb }} {{ goat_get_key }}\"\n",
        );
        let got = secrets_needed(
            r,
            &["dev_hosts".into()],
            "goat-get",
            "goat-get",
            &r.join("ops/ansible/goat-get-deploy.yml"),
        );
        assert_eq!(
            got.get("goat_get_github_token").map(String::as_str),
            Some("GOAT_CLI_RELEASE_TOKEN|GH_TOKEN|GHCR_READ_TOKEN")
        );
        assert_eq!(
            got.get("goat_get_nb").map(String::as_str),
            Some("DEV_A_NB_API_TOKEN")
        );
        assert_eq!(
            got.get("goat_get_key").map(String::as_str),
            Some("FIXTURE_ONE|FIXTURE_MANY")
        );
        assert!(
            !got.contains_key("goat_get_cache"),
            "a shell path is not a secret"
        );
        assert!(
            !got.contains_key("goat_get_optional"),
            "a literal fallback makes it optional"
        );
        assert!(
            !got.contains_key("goat_get_unused"),
            "a binding nothing reads is not a need"
        );
        let have: std::collections::HashSet<String> = ["GH_TOKEN".to_string()].into();
        assert!(satisfied(
            &have,
            "GOAT_CLI_RELEASE_TOKEN|GH_TOKEN|GHCR_READ_TOKEN"
        ));
        assert!(!satisfied(&have, "DEV_A_NB_API_TOKEN"));
        // A member group that sets the variable itself takes it over.
        write(
            r,
            "ops/ansible/group_vars/dev_hosts/vars.yml",
            "site_id: dev-a\ngoat_get_github_token: literal\n",
        );
        let got = secrets_needed(
            r,
            &["dev_hosts".into()],
            "goat-get",
            "goat-get",
            &r.join("ops/ansible/goat-get-deploy.yml"),
        );
        assert!(!got.contains_key("goat_get_github_token"));
    }

    /// A group's env lookup with a literal fallback is not a need, as for role
    /// defaults, and a single-file group_vars/<group>.yml is read as Ansible reads
    /// it: only when there is no group_vars/<group>/ directory (issue #2395).
    #[test]
    fn a_group_fallback_is_optional_and_a_group_file_is_read() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let play = r.join("ops/ansible/app-deploy.yml");
        write(
            r,
            "ops/ansible/app-deploy.yml",
            "- hosts: \"{{ target }}\"\n  roles: [app]\n",
        );
        write(r, "ops/ansible/roles/app/tasks/main.yml", "- debug: msg=\"{{ app_org }} {{ app_repo }} {{ app_bare }} {{ app_token }} {{ app_wrap }}\"\n");
        let env = |n: &str| format!("lookup('env', '{n}')");
        let vars = [
            format!("app_org: \"{{{{ {} or 'example' }}}}\"", env("FIXTURE_ORG")),
            format!(
                "app_repo: \"{{{{ {} | default('example/repo', true) }}}}\"",
                env("FIXTURE_REPO")
            ),
            format!(
                "app_bare: \"{{{{ {} | default('') }}}}\"",
                env("FIXTURE_BARE")
            ),
            format!(
                "app_wrap: \"{{% if {} %}}{{% else %}}wrapped {{% endif %}}\"",
                env("FIXTURE_WRAP")
            ),
            format!("app_token: \"{{{{ {} }}}}\"", env("FIXTURE_TOKEN")),
        ]
        .join("\n")
            + "\n";
        let only_token: BTreeMap<String, String> =
            [("app_token".to_string(), "FIXTURE_TOKEN".to_string())].into();
        write(r, "ops/ansible/group_vars/dir_hosts/vars.yml", &vars);
        assert_eq!(
            secrets_needed(r, &["dir_hosts".into()], "app", "app", &play),
            only_token,
            "a literal fallback is not a need"
        );
        write(r, "ops/ansible/group_vars/file_hosts.yml", &vars);
        assert_eq!(
            secrets_needed(r, &["file_hosts".into()], "app", "app", &play),
            only_token,
            "a group file is read"
        );
        write(
            r,
            "ops/ansible/group_vars/file_hosts/vars.yml",
            "site_id: dev-a\n",
        );
        assert!(
            secrets_needed(r, &["file_hosts".into()], "app", "app", &play).is_empty(),
            "a directory hides the file"
        );
    }

    /// A component the environment's groups turn off by its catalog flag
    /// (ops/goatbuilder/endstate/catalog.yaml `present: {var: ...}`) deploys
    /// nothing, so none of its secrets is needed: its row is skipped, as declared.
    /// A component on by default, one the group sets true, one the catalog has
    /// no flag for, and one not in the catalog are still checked.
    #[test]
    fn a_component_declared_off_needs_none_of_its_secrets() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(r, "ops/goatbuilder/endstate/catalog.yaml", "services:\n  goat-get:\n    present: {var: goat_get_enabled}\n    ledger: goat-get\n  docs:\n    present: {var: goat_docs_enabled}\n    ledger: goat-docs\n  portal:\n    present: {every_site: true, pin: portal}\n");
        let groups = ["dev_hosts".to_string()];
        write(
            r,
            "ops/ansible/group_vars/dev_hosts/vars.yml",
            "site_id: dev-a\ngoat_get_enabled: false\ngoat_docs_enabled: true\n",
        );
        assert_eq!(
            declared_off(r, &groups, "goat-get").as_deref(),
            Some("goat_get_enabled")
        );
        assert_eq!(
            declared_off(r, &groups, "goat-docs").as_deref(),
            None,
            "set true"
        );
        assert_eq!(
            declared_off(r, &groups, "portal").as_deref(),
            None,
            "no flag to turn it off"
        );
        assert_eq!(
            declared_off(r, &groups, "elsewhere").as_deref(),
            None,
            "not in the catalog"
        );
        write(
            r,
            "ops/ansible/group_vars/dev_hosts/vars.yml",
            "site_id: dev-a\ngoat_get_enabled: False\n",
        );
        assert_eq!(
            declared_off(r, &groups, "goat-get").as_deref(),
            Some("goat_get_enabled"),
            "YAML False"
        );
        write(
            r,
            "ops/ansible/group_vars/dev_hosts/vars.yml",
            "site_id: dev-a\n",
        );
        assert_eq!(
            declared_off(r, &groups, "goat-get").as_deref(),
            None,
            "on by default"
        );
        let row = declared_off_row("dev", &groups, "goat-get", "goat_get_enabled");
        assert!(
            row.ok && row.skipped(),
            "a declared skip did not run: {row:?}"
        );
        assert_eq!(row.name, "secrets:dev:goat-get");
        assert!(row.detail.starts_with("not checked: declared: goat_get_enabled is false for every group of dev (dev_hosts)"), "{row:?}");
    }

    /// An environment of several groups skips a component's secrets only when
    /// every group turns it off: one group that leaves it on (by default or
    /// set true) still deploys it, whatever the order of the groups.
    #[test]
    fn a_component_off_in_one_group_only_still_needs_its_secrets() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(
            r,
            "ops/goatbuilder/endstate/catalog.yaml",
            "services:\n  goat-get:\n    present: {var: goat_get_enabled}\n    ledger: goat-get\n",
        );
        let both = |a: &str, b: &str| {
            write(r, "ops/ansible/group_vars/joiner_hosts/vars.yml", a);
            write(r, "ops/ansible/group_vars/founder_hosts/vars.yml", b);
        };
        let groups = ["joiner_hosts".to_string(), "founder_hosts".to_string()];
        let reversed = ["founder_hosts".to_string(), "joiner_hosts".to_string()];
        both("goat_get_enabled: false\n", "site_id: founder\n");
        assert_eq!(
            declared_off(r, &groups, "goat-get"),
            None,
            "the founder deploys it by default"
        );
        assert_eq!(
            declared_off(r, &reversed, "goat-get"),
            None,
            "in either order"
        );
        both("goat_get_enabled: false\n", "goat_get_enabled: true\n");
        assert_eq!(
            declared_off(r, &groups, "goat-get"),
            None,
            "a later explicit true is kept"
        );
        both("goat_get_enabled: false\n", "goat_get_enabled: no\n");
        assert_eq!(
            declared_off(r, &groups, "goat-get").as_deref(),
            Some("goat_get_enabled"),
            "off in every group"
        );
    }

    /// A component the pin table declares absent for the site's goatnet (the
    /// block a one-core-host site copies from the example's absent list)
    /// deploys nothing, so the doctor before a first standup does not ask for
    /// its secrets; one the goatnet runs, or one absent for another member
    /// only, still needs them.
    #[test]
    fn a_component_declared_absent_in_the_pins_needs_none_of_its_secrets() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(r, "ops/goatbuilder/endstate/catalog.yaml", "services:\n  audit-subscriber:\n    present: {pin: audit-subscriber}\n    ledger: audit-subscriber\n  mesh-health:\n    present: {pin: mesh-health}\n    ledger: mesh-health\n  onboard-runner:\n    present: {every_site: true, pin: onboard-runner, var: onboard_runner_enabled}\n  minio:\n    present: {var: minio_enabled}\n");
        write(
            r,
            "ops/pins/fleet-pins.yaml",
            "goatnets:\n  meadow:\n    members: [meadow_hosts, meadow_b_hosts]\ncomponents:\n  audit-subscriber:\n    var: audit_subscriber_image\n    fleet: \"a@sha256:1\"\n    deviations:\n      meadow:\n        absent: true\n        reason: one core host\n  mesh-health:\n    var: mesh_health_image\n    fleet: \"m@sha256:1\"\n    deviations:\n      meadow_b_hosts:\n        absent: true\n        reason: one host\n  onboard-runner:\n    var: onboard_runner_image\n    fleet: \"o@sha256:1\"\n",
        );
        let table = crate::pins::load_table(&r.join("ops/pins/fleet-pins.yaml")).unwrap();
        let one = ["meadow_hosts".to_string()];
        let both = ["meadow_hosts".to_string(), "meadow_b_hosts".to_string()];
        assert_eq!(
            declared_absent(r, Some(&table), &one, "mesh-health"),
            None,
            "absent for the other member only"
        );
        assert_eq!(
            declared_absent(
                r,
                Some(&table),
                &["meadow_b_hosts".to_string()],
                "mesh-health"
            )
            .as_deref(),
            Some("meadow in ops/pins/fleet-pins.yaml")
        );
        assert_eq!(
            declared_absent(r, Some(&table), &both, "mesh-health"),
            None,
            "one group of the environment runs it"
        );
        assert_eq!(
            declared_absent(r, Some(&table), &one, "onboard-runner"),
            None,
            "the goatnet runs it"
        );
        assert_eq!(
            declared_absent(r, Some(&table), &one, "minio"),
            None,
            "no pin row: its flag decides"
        );
        assert_eq!(
            declared_absent(r, None, &one, "audit-subscriber"),
            None,
            "no table read"
        );
        assert_eq!(
            declared_absent(r, Some(&table), &one, "audit-subscriber").as_deref(),
            Some("meadow in ops/pins/fleet-pins.yaml")
        );
        let mut lite = crate::pins::load_table(&r.join("ops/pins/fleet-pins.yaml")).unwrap();
        lite.lite.insert("meadow".to_string());
        assert_eq!(
            declared_absent(r, Some(&lite), &one, "audit-subscriber").as_deref(),
            Some("meadow in ops/pins/lite-pins.yaml"),
            "a lite goatnet's deviations are in the sidecar"
        );
        let row = declared_absent_row(
            "meadow",
            "audit-subscriber",
            "meadow in ops/pins/fleet-pins.yaml",
        );
        assert!(
            row.ok && row.skipped(),
            "a declared skip did not run: {row:?}"
        );
        assert_eq!(row.name, "secrets:meadow:audit-subscriber");
        assert!(row.detail.starts_with("not checked: declared: audit-subscriber is absent for meadow in ops/pins/fleet-pins.yaml"), "{row:?}");
    }

    /// `doctor --site <site>` judges the secrets of what a run of that site
    /// deploys: a component the site's member declares absent is a declared
    /// skip, though another member of the goatnet runs it. Without --site, or
    /// for an environment that does not hold the site, every group counts.
    #[test]
    fn doctor_site_reads_the_secrets_of_what_that_site_runs() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(
            r,
            "ops/goatbuilder/endstate/catalog.yaml",
            "services:\n  portal:\n    present: {pin: portal}\n    ledger: portal\n",
        );
        write(r, "ops/pins/fleet-pins.yaml", "goatnets:\n  meadow:\n    members: [meadow_hosts, meadow_b_hosts]\ncomponents:\n  portal:\n    var: portal_image\n    fleet: \"p@sha256:1\"\n    deviations:\n      meadow_b_hosts:\n        absent: true\n        reason: the admin write surfaces stay at the founder\n");
        let table = crate::pins::load_table(&r.join("ops/pins/fleet-pins.yaml")).unwrap();
        let env: config::Environment = serde_yaml::from_str(
            "name: meadow\nconverger: push\ngroups: [meadow_hosts, meadow_b_hosts]\n",
        )
        .unwrap();
        let joiner = secrets_groups(&env, Some("meadow-b"));
        assert_eq!(joiner, ["meadow_b_hosts"]);
        assert_eq!(
            declared_absent(r, Some(&table), &joiner, "portal").as_deref(),
            Some("meadow in ops/pins/fleet-pins.yaml"),
            "the joiner runs no portal"
        );
        assert_eq!(
            declared_absent(
                r,
                Some(&table),
                &secrets_groups(&env, Some("meadow")),
                "portal"
            ),
            None,
            "the founder runs it"
        );
        assert_eq!(
            secrets_groups(&env, None),
            env.groups,
            "no --site: the whole environment"
        );
        assert_eq!(
            secrets_groups(&env, Some("elsewhere")),
            env.groups,
            "an environment without the site keeps every group"
        );
        assert_eq!(
            declared_absent(r, Some(&table), &secrets_groups(&env, None), "portal"),
            None
        );
    }

    /// A joining site's own secrets are written by its phase 3
    /// (join-site-secrets.py, the shared ones taken from its founder), so a doctor
    /// before that phase names it instead of failing the row. A founder's are
    /// made before its standup (goatbuilder secrets init), so its row still fails.
    #[test]
    fn a_joining_sites_secrets_are_named_with_phase_3_not_refused() {
        let t = tempfile::tempdir().unwrap();
        let repo = t.path();
        std::fs::create_dir_all(repo.join("ops/scripts")).unwrap();
        std::fs::write(
            repo.join("ops/scripts/newsite-secrets.sh"),
            "SPEC=$(cat <<EOF\n${S}_PG_PASS|hex32|postgres superuser\n${S}_KRATOS_COOKIE|hex32|\n${S}_PORTAL_OPERATOR_API_KEYS|pair:|optional\nEOF\n)\n",
        )
        .unwrap();
        for (g, site, founder) in [
            ("alpha_hosts", "alpha", "true"),
            ("beta_hosts", "beta", "false"),
            ("beta_x_hosts", "beta-x", "true"),
        ] {
            std::fs::create_dir_all(repo.join("ops/ansible/group_vars").join(g)).unwrap();
            std::fs::write(
                repo.join("ops/ansible/group_vars").join(g).join("vars.yml"),
                format!("site_id: {site}\ngoatnet_founder: {founder}\n"),
            )
            .unwrap();
        }
        let state = t.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let mut e = env("zagros");
        e.groups = vec![
            "alpha_hosts".to_string(),
            "beta_hosts".to_string(),
            "beta_x_hosts".to_string(),
        ];
        let none: std::collections::HashSet<String> = std::collections::HashSet::new();
        let needed = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<String, String>>()
        };

        let row = secrets_row(
            repo,
            &state,
            &e,
            "kratos",
            &needed(&[("a", "BETA_KRATOS_COOKIE"), ("b", "BETA_PG_PASS")]),
            &none,
        );
        assert!(row.ok && row.skipped(), "{}", row.detail);
        assert!(
            row.detail.contains("BETA_KRATOS_COOKIE is made by phase 3"),
            "{}",
            row.detail
        );
        assert!(
            row.detail.contains("join-site-secrets.py"),
            "{}",
            row.detail
        );
        let row = secrets_row(
            repo,
            &state,
            &e,
            "kratos",
            &needed(&[("a", "ALPHA_KRATOS_COOKIE")]),
            &none,
        );
        assert!(
            !row.ok,
            "a founder's secret is made before its standup: {}",
            row.detail
        );
        let row = secrets_row(
            repo,
            &state,
            &e,
            "portal",
            &needed(&[("a", "BETA_PORTAL_OPERATOR_API_KEYS")]),
            &none,
        );
        assert!(
            !row.ok,
            "the optional pair is not written by phase 3: {}",
            row.detail
        );

        // join-node runs a joining site's phase 3 and keeps its own record,
        // join-node-<site>-<node>-timings.tsv. Once it shows phase 3 done, a value
        // still missing fails the row. A record of another site, whose name only
        // starts like this one's, does not count.
        let rec =
            |file: &str, row: &str| std::fs::write(state.join(file), format!("{row}\n")).unwrap();
        rec(
            "join-node-beta-x-node-1-timings.tsv",
            "2026-12-05T08:00:00Z\t3\tsecrets\t4\t0\tok",
        );
        let row = secrets_row(
            repo,
            &state,
            &e,
            "kratos",
            &needed(&[("a", "BETA_KRATOS_COOKIE")]),
            &none,
        );
        assert!(
            row.ok && row.skipped(),
            "beta-x is another site: {}",
            row.detail
        );
        rec(
            "join-node-beta-node-1-timings.tsv",
            "2026-12-05T08:00:00Z\t2\tseed\t4\t0\tok",
        );
        let row = secrets_row(
            repo,
            &state,
            &e,
            "kratos",
            &needed(&[("a", "BETA_KRATOS_COOKIE")]),
            &none,
        );
        assert!(
            row.ok && row.skipped() && row.detail.contains("shows phase 3 not yet done"),
            "{}",
            row.detail
        );
        rec(
            "join-node-beta-node-1-timings.tsv",
            "2026-12-05T08:00:00Z\t3\tsecrets\t4\t0\tok",
        );
        let row = secrets_row(
            repo,
            &state,
            &e,
            "kratos",
            &needed(&[("a", "BETA_KRATOS_COOKIE")]),
            &none,
        );
        assert!(
            !row.ok,
            "join-node's phase 3 done and the secret missing must fail: {}",
            row.detail
        );
        assert!(
            row.detail
                .starts_with("1 of 1 not on this machine: BETA_KRATOS_COOKIE"),
            "{}",
            row.detail
        );
    }

    /// The site's NetBird API token is made at phase 11, the first login, so a
    /// doctor before the first standup names that phase instead of failing the
    /// row; a variable someone must supply before the standup still fails it.
    /// Once this machine's standup record shows phase 11 (or a later phase)
    /// done for the site, a missing token fails the row like any other.
    #[test]
    fn a_secret_the_standup_makes_later_is_named_with_its_phase_not_refused() {
        let t = tempfile::tempdir().unwrap();
        let state = t.path();
        let e = env("meadow");
        let have: std::collections::HashSet<String> =
            ["MEADOW_PORTAL_DB".to_string()].into_iter().collect();
        let none: std::collections::HashSet<String> = std::collections::HashSet::new();
        let needed = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<String, String>>()
        };
        let nb_needs = needed(&[("netbird_api_token", "MEADOW_NB_API_TOKEN")]);
        let repo = Path::new("/no/such/repo");

        // No standup record on this machine: before the first standup, or the
        // standup ran on another machine; the row says both.
        let row = secrets_row(repo, state, &e, "onboard-runner", &nb_needs, &have);
        assert!(row.ok && row.skipped(), "row text");
        assert!(
            row.detail
                .starts_with("not checked: declared: no standup record on this machine ("),
            "names the missing record"
        );
        assert!(
            row.detail.contains(state.to_str().unwrap()),
            "names the state directory"
        );
        assert!(
            row.detail
                .contains("before the first standup, MEADOW_NB_API_TOKEN is made by phase 11"),
            "names phase 11"
        );
        assert!(
            row.detail.contains(
                "if this goatnet's standup ran on another machine, export MEADOW_NB_API_TOKEN here"
            ),
            "row text"
        );
        let row = secrets_row(
            repo,
            state,
            &e,
            "portal",
            &needed(&[
                ("a", "MEADOW_PORTAL_DB"),
                ("b", "MEADOW_NB_API_TOKEN"),
                ("c", "MEADOW_OTHER"),
            ]),
            &have,
        );
        assert!(!row.ok, "row text");
        assert!(row.detail.starts_with("1 of 3 not on this machine: MEADOW_OTHER. Not yet: no standup record on this machine"), "row text");

        // A record that stops short of phase 11, one of another site, and a
        // failed phase 11: still not done.
        let rec = |file: &str, rows: &[&str]| {
            std::fs::write(
                state.join(file),
                rows.iter().map(|r| format!("{r}\n")).collect::<String>(),
            )
            .unwrap()
        };
        rec(
            "standup-meadow-timings.tsv",
            &[
                "2026-12-05T08:00:00Z\t1\tcontroller: 16 cores\t0\t0\tcontroller",
                "2026-12-05T08:01:00Z\t10\tservices\t300\t0\tok",
                "2026-12-05T08:06:00Z\t11\tbootstrap token\t4\t1\tGB-281",
            ],
        );
        rec(
            "standup-other-timings.tsv",
            &["2026-12-05T08:00:00Z\t12\tacl\t9\t0\tok"],
        );
        let row = secrets_row(repo, state, &e, "onboard-runner", &nb_needs, &none);
        assert!(row.ok && row.skipped(), "phase 11 not done here");
        assert!(
            row.detail
                .contains("MEADOW_NB_API_TOKEN is made by phase 11 of the standup")
                && row.detail.contains("shows phase 11 not yet done"),
            "a record without phase 11 has its own text"
        );

        // Phase 11 recorded done, token absent: the row fails.
        rec(
            "standup-meadow-timings.tsv",
            &["2026-12-05T08:06:00Z\t11\tbootstrap token\t4\t0\tok"],
        );
        let row = secrets_row(repo, state, &e, "onboard-runner", &nb_needs, &none);
        assert!(!row.ok, "phase 11 done and the token missing must fail");
        assert!(
            row.detail
                .starts_with("1 of 1 not on this machine: MEADOW_NB_API_TOKEN"),
            "row text"
        );
        assert!(!row.detail.contains("Not yet"), "row text");
        // A later phase done says the same.
        rec(
            "standup-meadow-timings.tsv",
            &["2026-12-05T08:20:00Z\t12\tacl\t9\t0\tok"],
        );
        assert!(!secrets_row(repo, state, &e, "onboard-runner", &nb_needs, &none).ok);
        // A site with a hyphen: its variable uses `_`.
        rec(
            "standup-north-gate-timings.tsv",
            &["2026-12-05T08:20:00Z\t11\tbootstrap token\t4\t0\tok"],
        );
        assert_eq!(
            standup_phase_done(state, "NORTH_GATE_NB_API_TOKEN", 11),
            Some(true)
        );
        assert_eq!(
            standup_phase_done(state, "NORTH_NB_API_TOKEN", 11),
            None,
            "no record for site north"
        );

        // Present: checked like any other variable, before or after.
        let have: std::collections::HashSet<String> =
            ["MEADOW_NB_API_TOKEN".to_string()].into_iter().collect();
        let row = secrets_row(repo, state, &e, "onboard-runner", &nb_needs, &have);
        assert!(row.ok && !row.skipped(), "row text");
        assert_eq!(made_by_standup("MEADOW_KRATOS_COOKIE"), None);
    }

    /// A store role the component includes holds its database password, named
    /// through a variable and read only on Postgres (as goat-zenoh-portal-store's).
    #[test]
    fn an_included_store_roles_password_is_required_on_postgres_only() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(
            r,
            "ops/ansible/app-deploy.yml",
            "- hosts: \"{{ target }}\"\n  roles: [app]\n",
        );
        write(r, "ops/ansible/roles/app/tasks/main.yml", "- name: app | the store\n  ansible.builtin.include_role:\n    name: app-store\n    public: true\n");
        write(
            r,
            "ops/ansible/roles/app-store/defaults/main.yml",
            "app_store: sqlite\napp_db_password_env: \"{{ site_id | upper | replace('-', '_') }}_APP_DB_PASS\"\napp_db_password: \"{{ lookup('env', app_db_password_env) }}\"  # when: app_store=postgres\n",
        );
        write(
            r,
            "ops/ansible/roles/app-store/tasks/main.yml",
            "- debug: msg=\"{{ app_db_password | length }}\"\n",
        );
        let play = r.join("ops/ansible/app-deploy.yml");
        write(
            r,
            "ops/ansible/group_vars/dev_hosts/vars.yml",
            "site_id: dev-a\napp_store: postgres\n",
        );
        let got = secrets_needed(r, &["dev_hosts".into()], "app", "app", &play);
        assert_eq!(
            got.get("app_db_password").map(String::as_str),
            Some("DEV_A_APP_DB_PASS")
        );
        write(
            r,
            "ops/ansible/group_vars/dev_hosts/vars.yml",
            "site_id: dev-a\napp_store: sqlite\n",
        );
        let got = secrets_needed(r, &["dev_hosts".into()], "app", "app", &play);
        assert!(
            !got.contains_key("app_db_password"),
            "a sqlite goatnet reads no database password"
        );
    }

    /// A secret a task reads (set_fact, an assert), in a later phase reached through an
    /// include, or in a role the play lists, is part of what the deploy needs, as a
    /// condition false on the goatnet takes it out. Mirrors
    /// tests/test_deploy_secrets_task_lookups.py.
    #[test]
    fn a_secret_a_task_reads_is_required_before_any_host() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(r, "ops/ansible/app-deploy.yml", "- hosts: \"{{ target | mandatory }}\"\n  roles:\n    - role: app\n    - role: app-client\n");
        write(
            r,
            "ops/ansible/roles/app/defaults/main.yml",
            "app_s3_endpoint: \"\"\napp_apply_policy: true\napp_s3_key_envvar: \"{{ site_id | upper | replace('-', '_') }}_APP_S3_KEY\"\napp_root_user_envvar: \"{{ store_root_user_envvar | default('') }}\"\napp_token_envvar: \"FIXTURE_OPTIONAL\"\n",
        );
        write(
            r,
            "ops/ansible/roles/app/tasks/main.yml",
            concat!(
                "- name: resolve the S3 key\n  ansible.builtin.set_fact:\n    app_s3_key: \"{{ lookup('env', app_s3_key_envvar) }}\"\n  when: app_s3_endpoint | length > 0\n",
                "- name: optional, guarded by its own presence\n  ansible.builtin.copy:\n    content: \"{{ lookup('env', app_token_envvar) }}\"\n    dest: /tmp/x\n  when: lookup('env', app_token_envvar) | length > 0\n",
                "- name: later phase\n  ansible.builtin.include_tasks:\n    file: policy.yml\n  when: app_apply_policy | bool\n",
            ),
        );
        write(r, "ops/ansible/roles/app/tasks/policy.yml", "- block:\n    - ansible.builtin.set_fact:\n        app_root_user: \"{{ lookup('env', app_root_user_envvar) }}\"\n");
        write(r, "ops/ansible/roles/app-client/tasks/main.yml", "- ansible.builtin.assert:\n    that: (lookup('env', 'FIXTURE_CLIENT') | length) >= 16\n");
        let play = r.join("ops/ansible/app-deploy.yml");
        write(r, "ops/ansible/group_vars/dev_hosts/vars.yml", "site_id: dev-a\napp_s3_endpoint: http://store:9000\nstore_root_user_envvar: FIXTURE_ROOT_USER\n");
        let got = secrets_needed(r, &["dev_hosts".into()], "app", "app", &play);
        assert_eq!(
            got.get("app_s3_key").map(String::as_str),
            Some("DEV_A_APP_S3_KEY")
        );
        assert_eq!(
            got.get("app_root_user").map(String::as_str),
            Some("FIXTURE_ROOT_USER"),
            "a later phase, through an include"
        );
        assert_eq!(
            got.get("app-client:FIXTURE_CLIENT").map(String::as_str),
            Some("FIXTURE_CLIENT"),
            "a role the play lists"
        );
        assert!(
            !got.values().any(|v| v.contains("FIXTURE_OPTIONAL")),
            "a task guarded by its own lookup is optional"
        );
        write(
            r,
            "ops/ansible/group_vars/dev_hosts/vars.yml",
            "site_id: dev-a\napp_apply_policy: false\n",
        );
        let got = secrets_needed(r, &["dev_hosts".into()], "app", "app", &play);
        assert!(!got.contains_key("app_s3_key"), "no endpoint, no S3 key");
        assert!(
            !got.contains_key("app_root_user"),
            "the policy phase is off"
        );
    }

    /// The real goat-get role: the token is part of what a deploy needs.
    #[test]
    fn goat_get_on_zagros_dev_needs_its_release_token() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let play = repo.join("ops/ansible/goat-get-deploy.yml");
        let got = secrets_needed(
            &repo,
            &["zagros_dev_hosts".into()],
            "goat-get",
            "goat-get",
            &play,
        );
        assert_eq!(
            got.get("goat_get_github_token").map(String::as_str),
            Some("GOAT_CLI_RELEASE_TOKEN|GH_TOKEN|GHCR_READ_TOKEN")
        );
    }

    /// An outside alert channel left empty is off, never a missing secret
    /// (ops/secrets/off-when-empty.txt); the goatnet's own ntfy still is one.
    #[test]
    fn observability_on_zagros_dev_needs_no_outside_alert_channel() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        if !repo
            .join("ops/ansible/group_vars/zagros_dev_hosts")
            .is_dir()
        {
            eprintln!("skipped: no zagros_dev_hosts in this tree (a goatcore checkout carries no goatnet)");
            return;
        }
        let play = repo.join("ops/ansible/obs.yml");
        let got = secrets_needed(
            &repo,
            &["zagros_dev_hosts".into()],
            "observability",
            "observability",
            &play,
        );
        for var in [
            "pagerduty_integration_key",
            "slack_webhook_url",
            "smtp_smarthost",
            "smtp_auth_username",
            "smtp_auth_password",
            "email_digest_recipients",
        ] {
            assert!(
                !got.contains_key(var),
                "{var} is an outside alert channel; empty turns it off"
            );
        }
        assert!(
            got.contains_key("ntfy_alertmanager_webhook_url"),
            "control: the goatnet's own channel is still a need"
        );
        assert!(off_when_empty(&repo).contains("PAGERDUTY_INTEGRATION_KEY"));
    }
}
