// SPDX-License-Identifier: Apache-2.0
//
// `goat warrant apply --membership` — warrant owns peer membership
// (docs/design/mesh-change-control.md §4, ADR 1189).
//
// The declaration is the directory `ops/warrant/membership/<scope>/`: a
// `_scope.yaml` header, fragment files of entries, and a generated per-person
// baseline (`_baseline.generated.yaml`). It says, per peer, which MANAGED
// groups it should hold. `_scope.yaml` saying `converge: enforce` is the
// switch: such a scope is governed by warrant, and the tools that used to
// write membership live (`goat admin members move`, `goat admin
// platform-admin`) print or write an entry instead (§4.5). A `converge: report`
// scope is an adoption draft: the converger reports against it and those tools
// still write live. This module is both halves: the converger, and the helpers
// those tools use to find and edit the declaration.
//
// Invariants (§4.4 — do not weaken):
//   - REPORT BY DEFAULT. `--mode enforce` is required to change anything, and
//     the file's `converge:` is the ceiling: the CLI can lower enforce to
//     report, never raise it (exit 2).
//   - UNKNOWN IS NEVER CHANGED. A peer with no baseline (declared or key) and
//     no `exact` or `hold` entry is reported `unknown` and left alone.
//   - ONLY MANAGED GROUPS. A managed group is one whose name starts with the
//     scope's prefix + `-`. `All` and every other prefix are never touched.
//   - BOUNDED. More than `--max-changes` peer-group operations → nothing is
//     changed, exit 3. A broken declaration or an empty activity log cannot
//     mass-revert a goatnet.
//   - MIRROR-FIRST. Every add lands and is re-read before any removal, and an
//     add into a group no enabled policy covers is refused (the members-move
//     coverage gate).
//   - AUDITED. One OperatorActionV1 `warrant.membership.apply` per enforce run
//     that changed something.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use panoscope_core::aclcheck::Declaration;
use panoscope_core::netbird::{NbEvent, NbGroup, NbPeer, NbUser, NetbirdClient, SetupKeyMeta};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[path = "warrant_membership/apply.rs"]
mod apply;
#[path = "warrant_membership/baseline.rs"]
mod baseline;
#[path = "warrant_membership/declaration.rs"]
mod declaration;
#[path = "warrant_membership/entries.rs"]
mod entries;
#[path = "warrant_membership/governance.rs"]
mod governance;
#[path = "warrant_membership/key_joins.rs"]
mod key_joins;
#[path = "warrant_membership/pause.rs"]
mod pause;
#[path = "warrant_membership/people.rs"]
mod people;
#[path = "warrant_membership/plan.rs"]
mod plan;
#[path = "warrant_membership/quarantine.rs"]
mod quarantine;

pub use apply::*;
pub use baseline::*;
pub use declaration::*;
pub use entries::*;
pub use governance::*;
pub use key_joins::*;
pub use pause::*;
pub use people::*;
pub use plan::*;
pub(crate) use quarantine::*;

/// Where the declarations live, relative to the repo root.
pub const MEMBERSHIP_DIR: &str = "ops/warrant/membership";
/// The operator doc for everything in this module.
pub const RUNBOOK: &str = "docs/operations/warrant-runbook.md §\"Membership\"";

/// Exit code: `--mode enforce` asked for on a file whose `converge:` is report.
pub const EXIT_MODE_CEILING: i32 = 2;
/// Exit code: the run would exceed `--max-changes`; nothing was changed.
pub const EXIT_MAX_CHANGES: i32 = 3;
/// Exit code: a security-quarantine transition was refused because the subject
/// is privileged, or because a person's ownership/identity privilege could not
/// be proved before changing membership. Other rows were still processed.
pub const EXIT_PRIVILEGED_QUARANTINE: i32 = 4;

/// A refusal that carries its own exit code. `main.rs` prints the message and
/// exits with the code instead of the generic 1, so a timer wrapper can tell
/// "refused by design" from "broke".
#[derive(Debug)]
pub struct WarrantExit {
    pub code: i32,
    pub msg: String,
}

impl std::fmt::Display for WarrantExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for WarrantExit {}

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Report,
    Enforce,
}

