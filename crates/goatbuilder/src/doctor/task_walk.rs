//! What a play's roles read: group_vars bindings, role defaults and the `when`
//! conditions that decide whether a task runs.

use super::*;

/// The vars files of `group` as Ansible finds them: every .yml/.yaml in
/// group_vars/<group>/, or when there is no such directory group_vars/<group>.yml
/// (else .yaml). With the directory present Ansible skips the file. Mirrors
/// `group_vars_files` in ops/scripts/deploy-secrets-needed.py.
pub(super) fn group_vars_files(repo: &Path, group: &str) -> Vec<PathBuf> {
    let base = repo.join("ops/ansible/group_vars").join(group);
    if let Ok(rd) = std::fs::read_dir(&base) {
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml"))
            .collect();
        files.sort();
        return files;
    }
    ["yml", "yaml"]
        .iter()
        .map(|ext| {
            repo.join("ops/ansible/group_vars")
                .join(format!("{group}.{ext}"))
        })
        .find(|p| p.is_file())
        .into_iter()
        .collect()
}

/// The scalar top-level values of the groups' vars files (site_id and the like).
pub(crate) fn group_scalars(repo: &Path, groups: &[String]) -> BTreeMap<String, String> {
    let re = regex::Regex::new(r"^([a-z][a-z0-9_]*):\s*(\S.*)$").unwrap();
    let mut out = BTreeMap::new();
    for g in groups {
        for f in group_vars_files(repo, g) {
            let Ok(t) = std::fs::read_to_string(&f) else {
                continue;
            };
            for line in t.lines() {
                if let Some(c) = re.captures(line) {
                    let v = c[2]
                        .split(" #")
                        .next()
                        .unwrap_or("")
                        .trim()
                        .trim_matches(|ch| ch == '\'' || ch == '"')
                        .to_string();
                    out.entry(c[1].to_string()).or_insert(v);
                }
            }
        }
    }
    out
}

