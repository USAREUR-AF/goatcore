//! Loading the membership declaration: scope, fragments, baselines and entries.

use super::*;

/// `_scope.yaml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeFile {
    version: u32,
    scope: String,
    converge: Converge,
}

/// A fragment. `deny_unknown_fields` is what refuses `scope:` / `converge:`
/// anywhere but `_scope.yaml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct FragmentFile {
    version: u32,
    #[serde(default)]
    entries: Option<Vec<MembershipEntry>>,
}

/// `_baseline.generated.yaml`. `identity_hashes` is deliberately top-level:
/// the previous reader did not deny unknown fields here, so old binaries accept
/// a new declaration while new binaries also accept the old declaration.
#[derive(Debug, Clone, Deserialize)]
struct BaselineFile {
    version: u32,
    scope: String,
    #[serde(default)]
    identity_hashes: BTreeMap<String, String>,
    #[serde(default)]
    people: Option<BTreeMap<String, PersonBaseline>>,
}

/// A scope's merged declaration.
#[derive(Debug, Clone)]
pub struct MembershipDecl {
    pub scope: String,
    pub converge: Converge,
    pub entries: Option<Vec<MembershipEntry>>,
    /// Handle → declared baseline, from `_baseline.generated.yaml` (empty when
    /// the file is absent).
    pub people: BTreeMap<String, PersonBaseline>,
    /// Peer → the fragment (relative to the scope directory) holding its entry.
    pub sources: BTreeMap<String, PathBuf>,
}

impl MembershipDecl {
    pub fn entries(&self) -> &[MembershipEntry] {
        self.entries.as_deref().unwrap_or(&[])
    }
}

/// One `entries:` row. Unknown fields are refused: a typo such as `grants:`
/// would otherwise parse as an entry with no form and silently mean "baseline".
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MembershipEntry {
    pub peer: String,
    #[serde(default, deserialize_with = "deserialize_peer_id")]
    pub peer_id: Option<String>,
    #[serde(default)]
    pub exact: Option<Vec<String>>,
    #[serde(default)]
    pub grant: Option<Vec<String>>,
    #[serde(default)]
    pub absent: Option<Vec<String>>,
    #[serde(default)]
    pub hold: Option<String>,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub expires: Option<String>,
}

fn deserialize_peer_id<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    match serde_yaml::Value::deserialize(deserializer)? {
        serde_yaml::Value::String(id) if !id.is_empty() && id.trim() == id => Ok(Some(id)),
        _ => Err(serde::de::Error::custom(
            "peer_id must be a non-empty string without surrounding whitespace",
        )),
    }
}

/// The three shapes an entry can take (§4.1: exactly one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryForm {
    Hold,
    Exact(BTreeSet<String>),
    GrantAbsent {
        grant: BTreeSet<String>,
        absent: BTreeSet<String>,
    },
}

fn set_of(v: &Option<Vec<String>>) -> BTreeSet<String> {
    v.iter().flatten().cloned().collect()
}

fn vec_or_none(s: BTreeSet<String>) -> Option<Vec<String>> {
    if s.is_empty() {
        None
    } else {
        Some(s.into_iter().collect())
    }
}

impl MembershipEntry {
    pub fn form(&self) -> anyhow::Result<EntryForm> {
        let has_ga = self.grant.is_some() || self.absent.is_some();
        match (self.hold.as_deref(), self.exact.is_some(), has_ga) {
            (Some("quarantine"), false, false) => Ok(EntryForm::Hold),
            (Some(other), false, false) => anyhow::bail!(
                "entry `{}`: hold `{other}` is not a hold this converger knows (only `quarantine`)",
                self.peer
            ),
            (None, true, false) => Ok(EntryForm::Exact(set_of(&self.exact))),
            (None, false, true) => Ok(EntryForm::GrantAbsent {
                grant: set_of(&self.grant),
                absent: set_of(&self.absent),
            }),
            _ => anyhow::bail!(
                "entry `{}` must carry exactly one of: grant/absent, exact, hold",
                self.peer
            ),
        }
    }

