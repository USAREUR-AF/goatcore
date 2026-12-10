//! The compose file the role renders, checked against its template's shape.

use super::*;

/// The top-level keys the role's `templates/docker-compose.yml.j2` writes.
pub const COMPOSE_TOP_KEYS: [&str; 1] = ["services"];

/// The keys the template writes for its one service. Nothing else (an
/// `entrypoint`, `configs`, `secrets`, `env_file`, `volumes_from`,
/// `extends`) is accepted: each can change what the router runs or reads.
pub const COMPOSE_SERVICE_KEYS: [&str; 11] = [
    "command",
    "container_name",
    "deploy",
    "environment",
    "healthcheck",
    "image",
    "labels",
    "ports",
    "restart",
    "ulimits",
    "volumes",
];

/// The volume modes the template writes (a volume without one is
/// read-write).
pub const COMPOSE_VOLUME_MODES: [&str; 1] = ["ro"];

/// The router's command as the template writes it.
pub const COMPOSE_COMMAND: [&str; 2] = ["--config", "/etc/zenoh/config.json5"];

/// The environment variables the template sets.
pub const COMPOSE_ENVIRONMENT: [&str; 2] = ["RUST_LOG", "ZENOH_RUNTIME"];

/// The environment variables the template sets only under a condition,
/// after [`COMPOSE_ENVIRONMENT`]: `GOAT_ZENOH_KX_PQ_ONLY` when the role's
/// `goat_zenoh_kx_pq_only` is on (ADR 1305 decision 5 step 3). Its value is
/// the template's literal, which [`compose_shape`] holds it to.
pub const COMPOSE_ENVIRONMENT_OPTIONAL: [&str; 1] = ["GOAT_ZENOH_KX_PQ_ONLY"];

/// The volumes of a compose file's one service, as (host source, container
/// target), once the file is shown to have the template's shape and no
/// more. Refused: a `$` anywhere (Compose interpolates it), a YAML anchor,
/// alias or merge key, a top-level key or a service key the template does
/// not write, a second service, a command other than the template's, an
/// environment other than its two keys (and its conditional one after them)
/// or a value holding a quote or a line break, a volume not written `source:target[:mode]` or with a relative
/// source, and two volumes with one target (Compose keeps the last).
pub fn compose_mounts(text: &str) -> Result<Vec<(String, String)>, String> {
    if text.contains('$') {
        return Err("it holds a '$', which Compose interpolates".into());
    }
    // A YAML tag (`!!binary`, `!!str`, Compose's `!reset` and `!override`,
    // `!<...>`, any `!name`) changes what Compose reads from what serde_yaml
    // gives: `!!binary` is decoded by Compose and then interpolated, `!reset`
    // drops the value. The role's template writes no '!', so any is refused.
    if let Some(l) = text.lines().find(|l| l.contains('!')) {
        return Err(format!(
            "it holds a '!', which starts a YAML tag Compose reads otherwise ({}); the role's template writes none",
            l.trim()
        ));
    }
    let d: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|e| format!("it is not YAML ({e})"))?;
    // A YAML escape (`\x24`, `\u0024`) gives a '$' the text does not show:
    // every parsed key and value is read for one too.
    fn dollar(v: &serde_yaml::Value) -> Option<String> {
        match v {
            serde_yaml::Value::String(s) if s.contains('$') => Some(s.clone()),
            serde_yaml::Value::Sequence(s) => s.iter().find_map(dollar),
            serde_yaml::Value::Mapping(m) => {
                m.iter().find_map(|(k, v)| dollar(k).or_else(|| dollar(v)))
            }
            serde_yaml::Value::Tagged(t) => dollar(&t.value),
            _ => None,
        }
    }
    fn nul(v: &serde_yaml::Value) -> bool {
        match v {
            serde_yaml::Value::String(s) => s.contains('\0'),
            serde_yaml::Value::Sequence(s) => s.iter().any(nul),
            serde_yaml::Value::Mapping(m) => m.iter().any(|(k, v)| nul(k) || nul(v)),
            serde_yaml::Value::Tagged(t) => nul(&t.value),
            _ => false,
        }
    }
    if let Some(s) = dollar(&d) {
        return Err(format!(
            "it holds '{s}', whose '$' (written as a YAML escape) Compose interpolates"
        ));
    }
    // A NUL, raw or as an escape, is read by serde_yaml and refused by
    // Compose at the restart.
    if text.contains('\0') || nul(&d) {
        return Err("it holds a NUL, which Compose refuses".into());
    }
    // serde_yaml applies anchors and aliases and keeps a merge key as a key,
    // while Compose applies the merge: the text is read for each, in block
    // and flow style, at every YAML line break, and for a directive.
    if let Some((what, l)) = yaml_indicator(text) {
        return Err(format!(
            "it uses {what} ({l}); the role's template writes none"
        ));
    }
    let m = d.as_mapping().ok_or("it is not a mapping")?;
    for k in m.keys() {
        let k = k.as_str().unwrap_or("?");
        if !COMPOSE_TOP_KEYS.contains(&k) {
            return Err(format!(
                "it sets the top-level key {k}, which the role's template does not write"
            ));
        }
    }
    let services = d
        .get("services")
        .and_then(|s| s.as_mapping())
        .ok_or("it names no services")?;
    let [(_, svc)] = services.iter().collect::<Vec<_>>()[..] else {
        return Err(format!("it names {} services, not one", services.len()));
    };
    let svc = svc.as_mapping().ok_or("its service is not a mapping")?;
    for k in svc.keys() {
        let k = k.as_str().unwrap_or("?");
        if !COMPOSE_SERVICE_KEYS.contains(&k) {
            return Err(format!(
                "its service sets {k}, which the role's template does not write"
            ));
        }
    }
    let get = |k: &str| svc.get(serde_yaml::Value::String(k.into()));
    let command: Option<Vec<&str>> = get("command")
        .and_then(|c| c.as_sequence())
        .and_then(|s| s.iter().map(|x| x.as_str()).collect());
    if command.as_deref() != Some(&COMPOSE_COMMAND[..]) {
        return Err(format!(
            "its command is not the template's {COMPOSE_COMMAND:?} ({})",
            serde_yaml::to_string(&get("command"))
                .unwrap_or_default()
                .trim()
        ));
    }
    let env = get("environment")
        .and_then(|e| e.as_mapping())
        .ok_or("its environment is not the template's mapping")?;
    let keys: Vec<&str> = env.keys().map(|k| k.as_str().unwrap_or("?")).collect();
    let with_optional: Vec<&str> = COMPOSE_ENVIRONMENT
        .iter()
        .chain(COMPOSE_ENVIRONMENT_OPTIONAL.iter())
        .copied()
        .collect();
    if keys != COMPOSE_ENVIRONMENT && keys != with_optional {
        return Err(format!(
            "its environment sets {keys:?}, not the template's {COMPOSE_ENVIRONMENT:?} (or {with_optional:?})"
        ));
    }
    for (k, v) in env {
        let v = v.as_str().ok_or_else(|| {
            format!(
                "its environment's {} is not a string",
                k.as_str().unwrap_or("?")
            )
        })?;
        if v.contains(['\n', '\r', '"', '\'']) {
            return Err(format!(
                "its environment's {} holds a quote or a line break",
                k.as_str().unwrap_or("?")
            ));
        }
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for v in get("volumes")
        .and_then(|v| v.as_sequence())
        .cloned()
        .unwrap_or_default()
    {
        let s = v.as_str().ok_or_else(|| {
            format!(
                "a volume is not written source:target ({})",
                serde_yaml::to_string(&v).unwrap_or_default().trim()
            )
        })?;
        let fields: Vec<&str> = s.split(':').collect();
        match fields[..] {
            [_, _] | [_, _, _] => {}
            _ => {
                return Err(format!(
                    "the volume '{s}' is not written source:target[:ro]"
                ))
            }
        }
        if let Some(mode) = fields.get(2) {
            if !COMPOSE_VOLUME_MODES.contains(mode) {
                return Err(format!(
                    "the volume '{s}' has the mode '{mode}', and the role's template writes only {COMPOSE_VOLUME_MODES:?}"
                ));
            }
        }
        let mut f = fields.iter().copied();
        match (f.next(), f.next()) {
            (Some(a), Some(b)) if a.starts_with('/') && b.starts_with('/') => {
                // Compose cleans a path before it mounts it, so only a path
                // already in clean form is compared as written.
                for p in [a, b] {
                    if !clean_path(p) {
                        return Err(format!(
                            "the volume '{s}' names {p}, which is not in clean form (a '.' or '..' segment, '//', or a trailing '/'); Compose cleans it before mounting"
                        ));
                    }
                }
                if out.iter().any(|(_, t)| t == b) {
                    return Err(format!("two volumes target {b}; Compose mounts the last"));
                }
                out.push((a.to_string(), b.to_string()))
            }
            (Some(_), Some(_)) => {
                return Err(format!(
                    "the volume '{s}' has a source or target that is not an absolute path"
                ))
            }
            _ => return Err(format!("the volume '{s}' is not written source:target")),
        }
    }
    // A mount inside another's target replaces what the router reads there
    // (a file over the TLS folder's CA bundle).
    for (_, t) in &out {
        if let Some((_, o)) = out.iter().find(|(_, o)| t.starts_with(&format!("{o}/"))) {
            return Err(format!(
                "the volume at {t} is inside the volume at {o}, and replaces what the router reads there"
            ));
        }
    }
    compose_shape(&d)?;
    Ok(out)
}