#[derive(Args, Debug)]
pub struct ApplyArgs {
    /// Converge peer membership (the only kind `apply` does today).
    #[arg(long)]
    pub membership: bool,
    /// Taxonomy scope, e.g. `zagros-dev`. Must equal `_scope.yaml`'s `scope:`.
    #[arg(long)]
    pub scope: String,
    /// The declaration DIRECTORY, e.g. `ops/warrant/membership/zagros-dev`
    /// (`_scope.yaml`, fragments, `_baseline.generated.yaml`). `--dir` is an
    /// alias.
    #[arg(long, alias = "dir")]
    pub file: PathBuf,
    /// Directory holding the goatnet's netbird_acl_taxonomy.yml and
    /// netbird_acl_matrix.yml, read to check the scope's prefix. Omitted:
    /// GOAT_ACL_DECLARATION_DIR, the active context, then the checkout.
    #[arg(long, value_name = "DIR")]
    pub acl_declaration: Option<PathBuf>,
    /// `report` changes nothing. `enforce` converges, and is refused when
    /// `_scope.yaml` says `converge: report`.
    #[arg(long, value_enum, default_value = "report")]
    pub mode: Mode,
    /// Refuse the whole run, changing nothing, if it would make more
    /// peer-group changes than this.
    #[arg(long, default_value_t = 10)]
    pub max_changes: usize,
    /// Print one stable JSON object instead of the table.
    #[arg(long)]
    pub json: bool,
    /// Write `goat_warrant_membership.prom` here (node_exporter textfile dir).
    #[arg(long)]
    pub textfile_dir: Option<PathBuf>,
    /// NetBird management URL (else $GOAT_NB_MGMT_URL).
    #[arg(long)]
    pub mgmt_url: Option<String>,
    /// Where `goat warrant pause` writes `pause-<scope>.json`. While a pause
    /// is in force the run is report-only, whatever `--mode` says.
    #[arg(long, default_value = DEFAULT_STATE_DIR)]
    pub state_dir: PathBuf,
}

// ---------------------------------------------------------------------------
// The declaration — a directory per scope (mesh-change-control.md §4.1)
// ---------------------------------------------------------------------------
//
//   ops/warrant/membership/<scope>/          (on a host /etc/goat/warrant/membership/<scope>/)
//     _scope.yaml                 version, scope, converge — required; the only
//                                 file allowed `scope:` / `converge:`
//     _baseline.generated.yaml    GENERATED per-person baseline (never hand-edited)
//     **/*.yaml                   fragments: `version: 1` + `entries: [...]`
//
// The merged view is every fragment's entries, one entry per peer across all
// fragments. Any other `_`-prefixed file is refused, as is the retired
// single-file `<scope>.yaml` layout.

/// The scope header file inside a scope directory.
pub const SCOPE_FILE: &str = "_scope.yaml";
/// The generated per-person baseline inside a scope directory.
pub const BASELINE_FILE: &str = "_baseline.generated.yaml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Converge {
    Report,
    Enforce,
}