    /// Build an entry from a form, filling the list fields accordingly.
    pub fn with_form(
        peer: &str,
        form: EntryForm,
        owner: &str,
        reason: &str,
        expires: Option<String>,
    ) -> Self {
        let mut e = MembershipEntry {
            peer: peer.to_string(),
            owner: owner.to_string(),
            reason: reason.to_string(),
            expires,
            ..Default::default()
        };
        match form {
            EntryForm::Hold => e.hold = Some("quarantine".into()),
            EntryForm::Exact(g) => e.exact = Some(g.into_iter().collect()),
            EntryForm::GrantAbsent { grant, absent } => {
                e.grant = vec_or_none(grant);
                e.absent = vec_or_none(absent);
            }
        }
        e
    }

    pub(crate) fn declares_quarantine(&self) -> bool {
        use crate::cmd::members::is_quarantine_group;

        self.hold.is_some()
            || self
                .exact
                .iter()
                .chain(self.grant.iter())
                .flatten()
                .any(|group| is_quarantine_group(group))
    }

    fn groups_named(&self) -> impl Iterator<Item = &String> {
        self.exact
            .iter()
            .flatten()
            .chain(self.grant.iter().flatten())
            .chain(self.absent.iter().flatten())
    }
}

/// The managed-group prefix for a scope.
///
/// ASSUMPTION: a scope's NetBird `site_prefix` is its scope id upper-cased
/// (`zagros-dev` → `ZAGROS-DEV`). That holds for every scope in
/// `netbird_acl_taxonomy.yml` today. `run_apply` cross-checks it against the
/// compiled-in taxonomy and refuses to run if the two disagree, so a scope
/// that breaks the convention fails loudly instead of managing the wrong
/// groups.
pub fn scope_prefix(scope: &str) -> String {
    scope.trim().to_uppercase()
}

/// Per-entry checks: non-empty peer, owner and reason, one form, every group
/// carrying the scope's prefix. `seen` collects peers so a duplicate inside
/// one list is refused.
fn check_entries(entries: &[MembershipEntry], scope: &str) -> anyhow::Result<()> {
    let prefix = format!("{}-", scope_prefix(scope));
    let mut seen = BTreeSet::new();
    for e in entries {
        if e.peer.trim().is_empty() {
            anyhow::bail!("an entry has an empty `peer:`");
        }
        if !seen.insert(e.peer.clone()) {
            anyhow::bail!("peer `{}` has more than one entry", e.peer);
        }
        if e.owner.trim().is_empty() || e.reason.trim().is_empty() {
            anyhow::bail!("entry `{}` needs both `owner:` and `reason:`", e.peer);
        }
        e.form()?;
        if let Some(g) = e.groups_named().find(|g| !g.starts_with(&prefix)) {
            anyhow::bail!(
                "entry `{}` names `{g}`, which is not a managed group of scope `{scope}` \
                 (managed groups start with `{prefix}`)",
                e.peer
            );
        }
    }
    Ok(())
}

/// Parse and check one fragment: `version: 1`, `entries:`, nothing else. The
/// full CI validation (taxonomy membership, expiry rules, EXTERNAL-INFRA and
/// PLATFORM-ADMIN placement) is `ops/warrant/membership.py --check`; this is
/// what the converger needs to not misbehave.
pub fn parse_fragment(text: &str, scope: &str) -> anyhow::Result<Vec<MembershipEntry>> {
    let f: FragmentFile = serde_yaml::from_str(text).map_err(|e| {
        anyhow::anyhow!(
            "does not parse as a fragment (`version: 1` + `entries:`; only {SCOPE_FILE} may \
             carry `scope:`/`converge:`): {e}"
        )
    })?;
    if f.version != 1 {
        anyhow::bail!("fragment version {} — this goat reads version 1", f.version);
    }
    let entries = f.entries.unwrap_or_default();
    check_entries(&entries, scope)?;
    Ok(entries)
}