/// The role's compose template, as this goatbuilder was built with it.
const COMPOSE_TEMPLATE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../ops/ansible/roles/goat-zenoh/templates/docker-compose.yml.j2"
));

/// The form of each value the compose template fills, by the variable that
/// fills it: a pattern for the whole value, with no quote, line break, space
/// or `$`. A number has no leading zero (YAML 1.1 reads `017` as octal), a
/// log filter starts with a letter (so it is not a number or a date), an
/// address is a dotted IPv4 one, a port is at most 65535 and a path is
/// absolute and clean. A variable the template uses that is not here makes
/// every compose file fail the check.
fn compose_form(var: &str) -> Option<&'static str> {
    Some(match var {
        "zenoh_stack" => r"[A-Za-z0-9][A-Za-z0-9_.-]*",
        "zenoh_router_image" => r"[A-Za-z0-9][A-Za-z0-9._/:@-]*",
        "goat_zenoh_nofile" | "goat_zenoh_rx_worker_threads" => r"[1-9][0-9]{0,9}",
        "goat_zenoh_cpus" => r"(?:0|[1-9][0-9]{0,3})(?:\.[0-9]{1,3})?",
        "goat_zenoh_memory" | "goat_zenoh_memory_reservation" => {
            r"[1-9][0-9]{0,12}[bkmgBKMG]?[bB]?"
        }
        "goat_zenoh_rust_log" => r"[A-Za-z][A-Za-z0-9_=,:.-]*",
        "goat_zenoh_listen_host" | "goat_zenoh_listen_lan_host" | "goat_zenoh_rest_host" => {
            r"[0-9]{1,3}(?:\.[0-9]{1,3}){3}"
        }
        "goat_zenoh_listen_port" | "goat_zenoh_quic_port" | "goat_zenoh_rest_port" => {
            r"[1-9][0-9]{0,4}"
        }
        "goat_zenoh_config_path"
        | "goat_zenoh_plugin_dir"
        | "goat_zenoh_tls_dir"
        | "goat_zenoh_storage_path" => r"/[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*",
        _ => return None,
    })
}

/// Whether a value the template fills with `var` holds what its form
/// allows beyond the pattern: an address and a port in range, a clean path,
/// an image name with a letter in it.
fn compose_value_ok(var: &str, v: &str) -> bool {
    match var {
        "goat_zenoh_listen_host" | "goat_zenoh_listen_lan_host" | "goat_zenoh_rest_host" => {
            v.parse::<std::net::Ipv4Addr>().is_ok()
        }
        "goat_zenoh_listen_port" | "goat_zenoh_quic_port" | "goat_zenoh_rest_port" => {
            v.parse::<u16>().is_ok()
        }
        "goat_zenoh_config_path"
        | "goat_zenoh_plugin_dir"
        | "goat_zenoh_tls_dir"
        | "goat_zenoh_storage_path" => clean_path(v),
        "zenoh_router_image" => v.chars().any(|c| c.is_ascii_alphabetic()),
        _ => true,
    }
}

/// A part of a value the template writes: its own text, or a variable's.
#[derive(Debug, Clone)]
enum Part {
    Text(String),
    Var(String),
}

