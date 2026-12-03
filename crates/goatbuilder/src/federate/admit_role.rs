//! Phase 10's admission on a core deployed by the goat-zenoh role
//! (docs/design/goatbuilder.md, "Admission on a goat-zenoh role core").
//!
//! A core the goat-zenoh role deploys is already declared: an inventory group
//! of the site inventory whose group_vars configure the role, the play that
//! runs the role (the fleet pin of the component whose image variable those
//! group_vars set, `deploy_playbook:`), and the role's own `site_id`. This
//! finds that declaration, so admission restarts the core by running the
//! role's play on that group with `-e target=<group> -e site_id=<site_id>`
//! (`--check --diff` for the dry run), with no restart command typed for it.
//!
//! Used only when the deployment names no route of its own (FED_CORE_PLAY or
//! FED_CORE_RESTART stay overrides). Nothing found: admission asks for those
//! settings as before. Found but not resolvable (several groups, no
//! `site_id`, no play): refused with GB-236, naming what was looked for and
//! where.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The goat-zenoh role's `zenoh_identity_model` for a core that renders its
/// whole access control from the role's template (no org fragment).
pub const SLOT_POOL: &str = "per-uuid-slot-pool";

/// The diff an `ansible-playbook --check --diff` run printed for the file
/// `path`: every block from its `--- before: <path>` line up to the task's
/// result line (`changed:`, `ok:`, `fatal:` ...), the next task or the next
/// diff, with colour codes and trailing blank lines taken out. Ansible names
/// the rendered side by a temporary path that differs on every run, so its
/// `+++ after: <path>` line is kept as `+++ after` alone: the same inputs
/// give the same text. Empty when the run would not change the file.
pub fn file_diff(output: &str, path: &str) -> String {
    let colour = regex::Regex::new("\x1b\\[[0-9;]*m").expect("regex");
    let clean = colour.replace_all(output, "");
    let start = format!("--- before: {path}");
    // Ansible's own lines start at the first column; a line of the diff
    // starts with ' ', '+', '-', '@' or '\\', so a configuration line that
    // reads like one ("ok: [", "TASK [") never ends the block.
    let ends = |l: &str| {
        [
            "changed: [",
            "ok: [",
            "fatal: [",
            "failed: [",
            "skipping: [",
        ]
        .iter()
        .any(|p| l.starts_with(p))
            || l.starts_with("TASK [")
            || l.starts_with("RUNNING HANDLER [")
            || l.starts_with("PLAY ")
            || l.starts_with("--- before")
    };
    let mut out = String::new();
    let mut block: Option<Vec<&str>> = None;
    for line in clean.lines() {
        if let Some(b) = block.as_mut() {
            if !ends(line) {
                let line = line.trim_end_matches('\r');
                b.push(if b.len() == 1 && line.starts_with("+++ after") {
                    "+++ after"
                } else {
                    line
                });
                continue;
            }
            while b.last().is_some_and(|l| l.trim().is_empty()) {
                b.pop();
            }
            for l in b.drain(..) {
                out.push_str(l);
                out.push('\n');
            }
            block = None;
        }
        if line.trim_end() == start {
            block = Some(vec![line.trim_end()]);
        }
    }
    if let Some(mut b) = block {
        while b.last().is_some_and(|l| l.trim().is_empty()) {
            b.pop();
        }
        for l in b {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// `ANSIBLE_MAX_DIFF_SIZE` for the core router's dry runs. Ansible prints no
/// diff for a file larger than 104448 bytes by default ("diff skipped"), and a
/// slot-pool core's configuration renders larger than that.
pub const MAX_DIFF_SIZE: &str = "16777216";

/// The core configuration's diff from a slot-pool role core's dry run, split
/// into the hunks that change this partner's rules and every other hunk.
#[derive(Debug, Clone, PartialEq)]
pub struct DryRunDiff {
    /// The `--- before` / `+++ after` lines.
    pub header: String,
    /// The hunks whose changed lines name this partner (`sovereign-<them>`,
    /// `sovereign_from_<them>`, or its CN).
    pub partner: Vec<String>,
    /// Every other hunk: what a fresh render of the role changes besides this
    /// admission (slots the portal assigned since the last deploy, say).
    pub other: Vec<String>,
}

impl DryRunDiff {
    /// The partner's hunks as the approval binds them: each `@@ -a,b +c,d @@`
    /// line kept as `@@`, so a hunk moved by another change elsewhere in the
    /// file is the same hunk.
    pub fn bound(&self) -> String {
        let at = regex::Regex::new(r"^@@ [^@]* @@").expect("regex");
        self.partner
            .iter()
            .map(|h| {
                h.lines()
                    .map(|l| format!("{}\n", at.replace(l, "@@")))
                    .collect::<String>()
            })
            .collect()
    }

    /// The header and the partner's hunks, as the summary shows them.
    pub fn shown(&self) -> String {
        if self.partner.is_empty() {
            return String::new();
        }
        format!("{}{}", self.header, self.partner.concat())
    }

    /// The other hunks, as the summary shows them.
    pub fn other_text(&self) -> String {
        self.other.concat()
    }
}

/// The sovereign ids a line names: in a rule, subject or store id
/// (`sovereign-<id>`, `sovereign-<id>-w`, `sovereign_from_<id>` ...), each
/// resolved to the longest of `known` it starts with (so `sovereign-xa-b-w`
/// is `xa-b`, not `xa`, when both are known), and as a CN of `known`.
fn sovereigns_in(line: &str, known: &[(String, String)]) -> BTreeSet<String> {
    let re = regex::Regex::new(r"sovereign(?:-|_from_)([a-z0-9][a-z0-9-]*)").expect("regex");
    let suffixes = [
        "-w-interest",
        "-w",
        "-r-interest",
        "-r",
        "-rp-r-interest",
        "-rp-r",
        "-rp-w-interest",
        "-rp-w",
        "-republisher",
    ];
    let mut out = BTreeSet::new();
    for c in re.captures_iter(line) {
        let tail = &c[1];
        let id = known
            .iter()
            .map(|(s, _)| s.as_str())
            .filter(|s| tail == *s || tail.starts_with(&format!("{s}-")))
            .max_by_key(|s| s.len())
            .map(String::from)
            .unwrap_or_else(|| {
                suffixes
                    .iter()
                    .find_map(|x| tail.strip_suffix(x))
                    .unwrap_or(tail)
                    .to_string()
            });
        out.insert(id);
    }
    for (s, cn) in known {
        if !cn.is_empty() && line.contains(&format!("\"{cn}\"")) {
            out.insert(s.clone());
        }
    }
    out
}

/// A slot-pool role core's dry run, read: the diff of `path` split into this
/// partner's hunks and the others ([`DryRunDiff`]). `known` is every
/// (sovereign, CN) the staged and the declared `zenoh_sovereign_peerings`
/// name, `them` among them. Refused, with the reason: a diff Ansible skipped
/// ("diff skipped"), the role's render of the configuration skipped on the
/// host, and a hunk that adds or removes another sovereign's rules, which is
/// another admission's change and never carried in this one.
pub fn dry_run_diff(
    output: &str,
    path: &str,
    them: &str,
    known: &[(String, String)],
) -> Result<DryRunDiff, String> {
    let colour = regex::Regex::new("\x1b\\[[0-9;]*m").expect("regex");
    let clean = colour.replace_all(output, "");
    // The render task's own output: from its `TASK [` line to the next task.
    let mut render = false;
    for l in clean.lines() {
        if l.starts_with("TASK [") || l.starts_with("RUNNING HANDLER [") || l.starts_with("PLAY ") {
            render = l.starts_with("TASK [") && l.contains("Render zenoh config.json5");
        } else if render && l.contains("diff skipped") {
            return Err(format!(
                "Ansible printed no diff of {path} ('{}'), so what the core would load cannot be shown",
                l.trim()
            ));
        } else if render && l.starts_with("skipping: [") {
            return Err(format!(
                "the role skipped rendering {path} on the core host ('{}'), so it would not load these rules",
                l.trim()
            ));
        }
    }
    let diff = file_diff(output, path);
    let mut header = String::new();
    let mut hunks: Vec<String> = Vec::new();
    for l in diff.lines() {
        if l.starts_with("@@") {
            hunks.push(String::new());
        }
        match hunks.last_mut() {
            Some(h) => {
                h.push_str(l);
                h.push('\n');
            }
            None => {
                header.push_str(l);
                header.push('\n');
            }
        }
    }
    let (mut partner, mut other) = (Vec::new(), Vec::new());
    for h in hunks {
        let named: BTreeSet<String> = h
            .lines()
            .filter(|l| l.starts_with('+') || l.starts_with('-'))
            .flat_map(|l| sovereigns_in(l, known))
            .collect();
        let others: Vec<&String> = named.iter().filter(|s| s.as_str() != them).collect();
        if !others.is_empty() {
            return Err(format!(
                "the dry run also adds or removes the rules of {}, which is another admission's change and never carried in this one",
                others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        if named.contains(them) {
            partner.push(h);
        } else {
            other.push(h);
        }
    }
    Ok(DryRunDiff {
        header,
        partner,
        other,
    })
}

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
        for (g, ms) in super::site_hosts::groups(&text) {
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
    for (file, text) in super::site_hosts::site_inventories(repo) {
        for (g, ms) in super::site_hosts::groups(&text) {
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
    let site_id = super::preflight::group_var(repo, &group, "site_id")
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
    Ok(Some(RoleCore {
        group,
        inventory,
        site_id,
        play,
        machines: addrs.len(),
    }))
}

/// A plain value of the goat-zenoh role's defaults.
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

impl RoleCore {
    /// The role's play on the core group, from `ops/ansible`, as admission's
    /// dry run (`check`) or restart.
    pub fn play_cmd(&self, repo: &Path, check: bool) -> String {
        self.play_cmd_with(repo, check, None)
    }

    /// The role's dry run (`--check --diff`) with the variables in `vars`
    /// given as extra variables (`-e @<vars>`), which override what the
    /// group's own files set: what the play would render once they are placed.
    /// Ansible's diff size limit is raised ([`MAX_DIFF_SIZE`]).
    pub fn check_cmd_with_vars(&self, repo: &Path, vars: &Path) -> String {
        format!(
            "export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && {}",
            self.play_cmd_with(repo, true, Some(vars))
        )
    }

    /// The role's dry run with Ansible's diff size limit raised
    /// ([`MAX_DIFF_SIZE`]), so a large configuration's diff is printed.
    pub fn check_cmd_full_diff(&self, repo: &Path) -> String {
        format!(
            "export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && {}",
            self.play_cmd_with(repo, true, None)
        )
    }

    fn play_cmd_with(&self, repo: &Path, check: bool, vars: Option<&Path>) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        format!(
            "cd {} && OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/with-aws {} -- ../scripts/ansible-preflight.sh -i {} -e target={} -e site_id={} {}{}{}",
            q(&repo.join("ops/ansible").display().to_string()),
            q(&crate::settings::aws_profile(repo)),
            q(&self.inventory),
            q(&self.group),
            q(&self.site_id),
            vars.map(|v| format!("-e {} ", q(&format!("@{}", v.display()))))
                .unwrap_or_default(),
            q(&self.play),
            if check { " --check --diff" } else { "" }
        )
    }

    /// Whether the role runs this core in per-uuid-slot-pool mode
    /// (`zenoh_identity_model` as the machine resolves it, [`Self::resolved`]).
    /// Such a core keeps no org fragment: the role renders its whole access
    /// control from config.json5.j2, each partner's rules from
    /// `zenoh_sovereign_peerings`. A value that does not resolve to a plain
    /// one is not taken to be this mode.
    pub fn slot_pool(&self, repo: &Path) -> bool {
        self.resolved(repo, "zenoh_identity_model")
            .is_ok_and(|v| v.trim().trim_matches(['"', '\'']) == SLOT_POOL)
    }

    /// The group's one machine, by its inventory name.
    pub fn host(&self, repo: &Path) -> Option<String> {
        let text = std::fs::read_to_string(repo.join("ops/ansible").join(&self.inventory)).ok()?;
        let ms: Vec<String> = super::site_hosts::groups(&text)
            .into_iter()
            .filter(|(g, _)| *g == self.group)
            .flat_map(|(_, ms)| ms.into_iter().map(|m| m.name))
            .collect();
        match ms.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// The machine's variables as Ansible's inventory resolves them, from
    /// `ops/ansible`: `ansible-inventory -i <inventory> --playbook-dir .
    /// --host <machine>` (host_vars, the group_vars of every group it is in,
    /// `all`, and the inventory's own). Unit tests give them through
    /// [`set_test_host_vars`] instead.
    pub fn host_vars(
        &self,
        repo: &Path,
    ) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        #[cfg(test)]
        {
            let _ = repo;
            TEST_HOST_VARS
                .with(|t| t.borrow().clone())
                .unwrap_or_else(|| Err("no inventory in a unit test".into()))
        }
        #[cfg(not(test))]
        {
            let host = self.host(repo).ok_or_else(|| {
                format!(
                    "[{}] in {} does not hold exactly one machine",
                    self.group, self.inventory
                )
            })?;
            let out = crate::federate::runenv::command("ansible-inventory")
                .args([
                    "-i",
                    self.inventory.as_str(),
                    "--playbook-dir",
                    ".",
                    "--host",
                    host.as_str(),
                ])
                .current_dir(repo.join("ops/ansible"))
                .stderr(std::process::Stdio::null())
                .output()
                .map_err(|e| format!("ansible-inventory could not start ({e})"))?;
            if !out.status.success() {
                return Err(format!(
                    "ansible-inventory --host {host} exited {}",
                    out.status.code().unwrap_or(1)
                ));
            }
            serde_json::from_slice::<serde_json::Value>(&out.stdout)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .ok_or_else(|| format!("ansible-inventory --host {host} printed no object"))
        }
    }

    /// A variable as the core machine resolves it: the inventory's value for
    /// it ([`Self::host_vars`]), else the role's default, with
    /// `{{ zenoh_stack }}` and `{{ site_id }}` put in (`site_id` is the one the
    /// play passes). Anything else templated is not guessed. When the
    /// inventory cannot be read (no ansible-inventory, a vault it cannot
    /// open), the group's own files decide, as [`Self::role_value`].
    pub fn resolved(&self, repo: &Path, key: &str) -> Result<String, String> {
        match self.host_vars(repo) {
            Ok(vars) => self.value_in(repo, &vars, key),
            Err(_) => self.role_value(repo, key),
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
        Ok(v)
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
                super::preflight::group_var(repo, &self.group, k)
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
        Ok(v)
    }

    /// One Ansible module call on the group's machine, as the play reaches it.
    fn module_cmd(&self, repo: &Path, module: &str, args: &str) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        format!(
            "cd {} && OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/with-aws {} -- ansible {} -i {} -b -m {} -a {}",
            q(&repo.join("ops/ansible").display().to_string()),
            q(&crate::settings::aws_profile(repo)),
            q(&self.group),
            q(&self.inventory),
            module,
            q(args)
        )
    }

    /// Copy `remote` on the core router to `local` on this machine.
    pub fn fetch_cmd(&self, repo: &Path, remote: &str, local: &Path) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.fetch",
            &format!("src={remote} dest={} flat=yes", local.display()),
        )
    }

    /// Copy `local` from this machine to `remote` on the core router.
    pub fn place_cmd(&self, repo: &Path, local: &Path, remote: &str) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.copy",
            &format!("src={} dest={remote}", local.display()),
        )
    }

    pub fn route(&self) -> String {
        format!(
            "the goat-zenoh role's play {} on [{}] in {} (site_id {})",
            self.play, self.group, self.inventory, self.site_id
        )
    }
}

/// The CN the partner's edge presents, from the subjects of the agreement's
/// access-control fragment (`cert_common_names`). The fragment also names our
/// own outbound republisher (`fed.<us>.<them>.republisher.01`,
/// `compose::republisher_cn`), which is not the partner; it is left out. When
/// the agreement names the partner's edge leaf (`parties[].peering_cn` of the
/// partner, `agreed`), that is the CN, and the fragment must name it as its
/// one partner subject. Without it, the fragment's one partner subject is.
/// Refused when the fragment names no partner subject, or several.
pub fn fragment_cn(fragment: &str, agreed: Option<&str>) -> Result<String, String> {
    let re = regex::Regex::new(r#"cert_common_names\s*:\s*\[([^\]]*)\]"#).expect("regex");
    let q = regex::Regex::new(r#""([^"]+)""#).expect("regex");
    let mut cns: Vec<String> = Vec::new();
    for c in re.captures_iter(fragment) {
        for n in q.captures_iter(&c[1]) {
            if !cns.contains(&n[1].to_string()) {
                cns.push(n[1].to_string());
            }
        }
    }
    let partner: Vec<&String> = cns
        .iter()
        .filter(|c| !c.contains(".republisher."))
        .collect();
    match (partner.as_slice(), agreed) {
        (_, Some(a)) if partner.len() == 1 && partner[0] == a => Ok(a.to_string()),
        (_, Some(a)) if partner.iter().any(|c| c.as_str() == a) => Err(format!(
            "the fragment names several partner subject CNs: {}",
            partner.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ")
        )),
        (_, Some(a)) if !cns.is_empty() => Err(format!(
            "the fragment names no subject with the CN the agreement gives the partner's edge ({a}); it names {}",
            cns.join(", ")
        )),
        ([one], None) => Ok((*one).clone()),
        ([], _) => Err("the fragment names no partner subject CN (cert_common_names)".into()),
        (many, _) => Err(format!(
            "the fragment names several partner subject CNs: {}",
            many.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// The file admission writes the core's admission of the partner into, in
/// the goat-zenoh role's own declarations: `group_vars/<group>/peerings.yml`.
pub fn peerings_file(repo: &Path, group: &str) -> PathBuf {
    repo.join("ops/ansible/group_vars")
        .join(group)
        .join("peerings.yml")
}

/// Whether a value holds a Jinja marker (`{{`, `{%` or `{#`): Ansible would
/// render it, so its literal text is not what the role reads.
fn is_templated(v: &str) -> bool {
    ["{{", "{%", "{#"].iter().any(|m| v.contains(m))
}

/// `zenoh_sovereign_peerings` with this partner's entry (`sovereign`, `cn`)
/// merged into what `group_vars/<group>/peerings.yml` holds: another
/// partner's entry is kept as it is, and this partner's other keys are kept.
/// Refused (GB-237) when another of the group's files sets the variable,
/// because it would then have two owners, and when an entry's `sovereign` is
/// a template, which no literal id matches.
pub fn merge_peerings(repo: &Path, group: &str, them: &str, cn: &str) -> Result<String, String> {
    let file = peerings_file(repo, group);
    one_owner(repo, group, &file)?;
    // The text is kept: everything but the list's own block is written back as read.
    let original: Option<String> = std::fs::read_to_string(&file).ok();
    let doc: serde_yaml::Value = match &original {
        Some(t) => serde_yaml::from_str(t).map_err(|e| {
            format!(
                "{} is not YAML ({e}) (GB-237). Nothing was written",
                file.display()
            )
        })?,
        None => serde_yaml::Value::Null,
    };
    // A mapping of variables, or nothing yet.
    let top = match &doc {
        serde_yaml::Value::Null => serde_yaml::Mapping::new(),
        serde_yaml::Value::Mapping(m) => m.clone(),
        _ => {
            return Err(format!(
                "{} is not a mapping of variables (GB-237): it is the core router group's group_vars file, so write it as `variable: value` lines. Nothing was written",
                file.strip_prefix(repo).unwrap_or(&file).display()
            ))
        }
    };
    let shown = file
        .strip_prefix(repo)
        .unwrap_or(&file)
        .display()
        .to_string();
    // What the file holds is kept, so it must be read whole: a value that is
    // not a list (a template that renders one, a mapping, a scalar) would read
    // as empty, and the file written back would hold this partner alone.
    let mut list: Vec<serde_yaml::Value> = match doc.get("zenoh_sovereign_peerings") {
        None | Some(serde_yaml::Value::Null) => Vec::new(),
        Some(serde_yaml::Value::Sequence(l)) => l.clone(),
        Some(other) => {
            let what = match other {
                serde_yaml::Value::String(t) if is_templated(t) => format!("the template {t:?}"),
                serde_yaml::Value::Mapping(_) => "a mapping".to_string(),
                _ => "not a list".to_string(),
            };
            return Err(format!(
                "{shown} sets zenoh_sovereign_peerings to {what} (GB-237): admission keeps every other partner's entry and must read them, so write the variable as a literal list of entries (sovereign, cn). Nothing was written"
            ));
        }
    };
    // An entry is found by its literal `sovereign`. One that is not a mapping
    // with a literal sovereign id would never match, so this partner would be
    // appended a second time.
    for (i, e) in list.iter().enumerate() {
        let sovereign = e.get("sovereign").and_then(|v| v.as_str());
        let why = match (e.as_mapping(), sovereign) {
            (None, _) => Some("is not a mapping of sovereign and cn".to_string()),
            (Some(_), None) => Some("has no literal sovereign".to_string()),
            (Some(_), Some(t)) if is_templated(t) => {
                Some(format!("has the sovereign template {t:?}"))
            }
            _ => None,
        };
        if let Some(why) = why {
            return Err(format!(
                "{shown}: entry {} of zenoh_sovereign_peerings {why} (GB-237): admission finds a partner's entry by its literal sovereign id, so write that entry's sovereign as the partner's id. Nothing was written",
                i + 1
            ));
        }
    }
    let key = |k: &str| serde_yaml::Value::String(k.into());
    match list
        .iter_mut()
        .find(|e| e.get("sovereign").and_then(|v| v.as_str()) == Some(them))
    {
        Some(e) => {
            if let Some(m) = e.as_mapping_mut() {
                m.insert(key("cn"), key(cn));
            }
        }
        None => {
            let mut m = serde_yaml::Mapping::new();
            m.insert(key("sovereign"), key(them));
            m.insert(key("cn"), key(cn));
            list.push(serde_yaml::Value::Mapping(m));
        }
    }
    let mut block = serde_yaml::Mapping::new();
    block.insert(
        key("zenoh_sovereign_peerings"),
        serde_yaml::Value::Sequence(list.clone()),
    );
    let block =
        serde_yaml::to_string(&serde_yaml::Value::Mapping(block)).map_err(|e| e.to_string())?;
    let refuse = |why: String| format!("{shown}: {why} (GB-237). Nothing was written");
    let text = match &original {
        // A new file: admission's header, then the list.
        None => format!("{}{block}", PEERINGS_HEADER.join("")),
        Some(t) => replace_list_block(t, &block).map_err(refuse)?,
    };
    // The rewrite must read back as the file did, but for the list: every other
    // variable with its value, the list as merged. Anything else is refused.
    let back: serde_yaml::Value = serde_yaml::from_str(&text)
        .map_err(|e| refuse(format!("the rewritten file would not be YAML ({e})")))?;
    let back = back.as_mapping().cloned().unwrap_or_default();
    let mut want = top.clone();
    want.insert(
        key("zenoh_sovereign_peerings"),
        serde_yaml::Value::Sequence(list),
    );
    if back != want {
        return Err(refuse(
            "admission cannot rewrite the list here without changing another variable (an anchor or alias shared with the list, or a layout it cannot split); edit zenoh_sovereign_peerings into a plain block list".into(),
        ));
    }
    Ok(text)
}

/// Refused (GB-237) when a file of the group other than `file` sets
/// `zenoh_sovereign_peerings`: the variable would then have two owners.
fn one_owner(repo: &Path, group: &str, file: &Path) -> Result<(), String> {
    let gv = repo.join("ops/ansible/group_vars");
    let mut others: Vec<PathBuf> = vec![
        gv.join(format!("{group}.yml")),
        gv.join(format!("{group}.yaml")),
    ];
    if let Ok(rd) = std::fs::read_dir(gv.join(group)) {
        others.extend(rd.filter_map(|e| e.ok().map(|e| e.path())));
    }
    for f in others.iter().filter(|f| *f != file) {
        let set = std::fs::read_to_string(f)
            .ok()
            .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
            .is_some_and(|d| d.get("zenoh_sovereign_peerings").is_some());
        if set {
            return Err(format!(
                "zenoh_sovereign_peerings is set in {}, and admission writes it in {} (GB-237): move the entries into {} and remove the variable from the other file",
                f.strip_prefix(repo).unwrap_or(f).display(),
                file.strip_prefix(repo).unwrap_or(file).display(),
                file.strip_prefix(repo).unwrap_or(file).display()
            ));
        }
    }
    Ok(())
}

/// The file of the group's group_vars whose `zenoh_sovereign_peerings` lists
/// `them` (an entry whose `sovereign` is that id), if any: where the core
/// declares the partner, whoever wrote it.
pub fn declaring_file(repo: &Path, group: &str, them: &str) -> Option<PathBuf> {
    let gv = repo.join("ops/ansible/group_vars");
    let mut files: Vec<PathBuf> = vec![
        gv.join(format!("{group}.yml")),
        gv.join(format!("{group}.yaml")),
    ];
    if let Ok(rd) = std::fs::read_dir(gv.join(group)) {
        let mut more: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        more.sort();
        files.extend(more);
    }
    files.into_iter().find(|f| {
        std::fs::read_to_string(f)
            .ok()
            .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
            .and_then(|d| d.get("zenoh_sovereign_peerings").cloned())
            .and_then(|l| l.as_sequence().cloned())
            .is_some_and(|l| {
                l.iter()
                    .any(|e| e.get("sovereign").and_then(|v| v.as_str()) == Some(them))
            })
    })
}

/// `zenoh_sovereign_peerings` as `text` (a peerings.yml) holds it: each
/// entry's (sovereign, cn). Empty when the text sets none.
pub fn peerings_in(text: &str) -> Vec<(String, String)> {
    serde_yaml::from_str::<serde_yaml::Value>(text)
        .ok()
        .and_then(|d| d.get("zenoh_sovereign_peerings").cloned())
        .and_then(|l| l.as_sequence().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|e| {
            Some((
                e.get("sovereign")?.as_str()?.to_string(),
                e.get("cn")
                    .and_then(|c| c.as_str())
                    .unwrap_or_default()
                    .to_string(),
            ))
        })
        .collect()
}

/// The CN the group's files declare for `them` in `zenoh_sovereign_peerings`.
pub fn declared_cn(repo: &Path, group: &str, them: &str) -> Option<String> {
    let f = declaring_file(repo, group, them)?;
    peerings_in(&std::fs::read_to_string(f).ok()?)
        .into_iter()
        .find(|(s, _)| s == them)
        .map(|(_, cn)| cn)
        .filter(|cn| !cn.is_empty())
}

/// `group_vars/<group>/peerings.yml` without this partner's entry, for the
/// back-out (ADR 1234): every other line is kept byte for byte, as admission
/// keeps them, and the last partner leaves `zenoh_sovereign_peerings: []`.
/// `Ok(None)` when the file does not list the partner. Refused (GB-237) on
/// what admission refuses: another file of the group setting the variable, a
/// list that is not literal, an entry without a literal sovereign id, or a
/// layout the rewrite would change.
pub fn remove_peering(repo: &Path, group: &str, them: &str) -> Result<Option<String>, String> {
    let file = peerings_file(repo, group);
    let shown = file
        .strip_prefix(repo)
        .unwrap_or(&file)
        .display()
        .to_string();
    let refuse = |why: String| format!("{shown}: {why} (GB-237). Nothing was written");
    let Ok(original) = std::fs::read_to_string(&file) else {
        return Ok(None);
    };
    one_owner(repo, group, &file)?;
    let doc: serde_yaml::Value =
        serde_yaml::from_str(&original).map_err(|e| refuse(format!("it is not YAML ({e})")))?;
    let Some(top) = doc.as_mapping() else {
        return Ok(None);
    };
    let list = match top.get("zenoh_sovereign_peerings") {
        None | Some(serde_yaml::Value::Null) => return Ok(None),
        Some(serde_yaml::Value::Sequence(l)) => l.clone(),
        Some(_) => {
            return Err(refuse(
                "zenoh_sovereign_peerings is not a literal list of entries".into(),
            ))
        }
    };
    for (i, e) in list.iter().enumerate() {
        match e.get("sovereign").and_then(|v| v.as_str()) {
            Some(t) if !is_templated(t) => {}
            _ => {
                return Err(refuse(format!(
                    "entry {} of zenoh_sovereign_peerings has no literal sovereign id, so the back-out cannot tell whether it is {them}'s",
                    i + 1
                )))
            }
        }
    }
    let kept: Vec<serde_yaml::Value> = list
        .iter()
        .filter(|e| e.get("sovereign").and_then(|v| v.as_str()) != Some(them))
        .cloned()
        .collect();
    if kept.len() == list.len() {
        return Ok(None);
    }
    let key = |k: &str| serde_yaml::Value::String(k.into());
    let mut block = serde_yaml::Mapping::new();
    block.insert(
        key("zenoh_sovereign_peerings"),
        serde_yaml::Value::Sequence(kept.clone()),
    );
    let block =
        serde_yaml::to_string(&serde_yaml::Value::Mapping(block)).map_err(|e| e.to_string())?;
    let text = replace_list_block(&original, &block).map_err(refuse)?;
    let back: serde_yaml::Value = serde_yaml::from_str(&text)
        .map_err(|e| refuse(format!("the rewritten file would not be YAML ({e})")))?;
    let mut want = top.clone();
    want.insert(
        key("zenoh_sovereign_peerings"),
        serde_yaml::Value::Sequence(kept),
    );
    if back.as_mapping() != Some(&want) {
        return Err(refuse(
            "the back-out cannot take the entry out here without changing another variable (an anchor or alias shared with the list, or a layout it cannot split)".into(),
        ));
    }
    Ok(Some(text))
}

/// The comment admission writes at the top of a new peerings.yml.
const PEERINGS_HEADER: [&str; 2] = [
    "# Each partner this core admits (the goat-zenoh role's zenoh_sovereign_peerings),\n",
    "# written by phase 10's admission from the agreement's access-control fragment.\n",
];

/// `text` with its top-level `zenoh_sovereign_peerings` block replaced by `block`
/// and every other line kept byte for byte. A block-style file's variables start
/// at column 0: a variable's block is its key line and the lines after it that
/// are indented or are sequence items (`-` at column 0), up to the next key line.
/// Comment and blank lines after the block's last item belong to what follows.
/// No such variable yet: `block` is added after the last line. Refused (the
/// reason, without the code): a flow-style top level, the variable twice, or a
/// comment inside the block, which the rewrite could not keep.
fn replace_list_block(text: &str, block: &str) -> Result<String, String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let is_content = |l: &str| !l.trim().is_empty() && !l.starts_with('#');
    let is_key = |l: &str| {
        is_content(l)
            && !l.starts_with([' ', '\t', '-'])
            && !l.starts_with("---")
            && !l.starts_with("...")
    };
    if let Some(first) = lines
        .iter()
        .find(|l| is_content(l) && !l.starts_with("---"))
    {
        if first.trim_start().starts_with(['{', '[']) {
            return Err("its top level is flow style ({ ... }), which admission cannot split into variables; write it as one `variable: value` block per line".into());
        }
    }
    let is_list_key = |l: &str| {
        let k = l
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches(['"', '\'']);
        is_key(l) && l.contains(':') && k == "zenoh_sovereign_peerings"
    };
    let starts: Vec<usize> = (0..lines.len())
        .filter(|&i| is_list_key(lines[i]))
        .collect();
    match starts.as_slice() {
        [] => {
            let sep = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            Ok(format!("{text}{sep}{block}"))
        }
        [i0] => {
            // The block ends at the next key line or at a document marker (`---`, `...`).
            let is_marker = |l: &str| l.starts_with("---") || l.starts_with("...");
            let next = (i0 + 1..lines.len())
                .find(|&i| is_key(lines[i]) || is_marker(lines[i]))
                .unwrap_or(lines.len());
            // The block ends at its last content line; trailing comments and blank
            // lines stay with what follows.
            let end = (*i0..next)
                .rev()
                .find(|&i| is_content(lines[i]))
                .unwrap_or(*i0);
            if let Some(i) = (*i0..=end).find(|&i| lines[i].contains('#')) {
                return Err(format!(
                    "line {} is inside zenoh_sovereign_peerings and holds a '#', and admission rewrites that list and cannot keep a comment in it; move the comment above the list or out of the file",
                    i + 1
                ));
            }
            Ok(format!(
                "{}{block}{}",
                lines[..*i0].concat(),
                lines[end + 1..].concat()
            ))
        }
        _ => Err("zenoh_sovereign_peerings is set more than once in it; keep one".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkout(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let base: &[(&str, &str)] = &[
            ("ops/ansible/roles/goat-zenoh/defaults/main.yml", "zenoh_router_image: \"x\"\nzenoh_sovereign_peerings: []\n"),
            ("ops/ansible/zenoh-deploy.yml", "- hosts: \"{{ target | mandatory }}\"\n"),
            ("ops/pins/fleet-pins.yaml", "components:\n  zenoh-router:\n    var: zenoh_router_image\n    ledger_component: zagros-zenoh\n    deploy_playbook: zenoh-deploy.yml\n  other:\n    var: other_image\n"),
        ];
        for (rel, text) in base.iter().chain(files.iter()) {
            let f = d.path().join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        d
    }

    const INV: (&str, &str) = (
        "ops/ansible/inventory/core-router.ini",
        "[core_router]\nzagros-core ansible_host=192.0.2.10 ansible_user=goat\n",
    );
    const GV: (&str, &str) = (
        "ops/ansible/group_vars/core_router/zenoh.yml",
        "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: zagros\n",
    );

    #[test]
    fn the_back_out_takes_one_partner_out_and_keeps_every_other_line() {
        let f = "ops/ansible/group_vars/core_router/peerings.yml";
        let r = checkout(&[(
            f,
            "# kept\nzenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.zagros.01\n  extra: 1\n- sovereign: xac\n  cn: fed.xac.zagros.01\n\n# after\nzenoh_from_retention_days: 7\n",
        )]);
        assert_eq!(
            remove_peering(r.path(), "core_router", "xab").unwrap().unwrap(),
            "# kept\nzenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n\n# after\nzenoh_from_retention_days: 7\n"
        );
        assert_eq!(
            remove_peering(r.path(), "core_router", "xad").unwrap(),
            None,
            "a partner not listed"
        );
        let r = checkout(&[(
            f,
            "zenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.zagros.01\n",
        )]);
        assert_eq!(
            remove_peering(r.path(), "core_router", "xab")
                .unwrap()
                .unwrap(),
            "zenoh_sovereign_peerings: []\n"
        );
        assert_eq!(
            remove_peering(checkout(&[]).path(), "core_router", "xab").unwrap(),
            None,
            "no file"
        );
    }

    #[test]
    fn the_back_out_refuses_what_admission_refuses() {
        let f = "ops/ansible/group_vars/core_router/peerings.yml";
        for (files, why) in [
            (
                vec![
                    (f, "zenoh_sovereign_peerings:\n- sovereign: xab\n"),
                    (
                        "ops/ansible/group_vars/core_router/zenoh.yml",
                        "zenoh_sovereign_peerings: []\n",
                    ),
                ],
                "is set in",
            ),
            (
                vec![(f, "zenoh_sovereign_peerings: \"{{ others }}\"\n")],
                "not a literal list",
            ),
            (
                vec![(f, "zenoh_sovereign_peerings:\n- sovereign: \"{{ p }}\"\n")],
                "no literal sovereign",
            ),
        ] {
            let r = checkout(&files);
            let e = remove_peering(r.path(), "core_router", "xab").unwrap_err();
            assert!(e.contains(why) && e.contains("GB-237"), "{e}");
        }
    }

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
        assert!(fetch.contains("ansible 'core_router' -i 'inventory/core-router.ini' -b -m ansible.builtin.fetch -a 'src=/etc/zagros-zenoh/acl-org-fragment.json5 dest=/w/fetched/org.json5 flat=yes'"), "{fetch}");
        let place = c.place_cmd(
            r.path(),
            Path::new("/w/staged/org.json5"),
            "/etc/zagros-zenoh/acl-org-fragment.json5",
        );
        assert!(place.contains("-m ansible.builtin.copy -a 'src=/w/staged/org.json5 dest=/etc/zagros-zenoh/acl-org-fragment.json5'"), "{place}");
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

    const FRAG: &str = "##ACL-ORG-REGION subjects\n      {\n        id: \"fed-xab\",\n        cert_common_names: [\"fed.xab.zagros.01\"],\n      },\n##ACL-ORG-REGION policies\n";

    /// The fragment apply renders names the partner's edge and our own
    /// outbound republisher. The CN admitted is the one the agreement gives
    /// the partner's edge, whatever the order of the subjects.
    #[test]
    fn the_partner_cn_is_the_agreed_one_beside_our_republisher() {
        let both = |first: &str, second: &str| {
            format!("##ACL-ORG-REGION subjects\n  {{ id: \"a\", cert_common_names: [\"{first}\"] }},\n  {{ id: \"b\", cert_common_names: [\"{second}\"] }},\n")
        };
        let (edge, ours) = ("fed.xab.xaa.01", "fed.xaa.xab.republisher.01");
        for f in [both(edge, ours), both(ours, edge)] {
            assert_eq!(fragment_cn(&f, Some(edge)).unwrap(), edge, "{f}");
            assert_eq!(fragment_cn(&f, None).unwrap(), edge, "{f}");
        }
        // Two partner candidates are still refused.
        let two = both(edge, "fed.xab.xaa.02");
        assert!(fragment_cn(&two, Some(edge))
            .unwrap_err()
            .contains("several partner"));
        assert!(fragment_cn(&two, None)
            .unwrap_err()
            .contains("several partner"));
        // A fragment without the agreed CN is refused, naming what it has.
        let other = both("fed.xac.xaa.01", ours);
        assert!(fragment_cn(&other, Some(edge))
            .unwrap_err()
            .contains("fed.xac.xaa.01"));
    }

    #[test]
    fn the_partner_entry_is_merged_from_the_fragments_subject() {
        assert_eq!(fragment_cn(FRAG, None).unwrap(), "fed.xab.zagros.01");
        assert_eq!(
            fragment_cn(FRAG, Some("fed.xab.zagros.01")).unwrap(),
            "fed.xab.zagros.01"
        );
        assert!(fragment_cn("no subjects", None).is_err());
        assert!(fragment_cn("cert_common_names: [\"a\", \"b\"]", None)
            .unwrap_err()
            .contains("several"));
        // A new file: this partner's entry alone.
        let r = checkout(&[INV, GV]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(v["zenoh_sovereign_peerings"][0]["sovereign"], "xab");
        assert_eq!(v["zenoh_sovereign_peerings"][0]["cn"], "fed.xab.zagros.01");
        // Another partner kept, this partner's other keys kept, its CN replaced.
        let r = checkout(&[INV, GV, ("ops/ansible/group_vars/core_router/peerings.yml",
            "zenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n- sovereign: xab\n  cn: old\n  release_key_exprs: [from/zagros/REL-ALL/**]\n")]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let l = v["zenoh_sovereign_peerings"].as_sequence().unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0]["sovereign"], "xac");
        assert_eq!(
            (l[1]["cn"].as_str(), l[1]["release_key_exprs"][0].as_str()),
            (Some("fed.xab.zagros.01"), Some("from/zagros/REL-ALL/**"))
        );
        assert_eq!(
            merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01")
                .unwrap()
                .matches("sovereign: xab")
                .count(),
            1
        );
        // Set in another of the group's files: two owners, refused.
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: x\nsite_id: zagros\nzenoh_sovereign_peerings: []\n",
            ),
        ]);
        assert!(merge_peerings(r.path(), "core_router", "xab", "c")
            .unwrap_err()
            .contains("(GB-237)"));
    }

    #[test]
    fn an_entry_whose_sovereign_is_templated_is_refused_not_appended_beside() {
        // The entry is found by its literal `sovereign`; a templated one would
        // never match, and a second entry for the same partner would be added.
        for templated in [
            "\"{{ partner_id }}\"",
            "\"{% if x %}xab{% endif %}\"",
            "\"xab{# the partner #}\"",
        ] {
            let r = checkout(&[
                INV,
                GV,
                (
                    "ops/ansible/group_vars/core_router/peerings.yml",
                    &format!("zenoh_sovereign_peerings:\n- sovereign: {templated}\n  cn: fed.xab.zagros.01\n"),
                ),
            ]);
            let e =
                merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap_err();
            assert!(
                e.contains("(GB-237)") && e.contains("literal sovereign id"),
                "{templated}: {e}"
            );
        }
        // The whole list as a template, a mapping or a scalar: refused, not
        // read as empty (which would write this partner alone, dropping the rest).
        for (value, said) in [
            ("\"{{ partners | to_entries }}\"", "the template"),
            ("{xac: {cn: fed.xac.zagros.01}}", "a mapping"),
            ("7", "not a list"),
        ] {
            let r = checkout(&[
                INV,
                GV,
                (
                    "ops/ansible/group_vars/core_router/peerings.yml",
                    &format!("zenoh_sovereign_peerings: {value}\n"),
                ),
            ]);
            let before = std::fs::read_to_string(
                r.path()
                    .join("ops/ansible/group_vars/core_router/peerings.yml"),
            )
            .unwrap();
            let e =
                merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap_err();
            assert!(
                e.contains("(GB-237)") && e.contains(said) && e.contains("Nothing was written"),
                "{value}: {e}"
            );
            assert_eq!(
                std::fs::read_to_string(
                    r.path()
                        .join("ops/ansible/group_vars/core_router/peerings.yml")
                )
                .unwrap(),
                before
            );
        }
        // Another partner's templated entry is named by its position, not as this partner.
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/group_vars/core_router/peerings.yml",
                "zenoh_sovereign_peerings:\n- sovereign: xac\n  cn: c\n- sovereign: \"{{ other }}\"\n  cn: d\n",
            ),
        ]);
        let e = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap_err();
        assert!(
            e.contains("entry 2") && !e.contains("sovereign: xab"),
            "{e}"
        );
        // A literal entry is matched, as before.
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/group_vars/core_router/peerings.yml",
                "zenoh_sovereign_peerings:\n- sovereign: xab\n  cn: old\n",
            ),
        ]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        assert_eq!(text.matches("sovereign: xab").count(), 1, "{text}");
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

    /// peerings.yml may hold more than the list. Admission changes only
    /// `zenoh_sovereign_peerings`; every other key and value stays as it was.
    #[test]
    fn admission_keeps_every_other_key_in_peerings_yml() {
        let body = "zenoh_peering_note: kept\nzenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\nzenoh_peering_limits:\n  xac: {rate: 100, size: 4096}\n  nested:\n    deep: [1, 2]\n";
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", body),
        ]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        let before: serde_yaml::Value = serde_yaml::from_str(body).unwrap();
        let after: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let (b, a) = (before.as_mapping().unwrap(), after.as_mapping().unwrap());
        assert_eq!(a.len(), b.len(), "no key added or dropped: {text}");
        for (k, v) in b {
            if k.as_str() == Some("zenoh_sovereign_peerings") {
                continue;
            }
            assert_eq!(a.get(k), Some(v), "{k:?} unchanged: {text}");
        }
        let l = after["zenoh_sovereign_peerings"].as_sequence().unwrap();
        assert_eq!(l.len(), 2, "{text}");
        assert_eq!(
            (l[0]["sovereign"].as_str(), l[1]["sovereign"].as_str()),
            (Some("xac"), Some("xab"))
        );
        // A second admission over admission's own output (its header comment included) works.
        let r2 = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", &text),
        ]);
        let again = merge_peerings(r2.path(), "core_router", "xad", "fed.xad.zagros.01").unwrap();
        let v: serde_yaml::Value = serde_yaml::from_str(&again).unwrap();
        assert_eq!(
            v["zenoh_peering_limits"], before["zenoh_peering_limits"],
            "{again}"
        );
        assert_eq!(
            v["zenoh_sovereign_peerings"].as_sequence().unwrap().len(),
            3,
            "{again}"
        );
    }

    /// Admission replaces only the `zenoh_sovereign_peerings` block and keeps
    /// every other line of the file byte for byte: comments anywhere outside the
    /// list (leading, between variables, after a value, after an apostrophe in a
    /// plain scalar), blank lines, `---`, and values whose meaning depends on their
    /// exact text (`0644`, which YAML 1.1 and so Ansible read as the int 420).
    #[test]
    fn every_line_outside_the_list_is_kept_byte_for_byte() {
        let head = "# who to call: the platform team\n#\n---\nzenoh_peering_note: it's agreed  # remove after the review\nzenoh_mode: 0644\n\n# the limits below are per partner\nzenoh_peering_limits:\n  xac: {rate: 100}  # agreed 2026-11-01\n";
        let list = "zenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n";
        let tail = "# end of the partners\nzenoh_peering_room: \"room #4\"\n";
        let body = format!("{head}{list}{tail}");
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", &body),
        ]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        assert!(
            text.starts_with(head),
            "everything before the list, byte for byte:\n{text}"
        );
        assert!(
            text.ends_with(tail),
            "everything after the list, byte for byte:\n{text}"
        );
        assert!(
            text.contains("zenoh_mode: 0644\n"),
            "0644 is not re-quoted: {text}"
        );
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let l = v["zenoh_sovereign_peerings"].as_sequence().unwrap();
        assert_eq!(
            (l.len(), l[1]["sovereign"].as_str()),
            (2, Some("xab")),
            "{text}"
        );
        // A rerun with nothing new changes nothing.
        let r2 = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", &text),
        ]);
        assert_eq!(
            merge_peerings(r2.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap(),
            text
        );
        // No list yet: it is added after the file's last line, which stays as it was.
        let r3 = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/group_vars/core_router/peerings.yml",
                "zenoh_mode: 0644  # octal\n",
            ),
        ]);
        let t3 = merge_peerings(r3.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        assert!(
            t3.starts_with("zenoh_mode: 0644  # octal\n") && t3.contains("- sovereign: xab"),
            "{t3}"
        );
    }

    /// A YAML document marker after the list is a line outside it: `...` (the end
    /// of the document) is kept as it was. A `---` after the list starts a second
    /// document, which the YAML reader refuses, so the file is refused, not dropped.
    #[test]
    fn a_document_marker_after_the_list_is_kept_or_refused_never_dropped() {
        let body = "zenoh_a: 1\nzenoh_sovereign_peerings: []\n...\n";
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", body),
        ]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        assert!(
            text.starts_with("zenoh_a: 1\n") && text.ends_with("\n...\n"),
            "`...` kept: {text}"
        );
        assert!(text.contains("- sovereign: xab"), "{text}");
        let body = "zenoh_a: 1\nzenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n---\n";
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", body),
        ]);
        let file = r
            .path()
            .join("ops/ansible/group_vars/core_router/peerings.yml");
        let e = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap_err();
        assert!(
            e.contains("(GB-237)") && e.contains("Nothing was written"),
            "{e}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), body, "unchanged");
    }

    /// What admission cannot keep is refused, and the file is left as it was: a
    /// comment inside the list it rewrites, a flow-style top level it cannot split
    /// into variables, the list written twice.
    #[test]
    fn what_admission_cannot_keep_is_refused_not_dropped() {
        for (why, body) in [
            ("a comment inside the list", "zenoh_sovereign_peerings:\n- sovereign: xac  # agreed\n  cn: fed.xac.zagros.01\n"),
            ("a comment line between entries", "zenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n# next\n- sovereign: xad\n  cn: fed.xad.zagros.01\n"),
            ("a flow-style top level", "{zenoh_mode: 1, zenoh_sovereign_peerings: []}\n"),
            ("an anchor in the list that another variable aliases", "zenoh_sovereign_peerings:\n- &first\n  sovereign: xac\n  cn: fed.xac.zagros.01\nzenoh_first_partner: *first\n"),
            ("the list written twice", "zenoh_sovereign_peerings: []\nzenoh_mode: 1\nzenoh_sovereign_peerings: []\n"),
        ] {
            let r = checkout(&[INV, GV, ("ops/ansible/group_vars/core_router/peerings.yml", body)]);
            let file = r.path().join("ops/ansible/group_vars/core_router/peerings.yml");
            let e = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01")
                .expect_err(&format!("{why} is refused"));
            assert!(e.contains("(GB-237)") && e.contains("Nothing was written"), "{why}: {e}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), body, "{why}: unchanged");
        }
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
                "-e site_id='zagros' -e '@/w/admission/run/vars.json' 'zenoh-deploy.yml' --check --diff"
            ),
            "{cmd}"
        );
        assert_eq!(
            c.play_cmd(r.path(), true),
            cmd.replace("-e '@/w/admission/run/vars.json' ", "")
                .replace(
                    &format!("export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && "),
                    ""
                )
        );
    }

    #[test]
    fn the_diff_of_one_file_is_taken_from_a_check_run_and_nothing_else() {
        let out = "PLAY [all] ****\n\nTASK [goat-zenoh : Deliver the goatnet's router leaf cert to host] ****\n--- before: /etc/xaa-zenoh/tls/router-cert.pem\n+++ after: /w/core.pem\n@@ -1 +1 @@\n-old\n+new\n\nchanged: [xaa-core]\n\nTASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n\x1b[0;31m--- before: /etc/xaa-zenoh/config.json5\x1b[0m\n+++ after: /repo/ops/ansible/roles/goat-zenoh/templates/config.json5.j2\n@@ -10,3 +10,4 @@\n   rules: [\n+    { id: \"sovereign-xab\" },\n   ],\n\n\x1b[0;33mchanged: [xaa-core]\x1b[0m\n\nRUNNING HANDLER [goat-zenoh : Restart zenoh router] ****\n";
        assert_eq!(
            file_diff(out, "/etc/xaa-zenoh/config.json5"),
            "--- before: /etc/xaa-zenoh/config.json5\n+++ after\n@@ -10,3 +10,4 @@\n   rules: [\n+    { id: \"sovereign-xab\" },\n   ],\n"
        );
        assert_eq!(
            file_diff(
                "TASK [x] ****\nok: [xaa-core]\n",
                "/etc/xaa-zenoh/config.json5"
            ),
            ""
        );
        assert_eq!(
            file_diff(out, "/etc/xaa-zenoh/config.json"),
            "",
            "the whole path, not a prefix"
        );
    }

    #[test]
    fn a_diff_block_ends_only_on_an_unindented_ansible_line() {
        let out = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/xaa-zenoh/config.json5\n+++ after: /tmp/x/config.json5.j2\n@@ -3,3 +3,4 @@\n   // changed: [kept, a comment in the file]\n TASK [ not a task ]\n+    { id: \"sovereign-xab\" },\n   ],\n\nchanged: [xaa-core]\n";
        assert_eq!(
            file_diff(out, "/etc/xaa-zenoh/config.json5"),
            "--- before: /etc/xaa-zenoh/config.json5\n+++ after\n@@ -3,3 +3,4 @@\n   // changed: [kept, a comment in the file]\n TASK [ not a task ]\n+    { id: \"sovereign-xab\" },\n   ],\n"
        );
    }

    /// A check run printing the config diff `hunks` (each an `@@` line and
    /// its body) under the slot-pool render task.
    fn check_run(hunks: &str) -> String {
        format!("PLAY [core_router] ****\n\nTASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/xaa-zenoh/config.json5\n+++ after: /tmp/ansible-local-1/config.json5.j2\n{hunks}\nchanged: [xaa-core]\n\nPLAY RECAP ****\n")
    }

    const CFG: &str = "/etc/xaa-zenoh/config.json5";

    fn known() -> Vec<(String, String)> {
        vec![
            ("xab".into(), "fed.xab.xaa.01".into()),
            ("xab-two".into(), "fed.xab-two.xaa.01".into()),
            ("xac".into(), "fed.xac.xaa.01".into()),
        ]
    }

    #[test]
    fn the_dry_run_splits_this_partners_hunks_from_the_others() {
        let partner = "@@ -7,2 +7,3 @@\n       subjects: [\n+        { id: \"sovereign-xab\", cert_common_names: [\"fed.xab.xaa.01\"] },\n       ],\n";
        let churn = "@@ -900,1 +901,1 @@\n-      slot: 3\n+      slot: 4\n";
        let d = dry_run_diff(
            &check_run(&format!("{partner}{churn}")),
            CFG,
            "xab",
            &known(),
        )
        .unwrap();
        assert_eq!(d.partner, vec![partner.to_string()]);
        assert_eq!(d.other, vec![churn.to_string()]);
        assert_eq!(
            d.shown(),
            format!("--- before: {CFG}\n+++ after\n{partner}")
        );
        // The partner's hunk is bound without its line numbers: a change
        // elsewhere that moves it leaves the binding as it was.
        let moved = partner.replace("@@ -7,2 +7,3 @@", "@@ -9,2 +9,3 @@");
        let d2 =
            dry_run_diff(&check_run(&format!("{moved}{churn}")), CFG, "xab", &known()).unwrap();
        assert_eq!(d.bound(), d2.bound());
        assert!(!d.bound().contains("slot"), "other hunks are not bound");
        // A rule id of a partner whose name starts with this one's is that
        // partner's, never this one's.
        let longer = "@@ -20,1 +20,2 @@\n+      { id: \"sovereign-xab-two-w\" },\n";
        let e = dry_run_diff(
            &check_run(&format!("{partner}{longer}")),
            CFG,
            "xab",
            &known(),
        )
        .unwrap_err();
        assert!(
            e.contains("xab-two") && e.contains("another admission"),
            "{e}"
        );
    }

    #[test]
    fn a_hunk_that_adds_or_removes_another_sovereigns_rules_is_refused_by_name() {
        let partner = "@@ -7,2 +7,3 @@\n+        { id: \"sovereign-xab\" },\n";
        for other in [
            "@@ -30,2 +31,1 @@\n-        { id: \"sovereign-xac-w\" },\n",
            "@@ -30,1 +31,2 @@\n+        { cert_common_names: [\"fed.xac.xaa.01\"] },\n",
            "@@ -50,1 +51,2 @@\n+        \"sovereign_from_xad\": {\n",
        ] {
            let e = dry_run_diff(
                &check_run(&format!("{partner}{other}")),
                CFG,
                "xab",
                &known(),
            )
            .unwrap_err();
            assert!(e.contains("another admission's change"), "{e}");
            assert!(
                e.contains("xac") || e.contains("xad"),
                "names the other sovereign: {e}"
            );
        }
        // A context line naming another sovereign is no change to it.
        let ctx = "@@ -30,2 +31,3 @@\n         { id: \"sovereign-xac-w\" },\n+      slot: 5\n";
        let d = dry_run_diff(&check_run(&format!("{partner}{ctx}")), CFG, "xab", &known()).unwrap();
        assert_eq!(d.other.len(), 1);
    }

    #[test]
    fn a_skipped_diff_or_a_skipped_render_is_refused() {
        let skipped = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\ndiff skipped: source file size is greater than 104448\nchanged: [xaa-core]\n";
        let e = dry_run_diff(skipped, CFG, "xab", &known()).unwrap_err();
        assert!(e.contains("diff skipped"), "{e}");
        // Under another task, a skipped diff is not the configuration's.
        let elsewhere = "TASK [goat-zenoh : Deliver a binary] ****\ndiff skipped: source file appears to be binary\nchanged: [xaa-core]\n";
        assert!(dry_run_diff(elsewhere, CFG, "xab", &known()).is_ok());
        let not_rendered = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\nskipping: [xaa-core]\n\nTASK [goat-zenoh : Restart] ****\nok: [xaa-core]\n";
        let e = dry_run_diff(not_rendered, CFG, "xab", &known()).unwrap_err();
        assert!(e.contains("skipped rendering"), "{e}");
        // Another task skipped is not the render skipped.
        let other = "TASK [goat-zenoh : Something else] ****\nskipping: [xaa-core]\n\nTASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\nok: [xaa-core]\n";
        let d = dry_run_diff(other, CFG, "xab", &known()).unwrap();
        assert!(d.partner.is_empty() && d.other.is_empty());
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
    }
}