fn parse_scope_file(text: &str, scope: &str) -> anyhow::Result<ScopeFile> {
    let s: ScopeFile = serde_yaml::from_str(text).map_err(|e| {
        anyhow::anyhow!("{SCOPE_FILE} does not parse (version, scope, converge only): {e}")
    })?;
    if s.version != 1 {
        anyhow::bail!(
            "{SCOPE_FILE} version {} — this goat reads version 1",
            s.version
        );
    }
    if s.scope != scope {
        anyhow::bail!(
            "membership declaration is for scope `{}`, not `{scope}` — refusing to apply it here",
            s.scope
        );
    }
    Ok(s)
}

fn parse_baseline_file(
    text: &str,
    scope: &str,
) -> anyhow::Result<BTreeMap<String, PersonBaseline>> {
    let b: BaselineFile = serde_yaml::from_str(text)
        .map_err(|e| anyhow::anyhow!("{BASELINE_FILE} does not parse: {e}"))?;
    if b.version != 1 {
        anyhow::bail!(
            "{BASELINE_FILE} version {} — this goat reads version 1",
            b.version
        );
    }
    if b.scope != scope {
        anyhow::bail!("{BASELINE_FILE} is for scope `{}`, not `{scope}`", b.scope);
    }
    let prefix = format!("{}-", scope_prefix(scope));
    let mut people = b.people.unwrap_or_default();
    for (h, hash) in &b.identity_hashes {
        if hash.len() != 64
            || !hash
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            anyhow::bail!(
                "{BASELINE_FILE}: identity_hashes.{h} must be a 64-character lowercase SHA-256 hash"
            );
        }
        let Some(person) = people.get_mut(h) else {
            anyhow::bail!(
                "{BASELINE_FILE}: identity_hashes names `{h}`, which has no people entry"
            );
        };
        person.email_hash.clone_from(hash);
    }
    for (h, p) in &people {
        if let Some(g) = p
            .device
            .iter()
            .chain(p.handset.iter())
            .find(|g| !g.starts_with(&prefix))
        {
            anyhow::bail!(
                "{BASELINE_FILE}: person `{h}` names `{g}`, which is not a managed group of \
                 scope `{scope}` (managed groups start with `{prefix}`)"
            );
        }
    }
    Ok(people)
}

/// Every regular file under `dir`, recursively, as paths relative to `dir`,
/// sorted. Dot-files (editor swap files, a writer's temp file) are skipped.
fn walk(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let here = dir.join(rel);
    let rd =
        std::fs::read_dir(&here).map_err(|e| anyhow::anyhow!("read {}: {e}", here.display()))?;
    let mut items: Vec<_> = rd.flatten().collect();
    items.sort_by_key(|e| e.file_name());
    for e in items {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with('.') {
            continue;
        }
        let r = rel.join(name);
        let p = dir.join(&r);
        if p.is_dir() {
            walk(dir, &r, out)?;
        } else if p.is_file() {
            out.push(r);
        }
    }
    Ok(())
}

fn retired_layout(file: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "{} is the retired single-file layout. A scope's declaration is now the directory \
         ops/warrant/membership/<scope>/ (on a host /etc/goat/warrant/membership/<scope>/): \
         {SCOPE_FILE} (version, scope, converge), fragment files `*.yaml` with `entries:`, and \
         the generated {BASELINE_FILE} (mesh-change-control.md §4.1). Pass the directory.",
        file.display()
    )
}