/// The template's tree: a value it writes as it is, one it fills from
/// variables, a mapping whose entries may be conditional, or a list whose
/// items may be conditional (`{% if %}`).
#[derive(Debug, Clone)]
enum Shape {
    Lit(serde_yaml::Value),
    Fill(Vec<Part>, String),
    Map(Vec<(bool, Shape, Shape)>),
    Seq(Vec<(bool, Shape)>),
}

/// The private-use characters that stand in for a variable (around its
/// index) and mark a conditional list item while the template is read as
/// YAML.
const VAR_MARK: char = '\u{E000}';
const OPTIONAL_MARK: char = '\u{E001}';

/// The role's compose template read as a [`Shape`]: comment lines dropped,
/// each `{{ ... }}` a variable (named by its first word), each list item
/// between `{% if %}` and `{% endif %}` conditional, and each mapping entry
/// there conditional when it is written `NAME: "value"` with no variable.
/// Any other Jinja statement fails it.
fn compose_template_shape(tpl: &str) -> Result<Shape, String> {
    let mut vars: Vec<String> = Vec::new();
    let mut yaml = String::new();
    let mut cond = false;
    for l in tpl.lines() {
        let t = l.trim();
        if t.starts_with('#') {
            continue;
        }
        if t.starts_with("{% if ") && t.ends_with("%}") && !cond {
            cond = true;
            continue;
        }
        if t == "{% endif %}" && cond {
            cond = false;
            continue;
        }
        if t.contains("{%") || t.contains("{#") {
            return Err(format!(
                "the template holds '{t}', which this check does not read"
            ));
        }
        let mut line = String::new();
        let mut rest = l;
        while let Some(i) = rest.find("{{") {
            let j = rest[i..]
                .find("}}")
                .ok_or_else(|| format!("the template's '{t}' opens a value it does not close"))?;
            let inner = rest[i + 2..i + j].trim();
            let name: String = inner
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if compose_form(&name).is_none() {
                return Err(format!(
                    "the template fills a value with {name}, which this check has no form for"
                ));
            }
            line.push_str(&rest[..i]);
            line.push_str(&format!("{VAR_MARK}{}{VAR_MARK}", vars.len()));
            vars.push(name);
            rest = &rest[i + j + 2..];
        }
        line.push_str(rest);
        if cond {
            let item = line
                .split_once("- \"")
                .filter(|(lead, _)| lead.trim().is_empty());
            let entry = line.split_once(": \"").filter(|(name, _)| {
                let n = name.trim_start();
                name.len() > n.len()
                    && !line.contains(VAR_MARK)
                    && n.starts_with(|c: char| c.is_ascii_uppercase())
                    && n.chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            });
            line = match (item, entry) {
                (Some((lead, item)), _) => format!("{lead}- \"{OPTIONAL_MARK}{item}"),
                (None, Some((name, value))) => {
                    let n = name.trim_start();
                    let lead = &name[..name.len() - n.len()];
                    format!("{lead}{OPTIONAL_MARK}{n}: \"{value}")
                }
                (None, None) => {
                    return Err(format!(
                        "the template's conditional line '{t}' is not a quoted list item or a NAME: \"value\" entry"
                    ))
                }
            };
        }
        yaml.push_str(&line);
        yaml.push('\n');
    }
    let v: serde_yaml::Value = serde_yaml::from_str(&yaml)
        .map_err(|e| format!("the template is not YAML once read ({e})"))?;
    fn shape(v: &serde_yaml::Value, vars: &[String]) -> Shape {
        match v {
            serde_yaml::Value::Mapping(m) => Shape::Map(
                m.iter()
                    .map(
                        |(k, v)| match k.as_str().and_then(|s| s.strip_prefix(OPTIONAL_MARK)) {
                            Some(rest) => (
                                true,
                                shape(&serde_yaml::Value::String(rest.into()), vars),
                                shape(v, vars),
                            ),
                            None => (false, shape(k, vars), shape(v, vars)),
                        },
                    )
                    .collect(),
            ),
            serde_yaml::Value::Sequence(s) => Shape::Seq(
                s.iter()
                    .map(
                        |x| match x.as_str().and_then(|s| s.strip_prefix(OPTIONAL_MARK)) {
                            Some(rest) => {
                                (true, shape(&serde_yaml::Value::String(rest.into()), vars))
                            }
                            None => (false, shape(x, vars)),
                        },
                    )
                    .collect(),
            ),
            serde_yaml::Value::String(s) if s.contains(VAR_MARK) => {
                let mut parts = Vec::new();
                let mut shown = String::new();
                for (i, p) in s.split(VAR_MARK).enumerate() {
                    if i % 2 == 0 {
                        if !p.is_empty() {
                            parts.push(Part::Text(p.to_string()));
                        }
                        shown.push_str(p);
                    } else {
                        let name = p
                            .parse::<usize>()
                            .ok()
                            .and_then(|i| vars.get(i))
                            .cloned()
                            .unwrap_or_default();
                        shown.push_str(&format!("{{{{ {name} }}}}"));
                        parts.push(Part::Var(name));
                    }
                }
                Shape::Fill(parts, shown)
            }
            other => Shape::Lit(other.clone()),
        }
    }
    Ok(shape(&v, &vars))
}

/// The values the variables took where the compose file was read so far.
type Bound = BTreeMap<String, String>;

