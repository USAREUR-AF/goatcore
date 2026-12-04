//! `goatbuilder names`: every name goat derives from a site (ADR 1293).
//!
//! The forms are data, `ops/naming/site-names.yaml`, carried in the binary. This
//! module and the Ansible filter `ops/ansible/filter_plugins/goat_names.py` are
//! the only two implementations, and both reproduce every case of
//! `ops/naming/vectors.yaml` (tests below; `tests/ansible_filter_plugins/test_goat_names.py`).
//!
//! A site that declares `goatnet` and `site_place` is derived. One that declares
//! no `site_place` is legacy: its names are today's, from `site_id` and
//! `intra_site_pair`, so a caller that uses this in place of its own copy changes
//! no live name.
//!
//! Refusals: a goatnet or place outside the grammar, or a declared name that
//! disagrees with the derived one (GB-580); a group_vars directory that cannot
//! be read (GB-254).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use regex::Regex;
use serde_yaml::Value;

use crate::{Check, Report, EXIT_REFUSED};

const SPEC: &str = include_str!("../../../ops/naming/site-names.yaml");

/// A site's variables, as its group_vars declare them (scalars as text).
pub type Vars = BTreeMap<String, String>;

fn spec() -> Value {
    serde_yaml::from_str(SPEC).expect("ops/naming/site-names.yaml parses (checked by the vector tests)")
}

fn form<'a>(spec: &'a Value, section: &str, key: &str) -> &'a str {
    spec[section][key].as_str().unwrap_or_else(|| panic!("site-names.yaml has no {section}.{key}"))
}

fn fill(form: &str, kw: &[(&str, &str)]) -> String {
    let mut out = form.to_string();
    for (k, v) in kw {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

fn get<'a>(v: &'a Vars, k: &str) -> &'a str {
    v.get(k).map(|s| s.trim()).unwrap_or("")
}

/// Ansible's `| bool`.
fn truthy(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "on" | "1" | "y" | "t")
}

fn derived(v: &Vars) -> bool {
    !get(v, "site_place").is_empty()
}

fn keys(key: &str) -> Vec<(&'static str, String)> {
    let key_us = key.replace('-', "_");
    vec![
        ("key", key.to_string()),
        ("KEY_US", key_us.to_uppercase()),
        ("key_us", key_us),
        ("KEY", key.to_uppercase()),
    ]
}

fn kw<'a>(k: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    k.iter().map(|(a, b)| (*a, b.as_str())).collect()
}

fn refuse(msg: String) -> anyhow::Error {
    goat_errors::coded("GB-580", msg).into()
}

/// The names of one site, keyed as `ops/naming/vectors.yaml` keys them.
pub fn site_names(v: &Vars) -> Result<BTreeMap<&'static str, String>> {
    let spec = spec();
    let g = &spec["grammar"];
    let place_re = Regex::new(g["place"].as_str().unwrap_or_default()).expect("place grammar");
    let goatnet_re = Regex::new(g["goatnet"].as_str().unwrap_or_default()).expect("goatnet grammar");
    let anchored = |re: &Regex, s: &str| re.find(s).is_some_and(|m| m.start() == 0 && m.end() == s.len());
    let mut out: BTreeMap<&'static str, String> = BTreeMap::new();
    let common = ["site_id", "ansible_group", "env_prefix", "netbird_prefix", "mesh_dns_group", "handset_dns_group"];

    if derived(v) {
        let (goatnet, place) = (get(v, "goatnet"), get(v, "site_place"));
        if goatnet.is_empty() {
            return Err(refuse("goatnet: a site that declares site_place must have its goatnet declared".into()));
        }
        let max = g["goatnet_max"].as_u64().unwrap_or(16) as usize;
        if !anchored(&goatnet_re, goatnet) || goatnet.len() > max {
            return Err(refuse(format!(
                "goatnet: {goatnet:?} is not lower-case letters and digits in words joined by '-', at most {max} characters (ADR 1293 §1)"
            )));
        }
        if !anchored(&place_re, place) {
            return Err(refuse(format!(
                "site_place: {place:?} is not 2 to 12 lower-case letters and digits starting with a letter (ADR 1293 §1)"
            )));
        }
        let mut k = keys(&format!("{goatnet}-{place}"));
        k.push(("place", place.to_string()));
        let kw = kw(&k);
        out.insert("mode", "derived".into());
        for name in common {
            out.insert(name, fill(form(&spec, "common", name), &kw));
        }
        for name in ["spock_node", "goatnet_site", "machine_site", "standby_app_name_a", "standby_app_name_b"] {
            out.insert(name, fill(form(&spec, "derived", name), &kw));
        }
        let hub = get(v, "goatnet_hub_place");
        if !hub.is_empty() && !anchored(&place_re, hub) {
            return Err(refuse(format!("goatnet_hub_place: {hub:?} is not a place (ADR 1293 §1)")));
        }
        out.insert("hub_site", hub.to_string());
        for (var, name) in [("site_id", "site_id"), ("goatnet_site", "goatnet_site"), ("goatnet_hub_site", "hub_site")] {
            let got = get(v, var);
            if !got.is_empty() && got != out[name] {
                return Err(refuse(format!(
                    "{var}: declared {got:?}, but the site's goatnet and place give {:?}; remove the declaration (ADR 1293 §2)",
                    out[name]
                )));
            }
        }
        return Ok(out);
    }

    let site_id = get(v, "site_id");
    if site_id.is_empty() {
        return Err(refuse(
            "site_id: a site with no site_place must declare site_id (legacy), or declare goatnet and site_place".into(),
        ));
    }
    let mut k = keys(site_id);
    k.push(("pair", if truthy(get(v, "intra_site_pair")) { "_a".into() } else { String::new() }));
    let kw = kw(&k);
    out.insert("mode", "legacy".into());
    for name in common {
        out.insert(name, fill(form(&spec, "common", name), &kw));
    }
    out.insert("spock_node", fill(form(&spec, "legacy", "spock_node"), &kw));
    out.insert("goatnet_site", get(v, "goatnet_site").into());
    out.insert("hub_site", get(v, "goatnet_hub_site").into());
    let from: Vec<String> = spec["legacy"]["machine_site_from"]
        .as_sequence()
        .map(|s| s.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    out.insert("machine_site", from.iter().map(|n| get(v, n)).find(|s| !s.is_empty()).unwrap_or("").into());
    out.insert("standby_app_name_a", get(v, "postgres_primary_app_name").into());
    out.insert("standby_app_name_b", get(v, "postgres_standby_app_name").into());
    Ok(out)
}

