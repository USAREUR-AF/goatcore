//! The membership plan: live peers and groups against the declaration.

use super::*;

// ---------------------------------------------------------------------------
// The plan — pure
// ---------------------------------------------------------------------------

/// A peer as the planner sees it: id, exact name, every group name it holds.
#[derive(Debug, Clone, Default)]
pub struct LivePeer {
    pub id: String,
    pub name: String,
    pub groups: Vec<String>,
}

impl From<&NbPeer> for LivePeer {
    fn from(p: &NbPeer) -> Self {
        LivePeer {
            id: p.id.clone(),
            name: p.name.clone(),
            groups: p.groups.iter().map(|g| g.name.clone()).collect(),
        }
    }
}

/// Live state of a group the plan may add into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupState {
    /// Referenced by at least one enabled rule of an enabled policy.
    pub covered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Match,
    Drift,
    /// Drift the converger will not apply: an add into a group that does not
    /// exist or that no enabled policy covers.
    Blocked,
    /// No baseline (declared or key) and no exact/hold entry — never changed.
    Unknown,
    /// An entry names a peer that does not exist.
    MissingPeer,
}

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub peer: String,
    pub id: String,
    /// Managed groups held now.
    pub current: Vec<String>,
    /// Managed groups the peer should hold; null when unknown.
    pub desired: Option<Vec<String>>,
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub status: Status,
    /// Where the peer's baseline came from: `declared` (the person's row in
    /// `_baseline.generated.yaml`), `key` (the minting setup key's
    /// auto_groups), or `none`.
    pub baseline_source: BaselineSource,
    /// Groups held that this scope does not manage (`All`, other prefixes).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unmanaged: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub rows: Vec<Row>,
}

impl Plan {
    fn count(&self, s: Status) -> usize {
        self.rows.iter().filter(|r| r.status == s).count()
    }
    pub fn matched(&self) -> usize {
        self.count(Status::Match)
    }
    /// Peers not holding what they should: applicable drift plus blocked.
    pub fn drift(&self) -> usize {
        self.count(Status::Drift) + self.count(Status::Blocked)
    }
    pub fn blocked(&self) -> usize {
        self.count(Status::Blocked)
    }
    pub fn unknown(&self) -> usize {
        self.count(Status::Unknown)
    }
    pub fn missing_peer(&self) -> usize {
        self.count(Status::MissingPeer)
    }
    /// Peers whose baseline came from `_baseline.generated.yaml`.
    pub fn baseline_declared(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.baseline_source == BaselineSource::Declared)
            .count()
    }
    pub fn peers_total(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.status != Status::MissingPeer)
            .count()
    }
    /// Peer-group add + remove operations the converger would make.
    pub fn changes_planned(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.status == Status::Drift)
            .map(|r| r.add.len() + r.remove.len())
            .sum()
    }
}

/// Is `name` a group this scope manages? It must carry `<prefix>-`, and must
/// not belong to another taxonomy scope whose prefix is LONGER and starts with
/// ours: on a server hosting `zagros` and `zagros-dev`, scope `zagros` must not
/// treat `ZAGROS-DEV-OBSERVER` as its own.
pub fn is_managed(name: &str, prefix: &str, excluded_prefixes: &[String]) -> bool {
    name.starts_with(&format!("{prefix}-"))
        && !excluded_prefixes
            .iter()
            .any(|x| name.starts_with(&format!("{x}-")))
}

