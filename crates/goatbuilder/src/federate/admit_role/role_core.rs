//! `RoleCore`: the role's core node, found from the inventory and group_vars.

use super::*;

/// The core router as the goat-zenoh role's declarations give it.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleCore {
    /// The inventory group the play targets.
    pub group: String,
    /// The inventory file that defines it, relative to `ops/ansible/`.
    pub inventory: String,
    /// The role's `site_id`.
    pub site_id: String,
    /// The play that runs the role, relative to `ops/ansible/`.
    pub play: String,
    /// How many machines the group holds.
    pub machines: usize,
}

/// Every top-level key the group's group_vars set: group_vars/<group>.yml,
/// .yaml, and each yml/yaml file in group_vars/<group>/.
fn group_keys(repo: &Path, group: &str) -> BTreeSet<String> {
    let gv = repo.join("ops/ansible/group_vars");
    let mut files = vec![
        gv.join(format!("{group}.yml")),
        gv.join(format!("{group}.yaml")),
    ];
    if let Ok(rd) = std::fs::read_dir(gv.join(group)) {
        files.extend(
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml")),
        );
    }
    let mut keys = BTreeSet::new();
    for f in files {
        let Some(doc) = std::fs::read_to_string(&f)
            .ok()
            .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
        else {
            continue;
        };
        if let Some(m) = doc.as_mapping() {
            keys.extend(m.keys().filter_map(|k| k.as_str().map(String::from)));
        }
    }
    keys
}

