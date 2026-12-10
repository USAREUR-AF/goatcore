//! The capability table and the allowlist of values set outside the pin table.

use super::*;

// --- the curated capability half, and the ungoverned tail -------------------------

/// Rows keyed by these fields; an extension row with the same key replaces the
/// row in place, a new key is appended. Under `deviations`, a var an extension
/// declares carries the extension's scopes only (resolve.py `load_caps`).
const CAPS_ROW_KEYS: [(&str, &str); 4] = [
    ("capabilities", "var"),
    ("node_shape", "var"),
    ("retired", "var"),
    ("cross_goatnet", "capability"),
];

pub fn load_caps(p: &Paths) -> Result<Value> {
    let mut data: Option<Value> = None;
    for path in p.caps_files() {
        let part = read_yaml(&path)?;
        check_caps(p, &path, &part)?;
        let Some(base) = data.as_mut() else {
            data = Some(part);
            continue;
        };
        let base = base.as_object_mut().expect("read_yaml returns a mapping");
        for (section, key) in CAPS_ROW_KEYS {
            let rows = match get(&part, section) {
                Some(Value::Array(a)) if !a.is_empty() => a.clone(),
                _ => continue,
            };
            let mut merged = match base.get(section) {
                Some(Value::Array(a)) => a.clone(),
                _ => Vec::new(),
            };
            for row in rows {
                let k = get(&row, key).cloned().unwrap_or(Value::Null);
                match merged
                    .iter()
                    .position(|r| get(r, key).cloned().unwrap_or(Value::Null) == k)
                {
                    Some(i) => merged[i] = row,
                    None => merged.push(row),
                }
            }
            base.insert(section.to_string(), Value::Array(merged));
        }
        if let Some(Value::Object(devs)) = get(&part, "deviations") {
            let mut all = match base.get("deviations") {
                Some(Value::Object(o)) => o.clone(),
                _ => Map::new(),
            };
            // A var an extension declares carries the extension's scopes only.
            for (var, scopes) in devs {
                all.insert(var.clone(), scopes.clone());
            }
            base.insert("deviations".to_string(), Value::Object(all));
        }
    }
    Ok(data.unwrap_or_else(|| Value::Object(Map::new())))
}

pub(super) fn check_caps(p: &Paths, path: &Path, data: &Value) -> Result<()> {
    for section in ["capabilities", "node_shape", "retired"] {
        let rows = match get(data, section) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a.clone(),
            Some(_) => return die(format!("{}: `{section}:` must be a list", p.rel(path))),
        };
        for row in rows {
            let row = if row.is_object() {
                row
            } else {
                Value::Object(Map::new())
            };
            if !truthy(get(&row, "var")) {
                return die(format!("{}: a `{section}:` row has no `var:`", p.rel(path)));
            }
            if s_of(get(&row, "why").filter(|v| truthy(Some(v))))
                .trim()
                .is_empty()
            {
                return die(format!("{}: `{section}` row '{}' has no `why:` — a tracked row must say why it earns one", p.rel(path), s_of(get(&row, "var"))));
            }
        }
    }
    let devs = match get(data, "deviations") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(o)) => o.clone(),
        Some(_) => return die(format!("{}: `deviations:` must be a mapping", p.rel(path))),
    };
    for (var, scopes) in &devs {
        if let Some(scopes) = scopes.as_object() {
            for (scope, dev) in scopes {
                let dev = if dev.is_object() {
                    dev.clone()
                } else {
                    Value::Object(Map::new())
                };
                if s_of(get(&dev, "reason").filter(|v| truthy(Some(v))))
                    .trim()
                    .is_empty()
                {
                    return die(format!("{}: deviation {var}/{scope} has no `reason:` — a deviation without a reason is a schema error (design doc §2 principle 2)", p.rel(path)));
                }
            }
        }
    }
    Ok(())
}

/// The shrink-only unmigrated-pin tail: (rows, count, declared baseline).
pub fn load_allowlist(p: &Paths) -> Result<(BTreeSet<String>, usize, Option<usize>)> {
    let path = p.allowlist();
    if !path.exists() {
        return Ok((BTreeSet::new(), 0, None));
    }
    let mut rows = BTreeSet::new();
    let mut baseline = None;
    let text = std::fs::read_to_string(&path).map_err(|e| {
        anyhow::Error::from(goat_errors::coded(
            "GB-254",
            format!("{}: {e}", path.display()),
        ))
    })?;
    for raw in text.lines() {
        if let Some(b) = raw.trim().strip_prefix("# baseline:") {
            if let Some(n) = b
                .split_whitespace()
                .next()
                .and_then(|x| x.parse::<usize>().ok())
            {
                baseline = Some(n);
            }
        }
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if !line.contains(':') {
            return die(format!(
                "{}: malformed row '{line}' (want <member_group>:<var>)",
                p.rel(&path)
            ));
        }
        rows.insert(line.to_string());
    }
    let n = rows.len();
    Ok((rows, n, baseline))
}

/// Governed-shaped pin keys defined outside pins.yml in a listed member:
/// (member, key, source path), in the package's scan order.
pub fn scan_outside_pins(
    p: &Paths,
    member_of: &[(String, String)],
) -> Result<Vec<(String, String, String)>> {
    let re = regex::Regex::new(r"(_image|_release_tag)$").unwrap();
    let mut members: Vec<&String> = member_of.iter().map(|(m, _)| m).collect();
    members.sort();
    let mut found = Vec::new();
    for member in members {
        for path in sorted_yml(&p.group_vars().join(member)) {
            if path
                .file_name()
                .map(|n| n == GENERATED_BASENAME)
                .unwrap_or(false)
            {
                continue;
            }
            if let Value::Object(m) = read_yaml(&path)? {
                for k in m.keys() {
                    if re.is_match(k) {
                        found.push((member.clone(), k.clone(), p.rel(&path)));
                    }
                }
            }
        }
    }
    Ok(found)
}