/// Load and check a scope directory: `_scope.yaml`, the optional generated
/// baseline, and every fragment, merged. One entry per peer ACROSS fragments;
/// a duplicate names both files.
pub fn load_decl(dir: &Path, scope: &str) -> anyhow::Result<MembershipDecl> {
    if dir.is_file() {
        return Err(retired_layout(dir));
    }
    if !dir.is_dir() {
        let legacy = dir.with_extension("yaml");
        if legacy.is_file() {
            return Err(retired_layout(&legacy));
        }
        anyhow::bail!(
            "membership declaration directory {} does not exist",
            dir.display()
        );
    }
    let scope_path = dir.join(SCOPE_FILE);
    let text = std::fs::read_to_string(&scope_path).map_err(|e| {
        anyhow::anyhow!(
            "read {}: {e} — every scope directory needs {SCOPE_FILE}",
            scope_path.display()
        )
    })?;
    let head = parse_scope_file(&text, scope)?;

    let mut files = Vec::new();
    walk(dir, Path::new(""), &mut files)?;
    let mut people = BTreeMap::new();
    let mut entries: Vec<MembershipEntry> = Vec::new();
    let mut sources: BTreeMap<String, PathBuf> = BTreeMap::new();
    for rel in files {
        let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let top = rel
            .parent()
            .map(|p| p.as_os_str().is_empty())
            .unwrap_or(true);
        if top && name == SCOPE_FILE {
            continue;
        }
        if top && name == BASELINE_FILE {
            let p = dir.join(&rel);
            let t = std::fs::read_to_string(&p)
                .map_err(|e| anyhow::anyhow!("read {}: {e}", p.display()))?;
            people = parse_baseline_file(&t, scope)?;
            continue;
        }
        if name.starts_with('_') {
            anyhow::bail!(
                "{}: `_`-prefixed files other than {SCOPE_FILE} and {BASELINE_FILE} (at the top of \
                 the scope directory) are refused — rename it or remove it",
                dir.join(&rel).display()
            );
        }
        if name.ends_with(".yml") {
            anyhow::bail!(
                "{}: fragments are `*.yaml`; a `.yml` file would be silently skipped — rename it",
                dir.join(&rel).display()
            );
        }
        if !name.ends_with(".yaml") {
            continue;
        }
        let p = dir.join(&rel);
        let t = std::fs::read_to_string(&p)
            .map_err(|e| anyhow::anyhow!("read {}: {e}", p.display()))?;
        let got = parse_fragment(&t, scope).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
        for e in got {
            if let Some(first) = sources.get(&e.peer) {
                anyhow::bail!(
                    "peer `{}` has an entry in both {} and {} — one entry per peer across the \
                     scope directory",
                    e.peer,
                    first.display(),
                    rel.display()
                );
            }
            sources.insert(e.peer.clone(), rel.clone());
            entries.push(e);
        }
    }
    Ok(MembershipDecl {
        scope: head.scope,
        converge: head.converge,
        entries: Some(entries),
        people,
        sources,
    })
}

// ---------------------------------------------------------------------------
// Governed scopes, and editing the declaration
// ---------------------------------------------------------------------------

/// `<repo root>/ops/warrant/membership/<scope>` (the scope DIRECTORY), repo
/// root found by walking up from the cwd (the same discovery operator
/// manifests use). None outside a checkout.
pub fn membership_path(scope: &str) -> Option<PathBuf> {
    membership_root().map(|r| r.join(scope))
}