fn db_suffixed(spec: &Value, db: &str) -> bool {
    spec["legacy"]["db_suffixed"].as_sequence().is_some_and(|s| s.iter().any(|x| x.as_str() == Some(db)))
}

/// The site's Spock node name in database `db`.
pub fn spock_node(v: &Vars, db: &str) -> Result<String> {
    let n = site_names(v)?;
    let spec = spec();
    Ok(if n["mode"] == "derived" {
        fill(form(&spec, "derived", "spock_node_db"), &[("place", &n["spock_node"])])
    } else if db_suffixed(&spec, db) {
        fill(form(&spec, "legacy", "spock_node_db_suffixed"), &[("node", &n["spock_node"]), ("db", db)])
    } else {
        n["spock_node"].clone()
    })
}

/// The subscription by which `subscriber` receives `provider`'s changes in database `db`.
/// Held to the vectors here; join-node and reseed take it when their copies are converted.
#[allow(dead_code)]
pub fn spock_subscription(provider: &Vars, subscriber: &Vars, db: &str) -> Result<String> {
    let (p, s) = (spock_node(provider, db)?, spock_node(subscriber, db)?);
    let spec = spec();
    let f = if derived(provider) && derived(subscriber) {
        form(&spec, "derived", "spock_subscription")
    } else if db_suffixed(&spec, db) {
        form(&spec, "legacy", "spock_subscription_db_suffixed")
    } else {
        form(&spec, "legacy", "spock_subscription")
    };
    Ok(fill(f, &[("provider", &p), ("subscriber", &s)]))
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// A group's variables from `group_vars/<group>`: every `.yml`/`.yaml` file of the
/// directory in name order (a later file over an earlier one, as Ansible reads
/// them), or the single file `group_vars/<group>.yml`. Top-level scalars only; a
/// value that is a Jinja expression cannot be read here and counts as unset.
pub fn group_vars(group_vars_dir: &Path, group: &str) -> Result<Vars> {
    let dir = group_vars_dir.join(group);
    let mut files: Vec<std::path::PathBuf> = if dir.is_dir() {
        std::fs::read_dir(&dir)
            .map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", dir.display())))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| matches!(p.extension().and_then(|x| x.to_str()), Some("yml" | "yaml")))
            .collect()
    } else {
        ["yml", "yaml"].iter().map(|x| group_vars_dir.join(format!("{group}.{x}"))).filter(|p| p.is_file()).collect()
    };
    files.sort();
    let mut out = Vars::new();
    for f in files {
        let text = std::fs::read_to_string(&f).map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", f.display())))?;
        let Ok(Value::Mapping(m)) = serde_yaml::from_str::<Value>(&text) else { continue };
        for (k, val) in m {
            if let (Some(k), Some(s)) = (k.as_str(), scalar(&val)) {
                if s.contains("{{") {
                    out.remove(k);
                } else {
                    out.insert(k.to_string(), s);
                }
            }
        }
    }
    Ok(out)
}

/// The inventory group of the goatnet's hub: the one site group (its own
/// `ansible_group`) whose Spock node name is `hub`. None when no group, or more
/// than one, is.
pub fn hub_group(repo: &Path, hub: &str) -> Option<String> {
    let gv = repo.join("ops/ansible/group_vars");
    let mut found: Vec<String> = std::fs::read_dir(&gv)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let group = e.file_name().to_string_lossy().trim_end_matches(".yml").to_string();
            let vars = group_vars(&gv, &group).ok()?;
            let n = site_names(&vars).ok()?;
            (n["ansible_group"] == group && n["spock_node"] == hub).then_some(group)
        })
        .collect();
    found.sort();
    found.dedup();
    (found.len() == 1).then(|| found.remove(0))
}