/// For a role-default value: the names any one of which satisfies it, or `None`
/// when it is not a need (a literal fallback, a shell name, or a name computed
/// from something unresolvable). Mirrors ops/scripts/deploy-secrets-needed.py.
///
/// `rvals` are the role's own scalar values, so a lookup whose argument is a variable
/// (`lookup('env', portal_db_password_env)`) resolves through it: the group's value
/// first, then the role's, holding a literal name or `{{ site_id … }}_SUFFIX`.
pub fn binding_alternatives(
    expr: &str,
    vars: &BTreeMap<String, String>,
    rvals: &BTreeMap<String, String>,
) -> Option<Vec<String>> {
    const NOT_SECRETS: [&str; 7] = ["HOME", "USER", "LOGNAME", "PATH", "PWD", "SHELL", "TMPDIR"];
    if regex::Regex::new(r#"default\(\s*['"]"#)
        .unwrap()
        .is_match(expr)
    {
        return None;
    }
    let lookup = regex::Regex::new(r#"lookup\(\s*['"]env['"]\s*,\s*"#).unwrap();
    // A literal name closes the lookup: `'ICAM_OIDC_' ~ (p.id …)` is computed, not a name.
    let literal = regex::Regex::new(r#"^['"]([A-Z][A-Z0-9_]*)['"]\s*\)"#).unwrap();
    let computed = regex::Regex::new(
        r#"^\(\s*(site_id_upper|site_id)\b(.*?)\)\s*[+~]\s*['"]([A-Z0-9_]+)['"]"#,
    )
    .unwrap();
    // The founder-first site a joining site's shared values are named by:
    // ((join_founder_site | default(site_id, true)) | upper ...) + '_SUFFIX'.
    let founder_first = regex::Regex::new(r#"^\(\s*\(\s*join_founder_site\s*\|\s*default\(\s*site_id\s*,\s*true\s*\)\s*\)(.*?)\)\s*[+~]\s*['"]([A-Z0-9_]+)['"]"#).unwrap();
    let variable = regex::Regex::new(r#"^([a-z][a-z0-9_]*)\s*\)"#).unwrap();
    let mut names = Vec::new();
    for m in lookup.find_iter(expr) {
        let rest = &expr[m.end()..];
        let n = if let Some(c) = literal.captures(rest) {
            c[1].to_string()
        } else if let Some(c) = variable.captures(rest) {
            name_in(&c[1], vars, rvals, 0)?
        } else if let Some(c) = founder_first.captures(rest) {
            site_name("join_founder_site", &c[1], &c[2], vars)?
        } else {
            let c = computed.captures(rest)?;
            site_name(&c[1], &c[2], &c[3], vars)?
        };
        names.push(n);
    }
    if names.is_empty() || names.iter().any(|n| NOT_SECRETS.contains(&n.as_str())) {
        return None;
    }
    Some(names)
}

/// A computed name: site_id (or site_id_upper, or join_founder_site falling back
/// to site_id) through the filters, then the suffix.
fn site_name(
    base: &str,
    filters: &str,
    suffix: &str,
    vars: &BTreeMap<String, String>,
) -> Option<String> {
    let fallback = regex::Regex::new(r#"default\(\s*['"]([A-Z0-9_]+)['"]"#).unwrap();
    let val = if base == "site_id_upper" {
        vars.get("site_id_upper")
            .cloned()
            .filter(|v| !v.is_empty())
            .or_else(|| fallback.captures(filters).map(|d| d[1].to_string()))?
    } else {
        let own = vars.get("site_id");
        let founder = vars
            .get("join_founder_site")
            .filter(|v| !v.is_empty() && base == "join_founder_site");
        let sid = founder.or(own)?.to_uppercase();
        if filters.contains("replace") {
            sid.replace('-', "_")
        } else {
            sid
        }
    };
    (!val.contains('{')).then(|| format!("{val}{suffix}"))
}

/// The environment name variable `var` holds: the group's value first, then the
/// roles'; a literal name, `{{ site_id … }}_SUFFIX`, or one more variable
/// `{{ other_var | default('NAME') }}` (audit-subscriber's root-credential names
/// default to the minio role's `minio_root_user_envvar`). Mirrors `_name_in`.
pub(super) fn name_in(
    var: &str,
    vars: &BTreeMap<String, String>,
    rvals: &BTreeMap<String, String>,
    depth: u8,
) -> Option<String> {
    let name_only = regex::Regex::new(r#"^[A-Z][A-Z0-9_]*$"#).unwrap();
    let templated =
        regex::Regex::new(r#"^\{\{\s*(site_id_upper|site_id)\b([^}]*)\}\}([A-Z0-9_]+)$"#).unwrap();
    let hop = regex::Regex::new(r#"^\{\{\s*([a-z][a-z0-9_]*)\s*(?:\|\s*default\(\s*['"]([A-Z0-9_]*)['"]\s*(?:,\s*true\s*)?\)\s*)?\}\}$"#).unwrap();
    let val = vars
        .get(var)
        .filter(|v| !v.is_empty())
        .or_else(|| rvals.get(var))
        .cloned()
        .unwrap_or_default();
    if name_only.is_match(&val) {
        return Some(val);
    }
    if let Some(t) = templated.captures(&val) {
        return site_name(&t[1], &t[2], &t[3], vars);
    }
    let founder_first = regex::Regex::new(r#"^\{\{\s*\(\s*join_founder_site\s*\|\s*default\(\s*site_id\s*,\s*true\s*\)\s*\)([^}]*)\}\}([A-Z0-9_]+)$"#).unwrap();
    if let Some(t) = founder_first.captures(&val) {
        return site_name("join_founder_site", &t[1], &t[2], vars);
    }
    let t = hop.captures(&val).filter(|_| depth < 3)?;
    name_in(&t[1], vars, rvals, depth + 1).or_else(|| {
        t.get(2)
            .map(|m| m.as_str().to_string())
            .filter(|s| !s.is_empty())
    })
}

// --- env lookups in the tasks a deploy runs ---------------------------------------
// A role can read a secret in a task, not in its defaults: audit-subscriber resolves
// its S3 keys and the MinIO root pair with set_fact, then asserts them, the root pair
// in an included lifecycle.yml that runs after the container is recreated. So the
// tasks the play runs are walked too, `when:` conditions carried down. Mirrors the
// task walk in ops/scripts/deploy-secrets-needed.py.

const TASK_NOT_NEEDS: [&str; 18] = [
    "name",
    "when",
    "changed_when",
    "failed_when",
    "until",
    "msg",
    "fail_msg",
    "success_msg",
    "tags",
    "notify",
    "register",
    "loop",
    "with_items",
    "with_dict",
    "loop_control",
    "no_log",
    "become",
    "delegate_to",
];

fn load_yaml(path: &Path) -> serde_yaml::Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_yaml::from_str(&t).ok())
        .unwrap_or(serde_yaml::Value::Null)
}

pub(super) fn scalar_text(v: &serde_yaml::Value) -> Option<String> {
    match v {
        serde_yaml::Value::String(s) => Some(s.clone()),
        serde_yaml::Value::Bool(b) => Some(if *b { "True".into() } else { "False".into() }),
        serde_yaml::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// A variable's scalar value (group first, then the roles'), or None when unknown or templated.
pub(super) fn var_value(
    var: &str,
    vars: &BTreeMap<String, String>,
    rvals: &BTreeMap<String, String>,
) -> Option<String> {
    var_value_at(var, vars, rvals, 0)
}

/// A variable's scalar value, following an alias of one other variable
/// (`"{{ other }}"` or `"{{ other | default(x) }}"`, the shape the portal's
/// replay switch takes from audit-subscriber's) a few hops; the default when
/// the other is not declared. None when unknown or otherwise templated.
fn var_value_at(
    var: &str,
    vars: &BTreeMap<String, String>,
    rvals: &BTreeMap<String, String>,
    depth: u8,
) -> Option<String> {
    static ALIAS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let unquote = |s: &str| s.trim().trim_matches(|c| c == '\'' || c == '"').to_string();
    let v = vars.get(var).or_else(|| rvals.get(var))?;
    let alias = ALIAS.get_or_init(|| {
        regex::Regex::new(
            r"^\{\{\s*([a-z_][a-z0-9_]*)\s*(?:\|\s*default\(\s*([^(){}]*?)\s*\)\s*)?\}\}$",
        )
        .unwrap()
    });
    if let Some(m) = alias.captures(unquote(v).as_str()) {
        if depth >= 4 {
            return None;
        }
        if vars.contains_key(&m[1]) || rvals.contains_key(&m[1]) {
            return var_value_at(&m[1], vars, rvals, depth + 1);
        }
        return m.get(2).map(|d| unquote(d.as_str()));
    }
    (!v.contains('{')).then(|| unquote(v))
}

/// True / false for the condition shapes the roles use on a variable; None when it
/// cannot be decided (the task then counts). Mirrors `eval_when`.
pub fn eval_when(
    cond: &str,
    vars: &BTreeMap<String, String>,
    rvals: &BTreeMap<String, String>,
) -> Option<bool> {
    let mut c = cond.trim();
    while c.starts_with('(') && c.ends_with(')') && c.matches('(').count() == 1 {
        c = c[1..c.len() - 1].trim();
    }
    if c.contains(" or ") {
        return None;
    }
    if c.contains(" and ") {
        let parts: Vec<Option<bool>> = c
            .split(" and ")
            .map(|x| eval_when(x, vars, rvals))
            .collect();
        if parts.contains(&Some(false)) {
            return Some(false);
        }
        return if parts.contains(&None) {
            None
        } else {
            Some(true)
        };
    }
    if let Some(rest) = c.strip_prefix("not ") {
        return eval_when(rest, vars, rvals).map(|b| !b);
    }
    let re = regex::Regex::new(r#"^\(?\s*([a-z_][a-z0-9_]*)\s*(?:\|\s*default\([^)]*\)\s*)?(\|\s*(bool|length|trim)\s*)?\)?\s*(?:(==|!=|>=|>|<=|<)\s*(\S+))?$"#).unwrap();
    let m = re.captures(c)?;
    let val = var_value(&m[1], vars, rvals)?;
    let filt = m.get(3).map(|x| x.as_str());
    let op = m.get(4).map(|x| x.as_str());
    let rhs = m.get(5).map(|x| x.as_str()).unwrap_or("");
    if filt == Some("length") {
        let left = val.chars().count() as i64;
        let Some(op) = op else { return Some(left > 0) };
        let n: i64 = rhs.parse().ok()?;
        return Some(match op {
            "==" => left == n,
            "!=" => left != n,
            ">" => left > n,
            ">=" => left >= n,
            "<" => left < n,
            _ => left <= n,
        });
    }
    match op {
        Some("==") => return Some(val == rhs.trim_matches(|c| c == '\'' || c == '"')),
        Some("!=") => return Some(val != rhs.trim_matches(|c| c == '\'' || c == '"')),
        Some(_) => return None,
        None => {}
    }
    match val.to_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" | "" => Some(false),
        _ => (filt != Some("bool")).then_some(true),
    }
}

fn conds_of(task: &serde_yaml::Value) -> Vec<serde_yaml::Value> {
    match task.get("when") {
        None | Some(serde_yaml::Value::Null) => vec![],
        Some(serde_yaml::Value::Sequence(s)) => s.clone(),
        Some(v) => vec![v.clone()],
    }
}

/// (nearest key, string) for every string leaf, skipping keys that never make a need.
pub(super) fn strings_of(
    node: &serde_yaml::Value,
    key: Option<&str>,
    out: &mut Vec<(Option<String>, String)>,
) {
    match node {
        serde_yaml::Value::String(s) => out.push((key.map(String::from), s.clone())),
        serde_yaml::Value::Mapping(m) => {
            for (k, v) in m {
                let ks = k.as_str();
                if ks
                    .map(|x| TASK_NOT_NEEDS.contains(&x) || x == "listen")
                    .unwrap_or(false)
                {
                    continue;
                }
                strings_of(v, ks.or(key), out);
            }
        }
        serde_yaml::Value::Sequence(s) => s.iter().for_each(|v| strings_of(v, key, out)),
        _ => {}
    }
}

struct TaskWalk<'a> {
    repo: &'a Path,
    vars: &'a BTreeMap<String, String>,
    rvals: BTreeMap<String, String>,
    out: BTreeMap<String, Vec<String>>,
    seen: std::collections::HashSet<(PathBuf, String)>,
    stack: Vec<String>,
}

impl TaskWalk<'_> {
    fn live(&self, conds: &[serde_yaml::Value]) -> bool {
        conds.iter().all(|c| match c {
            serde_yaml::Value::Bool(b) => *b,
            other => {
                let t = scalar_text(other).unwrap_or_default();
                !t.contains("lookup(") && eval_when(&t, self.vars, &self.rvals) != Some(false)
            }
        })
    }

    fn tasks(
        &mut self,
        items: Option<&serde_yaml::Value>,
        base: &Path,
        role: &str,
        conds: &[serde_yaml::Value],
    ) {
        let Some(serde_yaml::Value::Sequence(items)) = items else {
            return;
        };
        for t in items {
            if !t.is_mapping() {
                continue;
            }
            let mut here = conds.to_vec();
            here.extend(conds_of(t));
            let never = match t.get("tags") {
                Some(serde_yaml::Value::String(s)) => s.contains("never"),
                Some(serde_yaml::Value::Sequence(s)) => {
                    s.iter().any(|x| x.as_str() == Some("never"))
                }
                _ => false,
            };
            if !self.live(&here) || never {
                continue;
            }
            if ["block", "rescue", "always"]
                .iter()
                .any(|k| t.get(*k).is_some())
            {
                for k in ["block", "rescue", "always"] {
                    self.tasks(t.get(k), base, role, &here);
                }
                continue;
            }
            let inc = [
                "include_tasks",
                "import_tasks",
                "ansible.builtin.include_tasks",
                "ansible.builtin.import_tasks",
            ]
            .iter()
            .find_map(|k| t.get(*k));
            if let Some(inc) = inc {
                let f = inc
                    .get("file")
                    .and_then(|v| v.as_str())
                    .or_else(|| inc.as_str());
                if let Some(f) = f.filter(|f| !f.contains('{')) {
                    self.file(&base.join(f), base, role, &here);
                }
                continue; // an include's vars: are parameters; the included file decides
            }
            let rinc = [
                "include_role",
                "import_role",
                "ansible.builtin.include_role",
                "ansible.builtin.import_role",
            ]
            .iter()
            .find_map(|k| t.get(*k));
            if let Some(rinc) = rinc {
                if let Some(n) = rinc
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|n| !n.contains('{'))
                {
                    let entry = rinc
                        .get("tasks_from")
                        .and_then(|v| v.as_str())
                        .unwrap_or("main")
                        .to_string();
                    self.role(n, &here, &entry);
                }
                continue;
            }
            self.task(t, role);
        }
    }

    fn task(&mut self, t: &serde_yaml::Value, role: &str) {
        let ident = regex::Regex::new(r"^[a-z][a-z0-9_]*$").unwrap();
        let soft = regex::Regex::new(r"(?s)\bif\b.*\belse\b").unwrap();
        let mut facts: std::collections::HashSet<String> = std::collections::HashSet::new();
        for k in ["set_fact", "ansible.builtin.set_fact", "vars"] {
            if let Some(serde_yaml::Value::Mapping(m)) = t.get(k) {
                facts.extend(m.keys().filter_map(|x| x.as_str().map(String::from)));
            }
        }
        let mut leaves = Vec::new();
        strings_of(t, None, &mut leaves);
        for (key, text) in leaves {
            if !text.contains("lookup(") || soft.is_match(&text) {
                continue;
            }
            let Some(alts) = binding_alternatives(&text, self.vars, &self.rvals) else {
                continue;
            };
            let var = match key {
                Some(k) if facts.contains(&k) && ident.is_match(&k) => k,
                _ => format!("{role}:{}", alts[0]),
            };
            self.out.entry(var).or_insert(alts);
        }
    }

    fn file(&mut self, path: &Path, base: &Path, role: &str, conds: &[serde_yaml::Value]) {
        let sig = (path.to_path_buf(), format!("{conds:?}"));
        if self.seen.contains(&sig) || self.seen.len() > 500 {
            return;
        }
        self.seen.insert(sig);
        let doc = load_yaml(path);
        self.tasks(Some(&doc), base, role, conds);
    }

    fn role(&mut self, name: &str, conds: &[serde_yaml::Value], entry: &str) {
        let rdir = self.repo.join("ops/ansible/roles").join(name);
        if !rdir.is_dir() || self.stack.iter().any(|r| r == name) {
            return;
        }
        self.stack.push(name.to_string());
        let meta = load_yaml(&rdir.join("meta/main.yml"));
        if let Some(serde_yaml::Value::Sequence(deps)) = meta.get("dependencies") {
            for dep in deps.clone() {
                let dname = dep
                    .as_str()
                    .or_else(|| dep.get("role").and_then(|v| v.as_str()))
                    .map(String::from);
                if let Some(d) = dname.filter(|d| !d.contains('{')) {
                    let mut c = conds.to_vec();
                    c.extend(conds_of(&dep));
                    self.role(&d, &c, "main");
                }
            }
        }
        let tdir = rdir.join("tasks");
        for ext in ["yml", "yaml"] {
            let f = tdir.join(format!("{entry}.{ext}"));
            if f.is_file() {
                self.file(&f, &tdir, name, conds);
                break;
            }
        }
        self.stack.pop();
    }

    fn play(&mut self, path: &Path, depth: u8) {
        let doc = load_yaml(path);
        let base = path.parent().unwrap_or(self.repo).to_path_buf();
        let Some(plays) = doc.as_sequence() else {
            return;
        };
        for p in plays {
            if !p.is_mapping() {
                continue;
            }
            if let Some(imp) = p.get("import_playbook").and_then(|v| v.as_str()) {
                let imp = base.join(imp);
                if imp.is_file() && imp != path && depth < 3 {
                    self.play(&imp, depth + 1);
                }
                continue;
            }
            let pc = conds_of(p);
            self.tasks(p.get("pre_tasks"), &base, "play", &pc);
            if let Some(serde_yaml::Value::Sequence(roles)) = p.get("roles") {
                for r in roles {
                    let n = r
                        .as_str()
                        .or_else(|| r.get("role").and_then(|v| v.as_str()))
                        .or_else(|| r.get("name").and_then(|v| v.as_str()));
                    if let Some(n) = n.filter(|n| !n.contains('{')) {
                        let mut c = pc.clone();
                        c.extend(conds_of(r));
                        self.role(n, &c, "main");
                    }
                }
            }
            self.tasks(p.get("tasks"), &base, "play", &pc);
            self.tasks(p.get("post_tasks"), &base, "play", &pc);
        }
    }
}

/// The literal role names a play's `roles:` lists (through import_playbook).
pub(super) fn play_roles(play: &Path, depth: u8) -> Vec<String> {
    let mut out = Vec::new();
    let doc = load_yaml(play);
    for p in doc.as_sequence().into_iter().flatten() {
        if let Some(imp) = p.get("import_playbook").and_then(|v| v.as_str()) {
            let imp = play.parent().unwrap_or(Path::new(".")).join(imp);
            if imp.is_file() && imp != play && depth < 3 {
                out.extend(play_roles(&imp, depth + 1));
            }
        }
        if let Some(serde_yaml::Value::Sequence(roles)) = p.get("roles") {
            for r in roles {
                let n = r
                    .as_str()
                    .or_else(|| r.get("role").and_then(|v| v.as_str()))
                    .or_else(|| r.get("name").and_then(|v| v.as_str()));
                if let Some(n) = n.filter(|n| !n.contains('{')) {
                    out.push(n.to_string());
                }
            }
        }
    }
    out
}

/// The scalar top-level values of the roles' defaults and vars, first role first.
pub(super) fn role_scalars(repo: &Path, roles: &[String]) -> BTreeMap<String, String> {
    let scalar = regex::Regex::new(r"^([a-z][a-z0-9_]*):\s*(\S.*)$").unwrap();
    let mut out = BTreeMap::new();
    for r in roles {
        for sub in ["defaults", "vars"] {
            let Ok(rd) = std::fs::read_dir(repo.join("ops/ansible/roles").join(r).join(sub)) else {
                continue;
            };
            let mut files: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .map(|x| x == "yml" || x == "yaml")
                        .unwrap_or(false)
                })
                .collect();
            files.sort();
            for f in files {
                let Ok(t) = std::fs::read_to_string(&f) else {
                    continue;
                };
                for line in t.lines() {
                    if let Some(c) = scalar.captures(line) {
                        let v = c[2]
                            .split(" #")
                            .next()
                            .unwrap_or("")
                            .trim()
                            .trim_matches(|ch| ch == '\'' || ch == '"')
                            .to_string();
                        out.entry(c[1].to_string()).or_insert(v);
                    }
                }
            }
        }
    }
    out
}

/// ansible var (or `<role>:<NAME>` for a lookup no variable holds) -> names, for the
/// env lookups in the tasks the play runs on this goatnet. Mirrors `task_bindings`.
pub(super) fn task_bindings(
    repo: &Path,
    play: &Path,
    roles: &[String],
    vars: &BTreeMap<String, String>,
) -> BTreeMap<String, Vec<String>> {
    let mut w = TaskWalk {
        repo,
        vars,
        rvals: role_scalars(repo, roles),
        out: BTreeMap::new(),
        seen: Default::default(),
        stack: vec![],
    };
    w.play(play, 0);
    w.out
}

/// `roles` and every role they pull in: include_role / import_role by a literal
/// name in their tasks and handlers, and meta dependencies. Mirrors `role_closure`
/// in ops/scripts/deploy-secrets-needed.py.
pub(super) fn role_closure(repo: &Path, roles: &[String]) -> Vec<String> {
    let included = regex::Regex::new(
        r#"(?m)(?:include_role|import_role):\s*\n\s+name:\s*['"]?([A-Za-z0-9_.-]+)['"]?\s*$"#,
    )
    .unwrap();
    let mut seen: Vec<String> = Vec::new();
    let mut queue: std::collections::VecDeque<String> = roles.iter().cloned().collect();
    while let Some(r) = queue.pop_front() {
        if seen.contains(&r) {
            continue;
        }
        seen.push(r.clone());
        let rdir = repo.join("ops/ansible/roles").join(&r);
        if !rdir.is_dir() {
            continue;
        }
        for sub in ["tasks", "handlers"] {
            let mut stack = vec![rdir.join(sub)];
            let mut found: Vec<PathBuf> = Vec::new();
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else {
                    continue;
                };
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p
                        .extension()
                        .map(|x| x == "yml" || x == "yaml")
                        .unwrap_or(false)
                    {
                        found.push(p);
                    }
                }
            }
            found.sort();
            for p in found {
                let Ok(t) = std::fs::read_to_string(&p) else {
                    continue;
                };
                queue.extend(included.captures_iter(&t).map(|c| c[1].to_string()));
            }
        }
        if let Ok(t) = std::fs::read_to_string(rdir.join("meta/main.yml")) {
            let doc: serde_yaml::Value = serde_yaml::from_str(&t).unwrap_or_default();
            if let Some(deps) = doc.get("dependencies").and_then(|d| d.as_sequence()) {
                for dep in deps {
                    let name = dep
                        .as_str()
                        .or_else(|| dep.get("role").and_then(|v| v.as_str()));
                    if let Some(n) = name.filter(|n| !n.contains('{')) {
                        queue.push_back(n.to_string());
                    }
                }
            }
        }
    }
    seen
}

/// ansible var -> names, for the env lookups in the defaults and vars of `roles`
/// that no member group overrides and that the play or the role's own tasks and
/// templates reference (goat-get's GOAT_CLI_RELEASE_TOKEN lives there).
pub(super) fn role_default_bindings(
    repo: &Path,
    roles: &[String],
    groups: &[String],
    play_text: &str,
) -> BTreeMap<String, Vec<String>> {
    let word = regex::Regex::new(r"\b[a-z][a-z0-9_]+\b").unwrap();
    let binding = regex::Regex::new(r#"^([a-z][a-z0-9_]*):\s*["'](.*)["']\s*(#.*)?$"#).unwrap();
    let or_names =
        regex::Regex::new(r"#\s*or:\s*([A-Z][A-Z0-9_]*(?:\s*,\s*[A-Z][A-Z0-9_]*)*)").unwrap();
    // `# when: <var>=<value>`: needed only when the group's value (else the role's) is that.
    let when =
        regex::Regex::new(r"#.*?\bwhen:\s*([a-z][a-z0-9_]*)\s*=\s*([A-Za-z0-9_.-]+)").unwrap();
    let scalar = regex::Regex::new(r"^([a-z][a-z0-9_]*):\s*(\S.*)$").unwrap();
    let vars = group_scalars(repo, groups);
    let mut out = BTreeMap::new();
    for r in roles {
        let rdir = repo.join("ops/ansible/roles").join(r);
        let mut used: std::collections::HashSet<String> = word
            .find_iter(play_text)
            .map(|m| m.as_str().to_string())
            .collect();
        let mut stack = vec![rdir.clone()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    let n = p.file_name().and_then(|x| x.to_str()).unwrap_or("");
                    if n != "defaults" && n != "vars" {
                        stack.push(p);
                    }
                } else if let Ok(t) = std::fs::read_to_string(&p) {
                    used.extend(word.find_iter(&t).map(|m| m.as_str().to_string()));
                }
            }
        }
        let mut lines: Vec<String> = Vec::new();
        for sub in ["defaults", "vars"] {
            let Ok(rd) = std::fs::read_dir(rdir.join(sub)) else {
                continue;
            };
            let mut files: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .map(|x| x == "yml" || x == "yaml")
                        .unwrap_or(false)
                })
                .collect();
            files.sort();
            for f in files {
                let Ok(t) = std::fs::read_to_string(&f) else {
                    continue;
                };
                lines.extend(t.lines().map(str::to_string));
            }
        }
        let mut rvals: BTreeMap<String, String> = BTreeMap::new();
        for line in &lines {
            if let Some(c) = scalar.captures(line) {
                let v = c[2]
                    .split(" #")
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches(|ch| ch == '\'' || ch == '"')
                    .to_string();
                rvals.entry(c[1].to_string()).or_insert(v);
            }
        }
        for line in &lines {
            let Some(c) = binding.captures(line) else {
                continue;
            };
            let (var, expr) = (&c[1], &c[2]);
            if !expr.contains("lookup(") || vars.contains_key(var) || !used.contains(var) {
                continue;
            }
            let comment = c.get(3).map(|m| m.as_str()).unwrap_or("");
            if let Some(w) = when.captures(comment) {
                let actual = vars
                    .get(&w[1])
                    .filter(|v| !v.is_empty())
                    .or_else(|| rvals.get(&w[1]));
                if actual.map(String::as_str) != Some(&w[2]) {
                    continue;
                }
            }
            if let Some(mut alts) = binding_alternatives(expr, &vars, &rvals) {
                if let Some(o) = or_names.captures(comment) {
                    for n in o[1].split(',').map(str::trim) {
                        if !alts.iter().any(|a| a == n) {
                            alts.push(n.to_string());
                        }
                    }
                }
                out.insert(var.to_string(), alts);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// goat-get's release token lives in its role defaults, not group_vars: the
    /// deploy gate must require it, as any one of its three names.
    #[test]
    fn a_joining_site_needs_its_founders_name_where_a_role_names_the_founder_first() {
        // ((join_founder_site | default(site_id, true)) | upper ...) + '_SUFFIX': the
        // founder's at a joining site, the site's own at a founder (onboard-runner's
        // NetBird token). Mirrors tests/test_onboard_runner_joiner_token.py.
        let expr = "{{ lookup('env', ((join_founder_site | default(site_id, true)) | upper | replace('-', '_')) + '_NB_API_TOKEN') }}";
        let vars = |kv: &[(&str, &str)]| {
            kv.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>()
        };
        let none = BTreeMap::new();
        assert_eq!(
            binding_alternatives(
                expr,
                &vars(&[("site_id", "beta"), ("join_founder_site", "zagros")]),
                &none
            ),
            Some(vec!["ZAGROS_NB_API_TOKEN".to_string()])
        );
        assert_eq!(
            binding_alternatives(expr, &vars(&[("site_id", "zagros-b")]), &none),
            Some(vec!["ZAGROS_B_NB_API_TOKEN".to_string()])
        );
        assert_eq!(
            binding_alternatives(
                expr,
                &vars(&[("site_id", "zagros-b"), ("join_founder_site", "")]),
                &none
            ),
            Some(vec!["ZAGROS_B_NB_API_TOKEN".to_string()])
        );
        // A variable holding the name, as the portal reads it.
        let rvals: BTreeMap<String, String> = [("nb_env".to_string(), "{{ (join_founder_site | default(site_id, true)) | upper | replace('-', '_') }}_NB_API_TOKEN".to_string())].into();
        let by_name = "{{ lookup('env', nb_env) }}";
        assert_eq!(
            binding_alternatives(
                by_name,
                &vars(&[("site_id", "beta"), ("join_founder_site", "zagros")]),
                &rvals
            ),
            Some(vec!["ZAGROS_NB_API_TOKEN".to_string()])
        );
        assert_eq!(
            binding_alternatives(by_name, &vars(&[("site_id", "zagros-b")]), &rvals),
            Some(vec!["ZAGROS_B_NB_API_TOKEN".to_string()])
        );
        // A site_id-only name is unchanged at a joining site.
        let own = "{{ lookup('env', (site_id | upper | replace('-', '_')) + '_PG_PASS') }}";
        assert_eq!(
            binding_alternatives(
                own,
                &vars(&[("site_id", "beta"), ("join_founder_site", "zagros")]),
                &none
            ),
            Some(vec!["BETA_PG_PASS".to_string()])
        );
    }

    /// The portal's replay switch is an alias of audit-subscriber's
    /// (`"{{ audit_subscriber_replay_enabled | default(false) }}"`). The walk
    /// follows it, so a site that leaves replay off is not asked for the
    /// replay read secret; set on, or declared elsewhere, it is.
    #[test]
    fn a_switch_that_aliases_another_variable_is_decided_through_it() {
        let m = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<String, String>>()
        };
        let rvals = m(&[(
            "portal_replay_enabled",
            "{{ audit_subscriber_replay_enabled | default(false) }}",
        )]);
        assert_eq!(
            eval_when("portal_replay_enabled | bool", &m(&[]), &rvals),
            Some(false),
            "undeclared: its default"
        );
        assert_eq!(
            eval_when(
                "portal_replay_enabled | bool",
                &m(&[("audit_subscriber_replay_enabled", "true")]),
                &rvals
            ),
            Some(true)
        );
        assert_eq!(
            eval_when(
                "portal_replay_enabled | bool",
                &m(&[("audit_subscriber_replay_enabled", "false")]),
                &rvals
            ),
            Some(false)
        );
        assert_eq!(
            eval_when(
                "portal_replay_enabled | bool",
                &m(&[("audit_subscriber_replay_enabled", "{{ x }}y")]),
                &rvals
            ),
            None,
            "templated: undecided"
        );
        let bare = m(&[("portal_replay_enabled", "{{ other }}")]);
        assert_eq!(
            eval_when("portal_replay_enabled | bool", &m(&[]), &bare),
            None,
            "no default and not declared: undecided"
        );
        let cycle = m(&[("a", "{{ b }}"), ("b", "{{ a }}")]);
        assert_eq!(eval_when("a | bool", &m(&[]), &cycle), None, "a cycle ends");
    }
}