/// `<repo root>/ops/warrant/membership`, whether or not it exists. None
/// outside a checkout.
pub(super) fn membership_root() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    let root = crate::cmd::admin::discover_repo_root(&cwd)?;
    Some(root.join(MEMBERSHIP_DIR))
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn declaration_is_checked() {
        let bad = |entries: &str| {
            let text = format!("version: 1\nentries:{entries}\n");
            parse_fragment(&text, "zagros-dev").is_err()
        };
        // two forms
        assert!(bad("\n  - peer: a\n    exact: [ZAGROS-DEV-P2P]\n    grant: [ZAGROS-DEV-P2P]\n    owner: o\n    reason: r"));
        // typo'd field
        assert!(bad(
            "\n  - peer: a\n    grants: [ZAGROS-DEV-P2P]\n    owner: o\n    reason: r"
        ));
        // other prefix
        assert!(bad(
            "\n  - peer: a\n    grant: [ZAGROS-P2P]\n    owner: o\n    reason: r"
        ));
        // duplicate peer in one fragment
        assert!(bad("\n  - peer: a\n    hold: quarantine\n    owner: o\n    reason: r\n  - peer: a\n    hold: quarantine\n    owner: o\n    reason: r"));
        // unknown hold
        assert!(bad(
            "\n  - peer: a\n    hold: probation\n    owner: o\n    reason: r"
        ));
        // no owner
        assert!(bad("\n  - peer: a\n    hold: quarantine\n    reason: r"));
        // a fragment may not carry scope/converge
        assert!(parse_fragment(
            "version: 1\nscope: zagros-dev\nconverge: report\nentries: []\n",
            "zagros-dev"
        )
        .is_err());
        // _scope.yaml: wrong scope, entries in it, bad version
        assert!(parse_scope_file(
            "version: 1\nscope: zagros\nconverge: report\n",
            "zagros-dev"
        )
        .is_err());
        assert!(parse_scope_file(
            "version: 1\nscope: zagros-dev\nconverge: report\nentries: []\n",
            "zagros-dev"
        )
        .is_err());
        assert!(parse_scope_file(
            "version: 2\nscope: zagros-dev\nconverge: report\n",
            "zagros-dev"
        )
        .is_err());
        assert!(parse_scope_file(
            "version: 1\nscope: zagros-dev\nconverge: report\n",
            "zagros-dev"
        )
        .is_ok());
    }

    /// Every scope directory shipped in the repo loads; their entries change
    /// with the goatnet, so only validity is pinned here. Until the data moves
    /// to the directory layout there may be none — then there is nothing to
    /// check.
    #[test]
    fn shipped_declarations_load() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/warrant/membership");
        let Ok(rd) = std::fs::read_dir(&root) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                let scope = p.file_name().unwrap().to_str().unwrap().to_string();
                if let Err(err) = load_decl(&p, &scope) {
                    panic!("{}: {err:#}", p.display());
                }
            }
        }
    }

    #[test]
    fn duplicate_peer_across_fragments_names_both_files() {
        let (_t, dir) = scope_dir(&[
            ("_scope.yaml", SCOPE_REPORT),
            ("holds.yaml", &frag("peer-a", "    hold: quarantine\n")),
            (
                "orgs/acme.yaml",
                &frag("peer-a", "    grant: [ZAGROS-DEV-P2P]\n"),
            ),
        ]);
        let e = format!("{:#}", load_decl(&dir, "zagros-dev").unwrap_err());
        assert!(
            e.contains("holds.yaml") && e.contains("orgs/acme.yaml"),
            "{e}"
        );
    }

    #[test]
    fn stray_underscore_files_and_missing_scope_are_refused() {
        let (_t, dir) = scope_dir(&[
            ("_scope.yaml", SCOPE_REPORT),
            ("_notes.yaml", "version: 1\nentries: []\n"),
        ]);
        let e = format!("{:#}", load_decl(&dir, "zagros-dev").unwrap_err());
        assert!(e.contains("_notes.yaml"), "{e}");
        // _scope.yaml below the top is stray too.
        let (_t, dir) = scope_dir(&[
            ("_scope.yaml", SCOPE_REPORT),
            ("sub/_scope.yaml", SCOPE_REPORT),
        ]);
        assert!(load_decl(&dir, "zagros-dev").is_err());
        // A .yml fragment would be silently skipped: refused.
        let (_t, dir) = scope_dir(&[
            ("_scope.yaml", SCOPE_REPORT),
            ("people.yml", "version: 1\n"),
        ]);
        assert!(load_decl(&dir, "zagros-dev").is_err());
        // No _scope.yaml.
        let (_t, dir) = scope_dir(&[("people.yaml", "version: 1\nentries: []\n")]);
        let e = format!("{:#}", load_decl(&dir, "zagros-dev").unwrap_err());
        assert!(e.contains("_scope.yaml"), "{e}");
        // A fragment carrying converge:.
        let (_t, dir) = scope_dir(&[
            ("_scope.yaml", SCOPE_REPORT),
            (
                "people.yaml",
                "version: 1\nconverge: enforce\nentries: []\n",
            ),
        ]);
        assert!(load_decl(&dir, "zagros-dev").is_err());
        // A baseline for another scope, or naming an unmanaged group.
        for b in [
            "version: 1\nscope: zagros\npeople: {}\n",
            "version: 1\nscope: zagros-dev\npeople:\n  a:\n    device: [All]\n",
        ] {
            let (_t, dir) = scope_dir(&[
                ("_scope.yaml", SCOPE_REPORT),
                ("_baseline.generated.yaml", b),
            ]);
            assert!(load_decl(&dir, "zagros-dev").is_err(), "{b}");
        }
    }

    #[test]
    fn merge_rules() {
        let ga = |g: &[&str], a: &[&str]| {
            MembershipEntry::with_form(
                "p",
                EntryForm::GrantAbsent {
                    grant: set(g),
                    absent: set(a),
                },
                "o",
                "r",
                None,
            )
        };
        let m = merge_entry(
            Some(&ga(&["X-P2P"], &["X-OBS"])),
            ga(&["X-OBS"], &["X-DEV"]),
        )
        .unwrap();
        assert_eq!(
            m.form().unwrap(),
            EntryForm::GrantAbsent {
                grant: set(&["X-OBS", "X-P2P"]),
                absent: set(&["X-DEV"])
            }
        );
        let ex = MembershipEntry::with_form("p", EntryForm::Exact(set(&["X-DEV"])), "o", "r", None);
        let m = merge_entry(Some(&ex), ga(&["X-OBS"], &["X-DEV"])).unwrap();
        assert_eq!(m.form().unwrap(), EntryForm::Exact(set(&["X-OBS"])));
        let hold =
            MembershipEntry::with_form("p", EntryForm::Hold, "o", "r", Some("2026-09-30".into()));
        let m = merge_entry(Some(&ga(&["X-P2P"], &[])), hold.clone()).unwrap();
        assert_eq!(m.form().unwrap(), EntryForm::Hold);
        assert_eq!(m.expires.as_deref(), Some("2026-09-30"));
    }

    #[test]
    fn write_entry_edits_in_place_in_another_fragment() {
        let (_t, dir) = scope_dir(&[
            ("_scope.yaml", SCOPE_REPORT),
            (
                "orgs/acme.yaml",
                "# acme's people\nversion: 1\nentries:\n  - peer: peer-a\n    grant: [ZAGROS-DEV-P2P]\n    owner: o\n    reason: r\n  # keep me\n  - peer: peer-z\n    hold: quarantine\n    owner: o\n    reason: r\n",
            ),
        ]);
        let e = MembershipEntry::with_form(
            "peer-a",
            EntryForm::GrantAbsent {
                grant: set(&["ZAGROS-DEV-PLATFORM-ADMIN"]),
                absent: BTreeSet::new(),
            },
            "user369x",
            "platform-admin grant (ADR 1182)",
            None,
        );
        let (merged, file) = write_entry(&dir, "zagros-dev", PEOPLE_FILE, e).unwrap();
        assert_eq!(file, dir.join("orgs/acme.yaml"));
        assert!(!dir.join(PEOPLE_FILE).exists(), "no duplicate created");
        assert_eq!(
            merged.grant.as_deref().unwrap(),
            ["ZAGROS-DEV-P2P", "ZAGROS-DEV-PLATFORM-ADMIN"]
        );
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# acme's people\n") && text.contains("  # keep me\n"));
        let d = load_decl(&dir, "zagros-dev").unwrap();
        assert_eq!(d.entries().len(), 2);
    }

    #[test]
    fn membership_edits_preserve_an_existing_peer_binding() {
        let declaration = decl(
            "enforce",
            "\n  - peer: laptop\n    peer_id: \"123\"\n    exact: [ZAGROS-DEV-OBSERVER]\n    owner: operator\n    reason: test",
        );
        let existing = &declaration.entries()[0];
        let mut replacement =
            MembershipEntry::with_form("laptop", EntryForm::Hold, "operator", "test", None);
        let merged = merge_entry(Some(existing), replacement.clone()).unwrap();
        assert_eq!(merged.peer_id.as_deref(), Some("123"));
        let rendered = format!("version: 1\nentries:\n{}", entry_yaml(&merged, "  "));
        assert_eq!(parse_fragment(&rendered, S).unwrap(), vec![merged]);
        assert!(parse_fragment(&rendered.replace("\"123\"", "123"), S).is_err());
        replacement.peer_id = Some("another-id".into());
        assert!(merge_entry(Some(existing), replacement).is_err());
    }
}