/// Whether `v`, at `path`, is what the template writes there.
fn shape_matches(
    s: &Shape,
    v: &serde_yaml::Value,
    path: &str,
    b: &mut Bound,
) -> Result<(), String> {
    let show = |v: &serde_yaml::Value| {
        serde_yaml::to_string(v)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    match s {
        Shape::Lit(x) => {
            if x == v {
                Ok(())
            } else {
                Err(format!(
                    "its {path} is '{}', where the role's template writes '{}'",
                    show(v),
                    show(x)
                ))
            }
        }
        Shape::Fill(parts, shown) => {
            // A number the template writes unquoted is read as one; every
            // other filled value is a string.
            let numeric = matches!(&parts[..], [Part::Var(n)] if n == "goat_zenoh_nofile" || n == "goat_zenoh_rx_worker_threads");
            let text = match v {
                serde_yaml::Value::Number(n) if numeric && n.is_u64() => n.to_string(),
                serde_yaml::Value::String(t) if !numeric => t.clone(),
                _ => {
                    return Err(format!(
                        "its {path} is '{}', which is not the {} the role's template writes there ({shown})",
                        show(v),
                        if numeric { "number" } else { "string" }
                    ))
                }
            };
            if text.contains(['"', '\'', '\n', '\r']) {
                return Err(format!(
                    "its {path} holds a quote or a line break ('{}'), which no value the role's template fills may hold",
                    text.escape_debug()
                ));
            }
            let mut re = String::from("^");
            for p in parts {
                match p {
                    Part::Text(t) => re.push_str(&regex::escape(t)),
                    Part::Var(n) => re.push_str(&format!("({})", compose_form(n).unwrap_or("$^"))),
                }
            }
            re.push('$');
            let caps = regex::Regex::new(&re)
                .ok()
                .and_then(|r| r.captures(&text).map(|c| c.iter().skip(1).map(|m| m.map(|m| m.as_str().to_string())).collect::<Vec<_>>()))
                .ok_or_else(|| format!("its {path} is '{text}', which is not the form the role's template writes there ({shown})"))?;
            let names = parts.iter().filter_map(|p| match p {
                Part::Var(n) => Some(n),
                Part::Text(_) => None,
            });
            for (n, got) in names.zip(caps) {
                let got = got.unwrap_or_default();
                if !compose_value_ok(n, &got) {
                    return Err(format!("its {path} is '{text}', whose {n} '{got}' is not one the role's template may write ({shown})"));
                }
                match b.get(n) {
                    Some(was) if *was != got => {
                        return Err(format!(
                            "its {path} gives {n} as '{got}', where it is '{was}' elsewhere in the file; the role's template writes one value for it"
                        ))
                    }
                    _ => {
                        b.insert(n.clone(), got);
                    }
                }
            }
            Ok(())
        }
        Shape::Map(entries) => {
            let m = v.as_mapping().ok_or_else(|| {
                format!(
                    "its {path} is '{}', where the role's template writes a mapping",
                    show(v)
                )
            })?;
            let mut used = vec![false; entries.len()];
            for (k, val) in m {
                let ks = k.as_str().ok_or_else(|| {
                    format!("its {path} has a key that is not a string ('{}')", show(k))
                })?;
                let here = if path.is_empty() {
                    ks.to_string()
                } else {
                    format!("{path}.{ks}")
                };
                let lit = entries
                    .iter()
                    .position(|(_, sk, _)| matches!(sk, Shape::Lit(x) if x.as_str() == Some(ks)));
                let i = match lit {
                    Some(i) => Some(i),
                    None => entries.iter().enumerate().position(|(i, (_, sk, _))| {
                        !used[i]
                            && matches!(sk, Shape::Fill(..))
                            && shape_matches(sk, k, &here, &mut b.clone()).is_ok()
                    }),
                };
                let Some(i) = i.filter(|i| !used[*i]) else {
                    return Err(format!(
                        "its {} sets {ks}, which the role's template does not write",
                        if path.is_empty() { "top level" } else { path }
                    ));
                };
                used[i] = true;
                if matches!(entries[i].1, Shape::Fill(..)) {
                    shape_matches(&entries[i].1, k, &here, b)?;
                }
                shape_matches(&entries[i].2, val, &here, b)?;
            }
            if let Some(i) = (0..entries.len()).find(|i| !used[*i] && !entries[*i].0) {
                let k = match &entries[i].1 {
                    Shape::Lit(x) => show(x),
                    Shape::Fill(_, shown) => shown.clone(),
                    _ => "?".into(),
                };
                return Err(format!(
                    "its {} does not set {k}, which the role's template writes",
                    if path.is_empty() { "top level" } else { path }
                ));
            }
            Ok(())
        }
        Shape::Seq(items) => {
            let s = v.as_sequence().ok_or_else(|| {
                format!(
                    "its {path} is '{}', where the role's template writes a list",
                    show(v)
                )
            })?;
            let mut i = 0;
            for (optional, item) in items {
                let here = format!("{path}[{i}]");
                match s.get(i) {
                    Some(x) if *optional => {
                        let mut tried = b.clone();
                        if shape_matches(item, x, &here, &mut tried).is_ok() {
                            *b = tried;
                            i += 1;
                        }
                    }
                    Some(x) => {
                        shape_matches(item, x, &here, b)?;
                        i += 1;
                    }
                    None if *optional => {}
                    None => {
                        return Err(format!(
                            "its {path} has {} items, fewer than the role's template writes",
                            s.len()
                        ))
                    }
                }
            }
            if let Some(x) = s.get(i) {
                return Err(format!(
                    "its {path}[{i}] is '{}', an item the role's template does not write there",
                    show(x)
                ));
            }
            Ok(())
        }
    }
}

/// The compose file has the role template's tree: the same keys at every
/// depth, the same list items (a conditional one present or not), each
/// value the template writes as it is equal, and each value it fills in
/// its variable's form, with one value per variable across the file.
fn compose_shape(d: &serde_yaml::Value) -> Result<(), String> {
    let s = compose_template_shape(COMPOSE_TEMPLATE).map_err(|e| {
        format!("the role's compose template this goatbuilder was built with cannot be read ({e})")
    })?;
    shape_matches(&s, d, "", &mut Bound::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The role's compose file as its template renders it (rendered by
    /// Ansible from `templates/docker-compose.yml.j2` for the synthetic site
    /// zagros, in check mode).
    const RENDERED_COMPOSE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/federate/testdata/goat-zenoh-docker-compose.yml"
    ));

    /// The template's own rendered output passes, and gives its mounts.
    #[test]
    fn the_templates_compose_file_passes_and_gives_its_mounts() {
        let m = compose_mounts(RENDERED_COMPOSE).unwrap();
        assert!(m.contains(&(
            "/etc/zagros-zenoh/config.json5".to_string(),
            "/etc/zenoh/config.json5".to_string()
        )));
        assert!(m.contains(&(
            "/etc/zagros-zenoh/tls".to_string(),
            "/etc/zagros-zenoh/tls".to_string()
        )));
    }

    /// The shape the compose check allows is the template's: its top-level
    /// keys, its one service's keys, its command and its environment keys,
    /// read from the template itself.
    #[test]
    fn the_allowed_compose_shape_is_the_templates() {
        let tpl = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../ops/ansible/roles/goat-zenoh/templates/docker-compose.yml.j2"),
        )
        .unwrap();
        let key = |l: &str, indent: usize| -> Option<String> {
            let s = l.strip_prefix(&" ".repeat(indent))?;
            if s.starts_with([' ', '#', '-', '{']) {
                return None;
            }
            s.split_once(':').map(|(k, _)| k.to_string())
        };
        let top: Vec<String> = tpl.lines().filter_map(|l| key(l, 0)).collect();
        assert_eq!(top, COMPOSE_TOP_KEYS);
        let svc: BTreeSet<String> = tpl.lines().filter_map(|l| key(l, 4)).collect();
        assert_eq!(
            svc,
            COMPOSE_SERVICE_KEYS.iter().map(|s| s.to_string()).collect()
        );
        let section = |name: &str| -> Vec<&str> {
            let mut it = tpl
                .lines()
                .skip_while(|l| *l != format!("    {name}:"))
                .skip(1);
            let mut out = Vec::new();
            for l in it.by_ref() {
                if !l.starts_with("      ")
                    && !l.trim().is_empty()
                    && !l.trim_start().starts_with('#')
                    && !l.starts_with("{%")
                {
                    break;
                }
                out.push(l);
            }
            out
        };
        let command: Vec<&str> = section("command")
            .into_iter()
            .filter_map(|l| l.trim().strip_prefix("- "))
            .collect();
        assert_eq!(command, COMPOSE_COMMAND);
        let env: Vec<String> = section("environment")
            .into_iter()
            .filter_map(|l| key(l, 6))
            .collect();
        let with_optional: Vec<&str> = COMPOSE_ENVIRONMENT
            .iter()
            .chain(COMPOSE_ENVIRONMENT_OPTIONAL.iter())
            .copied()
            .collect();
        assert_eq!(env, with_optional);
    }

    /// Anything outside the template's shape is refused: a key the template
    /// does not write (an entrypoint, configs, secrets, env_file,
    /// volumes_from, extends, include), another command, another
    /// environment key or a value with a quote or a line break, a `$`
    /// (Compose interpolates it), a YAML anchor, alias or merge key, a
    /// relative volume source, a volume not written source:target, two
    /// volumes with one target (Compose keeps the last), and another top
    /// level or a second service.
    #[test]
    fn a_compose_file_outside_the_templates_shape_is_refused() {
        let c = RENDERED_COMPOSE;
        let svc = "    container_name: zagros-zenoh-router\n";
        let vol = "      - \"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"\n";
        let cases: Vec<(String, &str)> = vec![
            // (a) a value the template interpolates unescaped, breaking out
            // of its quotes into an entrypoint.
            (
                c.replace(
                    "      RUST_LOG: \"info\"\n",
                    "      RUST_LOG: \"info\"\n    entrypoint: [\"/zenohd\", \"--cfg=transport/link/tls/root_ca_certificate:/tmp/other.pem\"]\n    x-rest:\n",
                ),
                "entrypoint",
            ),
            // (b) a duplicate target: Compose keeps the last.
            (
                c.replace(vol, &format!("{vol}      - \"/tmp/other.json5:/etc/zenoh/config.json5:ro\"\n")),
                "/etc/zenoh/config.json5",
            ),
            // (c) configs targeting the configuration.
            (
                c.replace(svc, &format!("{svc}    configs:\n      - source: other\n        target: /etc/zenoh/config.json5\n")),
                "configs",
            ),
            (format!("{c}configs:\n  other:\n    file: /tmp/other.json5\n"), "configs"),
            (c.replace("RUST_LOG: \"info\"", "RUST_LOG: \"${LOG}\""), "$"),
            (c.replace("    restart: unless-stopped\n", "    restart: &r unless-stopped\n"), "anchor"),
            (c.replace(svc, &format!("{svc}    <<: {{privileged: true}}\n")), "merge"),
            (c.replace("      - /etc/zenoh/config.json5\n", "      - /tmp/other.json5\n"), "command"),
            (c.replace("      RUST_LOG: \"info\"\n", "      RUST_LOG: \"info\"\n      EXTRA: \"x\"\n"), "EXTRA"),
            (c.replace("RUST_LOG: \"info\"", "RUST_LOG: \"in'fo\""), "RUST_LOG"),
            (c.replace("RUST_LOG: \"info\"", "RUST_LOG: \"info\\nx\""), "RUST_LOG"),
            (c.replace(vol, "      - \"store:/var/lib/zagros-zenoh/store\"\n"), "store"),
            (c.replace(vol, "      - \"/var/lib/zagros-zenoh/store\"\n"), "source:target"),
            (c.replace(svc, &format!("{svc}    env_file: [/tmp/e]\n")), "env_file"),
            (c.replace(svc, &format!("{svc}    volumes_from: [other]\n")), "volumes_from"),
            (c.replace(svc, &format!("{svc}    extends: {{service: other}}\n")), "extends"),
            (format!("{c}include:\n  - /tmp/other.yml\n"), "include"),
            (format!("{c}  second:\n    image: x\n"), "services"),
        ];
        for (text, what) in cases {
            let e = compose_mounts(&text).expect_err(what);
            assert!(e.contains(what), "{what}: {e}");
        }
    }

    /// Compose cleans a mount path (`/./`, `//`, a trailing `/`) and keeps
    /// the last mount for a target: a source or target not already in clean
    /// form is refused, so two spellings of one target cannot both pass.
    #[test]
    fn a_compose_mount_path_not_in_clean_form_is_refused() {
        let c = RENDERED_COMPOSE;
        let vol = "      - \"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"\n";
        let add = |v: &str| c.replace(vol, &format!("{vol}      - \"{v}\"\n"));
        let cases = [
            add("/tmp/other.json5:/etc/zenoh/./config.json5:ro"),
            add("/tmp/other.json5:/etc/zenoh//config.json5:ro"),
            add("/tmp/evtls:/etc/zagros-zenoh/tls/:ro"),
            add("/tmp/x:/etc/zenoh/../zenoh/config.json5:ro"),
            c.replace(
                "\"/etc/zagros-zenoh/config.json5:/etc/zenoh/config.json5:ro\"",
                "\"/etc/zagros-zenoh/./config.json5:/etc/zenoh/config.json5:ro\"",
            ),
            c.replace(
                "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:ro\"",
                "\"/etc/zagros-zenoh/tls/:/etc/zagros-zenoh/tls:ro\"",
            ),
        ];
        for text in cases {
            let e = compose_mounts(&text).expect_err(&text);
            assert!(e.contains("clean"), "{e}");
        }
    }

    /// A mount whose target lies inside another mount's target (a file over
    /// the TLS folder's CA bundle) replaces what the router reads there:
    /// refused.
    #[test]
    fn a_mount_inside_another_mounts_target_is_refused() {
        let vol = "      - \"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"\n";
        let text = RENDERED_COMPOSE.replace(
            vol,
            &format!("{vol}      - \"/tmp/evil.pem:/etc/zagros-zenoh/tls/ca-root-cert.pem:ro\"\n"),
        );
        let e = compose_mounts(&text).unwrap_err();
        assert!(
            e.contains("/etc/zagros-zenoh/tls/ca-root-cert.pem") && e.contains("inside"),
            "{e}"
        );
    }

    /// A `$` written as a YAML escape is a `$` once parsed, which Compose
    /// interpolates at the restart: refused in any value or key.
    #[test]
    fn a_dollar_written_as_a_yaml_escape_is_refused() {
        let c = RENDERED_COMPOSE;
        for text in [
            c.replace(
                "image: example/zenoh:x@sha256:0000000000000000000000000000000000000000000000000000000000000000",
                "image: \"example/zenoh:\\x24{TAG:-x}\"",
            ),
            c.replace(
                "ZENOH_RUNTIME: \"(rx: (worker_threads: 8))\"",
                "ZENOH_RUNTIME: \"\\u0024{R:-x}\"",
            ),
            c.replace(
                "    restart: unless-stopped\n",
                "    restart: \"\\x24{R:-no}\"\n",
            ),
        ] {
            assert!(!text.contains('$'));
            let e = compose_mounts(&text).expect_err(&text);
            assert!(e.contains('$'), "{e}");
        }
    }

    /// A YAML tag is refused wherever it is: Compose decodes `!!binary` and
    /// then interpolates it, and acts on `!reset` and `!override`.
    #[test]
    fn a_yaml_tag_in_the_compose_file_is_refused() {
        let c = RENDERED_COMPOSE;
        let vol = "      - \"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"\n";
        for text in [
            c.replace(
                "image: example/zenoh:x@sha256:0000000000000000000000000000000000000000000000000000000000000000",
                "image: !!binary ZXhhbXBsZS96ZW5vaDoke1RBRzoteH0=",
            ),
            c.replace(
                "ZENOH_RUNTIME: \"(rx: (worker_threads: 8))\"",
                "ZENOH_RUNTIME: !!binary JHtSOi14fQ==",
            ),
            c.replace("    command:\n", "    command: !reset\n"),
            c.replace(vol, &format!("{vol}      - !reset \"/tmp/evil:/opt/q\"\n")),
            c.replace("    volumes:\n", "    volumes: !override\n"),
            c.replace("restart: unless-stopped", "restart: !foo unless-stopped"),
            c.replace(
                "restart: unless-stopped",
                "restart: !<tag:yaml.org,2002:str> unless-stopped",
            ),
        ] {
            let e = compose_mounts(&text).expect_err(&text);
            assert!(e.contains("YAML tag"), "{e}");
        }
    }

    /// A volume's mode is the template's (`ro`) or none: an SELinux
    /// relabel, another mode, or a fourth field is refused.
    #[test]
    fn a_volume_mode_the_template_does_not_write_is_refused() {
        let vol = "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:ro\"";
        for v in [
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:Z\"",
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:z\"",
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:rw,z\"",
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:rw\"",
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:ro:/etc/zenoh/config.json5\"",
        ] {
            let text = RENDERED_COMPOSE.replace(vol, v);
            assert_ne!(text, RENDERED_COMPOSE);
            let e = compose_mounts(&text).expect_err(v);
            assert!(
                e.contains("mode") || e.contains("source:target[:ro]"),
                "{v}: {e}"
            );
        }
    }

    /// Below the service's keys the compose file is the template's tree:
    /// a device request a filled value broke out into (`devices`, which
    /// Compose turns into a CDI request), a healthcheck command other than
    /// the template's, a port published as Compose's default, and a label
    /// or a ulimit the template does not write are each refused.
    #[test]
    fn a_compose_file_is_refused_below_its_keys_where_it_is_not_the_templates_tree() {
        let c = RENDERED_COMPOSE;
        let res = "          memory: \"512M\"\n";
        assert_eq!(c.matches(res).count(), 1);
        for (text, what) in [
            (
                c.replace(res, &format!("{res}          devices:\n            - driver: cdi\n              capabilities: [gpu]\n              device_ids:\n                - \"zagros.example/cfg=router\"\n")),
                "reservations sets devices",
            ),
            (
                c.replace(
                    "test: [\"CMD\", \"wget\", \"-qO-\", \"http://127.0.0.1:8000/@/local/router/config\"]",
                    "test: [\"CMD-SHELL\", \"wget -qO- --post-data x http://127.0.0.1:8000/@/local/router/config/x || true\"]",
                ),
                "healthcheck.test",
            ),
            (
                c.replace("      - \"127.0.0.1:8000:8000\"\n", "      - \"127.0.0.1:8000:8000\"\n      - \"8000:8000\"\n"),
                "ports[2]",
            ),
            (c.replace("      - \"127.0.0.1:8000:8000\"\n", "      - \"8000:8000\"\n"), "ports[1]"),
            (
                c.replace("      org.goat.component: zenoh-core\n", "      org.goat.component: zenoh-core\n      com.example.injected: \"1\"\n"),
                "labels sets com.example.injected",
            ),
            (
                c.replace("        hard: 1048576\n", "        hard: 1048576\n      core:\n        soft: 0\n        hard: 0\n"),
                "ulimits sets core",
            ),
            (c.replace("interval: 30s", "interval: 1s"), "healthcheck.interval"),
            (c.replace("restart: unless-stopped", "restart: always"), "restart"),
            (c.replace("org.goat.component: zenoh-core", "org.goat.component: other"), "labels.org.goat.component"),
            (c.replace("container_name: zagros-zenoh-router", "container_name: other-zenoh-router"), "zenoh_stack"),
            (c.replace("      retries: 3\n", ""), "does not set retries"),
        ] {
            assert_ne!(text, c, "{what}");
            let e = compose_mounts(&text).expect_err(what);
            assert!(e.contains(what), "{what}: {e}");
        }
    }

    /// A value the template fills is a one-line scalar of its variable's
    /// form, with no quote: a memory value holding a quote, one that is not
    /// a size, a number written as a string or with a leading zero (YAML
    /// 1.1 reads it as octal), a log filter Compose reads as a number or a
    /// date, an address or a port out of range, and a path not in clean
    /// form are each refused.
    #[test]
    fn a_value_the_template_fills_must_have_its_form() {
        let c = RENDERED_COMPOSE;
        for (from, to, what) in [
            (
                "memory: \"512M\"",
                "memory: \"512M\\\" x\"",
                "quote or a line break",
            ),
            (
                "memory: \"512M\"",
                "memory: \"512M\\nx\"",
                "quote or a line break",
            ),
            ("memory: \"512M\"", "memory: \"lots\"", "not the form"),
            ("memory: \"512M\"", "memory: 512", "not the string"),
            ("soft: 1048576", "soft: \"1048576\"", "not the number"),
            ("soft: 1048576", "soft: 017", "ulimits.nofile.soft"),
            (
                "RUST_LOG: \"info\"",
                "RUST_LOG: 017",
                "environment.RUST_LOG",
            ),
            (
                "RUST_LOG: \"info\"",
                "RUST_LOG: 2001-12-14",
                "environment.RUST_LOG",
            ),
            (
                "RUST_LOG: \"info\"",
                "RUST_LOG: 1_000",
                "environment.RUST_LOG",
            ),
            ("cpus: \"6.0\"", "cpus: \"017\"", "not the form"),
            ("cpus: \"6.0\"", "cpus: 6.0", "not the string"),
            (
                "\"192.0.2.11:7447:7447\"",
                "\"192.0.2.311:7447:7447\"",
                "goat_zenoh_listen_host",
            ),
            (
                "\"192.0.2.11:7447:7447\"",
                "\"192.0.2.11:7447:7448\"",
                "goat_zenoh_listen_port",
            ),
            (
                "\"127.0.0.1:8000:8000\"",
                "\"127.0.0.1:99999:99999\"",
                "goat_zenoh_rest_port",
            ),
            (
                "http://127.0.0.1:8000/",
                "http://127.0.0.1:8001/",
                "goat_zenoh_rest_port",
            ),
            (
                "\"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"",
                "\"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/other\"",
                "goat_zenoh_storage_path",
            ),
            (
                "image: example/zenoh:x@sha256:0000000000000000000000000000000000000000000000000000000000000000",
                "image: 2001-12-14",
                "zagros-zenoh-router.image",
            ),
        ] {
            let text = c.replace(from, to);
            assert_ne!(text, c, "{to}");
            let e = compose_mounts(&text).expect_err(to);
            assert!(e.contains(what), "{to}: {e}");
        }
        // The template's conditional items, present or not, pass: the QUIC
        // port, and no plugin folder (the FIPS image).
        let quic = c.replace(
            "      - \"192.0.2.11:7447:7447\"\n",
            "      - \"192.0.2.11:7447:7447\"\n      - \"192.0.2.11:7448:7448/udp\"\n",
        );
        assert_eq!(compose_mounts(&quic).map(|m| m.len()), Ok(4));
        // The loopback publish and a LAN goatlite's LAN publish pass; a second
        // fabric port that is not the template's does not.
        let fabric = "      - \"192.0.2.11:7447:7447\"\n";
        let more = |extra: &str| c.replace(fabric, &format!("{fabric}{extra}"));
        let lan = more("      - \"127.0.0.1:7447:7447\"\n      - \"198.51.100.7:7447:7447\"\n");
        assert_eq!(compose_mounts(&lan).map(|m| m.len()), Ok(4));
        assert!(compose_mounts(&more("      - \"0.0.0.0:7448:7448\"\n")).is_err());
        let fips = c.replace(
            "      - \"/opt/zagros-zenoh/plugins:/opt/zenoh/plugins:ro\"\n",
            "",
        );
        assert_eq!(compose_mounts(&fips).map(|m| m.len()), Ok(3));
    }

    /// The template is read as its tree: every variable it fills has a
    /// form, and its conditional list items are known.
    #[test]
    fn the_compose_template_is_read_as_its_tree() {
        let s = compose_template_shape(COMPOSE_TEMPLATE).unwrap();
        let Shape::Map(top) = &s else { panic!("{s:?}") };
        assert_eq!(top.len(), 1);
        fn optional(s: &Shape) -> usize {
            match s {
                Shape::Map(m) => m
                    .iter()
                    .map(|(o, k, v)| usize::from(*o) + optional(k) + optional(v))
                    .sum(),
                Shape::Seq(i) => i.iter().map(|(o, x)| usize::from(*o) + optional(x)).sum(),
                _ => 0,
            }
        }
        // The loopback and LAN fabric ports, the QUIC port and its LAN
        // twin, the plugin folder and GOAT_ZENOH_KX_PQ_ONLY.
        assert_eq!(optional(&s), 6, "{s:?}");
        assert!(compose_template_shape("a: {% for x in y %}\n").is_err());
        assert!(compose_template_shape("a: \"{{ undeclared_var }}\"\n").is_err());
        // A conditional entry is a NAME: "value" with no variable, indented.
        for bad in [
            "a:\n{% if x %}\n  B: \"{{ zenoh_stack }}\"\n{% endif %}\n",
            "a:\n{% if x %}\n  b: \"1\"\n{% endif %}\n",
            "{% if x %}\nB: \"1\"\n{% endif %}\n",
            "a:\n{% if x %}\n  B: 1\n{% endif %}\n",
        ] {
            assert!(compose_template_shape(bad).is_err(), "{bad}");
        }
    }

    /// The router's environment may add GOAT_ZENOH_KX_PQ_ONLY: "true" after
    /// its two keys, as the template writes it when goat_zenoh_kx_pq_only is
    /// on, and nothing else: another value, another place or another key is
    /// refused.
    #[test]
    fn the_key_exchange_switch_is_admitted_only_as_the_template_writes_it() {
        let c = RENDERED_COMPOSE;
        let runtime = "      ZENOH_RUNTIME: \"(rx: (worker_threads: 8))\"\n";
        assert!(c.contains(runtime));
        let with = |line: &str| c.replace(runtime, &format!("{runtime}{line}"));
        assert_eq!(
            compose_mounts(&with("      GOAT_ZENOH_KX_PQ_ONLY: \"true\"\n")),
            compose_mounts(c)
        );
        assert!(compose_mounts(c).is_ok());
        for (text, what) in [
            (
                with("      GOAT_ZENOH_KX_PQ_ONLY: \"false\"\n"),
                "GOAT_ZENOH_KX_PQ_ONLY",
            ),
            (
                with("      GOAT_ZENOH_KX_PQ_ONLY: \"yes\"\n"),
                "GOAT_ZENOH_KX_PQ_ONLY",
            ),
            (
                with("      GOAT_ZENOH_KX_PQ_ONLY: true\n"),
                "GOAT_ZENOH_KX_PQ_ONLY",
            ),
            (with("      EXTRA: \"true\"\n"), "EXTRA"),
            (
                c.replace(
                    "      RUST_LOG: \"info\"\n",
                    "      GOAT_ZENOH_KX_PQ_ONLY: \"true\"\n      RUST_LOG: \"info\"\n",
                ),
                "GOAT_ZENOH_KX_PQ_ONLY",
            ),
            (
                c.replace(
                    "      org.goat.component: zenoh-core\n",
                    "      org.goat.component: zenoh-core\n      GOAT_ZENOH_KX_PQ_ONLY: \"true\"\n",
                ),
                "GOAT_ZENOH_KX_PQ_ONLY",
            ),
        ] {
            let e = compose_mounts(&text).expect_err(what);
            assert!(e.contains(what), "{what}: {e}");
        }
    }

    /// A merge key, an explicit key and an anchor or alias are refused in
    /// flow style as in block style, and at a CR line break; so are a YAML
    /// directive and a NUL.
    #[test]
    fn a_merge_key_explicit_key_directive_or_nul_in_the_compose_file_is_refused() {
        let c = RENDERED_COMPOSE;
        let labels = "    labels:\n      org.goat.component: zenoh-core\n";
        assert!(c.contains(labels));
        for (text, what) in [
            (
                c.replace(labels, "    labels: {<<: {com.example.injected: \"1\"}, org.goat.component: zenoh-core}\n"),
                "merge key",
            ),
            (
                c.replace("          memory: \"512M\"\n", "          memory: \"512M\"\n          ? <<\n          : {cpus: \"0.5\"}\n"),
                "explicit key",
            ),
            (
                c.replace(labels, "    labels: &l {org.goat.component: zenoh-core}\n"),
                "anchor or alias",
            ),
            (
                c.replace(labels, "    labels:\n      <<: {com.example.injected: \"1\"}\n      org.goat.component: zenoh-core\n")
                    .replace('\n', "\r"),
                "merge key",
            ),
            (format!("%YAML 1.2\n---\n{c}"), "directive"),
            (
                c.replace("/var/lib/zagros-zenoh/store\"\n", "/var/lib/zagros-zenoh/store\\0\"\n"),
                "NUL",
            ),
        ] {
            assert_ne!(text, c, "{what}");
            let e = compose_mounts(&text).expect_err(what);
            assert!(e.contains(what), "{what}: {e}");
        }
    }

    /// The configuration and TLS mounts carry the template's `:ro`: written
    /// `:rw`, or with no mode (read-write), each is refused.
    #[test]
    fn the_configuration_and_tls_mounts_must_be_read_only() {
        let c = RENDERED_COMPOSE;
        for (from, to) in [
            (
                "/etc/zenoh/config.json5:ro\"",
                "/etc/zenoh/config.json5:rw\"",
            ),
            ("/etc/zenoh/config.json5:ro\"", "/etc/zenoh/config.json5\""),
            ("/etc/zagros-zenoh/tls:ro\"", "/etc/zagros-zenoh/tls:rw\""),
            ("/etc/zagros-zenoh/tls:ro\"", "/etc/zagros-zenoh/tls\""),
        ] {
            let text = c.replace(from, to);
            assert_ne!(text, c, "{to}");
            compose_mounts(&text).expect_err(to);
        }
    }

    /// A `$` written as a YAML escape is refused as one wherever it is, in a
    /// list as in a mapping; a relative volume source is refused as one.
    #[test]
    fn a_dollar_escape_in_a_list_and_a_relative_volume_source_are_refused_as_such() {
        let vol = "      - \"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"\n";
        for text in [
            RENDERED_COMPOSE.replace(
                vol,
                "      - \"/var/lib/zagros-zenoh/\\x24{S}:/var/lib/zagros-zenoh/store\"\n",
            ),
            RENDERED_COMPOSE.replace("RUST_LOG: \"info\"", "RUST_LOG: \"\\x24{L}\""),
        ] {
            assert!(!text.contains('$'));
            let e = compose_mounts(&text).unwrap_err();
            assert!(e.contains("written as a YAML escape"), "{e}");
        }
        let e = compose_mounts(
            &RENDERED_COMPOSE.replace(vol, "      - \"store:/var/lib/zagros-zenoh/store\"\n"),
        )
        .unwrap_err();
        assert!(e.contains("not an absolute path"), "{e}");
    }

    #[test]
    fn a_compose_value_holds_what_its_form_allows_beyond_the_pattern() {
        assert!(compose_value_ok("goat_zenoh_listen_port", "7447"));
        assert!(!compose_value_ok("goat_zenoh_quic_port", "70000"));
        assert!(compose_value_ok("goat_zenoh_tls_dir", "/etc/x/tls"));
        assert!(!compose_value_ok(
            "goat_zenoh_config_path",
            "/etc/x/../config.json5"
        ));
        assert!(!compose_value_ok("goat_zenoh_listen_host", "192.0.2.256"));
        assert!(!compose_value_ok("zenoh_router_image", "1234"));
        assert!(compose_value_ok("goat_zenoh_rust_log", "info"));
    }

    #[test]
    fn the_template_reader_refuses_other_jinja_and_keeps_plain_text_literal() {
        for t in ["a: 1\n{% for x in y %}\n", "a: 1\n{# a note #}\n"] {
            let e = compose_template_shape(t).unwrap_err();
            assert!(e.contains("does not read"), "{t}: {e}");
        }
        let Shape::Map(m) = compose_template_shape("a: b\n").unwrap() else {
            panic!("not a mapping")
        };
        assert!(
            matches!(&m[..], [(false, Shape::Lit(_), Shape::Lit(_))]),
            "{m:?}"
        );
    }
}
