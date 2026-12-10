//! Peering fragments: reading, merging, checking and removing peerings.

use super::*;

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

/// This partner's `zenoh_sovereign_peerings` entry as the fragment `goat
/// federate apply` rendered from the agreement declares it: the partner's
/// edge CN, and the fields the goat-zenoh role renders the partner's read
/// rules and our outbound republisher's subject from (roles/goat-zenoh
/// defaults, "Sovereign peerings (ADR 1157 P2)"). A field the fragment does
/// not grant is `None`: the agreement offers the partner nothing to read, or
/// we republish nothing to it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub cn: String,
    /// `fed-r-<them>`: our wire names the partner may read.
    pub release_key_exprs: Option<Vec<String>>,
    /// `fed-r-interest-<them>`: where the partner's interest may reach.
    pub release_interest_key_exprs: Option<Vec<String>>,
    /// The CN of subject `fed-rp-<them>`, our outbound republisher.
    pub republisher_cn: Option<String>,
    /// `fed-rp-r-<them>`: the offered release sets the republisher reads.
    pub republisher_release_key_exprs: Option<Vec<String>>,
}

#[cfg(test)]
impl Entry {
    /// An entry that grants the partner nothing beyond writing its own namespace.
    pub fn cn(cn: &str) -> Self {
        Entry {
            cn: cn.to_string(),
            ..Default::default()
        }
    }
}

/// The fields of [`Entry`] admission owns, in the order it writes them.
const ENTRY_FIELDS: &[&str] = &[
    "release_key_exprs",
    "release_interest_key_exprs",
    "republisher_cn",
    "republisher_release_key_exprs",
];