/// What `goatbuilder names` reads: a site group's group_vars, or the two facts given directly.
pub struct Options<'a> {
    pub group: Option<&'a str>,
    pub group_vars: Option<&'a Path>,
    pub goatnet: Option<&'a str>,
    pub place: Option<&'a str>,
}

pub fn run(repo: &Path, o: &Options) -> Result<Report> {
    let vars = match (o.group, o.goatnet, o.place) {
        (Some(g), None, None) => {
            let dir = o.group_vars.map(Path::to_path_buf).unwrap_or_else(|| repo.join("ops/ansible/group_vars"));
            group_vars(&dir, g)?
        }
        (None, Some(n), Some(p)) => Vars::from([("goatnet".into(), n.into()), ("site_place".into(), p.into())]),
        _ => {
            return Err(refuse("give a site group, or both --goatnet and --place".to_string()))
        }
    };
    let names = site_names(&vars)?;
    let mut rows: Vec<Check> = names
        .iter()
        .map(|(k, v)| Check { name: (*k).to_string(), ok: true, detail: v.clone(), fix: None })
        .collect();
    for db in ["netbird", "kratos", "hydra"] {
        rows.push(Check { name: format!("spock_node[{db}]"), ok: true, detail: spock_node(&vars, db)?, fix: None });
    }
    Ok(Report::new("names", rows, EXIT_REFUSED))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = include_str!("../../../ops/naming/vectors.yaml");

    fn vars(v: &Value) -> Vars {
        v.as_mapping()
            .map(|m| m.iter().filter_map(|(k, v)| Some((k.as_str()?.to_string(), scalar(v)?))).collect())
            .unwrap_or_default()
    }

    fn vectors() -> Value {
        serde_yaml::from_str(VECTORS).unwrap()
    }

    #[test]
    fn every_site_vector_is_reproduced() {
        let v = vectors();
        for (id, case) in v["sites"].as_mapping().unwrap() {
            let got = site_names(&vars(&case["vars"])).unwrap();
            for (k, want) in case["names"].as_mapping().unwrap() {
                assert_eq!(got[k.as_str().unwrap()], want.as_str().unwrap(), "site {id:?}, name {k:?}");
            }
            if let Some(nodes) = case["nodes"].as_mapping() {
                for (db, want) in nodes {
                    assert_eq!(spock_node(&vars(&case["vars"]), db.as_str().unwrap()).unwrap(), want.as_str().unwrap(), "site {id:?}, db {db:?}");
                }
            }
        }
    }

    #[test]
    fn every_subscription_vector_is_reproduced() {
        let v = vectors();
        for c in v["subscriptions"].as_sequence().unwrap() {
            let site = |k: &str| vars(&v["sites"][c[k].as_str().unwrap()]["vars"]);
            let got = spock_subscription(&site("provider"), &site("subscriber"), c["db"].as_str().unwrap()).unwrap();
            assert_eq!(got, c["name"].as_str().unwrap(), "{c:?}");
        }
    }

    #[test]
    fn every_refused_vector_is_refused_for_its_reason() {
        let v = vectors();
        for c in v["refused"].as_sequence().unwrap() {
            let e = site_names(&vars(&c["vars"])).expect_err(&format!("{c:?} must be refused"));
            let because = c["because"].as_str().unwrap();
            assert!(format!("{e:#}").contains(&format!("{because}:")), "{c:?}: {e:#}");
        }
    }

    #[test]
    fn the_hub_group_is_found_by_its_derived_node() {
        let d = tempfile::tempdir().unwrap();
        let gv = d.path().join("ops/ansible/group_vars");
        for (g, body) in [
            ("zagros_dev_hosts", "site_id: zagros-dev\n"),
            ("zagros_dev_b_hosts", "site_id: zagros-dev-b\nintra_site_pair: yes\n"),
            ("zagros_north_hosts", "goatnet: zagros\nsite_place: north\n"),
        ] {
            std::fs::create_dir_all(gv.join(g)).unwrap();
            std::fs::write(gv.join(g).join("vars.yml"), body).unwrap();
        }
        assert_eq!(hub_group(d.path(), "zagros_dev").as_deref(), Some("zagros_dev_hosts"));
        assert_eq!(hub_group(d.path(), "zagros_dev_b_a").as_deref(), Some("zagros_dev_b_hosts"));
        assert_eq!(hub_group(d.path(), "north").as_deref(), Some("zagros_north_hosts"));
        assert_eq!(hub_group(d.path(), "zagros_dev_b"), None);
    }

    #[test]
    fn a_later_group_vars_file_overrides_an_earlier_one() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("g")).unwrap();
        std::fs::write(d.path().join("g/a.yml"), "site_id: one\nintra_site_pair: false\n").unwrap();
        std::fs::write(d.path().join("g/b.yml"), "intra_site_pair: true\n").unwrap();
        assert_eq!(spock_node(&group_vars(d.path(), "g").unwrap(), "netbird").unwrap(), "one_a");
    }
}
