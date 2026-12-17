//! Writing one membership entry into its fragment file.

use super::*;

fn yaml_scalar(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '/'))
        && !matches!(
            s,
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
        );
    if plain {
        s.to_string()
    } else {
        // A JSON string is a valid YAML double-quoted scalar.
        serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
    }
}

/// Render one entry as the YAML list item that goes under `entries:`.
pub fn entry_yaml(e: &MembershipEntry, indent: &str) -> String {
    let list = |v: &[String]| {
        format!(
            "[{}]",
            v.iter()
                .map(|g| yaml_scalar(g))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let mut out = format!("{indent}- peer: {}\n", yaml_scalar(&e.peer));
    let sub = format!("{indent}  ");
    if let Some(id) = &e.peer_id {
        let id = serde_json::to_string(id).expect("string serialization");
        out.push_str(&format!("{sub}peer_id: {id}\n"));
    }
    if let Some(h) = &e.hold {
        out.push_str(&format!("{sub}hold: {}\n", yaml_scalar(h)));
    }
    if let Some(x) = &e.exact {
        out.push_str(&format!("{sub}exact: {}\n", list(x)));
    }
    if let Some(g) = &e.grant {
        out.push_str(&format!("{sub}grant: {}\n", list(g)));
    }
    if let Some(a) = &e.absent {
        out.push_str(&format!("{sub}absent: {}\n", list(a)));
    }
    out.push_str(&format!("{sub}owner: {}\n", yaml_scalar(&e.owner)));
    out.push_str(&format!(
        "{sub}reason: {}\n",
        serde_json::to_string(&e.reason).unwrap_or_default()
    ));
    if let Some(x) = &e.expires {
        out.push_str(&format!("{sub}expires: {}\n", yaml_scalar(x)));
    }
    out
}

/// Fold a new entry into an existing one for the same peer.
///
/// - a `hold` or an `exact` replaces whatever was there;
/// - grant/absent onto grant/absent: the new grants join the old ones and
///   leave `absent`, the new absents join the old ones and leave `grant`;
/// - grant/absent onto `exact`: the exact list is edited, and stays exact;
/// - grant/absent onto a `hold`: replaces it (moving a peer out of quarantine
///   ends the hold).
pub fn merge_entry(
    existing: Option<&MembershipEntry>,
    new: MembershipEntry,
) -> anyhow::Result<MembershipEntry> {
    let Some(old) = existing else { return Ok(new) };
    anyhow::ensure!(
        old.peer_id.is_none() || new.peer_id.is_none() || old.peer_id == new.peer_id,
        "entry `{}` is already bound to a different peer ID",
        old.peer
    );
    let peer_id = new.peer_id.clone().or_else(|| old.peer_id.clone());
    let new_form = new.form()?;
    let old_form = old.form()?;
    let expires = new.expires.clone().or_else(|| old.expires.clone());
    let merged = match (old_form, new_form) {
        (_, f @ (EntryForm::Hold | EntryForm::Exact(_))) => f,
        (EntryForm::Hold, f) => f,
        (EntryForm::Exact(mut x), EntryForm::GrantAbsent { grant, absent }) => {
            x.extend(grant);
            x.retain(|g| !absent.contains(g));
            EntryForm::Exact(x)
        }
        (
            EntryForm::GrantAbsent {
                grant: og,
                absent: oa,
            },
            EntryForm::GrantAbsent {
                grant: ng,
                absent: na,
            },
        ) => {
            let grant: BTreeSet<String> = og
                .union(&ng)
                .filter(|g| !na.contains(*g))
                .cloned()
                .collect();
            let absent: BTreeSet<String> = oa
                .union(&na)
                .filter(|g| !ng.contains(*g))
                .cloned()
                .collect();
            EntryForm::GrantAbsent { grant, absent }
        }
    };
    let mut entry = MembershipEntry::with_form(&new.peer, merged, &new.owner, &new.reason, expires);
    entry.peer_id = peer_id;
    Ok(entry)
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn peer_of_item(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix("- peer:")?;
    let v = rest.split(" #").next().unwrap_or("").trim();
    Some(v.trim_matches('"').trim_matches('\'').to_string())
}

/// Text-level edit that keeps every comment and every other entry byte for
/// byte: replace this peer's list item if there is one, else append a new
/// item under `entries:`. Pure; the caller re-parses the result.
fn splice_entry(text: &str, entry: &MembershipEntry) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if let Some(i) = lines
        .iter()
        .position(|l| peer_of_item(l).as_deref() == Some(entry.peer.as_str()))
    {
        let ind = indent_of(lines[i]);
        let mut j = i + 1;
        while j < lines.len() {
            let l = lines[j];
            if !l.trim().is_empty() && indent_of(l) <= ind {
                break;
            }
            j += 1;
        }
        // Leave trailing blank lines to separate the next item.
        while j > i + 1 && lines[j - 1].trim().is_empty() {
            j -= 1;
        }
        let rendered = entry_yaml(entry, &" ".repeat(ind));
        let mut out: Vec<String> = lines[..i].iter().map(|s| s.to_string()).collect();
        out.extend(rendered.lines().map(String::from));
        out.extend(lines[j..].iter().map(|s| s.to_string()));
        return out.join("\n") + "\n";
    }
    let item_indent = lines
        .iter()
        .find(|l| peer_of_item(l).is_some())
        .map(|l| indent_of(l))
        .unwrap_or(2);
    let mut out: Vec<String> = lines
        .iter()
        .map(|l| {
            let t = l.trim_end();
            if t.starts_with("entries:")
                && t.trim_start_matches("entries:").trim().starts_with("[]")
            {
                "entries:".to_string()
            } else {
                l.to_string()
            }
        })
        .collect();
    while out.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        out.pop();
    }
    out.extend(
        entry_yaml(entry, &" ".repeat(item_indent))
            .lines()
            .map(String::from),
    );
    out.join("\n") + "\n"
}

/// Designated writer target for hold entries (quarantine, probation).
pub const HOLDS_FILE: &str = "holds.yaml";
/// Designated writer target for ADR 1178 service hosts (exact EXTERNAL-INFRA).
pub const SERVICES_FILE: &str = "services.yaml";
/// Designated writer target for person grant/absent entries
/// (`members move --write-entry`, `platform-admin --write-entry`).
pub const PEOPLE_FILE: &str = "people.yaml";

/// The fragment a NEW entry of this form goes into (§4.1 layout). A peer that
/// already has an entry is edited where it is, whatever this says.
pub fn target_fragment(form: &EntryForm, prefix: &str) -> &'static str {
    match form {
        EntryForm::Hold => HOLDS_FILE,
        EntryForm::Exact(g) if g.len() == 1 => {
            let only = g.iter().next().map(String::as_str).unwrap_or("");
            if only == format!("{prefix}-EXTERNAL-INFRA") {
                SERVICES_FILE
            } else if only.starts_with(&format!("{prefix}-PROBATION-")) {
                HOLDS_FILE
            } else {
                PEOPLE_FILE
            }
        }
        _ => PEOPLE_FILE,
    }
}