// ---------------------------------------------------------------------------
// Tests — the pure planner, the gates, and the file edit.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) const P: &str = "ZAGROS-DEV";

    pub(super) fn decl(converge: &str, entries: &str) -> MembershipDecl {
        let text = format!("version: 1\nentries:{entries}\n");
        MembershipDecl {
            scope: "zagros-dev".into(),
            converge: if converge == "enforce" {
                Converge::Enforce
            } else {
                Converge::Report
            },
            entries: Some(parse_fragment(&text, "zagros-dev").unwrap()),
            people: BTreeMap::new(),
            sources: BTreeMap::new(),
        }
    }

    /// A key baseline.
    pub(super) fn key(g: &[&str]) -> Baseline {
        Baseline {
            source: BaselineSource::Key,
            groups: set(g),
        }
    }

    pub(super) fn peer(id: &str, name: &str, groups: &[&str]) -> LivePeer {
        LivePeer {
            id: id.into(),
            name: name.into(),
            groups: groups.iter().map(|g| g.to_string()).collect(),
        }
    }

    pub(super) fn set(g: &[&str]) -> BTreeSet<String> {
        g.iter().map(|s| s.to_string()).collect()
    }

    pub(super) fn live(names: &[&str]) -> BTreeMap<String, GroupState> {
        names
            .iter()
            .map(|n| (n.to_string(), GroupState { covered: true }))
            .collect()
    }

    pub(super) fn all_groups() -> BTreeMap<String, GroupState> {
        live(&[
            "ZAGROS-DEV-DEVELOPER",
            "ZAGROS-DEV-OBSERVER",
            "ZAGROS-DEV-P2P",
            "ZAGROS-DEV-QUARANTINED",
            "ZAGROS-DEV-EXTERNAL-INFRA",
        ])
    }

    pub(super) fn row<'a>(p: &'a Plan, name: &str) -> &'a Row {
        p.rows.iter().find(|r| r.peer == name).unwrap()
    }

    pub(super) fn quarantine_row(peer: &LivePeer) -> Row {
        Row {
            peer: peer.name.clone(),
            id: peer.id.clone(),
            current: peer.groups.clone(),
            desired: Some(vec!["ZAGROS-DEV-QUARANTINED".into()]),
            add: vec!["ZAGROS-DEV-QUARANTINED".into()],
            remove: peer.groups.clone(),
            status: Status::Drift,
            baseline_source: BaselineSource::Declared,
            unmanaged: Vec::new(),
            note: String::new(),
        }
    }

    pub(super) fn person_baseline(email: &str, groups: &[&str]) -> PersonBaseline {
        PersonBaseline {
            email_hash: email_hash(email),
            device: groups.iter().map(|g| g.to_string()).collect(),
            handset: vec![format!("{P}-OBSERVER")],
        }
    }

    pub(super) fn ory_index(email: &str, groups: &[&str]) -> OryPrivilegeIndex {
        OryPrivilegeIndex::one(email, groups)
    }

    #[test]
    fn doubled_handle_does_not_accept_different_multitoken_org() {
        let people = BTreeMap::from([(
            "user371x".to_string(),
            person_baseline("jonas@example.test", &["ZAGROS-DEVELOPER"]),
        )]);
        assert_eq!(
            declared_person_candidates(
                "peer-user371x-user371x-zagros-2026-06-16-x",
                "zagros",
                &people,
            )
            .len(),
            1
        );
        let p = peer(
            "p1",
            "peer-user371x-acme-corp-zagros-2026-06-16-x",
            &["ZAGROS-DEVELOPER"],
        );
        let idx = ory_index("jonas@example.test", &["DEVELOPER"]);
        let refusal = quarantine_refusal(
            &p,
            &set(&["ZAGROS-QUARANTINED"]),
            "zagros",
            "ZAGROS",
            &people,
            None,
            Ok(&idx),
        )
        .unwrap();
        assert!(refusal.contains("no unique declared person owns this person-shaped peer"));
        assert!(refusal.contains("Privilege cannot be ruled out"));
    }

    #[test]
    fn identity_path_evaluates_every_candidate_for_a_matching_live_peer() {
        let people = BTreeMap::from([
            (
                "maintainer".to_string(),
                person_baseline("maintainer@example.test", &["ZAGROS-DEV-PLATFORM-ADMIN"]),
            ),
            (
                "maintainer-smith".to_string(),
                person_baseline("target@example.test", &["ZAGROS-DEV-DEVELOPER"]),
            ),
        ]);
        let peers = vec![peer(
            "p1",
            "peer-maintainer-smith-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-DEVELOPER"],
        )];
        let mut idx = ory_index("target@example.test", &["DEVELOPER"]);
        idx.by_email_hash.insert(
            email_hash("maintainer@example.test"),
            vec![set(&["DEVELOPER"])],
        );

        let refusal = ory_identity_quarantine_refusal(
            "target@example.test",
            S,
            P,
            &people,
            &peers,
            &BTreeMap::new(),
            Ok(&idx),
        )
        .unwrap();
        assert!(refusal.contains("one possible owner is privileged"));
        assert!(!refusal.contains("sever the account"));
    }

    #[test]
    fn identity_path_defers_unique_privilege_until_peer_ambiguity_is_known() {
        let people = BTreeMap::from([
            (
                "maintainer".to_string(),
                person_baseline("maintainer@example.test", &["ZAGROS-DEV-DEVELOPER"]),
            ),
            (
                "maintainer-smith".to_string(),
                person_baseline("target@example.test", &["ZAGROS-DEV-PLATFORM-ADMIN"]),
            ),
        ]);
        let peers = vec![peer(
            "p1",
            "peer-maintainer-smith-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-DEVELOPER"],
        )];
        let mut idx = ory_index("target@example.test", &["DEVELOPER"]);
        idx.by_email_hash.insert(
            email_hash("maintainer@example.test"),
            vec![set(&["DEVELOPER"])],
        );

        let refusal = ory_identity_quarantine_refusal(
            "target@example.test",
            S,
            P,
            &people,
            &peers,
            &BTreeMap::new(),
            Ok(&idx),
        )
        .unwrap();
        assert!(refusal.contains("one possible owner is privileged"));
        assert!(!refusal.contains("sever the account"));
    }

    #[test]
    fn converger_allows_proven_ordinary_ambiguity_and_blocks_possible_admin() {
        let ordinary_peer = peer(
            "p1",
            "peer-maintainer-smith-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-DEVELOPER"],
        );
        let privileged_peer = peer(
            "p2",
            "peer-jane-doe-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-DEVELOPER"],
        );
        let people = BTreeMap::from([
            (
                "maintainer".to_string(),
                person_baseline("maintainer@example.test", &["ZAGROS-DEV-DEVELOPER"]),
            ),
            (
                "maintainer-smith".to_string(),
                person_baseline("maintainer-smith@example.test", &["ZAGROS-DEV-DEVELOPER"]),
            ),
            (
                "jane".to_string(),
                person_baseline("jane@example.test", &["ZAGROS-DEV-DEVELOPER"]),
            ),
            (
                "jane-doe".to_string(),
                person_baseline("jane-doe@example.test", &["ZAGROS-DEV-PLATFORM-ADMIN"]),
            ),
        ]);
        let mut idx = OryPrivilegeIndex::default();
        for email in [
            "maintainer@example.test",
            "maintainer-smith@example.test",
            "jane@example.test",
            "jane-doe@example.test",
        ] {
            idx.by_email_hash
                .insert(email_hash(email), vec![set(&["DEVELOPER"])]);
        }
        let mut plan = Plan {
            rows: vec![
                quarantine_row(&ordinary_peer),
                quarantine_row(&privileged_peer),
            ],
        };
        assert_eq!(
            guard_quarantine_plan(
                &mut plan,
                &[ordinary_peer, privileged_peer],
                S,
                P,
                &people,
                &BTreeMap::new(),
                Ok(&idx),
            ),
            1
        );
        assert_eq!(plan.rows[0].status, Status::Drift);
        assert_eq!(plan.rows[1].status, Status::Blocked);
        assert!(plan.rows[1]
            .note
            .contains("one possible owner is privileged"));
    }

    #[test]
    fn mode_ceiling_is_the_file() {
        assert_eq!(
            effective_mode(Mode::Report, Converge::Enforce).unwrap(),
            Mode::Report
        );
        assert_eq!(
            effective_mode(Mode::Enforce, Converge::Enforce).unwrap(),
            Mode::Enforce
        );
        assert_eq!(
            effective_mode(Mode::Report, Converge::Report).unwrap(),
            Mode::Report
        );
        assert_eq!(
            effective_mode(Mode::Enforce, Converge::Report)
                .unwrap_err()
                .code,
            EXIT_MODE_CEILING
        );
    }

    // -- the directory layout ------------------------------------------------

    /// A scope directory from (relative path, body) pairs.
    pub(super) fn scope_dir(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("zagros-dev");
        for (rel, body) in files {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        (t, dir)
    }

    pub(super) const SCOPE_REPORT: &str = "version: 1\nscope: zagros-dev\nconverge: report\n";

    pub(super) fn frag(peer: &str, body: &str) -> String {
        format!("version: 1\nentries:\n  - peer: {peer}\n{body}    owner: o\n    reason: r\n")
    }

    #[test]
    fn directory_merges_fragments_recursively() {
        let (_t, dir) = scope_dir(&[
            ("_scope.yaml", SCOPE_REPORT),
            ("holds.yaml", &frag("peer-x", "    hold: quarantine\n")),
            (
                "orgs/acme.yaml",
                &frag("peer-a", "    grant: [ZAGROS-DEV-P2P]\n"),
            ),
            ("people.yaml", "version: 1\nentries: []\n"),
            ("README.md", "not a fragment"),
            (".people.yaml.tmp.1", "garbage"),
            (
                "_baseline.generated.yaml",
                "version: 1\nscope: zagros-dev\nidentity_hashes:\n  alice: ff8d9819fc0e12bf0d24892e45987e249a28dce836a85cad60e28eaaa8c6d976\npeople:\n  alice:\n    device: [ZAGROS-DEV-DEVELOPER]\n    handset: [ZAGROS-DEV-OBSERVER]\n",
            ),
        ]);
        let d = load_decl(&dir, "zagros-dev").unwrap();
        assert_eq!(d.converge, Converge::Report);
        let peers: BTreeSet<&str> = d.entries().iter().map(|e| e.peer.as_str()).collect();
        assert_eq!(peers, BTreeSet::from(["peer-a", "peer-x"]));
        assert_eq!(d.sources["peer-a"], PathBuf::from("orgs/acme.yaml"));
        assert_eq!(d.sources["peer-x"], PathBuf::from("holds.yaml"));
        assert_eq!(d.people["alice"].handset, vec!["ZAGROS-DEV-OBSERVER"]);
        assert_eq!(
            d.people["alice"].email_hash,
            "ff8d9819fc0e12bf0d24892e45987e249a28dce836a85cad60e28eaaa8c6d976"
        );
    }

    #[test]
    fn pre_migration_baseline_remains_readable_and_has_no_identity_join() {
        let (_t, dir) = scope_dir(&[
            ("_scope.yaml", SCOPE_REPORT),
            (
                "_baseline.generated.yaml",
                "version: 1\nscope: zagros-dev\npeople:\n  alice:\n    device: [ZAGROS-DEV-DEVELOPER]\n",
            ),
        ]);
        let d = load_decl(&dir, "zagros-dev").unwrap();
        assert!(d.people["alice"].email_hash.is_empty());
    }

    // -- baselines -----------------------------------------------------------

    pub(super) fn people() -> BTreeMap<String, PersonBaseline> {
        BTreeMap::from([
            (
                "alice".to_string(),
                PersonBaseline {
                    email_hash: email_hash("alice@example.test"),
                    device: vec!["ZAGROS-DEV-DEVELOPER".into()],
                    handset: vec!["ZAGROS-DEV-OBSERVER".into()],
                },
            ),
            (
                "alice-smith".to_string(),
                PersonBaseline {
                    email_hash: email_hash("alice.smith@example.test"),
                    device: vec!["ZAGROS-DEV-P2P".into()],
                    handset: vec![],
                },
            ),
        ])
    }

    pub(super) fn join(name: Option<&str>, groups: Option<&[&str]>) -> KeyJoin {
        KeyJoin {
            key_name: name.map(str::to_string),
            groups: groups.map(set),
        }
    }

    pub(super) const S: &str = "zagros-dev";

    #[test]
    fn plan_rows_carry_the_baseline_source() {
        let mut d = decl("report", " []");
        d.people = people();
        let peers = vec![
            peer(
                "a",
                "peer-alice-zagros-dev-2026-09-01-laptop",
                &["ZAGROS-DEV-DEVELOPER"],
            ),
            peer(
                "b",
                "peer-bob-zagros-dev-2026-09-01-mac",
                &["ZAGROS-DEV-OBSERVER"],
            ),
            peer(
                "c",
                "peer-carol-zagros-dev-2026-09-01-mac",
                &["ZAGROS-DEV-OBSERVER"],
            ),
        ];
        let joins = BTreeMap::from([
            (
                "a".to_string(),
                join(Some("ka"), Some(&["ZAGROS-DEV-OBSERVER"])),
            ),
            (
                "b".to_string(),
                join(Some("kb"), Some(&["ZAGROS-DEV-OBSERVER"])),
            ),
        ]);
        let base = resolve_baselines("zagros-dev", &d.people, &peers, &joins);
        let plan = plan_membership(&d, P, &[], &peers, &base, &all_groups()).unwrap();
        let a = row(&plan, "peer-alice-zagros-dev-2026-09-01-laptop");
        assert_eq!(a.baseline_source, BaselineSource::Declared);
        assert_eq!(a.status, Status::Match);
        assert_eq!(
            row(&plan, "peer-bob-zagros-dev-2026-09-01-mac").baseline_source,
            BaselineSource::Key
        );
        let c = row(&plan, "peer-carol-zagros-dev-2026-09-01-mac");
        assert_eq!(
            (c.baseline_source, c.status),
            (BaselineSource::None, Status::Unknown)
        );
        assert_eq!(plan.baseline_declared(), 1);
        let v = serde_json::to_value(a).unwrap();
        assert_eq!(v["baseline_source"], "declared");
    }

    // -- writers ---------------------------------------------------------------

    #[test]
    fn write_entry_creates_the_target_then_merges_and_keeps_comments() {
        let (_t, dir) = scope_dir(&[(
            "_scope.yaml",
            "# header comment\nversion: 1\nscope: zagros-dev\nconverge: report\n",
        )]);
        let e1 = MembershipEntry::with_form(
            "peer-a",
            EntryForm::GrantAbsent {
                grant: set(&["ZAGROS-DEV-P2P"]),
                absent: BTreeSet::new(),
            },
            "alice",
            "dev clique: \"reason 1\"",
            Some("2026-12-01".into()),
        );
        let (_, f1) = write_entry(&dir, "zagros-dev", PEOPLE_FILE, e1).unwrap();
        assert_eq!(f1, dir.join(PEOPLE_FILE));
        let e2 = MembershipEntry::with_form(
            "peer-b",
            EntryForm::Hold,
            "user369x",
            "flood",
            Some("2026-09-30".into()),
        );
        let (_, f2) = write_entry(&dir, "zagros-dev", HOLDS_FILE, e2.clone()).unwrap();
        assert_eq!(f2, dir.join(HOLDS_FILE));
        let e3 = MembershipEntry::with_form(
            "peer-a",
            EntryForm::GrantAbsent {
                grant: BTreeSet::new(),
                absent: set(&["ZAGROS-DEV-OBSERVER"]),
            },
            "alice",
            "second",
            None,
        );
        let (merged, f3) = write_entry(&dir, "zagros-dev", PEOPLE_FILE, e3).unwrap();
        assert_eq!(f3, dir.join(PEOPLE_FILE));
        assert_eq!(
            merged.grant.as_deref(),
            Some(&["ZAGROS-DEV-P2P".to_string()][..])
        );
        assert_eq!(
            merged.absent.as_deref(),
            Some(&["ZAGROS-DEV-OBSERVER".to_string()][..])
        );
        assert_eq!(merged.expires.as_deref(), Some("2026-12-01"));

        let text = std::fs::read_to_string(dir.join(PEOPLE_FILE)).unwrap();
        assert!(text.starts_with("version: 1\n"));
        let d = load_decl(&dir, "zagros-dev").unwrap();
        assert_eq!(d.entries().len(), 2);
        assert_eq!(
            d.entries().iter().find(|e| e.peer == "peer-a"),
            Some(&merged)
        );
        assert_eq!(d.entries().iter().find(|e| e.peer == "peer-b"), Some(&e2));
        // _scope.yaml untouched.
        assert!(std::fs::read_to_string(dir.join("_scope.yaml"))
            .unwrap()
            .starts_with("# header comment\n"));
    }

    // -- pause ------------------------------------------------------------

    pub(super) fn t(s: &str) -> chrono::DateTime<chrono::Utc> {
        parse_utc(s).unwrap()
    }

    pub(super) fn pause_json(scope: &str, until: &str) -> String {
        serde_json::to_string(&PauseRecord {
            scope: scope.into(),
            until: until.into(),
            reason: "emergency quarantine of peer-x".into(),
            actor: "maintainer".into(),
            created: "2026-09-23T10:00:00Z".into(),
        })
        .unwrap()
    }

    #[test]
    fn active_pause_runs_as_report() {
        let now = t("2026-09-23T10:30:00Z");
        let st = pause_state(
            Some(&pause_json("zagros-dev", "2026-09-23T11:00:00Z")),
            "zagros-dev",
            now,
        );
        assert!(matches!(st, PauseState::Active(ref p) if p.actor == "maintainer"));
        assert_eq!(mode_under_pause(Mode::Enforce, &st), Mode::Report);
        assert_eq!(mode_under_pause(Mode::Report, &st), Mode::Report);
    }
}
