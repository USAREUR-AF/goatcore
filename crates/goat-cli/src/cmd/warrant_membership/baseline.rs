//! The baseline a plan is judged against, the effective mode and the change cap.

use super::*;

/// Where a peer's baseline came from (§4.2 as amended: declared first, then
/// the minting key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BaselineSource {
    /// The person's `device` or `handset` list in `_baseline.generated.yaml`.
    Declared,
    /// The auto_groups of the setup key that minted the peer.
    Key,
    /// Neither: the peer is unknown unless an `exact` or `hold` entry names it.
    None,
}

/// A peer's resolved baseline: the group names it starts from, before its
/// entry (if any) is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Baseline {
    pub source: BaselineSource,
    pub groups: BTreeSet<String>,
}

/// One peer's baseline: (1) a person peer whose handle is in the declared
/// baseline (anchored on `scope`, see [`declared_handle`]) gets that
/// person's `handset` list when it is a handset, else their `device` list;
/// (2) otherwise its minting key's auto_groups; (3) otherwise none.
pub fn resolve_baseline(
    peer_name: &str,
    scope: &str,
    people: &BTreeMap<String, PersonBaseline>,
    join: Option<&KeyJoin>,
) -> Option<Baseline> {
    if let Some(h) = declared_handle(peer_name, scope, people) {
        let p = &people[h];
        let list = if is_handset(peer_name, join) {
            &p.handset
        } else {
            &p.device
        };
        return Some(Baseline {
            source: BaselineSource::Declared,
            groups: list.iter().cloned().collect(),
        });
    }
    join.and_then(|j| j.groups.clone()).map(|groups| Baseline {
        source: BaselineSource::Key,
        groups,
    })
}

/// Peer id → resolved baseline, for every peer that has one.
pub fn resolve_baselines(
    scope: &str,
    people: &BTreeMap<String, PersonBaseline>,
    peers: &[LivePeer],
    joins: &BTreeMap<String, KeyJoin>,
) -> BTreeMap<String, Baseline> {
    peers
        .iter()
        .filter_map(|p| {
            resolve_baseline(&p.name, scope, people, joins.get(&p.id)).map(|b| (p.id.clone(), b))
        })
        .collect()
}

/// The mode a run actually uses, or the refusal when the CLI asks for more
/// than the file allows.
pub fn effective_mode(requested: Mode, ceiling: Converge) -> Result<Mode, WarrantExit> {
    match (requested, ceiling) {
        (Mode::Enforce, Converge::Report) => Err(WarrantExit {
            code: EXIT_MODE_CEILING,
            msg: "refused: --mode enforce on a declaration that says `converge: report`. \
                  The file is the ceiling — the CLI can lower enforce to report, never raise it. \
                  Change `converge:` in a reviewed PR first."
                .into(),
        }),
        (m, _) => Ok(m),
    }
}

/// The `--max-changes` gate.
pub fn check_max_changes(planned: usize, max: usize) -> Result<(), WarrantExit> {
    if planned > max {
        Err(WarrantExit {
            code: EXIT_MAX_CHANGES,
            msg: format!(
                "refused: this run would make {planned} peer-group changes, over --max-changes \
                 {max}. Nothing was changed. Read the report (--mode report) — a broken \
                 declaration or an empty activity log looks exactly like this. If the changes are \
                 intended, re-run once with a higher --max-changes."
            ),
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn max_changes_refuses_over_the_limit() {
        assert!(check_max_changes(10, 10).is_ok());
        let e = check_max_changes(11, 10).unwrap_err();
        assert_eq!(e.code, EXIT_MAX_CHANGES);
        assert!(e.msg.contains("Nothing was changed"));
    }

    #[test]
    fn declared_baseline_wins_over_the_key() {
        let p = people();
        let kj = join(
            Some("peer-alice-zagros-dev"),
            Some(&["ZAGROS-DEV-OBSERVER"]),
        );
        let b =
            resolve_baseline("peer-alice-zagros-dev-2026-09-01-laptop", S, &p, Some(&kj)).unwrap();
        assert_eq!(b.source, BaselineSource::Declared);
        assert_eq!(b.groups, set(&["ZAGROS-DEV-DEVELOPER"]));
        // Longest handle wins: alice-smith is not alice.
        let b =
            resolve_baseline("peer-alice-smith-zagros-dev-2026-09-01-mac", S, &p, None).unwrap();
        assert_eq!(b.groups, set(&["ZAGROS-DEV-P2P"]));
    }

    #[test]
    fn handset_takes_the_handset_list() {
        let p = people();
        // By the minting key's name.
        let kj = join(Some("peer-alice-zagros-dev-handset"), None);
        let b =
            resolve_baseline("peer-alice-zagros-dev-2026-09-01-iPhone", S, &p, Some(&kj)).unwrap();
        assert_eq!(
            (b.source, b.groups),
            (BaselineSource::Declared, set(&["ZAGROS-DEV-OBSERVER"]))
        );
        // By the peer's own name.
        let b = resolve_baseline(
            "peer-alice-handset-zagros-dev-2026-09-01-iPhone",
            S,
            &p,
            None,
        )
        .unwrap();
        assert_eq!(b.groups, set(&["ZAGROS-DEV-OBSERVER"]));
        // A declared person with an empty handset list: declared, empty.
        let b = resolve_baseline(
            "peer-alice-smith-zagros-dev-2026-09-01-iPhone",
            S,
            &p,
            Some(&kj),
        );
        assert_eq!(
            b,
            Some(Baseline {
                source: BaselineSource::Declared,
                groups: BTreeSet::new()
            })
        );
    }

    #[test]
    fn key_then_none_when_not_declared() {
        let p = people();
        let kj = join(Some("k"), Some(&["ZAGROS-DEV-OBSERVER"]));
        // Not a person peer name at all.
        let b = resolve_baseline("vendor-registry-01", S, &p, Some(&kj)).unwrap();
        assert_eq!(b.source, BaselineSource::Key);
        // A person peer whose handle is not declared.
        let b = resolve_baseline("peer-bob-zagros-dev-2026-09-01-mac", S, &p, Some(&kj)).unwrap();
        assert_eq!(b.source, BaselineSource::Key);
        // No key groups (deleted key: only a name survived) → none.
        let gone = join(Some("peer-bob-zagros-dev"), None);
        assert!(
            resolve_baseline("peer-bob-zagros-dev-2026-09-01-mac", S, &p, Some(&gone)).is_none()
        );
        assert!(resolve_baseline("peer-bob-zagros-dev-2026-09-01-mac", S, &p, None).is_none());
    }

    #[test]
    fn wrong_scope_in_the_name_falls_back_to_the_key() {
        let p = people();
        let kj = join(Some("k"), Some(&["ZAGROS-DEV-OBSERVER"]));
        // Minted for one scope, converged on another.
        assert_eq!(
            declared_handle("peer-alice-zagros-2026-09-01-mac", S, &p),
            None
        );
        let b = resolve_baseline("peer-alice-zagros-2026-09-01-mac", S, &p, Some(&kj)).unwrap();
        assert_eq!(b.source, BaselineSource::Key);
        assert!(resolve_baseline("peer-alice-zagros-2026-09-01-mac", S, &p, None).is_none());
        // The same name on its own scope is declared.
        let b = resolve_baseline("peer-alice-zagros-2026-09-01-mac", "zagros", &p, None).unwrap();
        assert_eq!(b.source, BaselineSource::Declared);
    }
}