/// This partner's [`Entry`] from the fragment: `cn` is the partner's edge CN
/// ([`fragment_cn`]); the rest is read from the fragment's rules and subjects
/// by the ids `goat federate apply` gives them (crates/goat-federation
/// render.rs). Refused when a key expression or CN would not render into the
/// role's template unchanged, and when the republisher's subject and its read
/// rule are not both there.
pub fn fragment_entry(fragment: &str, them: &str, cn: &str) -> Result<Entry, String> {
    let ids = regex::Regex::new(r#"(?s)\{\s*id\s*:\s*"([^"]+)"\s*,([^{}]*?)\}"#).expect("regex");
    let list = |field: &str, body: &str| -> Option<Vec<String>> {
        let re = regex::Regex::new(&format!(r#"{field}\s*:\s*\[([^\]]*)\]"#)).expect("regex");
        let q = regex::Regex::new(r#""([^"]*)""#).expect("regex");
        re.captures(body)
            .map(|c| q.captures_iter(&c[1]).map(|n| n[1].to_string()).collect())
    };
    let mut rules: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut subjects: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for c in ids.captures_iter(fragment) {
        if let Some(k) = list("key_exprs", &c[2]) {
            rules.insert(c[1].to_string(), k);
        } else if let Some(n) = list("cert_common_names", &c[2]) {
            subjects.insert(c[1].to_string(), n);
        }
    }
    let rule = |id: String| -> Result<Option<Vec<String>>, String> {
        match rules.get(&id) {
            None => Ok(None),
            Some(k) if k.is_empty() => Ok(None),
            Some(k) => match k.iter().find(|x| !crate::federate::acl_entries::valid_key_expr(x)) {
                Some(bad) => Err(format!(
                    "the fragment's rule {id} holds the key expression {bad:?}, which the role cannot render unchanged"
                )),
                None => Ok(Some(k.clone())),
            },
        }
    };
    let republisher_cn = match subjects.get(&format!("fed-rp-{them}")).map(Vec::as_slice) {
        None | Some([]) => None,
        Some([one]) if crate::federate::acl_entries::valid_cn(one) => Some(one.clone()),
        Some([one]) => {
            return Err(format!(
                "the fragment's subject fed-rp-{them} names the CN {one:?}, which the role cannot render unchanged"
            ))
        }
        Some(many) => {
            return Err(format!(
                "the fragment's subject fed-rp-{them} names several CNs: {}",
                many.join(", ")
            ))
        }
    };
    let entry = Entry {
        cn: cn.to_string(),
        release_key_exprs: rule(format!("fed-r-{them}"))?,
        release_interest_key_exprs: rule(format!("fed-r-interest-{them}"))?,
        republisher_cn,
        republisher_release_key_exprs: rule(format!("fed-rp-r-{them}"))?,
    };
    if entry.republisher_cn.is_some() != entry.republisher_release_key_exprs.is_some() {
        return Err(format!(
            "the fragment has {} of our republisher for {them} without {}: the role renders its subject and its rules together",
            if entry.republisher_cn.is_some() { format!("subject fed-rp-{them}") } else { format!("rule fed-rp-r-{them}") },
            if entry.republisher_cn.is_some() { format!("rule fed-rp-r-{them}") } else { format!("subject fed-rp-{them}") },
        ));
    }
    if entry.republisher_cn.is_some() && entry.release_key_exprs.is_none() {
        return Err(format!(
            "the fragment has our republisher for {them} but no rule fed-r-{them}: the republisher writes the wire names that rule releases"
        ));
    }
    Ok(entry)
}

/// `zenoh_sovereign_peerings` with this partner's entry merged into what
/// `group_vars/<group>/peerings.yml` holds: another partner's entry is kept
/// as it is. In this partner's entry, `cn` and the fields of [`Entry`] are
/// set from the agreement's fragment, a field the fragment does not grant is
/// removed (the agreement no longer offers it), and every other key is kept.
/// Refused (GB-237) when another of the group's files sets the variable,
/// because it would then have two owners, and when an entry's `sovereign` is
/// a template, which no literal id matches.
pub fn merge_peerings(
    repo: &Path,
    group: &str,
    them: &str,
    entry: &Entry,
) -> Result<String, String> {
    let cn = entry.cn.as_str();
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
    let strings = |l: &[String]| serde_yaml::Value::Sequence(l.iter().map(|k| key(k)).collect());
    let set = |m: &mut serde_yaml::Mapping| {
        m.insert(key("cn"), key(cn));
        for field in ENTRY_FIELDS {
            let v = match *field {
                "release_key_exprs" => entry.release_key_exprs.as_deref().map(strings),
                "release_interest_key_exprs" => {
                    entry.release_interest_key_exprs.as_deref().map(strings)
                }
                "republisher_cn" => entry.republisher_cn.as_deref().map(key),
                _ => entry.republisher_release_key_exprs.as_deref().map(strings),
            };
            match v {
                Some(v) => {
                    m.insert(key(field), v);
                }
                None => {
                    m.remove(key(field));
                }
            }
        }
    };
    match list
        .iter_mut()
        .find(|e| e.get("sovereign").and_then(|v| v.as_str()) == Some(them))
    {
        Some(e) => {
            if let Some(m) = e.as_mapping_mut() {
                set(m);
            }
        }
        None => {
            let mut m = serde_yaml::Mapping::new();
            m.insert(key("sovereign"), key(them));
            set(&mut m);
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

fn peering_list(text: &str) -> Vec<serde_yaml::Value> {
    serde_yaml::from_str::<serde_yaml::Value>(text)
        .ok()
        .and_then(|d| d.get("zenoh_sovereign_peerings").cloned())
        .and_then(|l| l.as_sequence().cloned())
        .unwrap_or_default()
}

/// `zenoh_sovereign_peerings` as `text` (a peerings.yml) holds it: each
/// entry's (sovereign, cn). Empty when the text sets none.
pub fn peerings_in(text: &str) -> Vec<(String, String)> {
    peering_list(text)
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

/// Every certificate CN `text`'s `zenoh_sovereign_peerings` gives a
/// sovereign (`cn` and `republisher_cn`), with that sovereign.
pub fn peering_cns(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for e in peering_list(text) {
        let Some(s) = e.get("sovereign").and_then(|v| v.as_str()) else {
            continue;
        };
        for k in ["cn", "republisher_cn"] {
            if let Some(cn) = e.get(k).and_then(|v| v.as_str()).filter(|c| !c.is_empty()) {
                out.push((cn.to_string(), s.to_string()));
            }
        }
    }
    out
}

/// Refused unless `them` and every entry of `text`'s
/// `zenoh_sovereign_peerings` hold a sovereign id of 2 to 16 of a-z, 0-9 and
/// '-', every `cn` and `republisher_cn` only A-Z, a-z, 0-9, '.' and '-', and
/// every key-expression list ([`crate::federate::acl_entries::KEY_EXPR_FIELDS`]) is a
/// list of key expressions without space, quote or backslash, which the
/// template renders raw between quotes:
/// the rules of a sovereign are found by its id and CN, so another shape
/// could not be told apart.
pub fn check_peerings(text: &str, them: &str) -> Result<(), String> {
    use crate::federate::acl_entries::{
        valid_cn, valid_key_expr, valid_sovereign, KEY_EXPR_FIELDS,
    };
    if !valid_sovereign(them) {
        return Err(format!(
            "the partner id '{them}' is not 2 to 16 of a-z, 0-9 and '-'"
        ));
    }
    for e in peering_list(text) {
        let s = e.get("sovereign").and_then(|v| v.as_str()).unwrap_or("");
        if !valid_sovereign(s) {
            return Err(format!(
                "a zenoh_sovereign_peerings entry's sovereign '{s}' is not 2 to 16 of a-z, 0-9 and '-'"
            ));
        }
        for k in ["cn", "republisher_cn"] {
            if let Some(v) = e.get(k) {
                let cn = v.as_str().unwrap_or("");
                if !valid_cn(cn) {
                    return Err(format!(
                        "the {k} '{cn}' of sovereign {s} is not only A-Z, a-z, 0-9, '.' and '-'"
                    ));
                }
            }
        }
        for k in KEY_EXPR_FIELDS {
            let Some(v) = e.get(*k).filter(|v| !v.is_null()) else {
                continue;
            };
            let Some(list) = v.as_sequence() else {
                return Err(format!(
                    "the {k} of sovereign {s} is not a list of key expressions"
                ));
            };
            for x in list {
                let ke = x.as_str().unwrap_or("");
                if !valid_key_expr(ke) {
                    return Err(format!(
                        "the {k} of sovereign {s} holds {ke:?}, which is not a key expression of printable ASCII without space, quote or backslash"
                    ));
                }
            }
        }
    }
    Ok(())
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
    use super::super::tests::*;
    use super::*;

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

    /// The whole entry, read from a fragment as `goat federate apply` renders
    /// it (tests/fixtures/backout-role-core/org-admitted.json5), merged into
    /// an entry holding only sovereign and cn, as phases 9 and 10 leave it.
    #[test]
    fn the_whole_entry_is_read_from_the_fragment() {
        let frag = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/backout-role-core/org-admitted.json5"
        ));
        let e = fragment_entry(frag, "xab", "fed.xab.xaa.01").unwrap();
        let v = |l: &[&str]| Some(l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            e,
            Entry {
                cn: "fed.xab.xaa.01".into(),
                release_key_exprs: v(&["from/xaa/all/**", "from/xaa/xab/**"]),
                release_interest_key_exprs: v(&["from/xaa/**"]),
                republisher_cn: Some("fed.xaa.xab.republisher.01".into()),
                republisher_release_key_exprs: v(&["release/all/**", "release/xab/**"]),
            }
        );
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/group_vars/core_router/peerings.yml",
                "zenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.xaa.01\n",
            ),
        ]);
        let text = merge_peerings(r.path(), "core_router", "xab", &e).unwrap();
        let doc: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let got = &doc["zenoh_sovereign_peerings"][0];
        assert_eq!(got["release_key_exprs"][1], "from/xaa/xab/**", "{text}");
        assert_eq!(
            got["release_interest_key_exprs"][0], "from/xaa/**",
            "{text}"
        );
        assert_eq!(
            got["republisher_cn"], "fed.xaa.xab.republisher.01",
            "{text}"
        );
        assert_eq!(
            got["republisher_release_key_exprs"][0], "release/all/**",
            "{text}"
        );
        // A receive-only fragment grants nothing to read and no republisher.
        assert_eq!(
            fragment_entry(FRAG, "xab", "fed.xab.zagros.01").unwrap(),
            Entry::cn("fed.xab.zagros.01")
        );
        // The republisher's subject without its read rule is refused.
        let half = frag.replace("id: \"fed-rp-r-xab\"", "id: \"other\"");
        assert!(fragment_entry(&half, "xab", "fed.xab.xaa.01")
            .unwrap_err()
            .contains("without rule fed-rp-r-xab"));
        // A key expression the template cannot render unchanged is refused.
        let bad = frag.replace("\"from/xaa/xab/**\"", "\"from/xaa/x b/**\"");
        assert!(fragment_entry(&bad, "xab", "fed.xab.xaa.01")
            .unwrap_err()
            .contains("fed-r-xab"));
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
        let text = merge_peerings(
            r.path(),
            "core_router",
            "xab",
            &Entry::cn("fed.xab.zagros.01"),
        )
        .unwrap();
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(v["zenoh_sovereign_peerings"][0]["sovereign"], "xab");
        assert_eq!(v["zenoh_sovereign_peerings"][0]["cn"], "fed.xab.zagros.01");
        // Another partner kept, this partner's other keys kept, its CN replaced,
        // and a grant the fragment no longer makes taken out.
        let r = checkout(&[INV, GV, ("ops/ansible/group_vars/core_router/peerings.yml",
            "zenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n- sovereign: xab\n  cn: old\n  note: kept\n  release_key_exprs: [from/zagros/REL-ALL/**]\n")]);
        let text = merge_peerings(
            r.path(),
            "core_router",
            "xab",
            &Entry::cn("fed.xab.zagros.01"),
        )
        .unwrap();
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let l = v["zenoh_sovereign_peerings"].as_sequence().unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0]["sovereign"], "xac");
        assert_eq!(
            (l[1]["cn"].as_str(), l[1]["note"].as_str()),
            (Some("fed.xab.zagros.01"), Some("kept"))
        );
        assert!(l[1].get("release_key_exprs").is_none(), "{text}");
        assert_eq!(
            merge_peerings(
                r.path(),
                "core_router",
                "xab",
                &Entry::cn("fed.xab.zagros.01")
            )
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
        assert!(
            merge_peerings(r.path(), "core_router", "xab", &Entry::cn("c"))
                .unwrap_err()
                .contains("(GB-237)")
        );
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
            let e = merge_peerings(
                r.path(),
                "core_router",
                "xab",
                &Entry::cn("fed.xab.zagros.01"),
            )
            .unwrap_err();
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
            let e = merge_peerings(
                r.path(),
                "core_router",
                "xab",
                &Entry::cn("fed.xab.zagros.01"),
            )
            .unwrap_err();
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
        let e = merge_peerings(
            r.path(),
            "core_router",
            "xab",
            &Entry::cn("fed.xab.zagros.01"),
        )
        .unwrap_err();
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
        let text = merge_peerings(
            r.path(),
            "core_router",
            "xab",
            &Entry::cn("fed.xab.zagros.01"),
        )
        .unwrap();
        assert_eq!(text.matches("sovereign: xab").count(), 1, "{text}");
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
        let text = merge_peerings(
            r.path(),
            "core_router",
            "xab",
            &Entry::cn("fed.xab.zagros.01"),
        )
        .unwrap();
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
        let again = merge_peerings(
            r2.path(),
            "core_router",
            "xad",
            &Entry::cn("fed.xad.zagros.01"),
        )
        .unwrap();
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
        let text = merge_peerings(
            r.path(),
            "core_router",
            "xab",
            &Entry::cn("fed.xab.zagros.01"),
        )
        .unwrap();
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
            merge_peerings(
                r2.path(),
                "core_router",
                "xab",
                &Entry::cn("fed.xab.zagros.01")
            )
            .unwrap(),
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
        let t3 = merge_peerings(
            r3.path(),
            "core_router",
            "xab",
            &Entry::cn("fed.xab.zagros.01"),
        )
        .unwrap();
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
        let text = merge_peerings(
            r.path(),
            "core_router",
            "xab",
            &Entry::cn("fed.xab.zagros.01"),
        )
        .unwrap();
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
        let e = merge_peerings(
            r.path(),
            "core_router",
            "xab",
            &Entry::cn("fed.xab.zagros.01"),
        )
        .unwrap_err();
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
            let e = merge_peerings(r.path(), "core_router", "xab", &Entry::cn("fed.xab.zagros.01"))
                .expect_err(&format!("{why} is refused"));
            assert!(e.contains("(GB-237)") && e.contains("Nothing was written"), "{why}: {e}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), body, "{why}: unchanged");
        }
    }

    #[test]
    fn peering_ids_and_cns_are_checked_and_read() {
        let text = "zenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.xaa.01\n  republisher_cn: fed.xaa.xab.republisher.01\n- sovereign: xac\n  cn: fed.xac.xaa.01\n";
        assert!(check_peerings(text, "xab").is_ok());
        assert_eq!(
            peering_cns(text),
            vec![
                ("fed.xab.xaa.01".to_string(), "xab".to_string()),
                ("fed.xaa.xab.republisher.01".to_string(), "xab".to_string()),
                ("fed.xac.xaa.01".to_string(), "xac".to_string()),
            ]
        );
        assert!(check_peerings(text, "Xab").unwrap_err().contains("'Xab'"));
        assert!(
            check_peerings(&text.replace("sovereign: xac", "sovereign: Xac"), "xab")
                .unwrap_err()
                .contains("'Xac'")
        );
        assert!(check_peerings(
            &text.replace("cn: fed.xac.xaa.01", "cn: \"fed\\\\.xac\""),
            "xab"
        )
        .unwrap_err()
        .contains("cn"));
    }
}