/// Add or merge `entry` into the scope directory `dir`.
///
/// The peer's entry is edited IN PLACE in whichever fragment already holds it
/// (so a writer never creates a second entry for a peer); a peer with no entry
/// goes into `target` (a path relative to `dir`, e.g. [`PEOPLE_FILE`]), which
/// is created with a `version: 1` / `entries: []` header when missing. The
/// whole directory is re-loaded and checked to hold exactly the merged entry
/// before the fragment is replaced (atomically). Returns the merged entry and
/// the file written.
pub fn write_entry(
    dir: &Path,
    scope: &str,
    target: &str,
    entry: MembershipEntry,
) -> anyhow::Result<(MembershipEntry, PathBuf)> {
    write_entry_edit(dir, scope, target, entry, None)
}

pub(crate) fn write_entry_edit(
    dir: &Path,
    scope: &str,
    target: &str,
    entry: MembershipEntry,
    replace_stale_binding: Option<&str>,
) -> anyhow::Result<(MembershipEntry, PathBuf)> {
    let decl = load_decl(dir, scope)?;
    let prepared = prepare_entry(dir, &decl, target, entry, replace_stale_binding)?;
    let path = dir.join(&prepared.fragment);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| anyhow::anyhow!("create {}: {e}", parent.display()))?;
    }
    write_atomic(&path, prepared.text.as_bytes())?;
    Ok((prepared.entry, path))
}