/// Compute the plan (§4.2). `baselines` maps a peer id to its resolved
/// baseline ([`resolve_baselines`]); a peer absent from it has none.
pub fn plan_membership(
    decl: &MembershipDecl,
    prefix: &str,
    excluded_prefixes: &[String],
    peers: &[LivePeer],
    baselines: &BTreeMap<String, Baseline>,
    live_groups: &BTreeMap<String, GroupState>,
) -> anyhow::Result<Plan> {
    let managed = |g: &str| is_managed(g, prefix, excluded_prefixes);
    let by_peer: BTreeMap<&str, &MembershipEntry> = decl
        .entries()
        .iter()
        .map(|e| (e.peer.as_str(), e))
        .collect();
    let quarantined = format!("{prefix}-QUARANTINED");

    let mut names = BTreeMap::new();
    for peer in peers {
        names
            .entry(peer.name.as_str())
            .and_modify(|id| *id = None)
            .or_insert(Some(peer.id.as_str()));
    }
    let mut blocked_names = BTreeSet::new();
    let mut blocked_ids = BTreeSet::new();
    for entry in decl.entries() {
        if let Some(id) = entry.peer_id.as_deref() {
            if names.get(entry.peer.as_str()).copied().flatten() != Some(id) {
                blocked_names.insert(entry.peer.as_str());
                blocked_ids.insert(id);
            }
        }
    }

    let mut rows = Vec::new();
    for p in peers {
        let current: BTreeSet<String> = p.groups.iter().filter(|g| managed(g)).cloned().collect();
        let unmanaged: Vec<String> = p.groups.iter().filter(|g| !managed(g)).cloned().collect();
        let entry = by_peer.get(p.name.as_str()).copied();
        let form = entry.map(|e| e.form()).transpose()?;
        let source = baselines
            .get(&p.id)
            .map(|b| b.source)
            .unwrap_or(BaselineSource::None);
        let baseline = baselines.get(&p.id).map(|b| {
            b.groups
                .iter()
                .filter(|g| managed(g))
                .cloned()
                .collect::<BTreeSet<_>>()
        });

        let desired: Option<BTreeSet<String>> = match (&form, baseline) {
            (Some(EntryForm::Hold), _) => Some(BTreeSet::from([quarantined.clone()])),
            (Some(EntryForm::Exact(x)), _) => Some(x.clone()),
            (Some(EntryForm::GrantAbsent { grant, absent }), Some(b)) => Some(
                b.union(grant)
                    .filter(|g| !absent.contains(*g))
                    .cloned()
                    .collect(),
            ),
            (None, Some(b)) => Some(b),
            (_, None) => None,
        };

        let mut row = Row {
            peer: p.name.clone(),
            id: p.id.clone(),
            current: current.iter().cloned().collect(),
            desired: None,
            add: Vec::new(),
            remove: Vec::new(),
            status: Status::Unknown,
            baseline_source: source,
            unmanaged,
            note: String::new(),
        };
        // An independently declared hold or a change that only removes
        // current access can proceed on a uniquely identified peer even
        // when a stale entry elsewhere points to the same ID.
        let containment = match &form {
            Some(EntryForm::Hold) => managed(&quarantined),
            Some(EntryForm::Exact(groups)) if !groups.is_empty() => groups.iter().all(|group| {
                managed(group)
                    && (group == &quarantined || crate::cmd::members::is_probation_group(group))
            }),
            _ => false,
        };
        let removes_only = desired
            .as_ref()
            .is_some_and(|groups| groups.is_subset(&current));
        let safe_independent_change = (containment || removes_only)
            && names.get(p.name.as_str()).copied().flatten() == Some(p.id.as_str());
        if blocked_names.contains(p.name.as_str())
            || (blocked_ids.contains(p.id.as_str()) && !safe_independent_change)
        {
            row.status = Status::Blocked;
            row.note = "refused: declared peer name and ID do not identify one live peer".into();
            rows.push(row);
            continue;
        }
        let Some(desired) = desired else {
            row.note = if entry.is_some() {
                "grant/absent needs a baseline; none found (not in the declared baseline, no \
                 minting key) — use exact or hold"
                    .into()
            } else {
                "no baseline: not in the declared baseline, and no minting key (key deleted, \
                 or interactive login)"
                    .into()
            };
            rows.push(row);
            continue;
        };
        row.add = desired.difference(&current).cloned().collect();
        row.remove = current.difference(&desired).cloned().collect();
        row.desired = Some(desired.into_iter().collect());
        row.status = if row.add.is_empty() && row.remove.is_empty() {
            Status::Match
        } else {
            Status::Drift
        };
        if row.status == Status::Drift {
            let bad: Vec<String> = row
                .add
                .iter()
                .filter_map(|g| match live_groups.get(g) {
                    None => Some(format!("{g} does not exist")),
                    Some(s) if !s.covered => Some(format!("{g} is covered by no enabled policy")),
                    _ => None,
                })
                .collect();
            if !bad.is_empty() {
                row.status = Status::Blocked;
                row.note = format!("refused (coverage gate): {}", bad.join("; "));
            }
        }
        rows.push(row);
    }

    for e in decl.entries() {
        if !names.contains_key(e.peer.as_str()) {
            rows.push(Row {
                peer: e.peer.clone(),
                id: String::new(),
                current: Vec::new(),
                desired: None,
                add: Vec::new(),
                remove: Vec::new(),
                status: Status::MissingPeer,
                baseline_source: BaselineSource::None,
                unmanaged: Vec::new(),
                note: "entry names a peer that does not exist".into(),
            });
        }
    }
    Ok(Plan { rows })
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn runtime_convergence_marks_privileged_quarantine_drift_blocked() {
        let privileged = peer(
            "p1",
            "peer-alice-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-DEVELOPER"],
        );
        let ordinary = peer("p2", "machine-sensor", &["ZAGROS-DEV-SENSOR"]);
        let people = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        )]);
        let baselines = BTreeMap::from([
            ("p1".to_string(), key(&["ZAGROS-DEV-DEVELOPER"])),
            ("p2".to_string(), key(&["ZAGROS-DEV-SENSOR"])),
        ]);
        let mut plan = Plan {
            rows: vec![
                Row {
                    peer: privileged.name.clone(),
                    id: privileged.id.clone(),
                    current: vec!["ZAGROS-DEV-DEVELOPER".into()],
                    desired: Some(vec!["ZAGROS-DEV-QUARANTINED".into()]),
                    add: vec!["ZAGROS-DEV-QUARANTINED".into()],
                    remove: vec!["ZAGROS-DEV-DEVELOPER".into()],
                    status: Status::Drift,
                    baseline_source: BaselineSource::Declared,
                    unmanaged: Vec::new(),
                    note: String::new(),
                },
                Row {
                    peer: ordinary.name.clone(),
                    id: ordinary.id.clone(),
                    current: vec!["ZAGROS-DEV-SENSOR".into()],
                    desired: Some(vec!["ZAGROS-DEV-QUARANTINED".into()]),
                    add: vec!["ZAGROS-DEV-QUARANTINED".into()],
                    remove: vec!["ZAGROS-DEV-SENSOR".into()],
                    status: Status::Drift,
                    baseline_source: BaselineSource::Key,
                    unmanaged: Vec::new(),
                    note: String::new(),
                },
            ],
        };
        let idx = ory_index("alice@example.test", &["PLATFORM-ADMIN"]);
        assert_eq!(
            guard_quarantine_plan(
                &mut plan,
                &[privileged, ordinary],
                S,
                P,
                &people,
                &baselines,
                Ok(&idx),
            ),
            1
        );
        assert_eq!(plan.rows[0].status, Status::Blocked);
        assert!(plan.rows[0].note.contains("Nothing was changed"));
        assert_eq!(plan.rows[1].status, Status::Drift);
        assert_eq!(plan.changes_planned(), 2);
        assert_eq!(
            applicable_rows(&plan)
                .map(|row| row.add.len() + row.remove.len())
                .sum::<usize>(),
            2
        );
        assert!(privilege_exit(Mode::Report, 1).is_none());
        let refusal = privilege_exit(Mode::Enforce, 1).unwrap();
        assert_eq!(refusal.code, EXIT_PRIVILEGED_QUARANTINE);
        assert!(refusal.msg.contains("other rows converged normally"));
    }

    #[test]
    fn converger_handles_doubled_legacy_owner() {
        let ordinary_peer = peer(
            "p1",
            "peer-user371x-user371x-zagros-dev-2026-06-16-JL-2.local",
            &["ZAGROS-DEV-DEVELOPER"],
        );
        let privileged_peer = peer(
            "p2",
            "peer-contributora-contributora-zagros-dev-2026-06-14-mac.local",
            &["ZAGROS-DEV-DEVELOPER"],
        );
        let people = BTreeMap::from([
            (
                "user371x".to_string(),
                person_baseline("jonas@example.test", &["ZAGROS-DEV-DEVELOPER"]),
            ),
            (
                "contributora".to_string(),
                person_baseline("user8x@example.test", &["ZAGROS-DEV-PLATFORM-ADMIN"]),
            ),
        ]);
        let mut idx = ory_index("jonas@example.test", &["DEVELOPER"]);
        idx.by_email_hash
            .insert(email_hash("user8x@example.test"), vec![set(&["DEVELOPER"])]);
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
        assert!(plan.rows[1].note.contains("sever the account"));
        assert!(!plan.rows[1].note.contains("Privilege cannot be ruled out"));
    }

    #[test]
    fn baseline_with_no_entry_is_the_desired_set() {
        let d = decl("report", " []");
        let peers = vec![
            peer("a", "peer-a", &["All", "ZAGROS-DEV-DEVELOPER"]),
            peer(
                "b",
                "peer-b",
                &["All", "ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-P2P"],
            ),
        ];
        let base = BTreeMap::from([
            ("a".to_string(), key(&["ZAGROS-DEV-DEVELOPER"])),
            ("b".to_string(), key(&["ZAGROS-DEV-DEVELOPER"])),
        ]);
        let plan = plan_membership(&d, P, &[], &peers, &base, &all_groups()).unwrap();
        assert_eq!(row(&plan, "peer-a").status, Status::Match);
        let b = row(&plan, "peer-b");
        assert_eq!(b.status, Status::Drift);
        assert_eq!(b.remove, vec!["ZAGROS-DEV-P2P"]);
        assert!(b.add.is_empty());
        assert_eq!(plan.changes_planned(), 1);
    }

    #[test]
    fn grant_and_absent_edit_the_baseline() {
        let d = decl(
            "enforce",
            "\n  - peer: peer-a\n    grant: [ZAGROS-DEV-P2P]\n    absent: [ZAGROS-DEV-OBSERVER]\n    owner: a\n    reason: x",
        );
        let peers = vec![peer(
            "a",
            "peer-a",
            &["All", "ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-OBSERVER"],
        )];
        let base = BTreeMap::from([(
            "a".to_string(),
            key(&["ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-OBSERVER"]),
        )]);
        let plan = plan_membership(&d, P, &[], &peers, &base, &all_groups()).unwrap();
        let a = row(&plan, "peer-a");
        assert_eq!(a.add, vec!["ZAGROS-DEV-P2P"]);
        assert_eq!(a.remove, vec!["ZAGROS-DEV-OBSERVER"]);
        assert_eq!(
            a.desired.as_deref().unwrap(),
            ["ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-P2P"]
        );
    }

    #[test]
    fn exact_replaces_the_baseline_even_when_unknown() {
        let d = decl(
            "enforce",
            "\n  - peer: vendor-registry-01\n    exact: [ZAGROS-DEV-EXTERNAL-INFRA]\n    owner: user369x\n    reason: x\n    expires: 2026-12-31",
        );
        let peers = vec![peer(
            "v",
            "vendor-registry-01",
            &["All", "ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-EXTERNAL-INFRA"],
        )];
        let plan = plan_membership(&d, P, &[], &peers, &BTreeMap::new(), &all_groups()).unwrap();
        let v = row(&plan, "vendor-registry-01");
        assert_eq!(v.status, Status::Drift);
        assert_eq!(v.remove, vec!["ZAGROS-DEV-DEVELOPER"]);
        assert!(v.add.is_empty());
    }

    #[test]
    fn hold_is_quarantined_alone() {
        let d = decl(
            "enforce",
            "\n  - peer: peer-x\n    hold: quarantine\n    owner: user369x\n    reason: flood\n    expires: 2026-09-30",
        );
        let peers = vec![peer(
            "x",
            "peer-x",
            &["All", "ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-P2P", "mesh-dns"],
        )];
        let base = BTreeMap::from([("x".to_string(), key(&["ZAGROS-DEV-DEVELOPER"]))]);
        let plan = plan_membership(&d, P, &[], &peers, &base, &all_groups()).unwrap();
        let x = row(&plan, "peer-x");
        assert_eq!(x.add, vec!["ZAGROS-DEV-QUARANTINED"]);
        assert_eq!(x.remove, vec!["ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-P2P"]);
        // Unmanaged groups are reported, never in add/remove.
        assert_eq!(x.unmanaged, vec!["All", "mesh-dns"]);
    }

    #[test]
    fn unknown_baseline_is_never_changed() {
        let d = decl(
            "enforce",
            "\n  - peer: peer-g\n    grant: [ZAGROS-DEV-P2P]\n    owner: g\n    reason: x",
        );
        let peers = vec![
            peer("u", "peer-u", &["All", "ZAGROS-DEV-DEVELOPER"]),
            peer("g", "peer-g", &["All", "ZAGROS-DEV-DEVELOPER"]),
        ];
        let plan = plan_membership(&d, P, &[], &peers, &BTreeMap::new(), &all_groups()).unwrap();
        for name in ["peer-u", "peer-g"] {
            let r = row(&plan, name);
            assert_eq!(r.status, Status::Unknown, "{name}");
            assert!(r.add.is_empty() && r.remove.is_empty());
            assert!(r.desired.is_none());
        }
        assert_eq!(plan.changes_planned(), 0);
        assert_eq!(plan.unknown(), 2);
    }

    #[test]
    fn other_prefixes_and_all_are_untouched() {
        let d = decl("enforce", " []");
        // Scope `zagros` on a server that also hosts `zagros-dev`: ZAGROS-DEV-* is not ours.
        let peers = vec![peer(
            "a",
            "peer-a",
            &[
                "All",
                "mesh-dns",
                "EX-SVN-OBSERVER",
                "ZAGROS-DEVELOPER",
                "ZAGROS-DEV-OBSERVER",
            ],
        )];
        let base = BTreeMap::from([("a".to_string(), key(&["ZAGROS-DEVELOPER"]))]);
        let d_zagros = MembershipDecl {
            scope: "zagros".into(),
            ..d
        };
        let plan = plan_membership(
            &d_zagros,
            "ZAGROS",
            &["ZAGROS-DEV".to_string()],
            &peers,
            &base,
            &live(&["ZAGROS-DEVELOPER"]),
        )
        .unwrap();
        let a = row(&plan, "peer-a");
        assert_eq!(a.status, Status::Match);
        assert_eq!(a.current, vec!["ZAGROS-DEVELOPER"]);
        assert!(a.unmanaged.contains(&"ZAGROS-DEV-OBSERVER".to_string()));
        assert!(a.unmanaged.contains(&"All".to_string()));
    }

    #[test]
    fn entry_for_a_missing_peer_is_reported() {
        let d = decl(
            "report",
            "\n  - peer: ghost\n    grant: [ZAGROS-DEV-P2P]\n    owner: g\n    reason: x",
        );
        let plan = plan_membership(&d, P, &[], &[], &BTreeMap::new(), &all_groups()).unwrap();
        assert_eq!(plan.missing_peer(), 1);
        assert_eq!(plan.peers_total(), 0);
        assert_eq!(row(&plan, "ghost").status, Status::MissingPeer);
    }

    #[test]
    fn coverage_gate_blocks_an_add_into_an_uncovered_or_absent_group() {
        let d = decl(
            "enforce",
            "\n  - peer: peer-a\n    grant: [ZAGROS-DEV-P2P]\n    owner: a\n    reason: x",
        );
        let peers = vec![peer("a", "peer-a", &["ZAGROS-DEV-DEVELOPER"])];
        let base = BTreeMap::from([("a".to_string(), key(&["ZAGROS-DEV-DEVELOPER"]))]);
        let mut groups = all_groups();
        groups.insert("ZAGROS-DEV-P2P".into(), GroupState { covered: false });
        let plan = plan_membership(&d, P, &[], &peers, &base, &groups).unwrap();
        assert_eq!(row(&plan, "peer-a").status, Status::Blocked);
        assert_eq!(plan.changes_planned(), 0);
        assert_eq!(plan.drift(), 1);
        groups.remove("ZAGROS-DEV-P2P");
        let plan = plan_membership(&d, P, &[], &peers, &base, &groups).unwrap();
        assert!(row(&plan, "peer-a").note.contains("does not exist"));
    }

    #[test]
    fn peer_bound_entry_requires_a_unique_live_name_and_matching_id() {
        let declaration = decl(
            "enforce",
            "\n  - peer: laptop\n    peer_id: \"peer-a\"\n    exact: [ZAGROS-DEV-OBSERVER]\n    owner: operator\n    reason: test",
        );
        let selected = peer("peer-a", "laptop", &["ZAGROS-DEV-DEVELOPER"]);
        let replacement = peer("peer-b", "laptop", &["ZAGROS-DEV-DEVELOPER"]);
        let renamed = peer("peer-a", "renamed", &["ZAGROS-DEV-DEVELOPER"]);
        let unrelated = peer("peer-c", "unrelated", &["ZAGROS-DEV-OBSERVER"]);
        let baselines = BTreeMap::from([
            ("peer-a".to_string(), key(&["ZAGROS-DEV-OBSERVER"])),
            ("peer-b".to_string(), key(&["ZAGROS-DEV-OBSERVER"])),
            ("peer-c".to_string(), key(&["ZAGROS-DEV-DEVELOPER"])),
        ]);
        let groups = all_groups();
        let plan = |peers: &[LivePeer]| {
            plan_membership(&declaration, P, &[], peers, &baselines, &groups).unwrap()
        };
        assert_eq!(plan(std::slice::from_ref(&selected)).changes_planned(), 2);
        for mut peers in [
            vec![replacement.clone()],
            vec![selected, replacement.clone()],
            vec![renamed, replacement],
        ] {
            let blocked = peers.len();
            peers.push(unrelated.clone());
            let result = plan(&peers);
            assert_eq!(result.blocked(), blocked);
            assert_eq!(result.changes_planned(), 2);
            assert!(result.rows[..blocked]
                .iter()
                .all(|row| row.desired.is_none()));
        }
    }
    #[test]
    fn stale_binding_preserves_an_independently_declared_hold() {
        for hold in [
            "hold: quarantine",
            "exact: [ZAGROS-DEV-PROBATION-DEVELOPER]",
        ] {
            let declaration = decl(
                "enforce",
                &format!("\n  - peer: old-name\n    peer_id: peer-a\n    exact: [ZAGROS-DEV-OBSERVER]\n    owner: operator\n    reason: move\n  - peer: current-name\n    {hold}\n    owner: operator\n    reason: hold"),
            );
            let peers = [
                peer("peer-a", "current-name", &["ZAGROS-DEV-DEVELOPER"]),
                peer("peer-b", "old-name", &["ZAGROS-DEV-DEVELOPER"]),
            ];
            let mut groups = all_groups();
            groups.insert(
                "ZAGROS-DEV-PROBATION-DEVELOPER".into(),
                GroupState { covered: true },
            );
            let plan =
                plan_membership(&declaration, P, &[], &peers, &BTreeMap::new(), &groups).unwrap();
            assert_eq!(row(&plan, "old-name").status, Status::Blocked);
            let independently_held = row(&plan, "current-name");
            assert_eq!(independently_held.status, Status::Drift);
            assert_eq!(independently_held.remove, ["ZAGROS-DEV-DEVELOPER"]);
        }
    }
    #[test]
    fn stale_binding_allows_baseline_removals_after_a_rename() {
        let declaration = decl(
            "enforce",
            "\n  - peer: old-name\n    peer_id: peer-a\n    exact: [ZAGROS-DEV-DEVELOPER]\n    owner: operator\n    reason: move",
        );
        let peers = [
            peer(
                "peer-a",
                "current-name",
                &["ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-OBSERVER"],
            ),
            peer("peer-b", "old-name", &["ZAGROS-DEV-DEVELOPER"]),
        ];
        let groups = all_groups();
        let baseline = BTreeMap::from([("peer-a".into(), key(&["ZAGROS-DEV-OBSERVER"]))]);
        let plan = plan_membership(&declaration, P, &[], &peers, &baseline, &groups).unwrap();
        let renamed = row(&plan, "current-name");
        assert_eq!(renamed.status, Status::Drift);
        assert_eq!(renamed.remove, ["ZAGROS-DEV-DEVELOPER"]);
        assert!(renamed.add.is_empty());
        assert_eq!(row(&plan, "old-name").status, Status::Blocked);

        let baseline = BTreeMap::from([("peer-a".into(), key(&["ZAGROS-DEV-P2P"]))]);
        let plan = plan_membership(&declaration, P, &[], &peers, &baseline, &groups).unwrap();
        assert_eq!(row(&plan, "current-name").status, Status::Blocked);
    }

    #[test]
    fn stale_binding_allows_only_effective_removals_under_an_independent_name() {
        let declaration = decl(
            "enforce",
            "\n  - peer: old-name\n    peer_id: peer-a\n    exact: [ZAGROS-DEV-DEVELOPER]\n    owner: operator\n    reason: move\n  - peer: current-name\n    absent: [ZAGROS-DEV-DEVELOPER]\n    owner: operator\n    reason: remove",
        );
        let peers = [
            peer(
                "peer-a",
                "current-name",
                &["ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-OBSERVER"],
            ),
            peer("peer-b", "old-name", &["ZAGROS-DEV-DEVELOPER"]),
        ];
        let baseline = |groups: &[&str]| BTreeMap::from([("peer-a".into(), key(groups))]);
        let groups = all_groups();
        let result = plan_membership(
            &declaration,
            P,
            &[],
            &peers,
            &baseline(&["ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-OBSERVER"]),
            &groups,
        )
        .unwrap();
        assert_eq!(row(&result, "old-name").status, Status::Blocked);
        let removed = row(&result, "current-name");
        assert_eq!(removed.status, Status::Drift);
        assert_eq!(removed.remove, ["ZAGROS-DEV-DEVELOPER"]);
        assert!(removed.add.is_empty());

        let with_addition = plan_membership(
            &declaration,
            P,
            &[],
            &peers,
            &baseline(&["ZAGROS-DEV-P2P"]),
            &groups,
        )
        .unwrap();
        assert_eq!(row(&with_addition, "current-name").status, Status::Blocked);
    }
}