/// The variables the goat-zenoh role defines (its defaults).
fn role_vars(repo: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(repo.join("ops/ansible/roles/goat-zenoh/defaults/main.yml"))
        .ok()
        .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
        .and_then(|d| {
            d.as_mapping().map(|m| {
                m.keys()
                    .filter_map(|k| k.as_str().map(String::from))
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// The deploy play of the fleet pin whose `var` the group sets, as
/// `goatbuilder deploy` finds it (push::find_play).
fn play_for(repo: &Path, keys: &BTreeSet<String>) -> Option<String> {
    let text = std::fs::read_to_string(repo.join("ops/pins/fleet-pins.yaml")).ok()?;
    let pins: serde_yaml::Value = serde_yaml::from_str(&text).ok()?;
    let ansible = repo.join("ops/ansible");
    let s =
        |v: Option<&serde_yaml::Value>| v.and_then(|x| x.as_str()).unwrap_or_default().to_string();
    let mut found: Vec<PathBuf> = Vec::new();
    for (name, comp) in pins.get("components")?.as_mapping()? {
        let var = s(comp.get("var"));
        if var.is_empty() || !keys.contains(&var) {
            continue;
        }
        let name = name.as_str().unwrap_or_default();
        let ledger = Some(s(comp.get("ledger_component")))
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| name.to_string());
        if let crate::push::Play::Found(p) =
            crate::push::find_play(&ansible, &s(comp.get("deploy_playbook")), &ledger, name)
        {
            if !found.contains(&p) {
                found.push(p);
            }
        }
    }
    match found.as_slice() {
        [one] => one
            .strip_prefix(&ansible)
            .ok()
            .map(|p| p.display().to_string()),
        _ => None,
    }
}

/// The addresses of the hosts of `group` in the peering inventories
/// (`ops/ansible/inventory/peering-*.ini`): the peering's own core.
fn peering_core_addresses(repo: &Path, group: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(rd) = std::fs::read_dir(repo.join("ops/ansible/inventory")) else {
        return out;
    };
    for f in rd.filter_map(|e| e.ok().map(|e| e.path())) {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !(name.starts_with("peering-") && name.ends_with(".ini")) {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        for (g, ms) in crate::federate::site_hosts::groups(&text) {
            if g == group {
                out.extend(ms.into_iter().map(|m| m.addr));
            }
        }
    }
    out
}

fn refuse(why: String) -> String {
    format!("our core router's goat-zenoh role declarations do not resolve (GB-236): {why}")
}

/// The goat-zenoh role core of this peering, from the site inventories and
/// their group_vars. `Ok(None)`: no group configures the role, so the
/// deployment's own settings are asked for. `Err`: found but not resolvable,
/// with what was looked for and where (GB-236). `core_group` is the
/// peering's core group, whose address picks one role group among several.
pub fn find(repo: &Path, core_group: &str) -> Result<Option<RoleCore>, String> {
    let role = role_vars(repo);
    if role.is_empty() {
        return Ok(None);
    }
    let looked = "the groups of ops/ansible/inventory/*.ini (not peering-*.ini) whose group_vars set a variable of roles/goat-zenoh/defaults/main.yml";
    // (group, inventory file, its machines' addresses, its group_vars keys)
    let mut cands: Vec<(String, String, BTreeSet<String>, BTreeSet<String>)> = Vec::new();
    for (file, text) in crate::federate::site_hosts::site_inventories(repo) {
        for (g, ms) in crate::federate::site_hosts::groups(&text) {
            if ms.is_empty() || cands.iter().any(|(c, ..)| *c == g) {
                continue;
            }
            let keys = group_keys(repo, &g);
            if keys.iter().any(|k| role.contains(k)) {
                let rel = file.trim_start_matches("ops/ansible/").to_string();
                cands.push((g, rel, ms.into_iter().map(|m| m.addr).collect(), keys));
            }
        }
    }
    if cands.len() > 1 {
        let all = cands
            .iter()
            .map(|(g, f, ..)| format!("[{g}] in {f}"))
            .collect::<Vec<_>>()
            .join(", ");
        let ours = peering_core_addresses(repo, core_group);
        cands.retain(|(_, _, addrs, _)| addrs.iter().any(|a| ours.contains(a)));
        if cands.len() != 1 {
            return Err(refuse(format!(
                "{all} configure the goat-zenoh role, and the address of the peering's core [{core_group}] in ops/ansible/inventory/peering-*.ini picks {} of them. Looked in {looked}",
                if cands.is_empty() { "none".to_string() } else { cands.len().to_string() }
            )));
        }
    }
    let Some((group, inventory, addrs, keys)) = cands.pop() else {
        return Ok(None);
    };
    let site_id = crate::federate::preflight::group_var(repo, &group, "site_id")
        .or_else(|| group.strip_suffix("_hosts").map(String::from))
        .filter(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        });
    let Some(site_id) = site_id else {
        return Err(refuse(format!(
            "[{group}] in {inventory} configures the role, but nothing gives its site_id: declare site_id in group_vars/{group}/ (the role's mandatory variable), or name the group <site>_hosts"
        )));
    };
    // A group's rendered pins.yml sets the image variable of every component
    // the goatnet runs, each with its own deploy play, so the core router's
    // play is first looked for among the variables the goat-zenoh role reads.
    let role_keys: BTreeSet<String> = keys.intersection(&role).cloned().collect();
    let Some(play) = play_for(repo, &role_keys).or_else(|| play_for(repo, &keys)) else {
        return Err(refuse(format!(
            "[{group}] in {inventory} configures the role, but no single fleet pin in ops/pins/fleet-pins.yaml whose var group_vars/{group}/ sets names a deploy play that exists (deploy_playbook:, else <ledger>-deploy.yml or <component>-deploy.yml)"
        )));
    };
    if play != ADMIT_PLAY {
        return Err(refuse(format!(
            "[{group}] in {inventory} configures the role, but the fleet pins deploy the core router with {play}, and admission's tagged subset is listed for {ADMIT_PLAY}"
        )));
    }
    Ok(Some(RoleCore {
        group,
        inventory,
        site_id,
        play,
        machines: addrs.len(),
    }))
}

/// A plain value of the goat-zenoh role's defaults.
/// Refused, with the reason: a value holding a Jinja statement or comment
/// (`{%`, `{#`), which Ansible would read otherwise; a path (a variable
/// named `*_path`, `*_paths` or `*_dir`, or a value starting with '/') not
/// in clean absolute form, the form [`compose_form`] gives paths; and any
/// other value holding whitespace, a control character, '=', a quote or a
/// backslash.
/// goat_leaf.py's `_HOME_LOOKUP`: the controller's home, as the play reads it.
fn home_lookup() -> regex::Regex {
    regex::Regex::new(r"\{\{\s*lookup\(\s*'env'\s*,\s*'HOME'\s*\)\s*\}\}").expect("regex")
}

fn plain_value(key: &str, v: &str) -> Result<(), String> {
    if v.contains("{%") || v.contains("{#") {
        return Err("holds a Jinja statement or comment ('{%' or '{#')".into());
    }
    let path = ["_path", "_paths", "_dir"].iter().any(|e| key.ends_with(e)) || v.starts_with('/');
    if path {
        let form = regex::Regex::new(r"^/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*$")
            .map(|r| r.is_match(v))
            .unwrap_or(false);
        if !form || !clean_path(v) {
            return Err("is not a clean absolute path ('/', then segments of A-Z, a-z, 0-9, '_', '.' and '-', with no '.' or '..' segment, no '//' and no trailing '/')".into());
        }
    } else if v
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '=' | '"' | '\\'))
    {
        return Err("holds whitespace, a control character, '=', a quote or a backslash".into());
    }
    Ok(())
}

fn role_default(repo: &Path, k: &str) -> Option<String> {
    let t = std::fs::read_to_string(repo.join("ops/ansible/roles/goat-zenoh/defaults/main.yml"))
        .ok()?;
    let d: serde_yaml::Value = serde_yaml::from_str(&t).ok()?;
    d.get(k)?.as_str().map(String::from)
}

#[cfg(test)]
type HostVars = Result<serde_json::Map<String, serde_json::Value>, String>;

#[cfg(test)]
thread_local! {
    static TEST_HOST_VARS: std::cell::RefCell<Option<HostVars>> = const { std::cell::RefCell::new(None) };
}

/// The machine variables [`RoleCore::host_vars`] gives on this test thread
/// (`None`: as if the inventory could not be read).
#[cfg(test)]
pub fn set_test_host_vars(v: Option<HostVars>) {
    TEST_HOST_VARS.with(|t| *t.borrow_mut() = v);
}

#[cfg(test)]
thread_local! {
    static TEST_INVENTORY_LIST: std::cell::RefCell<Option<serde_json::Value>> = const { std::cell::RefCell::new(None) };
}

/// The `ansible-inventory --list` output [`RoleCore::inventory_hosts`] reads
/// on this test thread (`None`: as if the inventory could not be read).
#[cfg(test)]
pub fn set_test_inventory_list(v: Option<serde_json::Value>) {
    TEST_INVENTORY_LIST.with(|t| *t.borrow_mut() = v);
}

/// The machines of `group` in an `ansible-inventory --list` output: its own
/// hosts and, through its children, theirs, each once.
pub fn listed_hosts(list: &serde_json::Value, group: &str) -> Vec<String> {
    fn walk(list: &serde_json::Value, g: &str, seen: &mut Vec<String>, out: &mut Vec<String>) {
        if seen.iter().any(|s| s == g) {
            return;
        }
        seen.push(g.to_string());
        let strs = |k: &str| -> Vec<String> {
            list.get(g)
                .and_then(|v| v.get(k))
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        for h in strs("hosts") {
            if !out.contains(&h) {
                out.push(h);
            }
        }
        for c in strs("children") {
            walk(list, &c, seen, out);
        }
    }
    let mut out = Vec::new();
    walk(list, group, &mut Vec::new(), &mut out);
    out
}

impl RoleCore {
    /// The role's play on the core group, from `ops/ansible`, as admission's
    /// dry run (`check`) or restart.
    pub fn play_cmd(&self, repo: &Path, check: bool) -> String {
        self.play_cmd_with(repo, check, None, false)
    }

    /// Admission's restart on a slot-pool core: the role's [`ADMIT_TAG`]
    /// subset, which renders the configuration, delivers the leaf and
    /// restarts the router, and nothing else.
    pub fn admit_restart_cmd(&self, repo: &Path) -> String {
        self.play_cmd_with(repo, false, None, true).replacen(
            "--tags ",
            &format!("-e {ADMIT_RESTART_VAR}=true --tags "),
            1,
        )
    }

    /// Admission's run when the run goes on through phase 12: the same subset
    /// as [`Self::admit_restart_cmd`], with the restart owed to phase 12's joint
    /// restart ([`RESTART_OWED_VAR`]).
    pub fn admit_owe_cmd(&self, repo: &Path) -> String {
        self.admit_restart_cmd(repo).replacen(
            "--tags ",
            &format!("-e {RESTART_OWED_VAR}=true --tags "),
            1,
        )
    }

    /// `docker inspect <container>` on the group's machine, through the
    /// command module ([`docker_state`] reads it).
    pub fn inspect_cmd(&self, repo: &Path, container: &str) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.command",
            serde_json::json!({"argv": ["docker", "inspect", container]}),
        )
    }

    /// The role's dry run (`--check --diff`) with the variables in `vars`
    /// given as extra variables (`-e @<vars>`), which override what the
    /// group's own files set: what the play would render once they are placed.
    /// Ansible's diff size limit is raised ([`MAX_DIFF_SIZE`]).
    pub fn check_cmd_with_vars(&self, repo: &Path, vars: &Path) -> String {
        format!(
            "export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && {}",
            self.play_cmd_with(repo, true, Some(vars), true)
        )
    }

    /// The role's dry run with Ansible's diff size limit raised
    /// ([`MAX_DIFF_SIZE`]), so a large configuration's diff is printed.
    pub fn check_cmd_full_diff(&self, repo: &Path) -> String {
        format!(
            "export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && {}",
            self.play_cmd_with(repo, true, None, true)
        )
    }

    fn play_cmd_with(&self, repo: &Path, check: bool, vars: Option<&Path>, admit: bool) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        format!(
            "cd {} && {ANSIBLE_ENV} ../scripts/with-aws {} -- ../scripts/ansible-preflight.sh {} -e target={} -e site_id={} {}{}{}{}",
            q(&repo.join("ops/ansible").display().to_string()),
            q(&crate::settings::aws_profile(repo)),
            self.inventory_args(repo),
            q(&self.group),
            q(&self.site_id),
            vars.map(|v| format!("-e {} ", q(&format!("@{}", v.display()))))
                .unwrap_or_default(),
            if admit { format!("--tags {} ", q(ADMIT_TAG)) } else { String::new() },
            q(&self.play),
            if check { " --check --diff" } else { "" }
        )
    }

    /// Whether the role runs this core in per-uuid-slot-pool mode
    /// ([`Self::mode`]).
    pub fn slot_pool(&self, repo: &Path) -> bool {
        self.mode(repo).0
    }

    /// Whether the role runs this core in per-uuid-slot-pool mode: on any of
    /// the group's machines, `zenoh_identity_model` as that machine resolves
    /// it ([`Self::host_vars`], else the role's default). Such a core keeps no
    /// org fragment: the role renders its whole access control from
    /// config.json5.j2, each partner's rules from `zenoh_sovereign_peerings`.
    /// A value that does not resolve to a plain one is not taken to be this
    /// mode. When the inventory cannot be read for a machine, the group's own
    /// files decide for it, and the second value says why, for the run to
    /// show.
    pub fn mode(&self, repo: &Path) -> (bool, Option<String>) {
        let is = |v: Result<String, String>| {
            v.is_ok_and(|v| v.trim().trim_matches(['"', '\'']) == SLOT_POOL)
        };
        let (hosts, listed) = self.hosts_listed(repo);
        let mut note = listed.err();
        let mut any = false;
        for h in &hosts {
            match self.host_vars(repo, h) {
                Ok(vars) => any |= is(self.value_in(repo, &vars, "zenoh_identity_model")),
                Err(e) => {
                    any |= is(self.role_value(repo, "zenoh_identity_model"));
                    note.get_or_insert(e);
                }
            }
        }
        if hosts.is_empty() {
            any = is(self.role_value(repo, "zenoh_identity_model"));
            note = Some(format!(
                "[{}] in {} lists no machine for ansible-inventory --host",
                self.group, self.inventory
            ));
        }
        (any, note.map(|e| format!("the core machine's variables could not be read ({e}); the group's own files and the role's defaults decide")))
    }

    /// The group's machines, by their inventory names, as Ansible lists them
    /// ([`Self::inventory_hosts`]: host ranges expanded, child groups'
    /// machines counted); none when the inventory cannot be listed. A count of
    /// machines reads [`Self::inventory_hosts`] itself, and refuses when it
    /// fails: the inventory file's own lines are never counted instead.
    pub fn hosts(&self, repo: &Path) -> Vec<String> {
        self.hosts_listed(repo).0
    }

    /// [`Self::hosts`], and whether Ansible listed them (`Err`: why not).
    pub fn hosts_listed(&self, repo: &Path) -> (Vec<String>, Result<(), String>) {
        match self.inventory_hosts(repo) {
            Ok(h) => (h, Ok(())),
            Err(e) => (Vec::new(), Err(e)),
        }
    }

    /// `ansible-inventory -i <inventory> --playbook-dir . <args>` from
    /// `ops/ansible`, through the same wrapper and environment as every other
    /// ansible call admission makes ([`ANSIBLE_ENV`], `with-aws`): its
    /// output, or why it failed.
    #[cfg(not(test))]
    fn inventory(&self, repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        let cmd = format!(
            "cd {} && {ANSIBLE_ENV} ../scripts/with-aws {} -- ansible-inventory {} --playbook-dir . {}",
            q(&repo.join("ops/ansible").display().to_string()),
            q(&crate::settings::aws_profile(repo)),
            self.inventory_args(repo),
            args.iter().map(|a| q(a)).collect::<Vec<_>>().join(" ")
        );
        let what = format!("ansible-inventory {}", args.join(" "));
        let out = crate::federate::runenv::command("bash")
            .args(["-c", &cmd])
            .current_dir(repo)
            .stderr(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("{what} could not start: {e}"))?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(format!("{what} exited {}", out.status.code().unwrap_or(1)))
        }
    }

    /// The group's machines as `ansible-inventory -i <inventory>
    /// --playbook-dir . --list` lists them, from `ops/ansible`. Unit tests give
    /// the list through [`set_test_inventory_list`] instead.
    pub fn inventory_hosts(&self, repo: &Path) -> Result<Vec<String>, String> {
        #[cfg(test)]
        let list: serde_json::Value = {
            let _ = repo;
            TEST_INVENTORY_LIST
                .with(|t| t.borrow().clone())
                .ok_or_else(|| "no inventory in a unit test".to_string())?
        };
        #[cfg(not(test))]
        let list: serde_json::Value = {
            let out = self.inventory(repo, &["--list"])?;
            serde_json::from_slice(&out)
                .map_err(|_| "ansible-inventory --list printed no JSON".to_string())?
        };
        Ok(listed_hosts(&list, &self.group))
    }

    /// The group's one machine, by its inventory name.
    pub fn host(&self, repo: &Path) -> Option<String> {
        match self.hosts(repo).as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// A machine's variables as Ansible's inventory resolves them, from
    /// `ops/ansible`: `ansible-inventory -i <inventory> --playbook-dir .
    /// --host <machine>` (host_vars, the group_vars of every group it is in,
    /// `all`, and the inventory's own). Unit tests give them through
    /// [`set_test_host_vars`] instead.
    pub fn host_vars(
        &self,
        repo: &Path,
        host: &str,
    ) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        #[cfg(test)]
        {
            let _ = (repo, host);
            TEST_HOST_VARS
                .with(|t| t.borrow().clone())
                .unwrap_or_else(|| Err("no inventory in a unit test".into()))
        }
        #[cfg(not(test))]
        {
            let out = self.inventory(repo, &["--host", host])?;
            serde_json::from_slice::<serde_json::Value>(&out)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .ok_or_else(|| format!("ansible-inventory --host {host} printed no object"))
        }
    }

    /// A variable as the core machine resolves it: the inventory's value for
    /// it ([`Self::host_vars`]), else the role's default, with
    /// `{{ zenoh_stack }}` and `{{ site_id }}` put in (`site_id` is the one the
    /// play passes). Anything else templated is not guessed. When the group
    /// holds more than one machine, or the inventory cannot be read, the
    /// group's own files decide, as [`Self::role_value`] ([`Self::mode`] says
    /// so).
    pub fn resolved(&self, repo: &Path, key: &str) -> Result<String, String> {
        match self.host(repo).map(|h| self.host_vars(repo, &h)) {
            Some(Ok(vars)) => self.value_in(repo, &vars, key),
            _ => self.role_value(repo, key),
        }
    }

    /// [`Self::resolved`] from given machine variables.
    pub fn value_in(
        &self,
        repo: &Path,
        vars: &serde_json::Map<String, serde_json::Value>,
        key: &str,
    ) -> Result<String, String> {
        let get = |k: &str| -> Option<String> {
            match vars.get(k) {
                Some(serde_json::Value::String(s)) => Some(s.clone()),
                Some(serde_json::Value::Number(n)) => Some(n.to_string()),
                Some(serde_json::Value::Bool(b)) => Some(b.to_string()),
                Some(_) => Some("{{ not a plain value }}".into()),
                None => role_default(repo, k),
            }
        };
        let stack = get("zenoh_stack")
            .unwrap_or_default()
            .replace("{{ site_id }}", &self.site_id);
        let v = get(key)
            .unwrap_or_default()
            .replace("{{ zenoh_stack }}", &stack)
            .replace("{{ site_id }}", &self.site_id);
        if v.is_empty() || v.contains("{{") || v.contains('\'') {
            return Err(format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {key} for [{}] is not a plain value (the inventory's value for its machine, else roles/goat-zenoh/defaults/main.yml, with site_id {} and zenoh_stack put in): '{v}'",
                self.group, self.site_id
            ));
        }
        plain_value(key, &v).map_err(|why| {
            format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {key} for [{}] {why}: '{v}'",
                self.group
            )
        })?;
        Ok(v)
    }

    /// A list variable as the core machine resolves it: the inventory's
    /// value for it ([`Self::host_vars`]), else the role's default; each
    /// element a plain string. A templated element, or a value that is not a
    /// list, is not guessed.
    pub fn resolved_list(&self, repo: &Path, key: &str) -> Result<Vec<String>, String> {
        let not = |why: String| {
            format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {key} for [{}] {why}",
                self.group
            )
        };
        let host = self.host(repo).ok_or_else(|| {
            not("cannot be read: the group does not hold exactly one machine".into())
        })?;
        let vars = self
            .host_vars(repo, &host)
            .map_err(|e| not(format!("cannot be read ({e})")))?;
        let v = match vars.get(key) {
            Some(v) => v.clone(),
            None => {
                let t = std::fs::read_to_string(
                    repo.join("ops/ansible/roles/goat-zenoh/defaults/main.yml"),
                )
                .unwrap_or_default();
                let d: serde_yaml::Value = serde_yaml::from_str(&t).unwrap_or_default();
                match d.get(key) {
                    None => serde_json::Value::Array(Vec::new()),
                    Some(y) => {
                        serde_json::to_value(y).map_err(|e| not(format!("is not a list ({e})")))?
                    }
                }
            }
        };
        let serde_json::Value::Array(items) = v else {
            return Err(not(format!("is not a list: {v}")));
        };
        items
            .iter()
            .map(|i| match i.as_str() {
                Some(s) if !s.is_empty() && !s.contains("{{") && !s.contains('\'') => {
                    plain_value(key, s)
                        .map(|_| s.to_string())
                        .map_err(|why| not(format!("holds '{s}', which {why}")))
                }
                _ => Err(not(format!("holds {i}, which is not a plain path"))),
            })
            .collect()
    }

    /// Where the role reads a router leaf file on the core machine, as the
    /// inventory resolves it ([`Self::host_vars`]): its `var`
    /// (`zenoh_router_leaf_cert_path` or `_key_path`), else the role's
    /// default, `goat_leaf(<file>, goat_router_leaf_site, goat_controller_state_dir)`
    /// with the machine's values of those two (site_id for the site).
    pub fn leaf_path(&self, repo: &Path, var: &str, file: &str) -> Result<PathBuf, String> {
        let not = |why: String| {
            format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {var} for [{}] {why}",
                self.group
            )
        };
        let host = self.host(repo).ok_or_else(|| {
            not("cannot be read: the group does not hold exactly one machine".into())
        })?;
        let vars = self
            .host_vars(repo, &host)
            .map_err(|e| not(format!("cannot be read ({e})")))?;
        let plain = |k: &str| -> Result<Option<String>, String> {
            match vars.get(k) {
                None => Ok(None),
                Some(serde_json::Value::String(s)) => {
                    let s = s.replace("{{ site_id }}", &self.site_id);
                    // The state root's declared form, `{{ lookup('env', 'HOME') }}/...`,
                    // is rendered by goat_leaf itself (filter_plugins/goat_leaf.py,
                    // _HOME_LOOKUP): the same pattern becomes `~`, which it expands.
                    let s = match k {
                        "goat_controller_state_dir" => {
                            home_lookup().replace_all(&s, "~").into_owned()
                        }
                        _ => s,
                    };
                    if s.is_empty() || s.contains("{{") {
                        Err(not(format!(
                            "takes {k} = '{s}', which is not a plain value"
                        )))
                    } else {
                        Ok(Some(s))
                    }
                }
                Some(v) => Err(not(format!("takes {k} = {v}, which is not a plain value"))),
            }
        };
        if let Some(p) = plain(var)? {
            return Ok(PathBuf::from(p));
        }
        let site = plain("goat_router_leaf_site")?.unwrap_or_else(|| self.site_id.clone());
        let root = plain("goat_controller_state_dir")?;
        crate::federate::admit_leaf::goat_leaf(repo, file, &site, root.as_deref()).ok_or_else(
            || {
                not(format!(
                    "cannot be resolved: goat_leaf({file}, {site}) failed"
                ))
            },
        )
    }

    /// A variable as the role resolves it for this group: the group's own
    /// plain value, else the role's default, with `{{ site_id }}` and
    /// `{{ zenoh_stack }}` put in. Anything else templated is not guessed.
    pub fn role_value(&self, repo: &Path, key: &str) -> Result<String, String> {
        let default = |k: &str| role_default(repo, k);
        // A value the group sets is its own, plain or not: a templated one is
        // not replaced by the role's default.
        let keys = group_keys(repo, &self.group);
        let own = |k: &str| match keys.contains(k) {
            true => Some(
                crate::federate::preflight::group_var(repo, &self.group, k)
                    .unwrap_or_else(|| "{{ templated }}".into()),
            ),
            false => default(k),
        };
        let stack = own("zenoh_stack")
            .unwrap_or_default()
            .replace("{{ site_id }}", &self.site_id);
        let v = own(key)
            .unwrap_or_default()
            .replace("{{ zenoh_stack }}", &stack)
            .replace("{{ site_id }}", &self.site_id);
        if v.is_empty() || v.contains("{{") || v.contains('\'') {
            return Err(format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {key} for [{}] is not a plain value (group_vars/{}/, else roles/goat-zenoh/defaults/main.yml, with site_id {} and zenoh_stack put in): '{v}'",
                self.group, self.group, self.site_id
            ));
        }
        plain_value(key, &v).map_err(|why| {
            format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {key} for [{}] {why}: '{v}'",
                self.group
            )
        })?;
        Ok(v)
    }

    /// The `-i` arguments of every ansible call admission makes. A door
    /// inventory (`inventory/doors-groupvars.ini`) holds only the door's group
    /// variables over the site's groups, so it is read after
    /// `inventory/mgmt-hosts.ini`, as every door play reads it (join-node,
    /// docs/design/env-doors.md): the core group's variables may name another
    /// machine of the goatnet by `hostvars`, such as a joining site's router in
    /// `goat_zenoh_connect_endpoints` (tutorial 2), and only mgmt-hosts.ini
    /// lists it.
    fn inventory_args(&self, repo: &Path) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        let base = "inventory/mgmt-hosts.ini";
        if self.inventory == DOOR_INVENTORY && repo.join("ops/ansible").join(base).is_file() {
            format!("-i {} -i {}", q(base), q(&self.inventory))
        } else {
            format!("-i {}", q(&self.inventory))
        }
    }

    /// One Ansible module call on the group's machine, as the play reaches
    /// it. Its arguments go as JSON, so no value can add or repeat a key (in
    /// Ansible's `key=value` form a later key wins).
    fn module_cmd(&self, repo: &Path, module: &str, args: serde_json::Value) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        format!(
            "cd {} && {ANSIBLE_ENV} ../scripts/with-aws {} -- ansible {} {} -b -m {} -a {}",
            q(&repo.join("ops/ansible").display().to_string()),
            q(&crate::settings::aws_profile(repo)),
            q(&self.group),
            self.inventory_args(repo),
            module,
            q(&args.to_string())
        )
    }

    /// Copy `remote` on the core router to `local` on this machine.
    pub fn fetch_cmd(&self, repo: &Path, remote: &str, local: &Path) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.fetch",
            serde_json::json!({"src": remote, "dest": local.display().to_string(), "flat": true}),
        )
    }

    /// What `remote` on the core router is, without following a symbolic
    /// link (`ansible.builtin.stat`, `follow=no`).
    pub fn stat_cmd(&self, repo: &Path, remote: &str) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.stat",
            serde_json::json!({"path": remote, "follow": false, "get_checksum": false, "get_mime": false, "get_attributes": false}),
        )
    }

    /// Every symbolic link in the folder `remote` on the core router, hidden
    /// ones and those in its subfolders included (`ansible.builtin.find`).
    pub fn links_cmd(&self, repo: &Path, remote: &str) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.find",
            serde_json::json!({"paths": remote, "file_type": "link", "hidden": true, "recurse": true, "follow": false}),
        )
    }

    /// Copy `local` from this machine to `remote` on the core router.
    pub fn place_cmd(&self, repo: &Path, local: &Path, remote: &str) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.copy",
            serde_json::json!({"src": local.display().to_string(), "dest": remote}),
        )
    }

    pub fn route(&self) -> String {
        format!(
            "the goat-zenoh role's play {} on [{}] in {} (site_id {})",
            self.play, self.group, self.inventory, self.site_id
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn the_role_core_comes_from_the_group_whose_vars_configure_the_role() {
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/inventory/zagros-site.ini",
                "[edge]\nzagros-edge ansible_host=192.0.2.20\n",
            ),
        ]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert_eq!(
            c,
            RoleCore {
                group: "core_router".into(),
                inventory: "inventory/core-router.ini".into(),
                site_id: "zagros".into(),
                play: "zenoh-deploy.yml".into(),
                machines: 1,
            }
        );
        let cmd = c.play_cmd(r.path(), true);
        assert!(cmd.contains("-i 'inventory/core-router.ini' -e target='core_router' -e site_id='zagros' 'zenoh-deploy.yml' --check --diff"), "{cmd}");
        assert!(!c.play_cmd(r.path(), false).contains("--check"));
    }

    /// A core whose fleet pins deploy the router with another play is
    /// refused: the admission subset is listed for zenoh-deploy.yml.
    #[test]
    fn a_core_deployed_by_another_play_is_refused() {
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/router-deploy.yml", "- hosts: \"{{ target | mandatory }}\"\n"),
            (
                "ops/pins/fleet-pins.yaml",
                "components:\n  zenoh-router:\n    var: zenoh_router_image\n    deploy_playbook: router-deploy.yml\n",
            ),
        ]);
        let e = find(r.path(), "xab_core").unwrap_err();
        assert!(
            e.contains("router-deploy.yml") && e.contains("zenoh-deploy.yml"),
            "{e}"
        );
    }

    #[test]
    fn the_org_fragment_path_is_the_roles_with_site_id_and_stack_put_in() {
        let role = ("ops/ansible/roles/goat-zenoh/defaults/main.yml", "zenoh_router_image: x\nzenoh_stack: \"{{ site_id }}-zenoh\"   # a comment\ngoat_zenoh_acl_org_path: \"/etc/{{ zenoh_stack }}/acl-org-fragment.json5\"\n");
        let r = checkout(&[INV, GV, role]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert_eq!(c.machines, 1);
        assert_eq!(
            c.role_value(r.path(), "goat_zenoh_acl_org_path").unwrap(),
            "/etc/zagros-zenoh/acl-org-fragment.json5"
        );
        let fetch = c.fetch_cmd(
            r.path(),
            "/etc/zagros-zenoh/acl-org-fragment.json5",
            Path::new("/w/fetched/org.json5"),
        );
        assert!(fetch.contains("ansible 'core_router' -i 'inventory/core-router.ini' -b -m ansible.builtin.fetch -a '{\"src\":\"/etc/zagros-zenoh/acl-org-fragment.json5\",\"dest\":\"/w/fetched/org.json5\",\"flat\":true}'"), "{fetch}");
        let place = c.place_cmd(
            r.path(),
            Path::new("/w/staged/org.json5"),
            "/etc/zagros-zenoh/acl-org-fragment.json5",
        );
        assert!(place.contains("-m ansible.builtin.copy -a '{\"src\":\"/w/staged/org.json5\",\"dest\":\"/etc/zagros-zenoh/acl-org-fragment.json5\"}'"), "{place}");
        // The group's own value wins; a template the role does not resolve here is refused.
        let gv = ("ops/ansible/group_vars/core_router/zenoh.yml", "zenoh_router_image: x\nsite_id: zagros\ngoat_zenoh_acl_org_path: /srv/zenoh/org.json5\nzenoh_stack: \"{{ other }}\"\n");
        let r = checkout(&[INV, gv, role]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert_eq!(
            c.role_value(r.path(), "goat_zenoh_acl_org_path").unwrap(),
            "/srv/zenoh/org.json5"
        );
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: x\nsite_id: zagros\nzenoh_stack: \"{{ other }}\"\n",
            ),
            role,
        ]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert!(c
            .role_value(r.path(), "goat_zenoh_acl_org_path")
            .unwrap_err()
            .contains("(GB-236)"));
    }

    #[test]
    fn no_group_configuring_the_role_finds_nothing() {
        let r = checkout(&[INV]);
        assert_eq!(find(r.path(), "xab_core").unwrap(), None);
    }

    #[test]
    fn site_id_from_a_site_hosts_group_name_else_refused() {
        let r = checkout(&[
            (
                "ops/ansible/inventory/mgmt.ini",
                "[zagros_hosts]\nh1 ansible_host=192.0.2.10\n",
            ),
            (
                "ops/ansible/group_vars/zagros_hosts/zenoh.yml",
                "zenoh_router_image: x\n",
            ),
        ]);
        assert_eq!(
            find(r.path(), "xab_core").unwrap().unwrap().site_id,
            "zagros"
        );
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: x\n",
            ),
        ]);
        let e = find(r.path(), "xab_core").unwrap_err();
        assert!(
            e.contains("(GB-236)") && e.contains("declare site_id in group_vars/core_router/"),
            "{e}"
        );
    }

    #[test]
    fn several_role_groups_are_narrowed_by_the_peerings_core_address_or_refused() {
        let two = ("ops/ansible/inventory/core-router.ini", "[core_router]\nzagros-core ansible_host=192.0.2.10\n[spare_router]\nspare ansible_host=192.0.2.11\n");
        let gv2 = (
            "ops/ansible/group_vars/spare_router.yml",
            "zenoh_router_image: y\nsite_id: spare\n",
        );
        let r = checkout(&[two, GV, gv2]);
        let e = find(r.path(), "xab_core").unwrap_err();
        assert!(
            e.contains("(GB-236)")
                && e.contains("[core_router] in inventory/core-router.ini")
                && e.contains("[spare_router]"),
            "{e}"
        );
        let r = checkout(&[
            two,
            GV,
            gv2,
            (
                "ops/ansible/inventory/peering-xab_edge.ini",
                "[xab_core]\nzagros-core-xab ansible_host=192.0.2.10\n",
            ),
        ]);
        assert_eq!(
            find(r.path(), "xab_core").unwrap().unwrap().group,
            "core_router"
        );
    }

    /// A goatlite's group_vars carry a rendered pins.yml that sets every
    /// component's image variable, each with a deploy play of its own. The
    /// core router's play is the one whose variable the goat-zenoh role reads.
    #[test]
    fn the_play_is_the_role_variables_when_pins_yml_sets_every_image() {
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/pins/fleet-pins.yaml",
                "components:\n  zenoh-router:\n    var: zenoh_router_image\n    ledger_component: zagros-zenoh\n    deploy_playbook: zenoh-deploy.yml\n  portal:\n    var: portal_image\n    deploy_playbook: portal-deploy.yml\n",
            ),
            ("ops/ansible/portal-deploy.yml", "- hosts: \"{{ target | mandatory }}\"\n"),
            (
                "ops/ansible/group_vars/core_router/pins.yml",
                "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nportal_image: \"ghcr.io/example-org/portal@sha256:00\"\n",
            ),
        ]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert_eq!(c.play, "zenoh-deploy.yml");
    }

    #[test]
    fn no_deploy_play_for_the_groups_image_variable_is_refused() {
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_sovereign_peerings: []\nsite_id: zagros\n",
            ),
        ]);
        let e = find(r.path(), "xab_core").unwrap_err();
        assert!(e.contains("(GB-236)") && e.contains("fleet pin"), "{e}");
    }

    #[test]
    fn a_slot_pool_core_is_read_from_the_groups_own_value_else_the_roles_default() {
        let core = |gv: &str| {
            let r = checkout(&[INV, ("ops/ansible/group_vars/core_router/zenoh.yml", gv)]);
            let c = find(r.path(), "zagros_core").unwrap().unwrap();
            c.slot_pool(r.path())
        };
        let base = "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: zagros\n";
        assert!(
            !core(base),
            "the role's default (none here) is not slot-pool"
        );
        assert!(core(&format!(
            "{base}zenoh_identity_model: per-uuid-slot-pool\n"
        )));
        assert!(core(&format!(
            "{base}zenoh_identity_model: \"per-uuid-slot-pool\"\n"
        )));
        assert!(!core(&format!("{base}zenoh_identity_model: per-vendor\n")));
        assert!(
            !core(&format!(
                "{base}zenoh_identity_model: \"{{{{ model }}}}\"\n"
            )),
            "a templated value is not guessed"
        );
        // The role's default decides when the group sets none.
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/roles/goat-zenoh/defaults/main.yml",
                "zenoh_router_image: \"x\"\nzenoh_identity_model: \"per-uuid-slot-pool\"\n",
            ),
        ]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        assert!(c.slot_pool(r.path()));
    }

    #[test]
    fn the_dry_run_vars_go_before_the_play_and_override_the_groups_files() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        let cmd = c.check_cmd_with_vars(r.path(), Path::new("/w/admission/run/vars.json"));
        assert!(
            cmd.ends_with(
                "-e site_id='zagros' -e '@/w/admission/run/vars.json' --tags 'zenoh-admit' 'zenoh-deploy.yml' --check --diff"
            ),
            "{cmd}"
        );
        assert_eq!(
            c.play_cmd(r.path(), true),
            cmd.replace("-e '@/w/admission/run/vars.json' --tags 'zenoh-admit' ", "")
                .replace(
                    &format!("export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && "),
                    ""
                )
        );
    }

    #[test]
    fn the_dry_runs_raise_ansibles_diff_size_limit() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        for cmd in [
            c.check_cmd_with_vars(r.path(), Path::new("/w/vars.json")),
            c.check_cmd_full_diff(r.path()),
        ] {
            assert!(
                cmd.starts_with(&format!(
                    "export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && cd "
                )),
                "{cmd}"
            );
        }
    }

    /// group_vars/all.yml declares goat_controller_state_dir as
    /// `{{ lookup('env', 'HOME') }}/.goat/state`; goat_leaf.py renders that form
    /// itself, so the leaf path is read the same way. Any other template is
    /// still refused (GB-236), not guessed.
    #[test]
    fn the_leaf_under_a_state_dir_in_the_controllers_home_is_read_as_goat_leaf_reads_it() {
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let plugin =
            std::fs::read_to_string(real.join("ops/ansible/filter_plugins/goat_leaf.py")).unwrap();
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/filter_plugins/goat_leaf.py", plugin.as_str()),
        ]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        set_test_inventory_list(Some(
            serde_json::json!({"core_router": {"hosts": ["zagros-core"]}}),
        ));
        let state = |v: &str| {
            set_test_host_vars(Some(Ok([(
                "goat_controller_state_dir".to_string(),
                serde_json::Value::String(v.to_string()),
            )]
            .into_iter()
            .collect())));
            c.leaf_path(r.path(), "zenoh_router_leaf_cert_path", "router-cert.pem")
        };
        let p = state("{{ lookup('env', 'HOME') }}/.goat/state").unwrap();
        let shown = p.display().to_string();
        assert!(
            shown.ends_with("/.goat/state/zagros-leaves/router-cert.pem")
                && !shown.contains('~')
                && !shown.contains("{{"),
            "{shown}"
        );
        let e = state("{{ goat_state_root }}/goat").unwrap_err();
        assert!(
            e.contains("GB-236")
                && e.contains("goat_controller_state_dir")
                && e.contains("goat_state_root"),
            "{e}"
        );
        set_test_host_vars(None);
        set_test_inventory_list(None);
    }

    #[test]
    fn the_mode_is_the_machines_as_the_inventory_resolves_it() {
        let vars = |pairs: &[(&str, &str)]| {
            Some(Ok(pairs
                .iter()
                .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.to_string())))
                .collect()))
        };
        // The group's files say per-vendor, the machine resolves slot-pool
        // (a host_vars file, a parent group): slot-pool.
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: zagros\nzenoh_identity_model: per-vendor\n",
            ),
        ]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        set_test_inventory_list(Some(
            serde_json::json!({"core_router": {"hosts": ["zagros-core"]}}),
        ));
        assert_eq!(
            c.host(r.path()).as_deref(),
            Some("zagros-core"),
            "the one machine asked about"
        );
        set_test_host_vars(vars(&[("zenoh_identity_model", SLOT_POOL)]));
        assert!(c.slot_pool(r.path()));
        // The group's files say slot-pool, the machine resolves per-vendor.
        let r2 = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: zagros\nzenoh_identity_model: per-uuid-slot-pool\n",
            ),
        ]);
        let c2 = find(r2.path(), "zagros_core").unwrap().unwrap();
        set_test_host_vars(vars(&[("zenoh_identity_model", "per-vendor")]));
        assert!(!c2.slot_pool(r2.path()));
        // A templated value stays not slot-pool, whatever the default says.
        let r3 = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/roles/goat-zenoh/defaults/main.yml",
                "zenoh_router_image: \"x\"\nzenoh_identity_model: \"per-uuid-slot-pool\"\ngoat_zenoh_config_path: \"/etc/{{ zenoh_stack }}/config.json5\"\nzenoh_stack: \"{{ site_id }}-zenoh\"\n",
            ),
        ]);
        let c3 = find(r3.path(), "zagros_core").unwrap().unwrap();
        set_test_host_vars(vars(&[("zenoh_identity_model", "{{ model }}")]));
        assert!(!c3.slot_pool(r3.path()));
        // Absent from the inventory: the role's default, with the stack put in.
        set_test_host_vars(vars(&[("site_id", "zagros")]));
        assert!(c3.slot_pool(r3.path()));
        assert_eq!(
            c3.resolved(r3.path(), "goat_zenoh_config_path").unwrap(),
            "/etc/zagros-zenoh/config.json5"
        );
        set_test_host_vars(vars(&[("zenoh_stack", "zagros-zfab")]));
        assert_eq!(
            c3.resolved(r3.path(), "goat_zenoh_config_path").unwrap(),
            "/etc/zagros-zfab/config.json5"
        );
        set_test_host_vars(None);
        set_test_inventory_list(None);
    }

    /// The core group's machines are the ones Ansible lists: host ranges
    /// expanded and child groups' machines counted; when the inventory
    /// cannot be read, the group's own lines, and the mode says so.
    #[test]
    fn the_core_groups_machines_are_the_ones_ansible_lists() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        set_test_inventory_list(Some(serde_json::json!({
            "core_router": {"hosts": ["zagros-core"], "children": ["extra"]},
            "extra": {"hosts": ["zagros-core2", "zagros-core"], "children": ["core_router"]},
        })));
        assert_eq!(c.hosts(r.path()), ["zagros-core", "zagros-core2"]);
        assert_eq!(c.host(r.path()), None, "two machines: no one machine");
        set_test_inventory_list(None);
        let (h, listed) = c.hosts_listed(r.path());
        assert!(h.is_empty(), "never the inventory file's own lines: {h:?}");
        assert!(listed.is_err());
        set_test_host_vars(None);
        assert!(c.mode(r.path()).1.unwrap().contains("could not be read"));
    }

    /// The walk reads tags and meta dependencies as Ansible does: a string
    /// of tags split at its commas; a meta dependency's main.yml, whatever
    /// `tasks_from` its entry names; and a role's meta dependencies when one
    /// of its other task files is included.
    #[test]
    fn the_tag_walk_reads_tags_and_meta_dependencies_as_ansible_does() {
        let d = tempfile::tempdir().unwrap();
        let files: &[(&str, &str)] = &[
            ("play.yml", "- hosts: all\n  roles: [a]\n"),
            ("roles/a/meta/main.yml", "dependencies:\n  - role: b\n    tasks_from: other\n"),
            ("roles/a/tasks/main.yml", "- name: A comma\n  tags: \"zenoh-admit, probe\"\n  ansible.builtin.debug: {}\n- name: A include\n  ansible.builtin.include_role:\n    name: c\n    tasks_from: sub\n"),
            ("roles/b/tasks/main.yml", "- name: B main\n  tags: [zenoh-admit]\n  ansible.builtin.debug: {}\n"),
            ("roles/b/tasks/other.yml", "- name: B other\n  ansible.builtin.debug: {}\n"),
            ("roles/c/meta/main.yml", "dependencies: [d]\n"),
            ("roles/c/tasks/main.yml", "- name: C main\n  ansible.builtin.debug: {}\n"),
            ("roles/c/tasks/sub.yml", "- name: C sub\n  ansible.builtin.debug: {}\n"),
            ("roles/d/tasks/main.yml", "- name: D main\n  tags: [zenoh-admit]\n  ansible.builtin.debug: {}\n"),
        ];
        for (rel, text) in files {
            let f = d.path().join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        let got: Vec<(String, String, BTreeSet<String>)> = play_tasks_in(d.path(), "play.yml")
            .into_iter()
            .map(|(r, t, tags)| {
                (
                    r,
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string(),
                    tags,
                )
            })
            .collect();
        let names: Vec<&str> = got.iter().map(|(_, n, _)| n.as_str()).collect();
        let tags = |n: &str| {
            got.iter()
                .find(|(_, x, _)| x == n)
                .map(|(_, _, t)| t.clone())
        };
        assert_eq!(
            tags("A comma"),
            Some(["probe".to_string(), "zenoh-admit".to_string()].into()),
            "{got:?}"
        );
        assert!(
            names.contains(&"B main") && !names.contains(&"B other"),
            "{names:?}"
        );
        assert!(
            names.contains(&"C sub") && names.contains(&"D main"),
            "{names:?}"
        );
    }

    /// The two dry runs and the restart run the subset; the role's whole play
    /// (the back-out's) does not.
    #[test]
    fn admission_runs_the_tagged_subset_only() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        for cmd in [
            c.check_cmd_with_vars(r.path(), Path::new("/w/vars.json")),
            c.check_cmd_full_diff(r.path()),
            c.admit_restart_cmd(r.path()),
        ] {
            assert!(cmd.contains(" --tags 'zenoh-admit'"), "{cmd}");
        }
        assert!(!c.admit_restart_cmd(r.path()).contains("--check"));
        assert!(!c.play_cmd(r.path(), false).contains("--tags"));
    }

    /// Every module call passes its arguments as JSON, so a value holding a
    /// space, '=', a quote or a backslash stays one value and adds no key.
    #[test]
    fn every_module_call_passes_its_arguments_as_json() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        let v = "/x y=z src=/w \"q' \\b";
        let arg = |cmd: &str| -> serde_json::Value {
            let a = cmd.rsplit_once(" -a ").unwrap().1;
            let inner = a
                .strip_prefix('\'')
                .and_then(|x| x.strip_suffix('\''))
                .unwrap_or_else(|| panic!("{cmd}"))
                .replace(r"'\''", "'");
            serde_json::from_str(&inner).unwrap_or_else(|e| panic!("{cmd}: {e}"))
        };
        let f = arg(&c.fetch_cmd(r.path(), v, Path::new(v)));
        assert_eq!(f, serde_json::json!({"src": v, "dest": v, "flat": true}));
        let p = arg(&c.place_cmd(r.path(), Path::new(v), v));
        assert_eq!(p, serde_json::json!({"src": v, "dest": v}));
        let s = arg(&c.stat_cmd(r.path(), v));
        assert_eq!(
            (&s["path"], &s["follow"]),
            (&serde_json::json!(v), &serde_json::json!(false))
        );
        let l = arg(&c.links_cmd(r.path(), v));
        assert_eq!(
            (&l["paths"], &l["file_type"]),
            (&serde_json::json!(v), &serde_json::json!("link"))
        );
        let i = arg(&c.inspect_cmd(r.path(), v));
        assert_eq!(i, serde_json::json!({"argv": ["docker", "inspect", v]}));
    }

    /// A path the inventory gives must be in clean absolute form, and no
    /// value may hold a Jinja statement or comment: each is refused, naming
    /// the variable (GB-236).
    #[test]
    fn an_inventory_value_that_is_not_plain_is_refused() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        let vars = |k: &str, v: &str| {
            let mut m = serde_json::Map::new();
            m.insert(k.into(), serde_json::json!(v));
            m
        };
        for (k, v) in [
            ("goat_zenoh_compose_path", "/opt/a.yml src=/opt/b.yml"),
            ("goat_zenoh_tls_dir", "/etc/x/tls=y"),
            ("goat_zenoh_tls_dir", "/etc/x/../tls"),
            ("goat_zenoh_tls_dir", "/etc/x/tls/"),
            ("goat_zenoh_tls_dir", "etc/x/tls"),
            (
                "goat_zenoh_config_path",
                "/etc/{% if a %}x{% endif %}/c.json5",
            ),
            ("goat_zenoh_config_path", "/etc/{# c #}x/c.json5"),
            ("zenoh_stack", "xaa {# c #}"),
        ] {
            let e = c.value_in(r.path(), &vars(k, v), k).expect_err(v);
            assert!(e.contains("GB-236") && e.contains(k), "{v}: {e}");
        }
        assert_eq!(
            c.value_in(
                r.path(),
                &vars("goat_zenoh_tls_dir", "/etc/x-y_z/t.ls"),
                "goat_zenoh_tls_dir"
            ),
            Ok("/etc/x-y_z/t.ls".to_string())
        );
    }
}