pub(crate) struct PreparedEntry {
    pub entry: MembershipEntry,
    pub fragment: PathBuf,
    pub replaces_existing: bool,
    pub creates_fragment: bool,
    pub text: String,
}

/// Prepare and validate the same edit as the writer, entirely in memory.
pub(crate) fn prepare_entry(
    dir: &Path,
    decl: &MembershipDecl,
    target: &str,
    entry: MembershipEntry,
    replace_stale_binding: Option<&str>,
) -> anyhow::Result<PreparedEntry> {
    let existing = decl.entries().iter().find(|e| e.peer == entry.peer);
    let rel = decl
        .sources
        .get(&entry.peer)
        .cloned()
        .unwrap_or_else(|| PathBuf::from(target));
    check_fragment_name(&rel)?;
    let path = dir.join(&rel);
    let (text, creates_fragment) = match std::fs::read_to_string(&path) {
        Ok(t) => (t, false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (NEW_FRAGMENT.to_string(), true),
        Err(e) => anyhow::bail!("read {}: {e}", path.display()),
    };
    let merged = if let Some(previous_id) = replace_stale_binding {
        let old =
            existing.ok_or_else(|| anyhow::anyhow!("no entry to rebind for `{}`", entry.peer))?;
        anyhow::ensure!(
            old.peer_id.as_deref() == Some(previous_id)
                && entry.peer_id.as_deref().is_some_and(|id| id != previous_id),
            "entry `{}` does not have the requested stale peer ID binding",
            entry.peer
        );
        let old_declares_probation = old
            .exact
            .iter()
            .chain(&old.grant)
            .flatten()
            .any(|group| crate::cmd::members::is_probation_group(group));
        anyhow::ensure!(
            matches!(entry.form()?, EntryForm::Hold) && !old.declares_quarantine() && !old_declares_probation,
            "only an ordinary entry may be rebound to a quarantine hold; review existing containment separately"
        );
        entry
    } else {
        merge_entry(existing, entry)?
    };
    let next = splice_entry(&text, &merged);
    let check = parse_fragment(&next, &decl.scope).map_err(|e| {
        anyhow::anyhow!(
            "refusing to write {}: the edit would not parse ({e})",
            path.display()
        )
    })?;
    if check.iter().find(|e| e.peer == merged.peer) != Some(&merged) {
        anyhow::bail!(
            "refusing to write {}: after the edit the entry for `{}` does not read back as intended \
             (is `entries:` the last key in the file?)",
            path.display(),
            merged.peer
        );
    }
    Ok(PreparedEntry {
        entry: merged,
        fragment: rel,
        replaces_existing: existing.is_some(),
        creates_fragment,
        text: next,
    })
}

/// The header a writer gives a fragment it creates.
const NEW_FRAGMENT: &str = "version: 1\nentries: []\n";

/// A writer target must be a plain `*.yaml` fragment path inside the scope
/// directory: no `..`, not absolute, not one of the `_` files.
fn check_fragment_name(rel: &Path) -> anyhow::Result<()> {
    let ok_parts = rel
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !ok_parts || !name.ends_with(".yaml") || name.starts_with('_') || name.starts_with('.') {
        anyhow::bail!(
            "`{}` is not a fragment a writer may target (a relative `*.yaml` path, not `_`-prefixed)",
            rel.display()
        );
    }
    Ok(())
}

pub(super) fn write_atomic(path: &Path, body: &[u8]) -> anyhow::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("out");
    let tmp = dir.join(format!(".{name}.tmp.{}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)
            .map_err(|e| anyhow::anyhow!("create {}: {e}", tmp.display()))?;
        f.write_all(body)?;
        f.sync_all().ok();
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        anyhow::anyhow!("rename {} -> {}: {e}", tmp.display(), path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn writer_targets_by_kind() {
        let p = "ZAGROS-DEV";
        assert_eq!(target_fragment(&EntryForm::Hold, p), HOLDS_FILE);
        assert_eq!(
            target_fragment(&EntryForm::Exact(set(&["ZAGROS-DEV-EXTERNAL-INFRA"])), p),
            SERVICES_FILE
        );
        assert_eq!(
            target_fragment(
                &EntryForm::Exact(set(&["ZAGROS-DEV-PROBATION-DEVELOPER"])),
                p
            ),
            HOLDS_FILE
        );
        assert_eq!(
            target_fragment(&EntryForm::Exact(set(&["ZAGROS-DEV-OBSERVER"])), p),
            PEOPLE_FILE
        );
        assert_eq!(
            target_fragment(
                &EntryForm::GrantAbsent {
                    grant: set(&["ZAGROS-DEV-P2P"]),
                    absent: BTreeSet::new()
                },
                p
            ),
            PEOPLE_FILE
        );
        assert!(check_fragment_name(Path::new("../x.yaml")).is_err());
        assert!(check_fragment_name(Path::new("_scope.yaml")).is_err());
        assert!(check_fragment_name(Path::new("orgs/acme.yaml")).is_ok());
    }

    #[test]
    fn rebind_hold_requires_the_stale_id_and_preserves_existing_containment() {
        let original = "version: 1\nentries:\n  - peer: peer-a\n    peer_id: previous-id\n    grant: [ZAGROS-DEV-P2P]\n    owner: operator\n    reason: fixture\n";
        let (_temp, dir) = scope_dir(&[("_scope.yaml", SCOPE_REPORT), (PEOPLE_FILE, original)]);
        let mut hold =
            MembershipEntry::with_form("peer-a", EntryForm::Hold, "operator", "hold", None);
        hold.peer_id = Some("replacement-id".into());

        for stale_id in [None, Some("wrong-id"), Some("replacement-id")] {
            assert!(
                write_entry_edit(&dir, "zagros-dev", HOLDS_FILE, hold.clone(), stale_id).is_err()
            );
            assert_eq!(
                std::fs::read_to_string(dir.join(PEOPLE_FILE)).unwrap(),
                original
            );
        }
        let (written, path) = write_entry_edit(
            &dir,
            "zagros-dev",
            HOLDS_FILE,
            hold.clone(),
            Some("previous-id"),
        )
        .unwrap();
        assert_eq!(written, hold);
        assert_eq!(path, dir.join(PEOPLE_FILE));
        assert_eq!(
            load_decl(&dir, "zagros-dev").unwrap().entries(),
            &[hold.clone()]
        );
        assert!(!dir.join(HOLDS_FILE).exists());

        hold.peer_id = Some("third-id".into());
        assert!(
            write_entry_edit(&dir, "zagros-dev", HOLDS_FILE, hold, Some("replacement-id")).is_err()
        );
    }

    #[test]
    fn prepare_entry_returns_the_existing_fragment_without_writing() {
        let original = "version: 1\nentries:\n  - peer: peer-a\n    grant: [ZAGROS-DEV-P2P]\n    owner: operator\n    reason: fixture\n";
        let (_temp, dir) =
            scope_dir(&[("_scope.yaml", SCOPE_REPORT), ("orgs/acme.yaml", original)]);
        let decl = load_decl(&dir, "zagros-dev").unwrap();
        let proposed = MembershipEntry::with_form(
            "peer-a",
            EntryForm::GrantAbsent {
                grant: set(&["ZAGROS-DEV-OBSERVER"]),
                absent: set(&["ZAGROS-DEV-DEVELOPER"]),
            },
            "operator",
            "fixture move",
            None,
        );
        let prepared = prepare_entry(&dir, &decl, PEOPLE_FILE, proposed.clone(), None).unwrap();
        assert_eq!(prepared.fragment, PathBuf::from("orgs/acme.yaml"));
        assert!(prepared.replaces_existing && !prepared.creates_fragment);
        assert_eq!(
            prepared.entry.grant.as_deref().unwrap(),
            ["ZAGROS-DEV-OBSERVER", "ZAGROS-DEV-P2P"]
        );
        let mut new_peer = proposed;
        new_peer.peer = "peer-b".into();
        let prepared = prepare_entry(&dir, &decl, PEOPLE_FILE, new_peer, None).unwrap();
        assert_eq!(prepared.fragment, PathBuf::from(PEOPLE_FILE));
        assert!(!prepared.replaces_existing && prepared.creates_fragment);
        assert!(prepared.text.starts_with("version: 1\nentries:\n"));
        assert!(!dir.join(PEOPLE_FILE).exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("orgs/acme.yaml")).unwrap(),
            original
        );
    }
}
