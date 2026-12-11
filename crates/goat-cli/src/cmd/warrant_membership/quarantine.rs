//! The quarantine refusals that guard a plan touching privileged people.

use super::*;

fn platform_admin_group(prefix: &str) -> String {
    format!("{prefix}-PLATFORM-ADMIN")
}

fn has_ory_admin(groups: &BTreeSet<String>) -> bool {
    groups
        .iter()
        .any(|g| matches!(g.as_str(), "PLATFORM-ADMIN" | "IAM-ADMIN" | "ADMINS"))
}

fn security_transition(
    current: &BTreeSet<String>,
    desired: &BTreeSet<String>,
    prefix: &str,
) -> bool {
    let quarantine = format!("{prefix}-QUARANTINED");
    current.contains(&quarantine) != desired.contains(&quarantine)
}

fn severance_refusal(reason: &str) -> String {
    format!(
        "REFUSED security-quarantine transition: {reason}. Privileged accounts do not use the \
         reversible quarantine workflow; sever the account and rotate its credentials under ADR \
         1091. Nothing was changed"
    )
}

pub(crate) fn unproven_owner_refusal(reason: &str) -> String {
    format!(
        "REFUSED security-quarantine transition: {reason}. Privilege cannot be ruled out, so the \
         reversible quarantine is refused. Fix the owner join (run from a repo checkout with the \
         goatnet's operator manifests, regenerate missing baseline data, or resolve conflicting \
         manifests or handle names) and retry; if the account is privileged, use ADR 1091 \
         severance and credential rotation instead. Nothing was changed"
    )
}

fn candidate_privilege_facts(
    person: &PersonBaseline,
    prefix: &str,
    ory: Result<&OryPrivilegeIndex, &str>,
) -> (bool, Option<&'static str>) {
    let declared_privileged = person
        .device
        .iter()
        .chain(person.handset.iter())
        .any(|g| g == &platform_admin_group(prefix));
    if person.email_hash == AMBIGUOUS_EMAIL_HASH {
        return (
            declared_privileged,
            Some(
                "the generated baseline and local operator manifest disagree about an owner; the join is ambiguous",
            ),
        );
    }
    if person.email_hash.is_empty() {
        return (
            declared_privileged,
            Some("a declared possible owner has no deployable Ory identity join"),
        );
    }
    let Ok(groups) = ory.and_then(|idx| {
        idx.groups_for(&person.email_hash)
            .map_err(|_| "the live Ory owner lookup was unavailable or ambiguous")
    }) else {
        return (
            declared_privileged,
            Some("the live Ory owner lookup was unavailable or ambiguous"),
        );
    };
    (declared_privileged || has_ory_admin(groups), None)
}

#[derive(Default)]
struct CandidateProof {
    ambiguous: bool,
    privileged: bool,
    unproven: Option<&'static str>,
}

impl CandidateProof {
    fn include(
        &mut self,
        candidates: &[(&str, &PersonBaseline)],
        prefix: &str,
        ory: Result<&OryPrivilegeIndex, &str>,
        mesh_privileged: bool,
    ) {
        self.ambiguous |= candidates.len() > 1;
        self.privileged |= mesh_privileged;
        for (_, person) in candidates {
            let (candidate_privileged, candidate_unproven) =
                candidate_privilege_facts(person, prefix, ory);
            self.privileged |= candidate_privileged;
            if self.unproven.is_none() {
                self.unproven = candidate_unproven;
            }
        }
    }

    fn refusal(self) -> Option<String> {
        if self.ambiguous && self.privileged {
            return Some(unproven_owner_refusal(
                "the person-to-peer ownership join is ambiguous and one possible owner is privileged",
            ));
        }
        if let Some(reason) = self.unproven {
            return Some(unproven_owner_refusal(reason));
        }
        self.privileged
            .then(|| severance_refusal("the subject is a privileged person"))
    }
}

fn candidate_set_quarantine_refusal(
    candidates: &[(&str, &PersonBaseline)],
    prefix: &str,
    ory: Result<&OryPrivilegeIndex, &str>,
    mesh_privileged: bool,
) -> Option<String> {
    let mut proof = CandidateProof::default();
    proof.include(candidates, prefix, ory, mesh_privileged);
    proof.refusal()
}

/// Evaluate a directly selected Ory identity even when no mesh mover exists.
/// This closes the partial-convergence case where the mesh is already at the
/// requested side of quarantine but the identity plane is not.
pub(crate) fn ory_identity_quarantine_refusal(
    email: &str,
    scope: &str,
    prefix: &str,
    people: &BTreeMap<String, PersonBaseline>,
    peers: &[LivePeer],
    baselines: &BTreeMap<String, Baseline>,
    ory: Result<&OryPrivilegeIndex, &str>,
) -> Option<String> {
    let hash = email_hash(email);
    let owners: Vec<(&str, &PersonBaseline)> = people
        .iter()
        .filter(|(_, person)| person.email_hash == hash)
        .map(|(handle, person)| (handle.as_str(), person))
        .collect();
    if owners.is_empty() {
        return Some(unproven_owner_refusal(
            "the person-to-peer ownership join was unavailable",
        ));
    }
    let mut proof = CandidateProof::default();
    proof.include(&owners, prefix, ory, false);
    let owner_handles: BTreeSet<&str> = owners.iter().map(|(handle, _)| *handle).collect();
    for peer in peers {
        let candidates = declared_person_candidates(&peer.name, scope, people);
        if candidates
            .iter()
            .any(|(candidate, _)| owner_handles.contains(candidate))
        {
            let mesh_privileged = peer
                .groups
                .iter()
                .any(|g| g == &platform_admin_group(prefix))
                || baselines
                    .get(&peer.id)
                    .map(|baseline| baseline.groups.contains(&platform_admin_group(prefix)))
                    .unwrap_or(false);
            proof.include(&candidates, prefix, ory, mesh_privileged);
        }
    }
    proof.refusal()
}

/// Return the reason a quarantine entry/exit must be refused. `None` means the
/// transition is allowed. Dormancy-only PROBATION transitions never enter this
/// function's policy path and remain releasable for administrators.
pub(crate) fn quarantine_refusal(
    peer: &LivePeer,
    desired: &BTreeSet<String>,
    scope: &str,
    prefix: &str,
    people: &BTreeMap<String, PersonBaseline>,
    resolved_baseline: Option<&Baseline>,
    ory: Result<&OryPrivilegeIndex, &str>,
) -> Option<String> {
    quarantine_refusal_with_owner_reason(
        peer,
        desired,
        scope,
        prefix,
        OwnerJoin {
            people,
            missing_reason: None,
        },
        resolved_baseline,
        ory,
    )
}

pub(crate) struct OwnerJoin<'a> {
    pub people: &'a BTreeMap<String, PersonBaseline>,
    pub missing_reason: Option<&'a str>,
}

pub(crate) fn quarantine_refusal_with_owner_reason(
    peer: &LivePeer,
    desired: &BTreeSet<String>,
    scope: &str,
    prefix: &str,
    owner_join: OwnerJoin<'_>,
    resolved_baseline: Option<&Baseline>,
    ory: Result<&OryPrivilegeIndex, &str>,
) -> Option<String> {
    let current: BTreeSet<String> = peer.groups.iter().cloned().collect();
    if !security_transition(&current, desired, prefix) {
        return None;
    }

    let mesh_privileged = current.contains(&platform_admin_group(prefix))
        || resolved_baseline
            .map(|b| b.groups.contains(&platform_admin_group(prefix)))
            .unwrap_or(false);
    let candidates = declared_person_candidates(&peer.name, scope, owner_join.people);
    if !candidates.is_empty() {
        return candidate_set_quarantine_refusal(&candidates, prefix, ory, mesh_privileged);
    }

    // `peer-…` is the person-device namespace. If no declared owner matches,
    // treating it as a machine would turn a missing roster into permission.
    if panoscope_core::peername::rest(&peer.name).is_some() {
        return Some(unproven_owner_refusal(owner_join.missing_reason.unwrap_or(
            "no unique declared person owns this person-shaped peer",
        )));
    }
    if mesh_privileged {
        return Some(severance_refusal(
            "the machine or system holds a PLATFORM-ADMIN mesh baseline",
        ));
    }
    None
}

pub(super) fn guard_quarantine_plan(
    plan: &mut Plan,
    peers: &[LivePeer],
    scope: &str,
    prefix: &str,
    people: &BTreeMap<String, PersonBaseline>,
    baselines: &BTreeMap<String, Baseline>,
    ory: Result<&OryPrivilegeIndex, &str>,
) -> usize {
    let quarantine = format!("{prefix}-QUARANTINED");
    let mut blocked = 0usize;
    for row in &mut plan.rows {
        let Some(desired) = row
            .desired
            .as_ref()
            .map(|v| v.iter().cloned().collect::<BTreeSet<_>>())
        else {
            continue;
        };
        if row.current.contains(&quarantine) == desired.contains(&quarantine) {
            continue;
        }
        let Some(peer) = peers.iter().find(|p| p.id == row.id) else {
            continue;
        };
        if let Some(reason) = quarantine_refusal(
            peer,
            &desired,
            scope,
            prefix,
            people,
            baselines.get(&peer.id),
            ory,
        ) {
            row.status = Status::Blocked;
            row.note = reason;
            blocked += 1;
        }
    }
    blocked
}

pub(super) fn privilege_exit(mode: Mode, blocked: usize) -> Option<WarrantExit> {
    (mode == Mode::Enforce && blocked > 0).then(|| WarrantExit {
        code: EXIT_PRIVILEGED_QUARANTINE,
        msg: format!(
            "refused: {blocked} security-quarantine transition(s) were refused by the \
             privileged-account gate; other rows converged normally"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn direct_ory_quarantine_checks_identity_when_mesh_has_no_mover() {
        let people = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        )]);
        let peers = vec![peer(
            "p1",
            "peer-alice-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-QUARANTINED"],
        )];
        let idx = ory_index("alice@example.test", &["IAM-ADMIN"]);
        assert!(ory_identity_quarantine_refusal(
            "alice@example.test",
            S,
            P,
            &people,
            &peers,
            &BTreeMap::new(),
            Ok(&idx),
        )
        .unwrap()
        .contains("privileged person"));
    }

    #[test]
    fn direct_ory_quarantine_checks_live_and_declared_mesh_privilege() {
        let people = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &["ZAGROS-DEV-PLATFORM-ADMIN"]),
        )]);
        let idx = ory_index("alice@example.test", &["DEVELOPER"]);
        assert!(ory_identity_quarantine_refusal(
            "alice@example.test",
            S,
            P,
            &people,
            &[],
            &BTreeMap::new(),
            Ok(&idx),
        )
        .is_some());

        let ordinary_people = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        )]);
        let peers = vec![peer(
            "p1",
            "peer-alice-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-PLATFORM-ADMIN"],
        )];
        assert!(ory_identity_quarantine_refusal(
            "alice@example.test",
            S,
            P,
            &ordinary_people,
            &peers,
            &BTreeMap::new(),
            Ok(&idx),
        )
        .is_some());
    }

    #[test]
    fn every_ory_admin_alias_refuses_security_quarantine() {
        let name = "peer-alice-zagros-dev-2026-09-01-laptop";
        let p = peer("p1", name, &["ZAGROS-DEV-DEVELOPER"]);
        let people = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        )]);
        let desired = set(&["ZAGROS-DEV-QUARANTINED"]);
        for role in ["PLATFORM-ADMIN", "IAM-ADMIN", "ADMINS"] {
            let idx = ory_index("alice@example.test", &[role]);
            let got = quarantine_refusal(&p, &desired, S, P, &people, None, Ok(&idx));
            assert!(got.unwrap().contains("privileged person"), "role {role}");
        }

        let quarantined = peer("p1", name, &["ZAGROS-DEV-QUARANTINED"]);
        let restore = set(&["ZAGROS-DEV-DEVELOPER"]);
        let idx = ory_index("alice@example.test", &["IAM-ADMIN"]);
        assert!(
            quarantine_refusal(&quarantined, &restore, S, P, &people, None, Ok(&idx),)
                .unwrap()
                .contains("privileged person")
        );
    }

    #[test]
    fn mesh_or_declared_platform_admin_refuses_quarantine() {
        let name = "peer-alice-zagros-dev-2026-09-01-laptop";
        let desired = set(&["ZAGROS-DEV-QUARANTINED"]);
        let idx = ory_index("alice@example.test", &["DEVELOPER"]);
        let people = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        )]);
        let live_admin = peer("p1", name, &["ZAGROS-DEV-PLATFORM-ADMIN"]);
        assert!(quarantine_refusal(&live_admin, &desired, S, P, &people, None, Ok(&idx)).is_some());

        let ordinary = peer("p1", name, &["ZAGROS-DEV-DEVELOPER"]);
        let declared_admin = key(&["ZAGROS-DEV-PLATFORM-ADMIN"]);
        assert!(quarantine_refusal(
            &ordinary,
            &desired,
            S,
            P,
            &people,
            Some(&declared_admin),
            Ok(&idx),
        )
        .is_some());
    }

    #[test]
    fn owner_lookup_unavailable_fails_closed_but_proven_ambiguity_is_allowed() {
        let name = "peer-maintainer-smith-zagros-dev-2026-09-01-laptop";
        let p = peer("p1", name, &["ZAGROS-DEV-DEVELOPER"]);
        let desired = set(&["ZAGROS-DEV-QUARANTINED"]);
        let one = BTreeMap::from([(
            "maintainer-smith".to_string(),
            person_baseline("owner@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        )]);
        let unavailable =
            quarantine_refusal(&p, &desired, S, P, &one, None, Err("lookup unavailable")).unwrap();
        assert!(unavailable.contains("unavailable"));
        assert!(unavailable.contains("Privilege cannot be ruled out"));
        assert!(!unavailable.contains("sever the account"));

        let mut two = one;
        two.insert(
            "maintainer".into(),
            person_baseline("other@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        );
        let mut idx = ory_index("owner@example.test", &["DEVELOPER"]);
        idx.by_email_hash
            .insert(email_hash("other@example.test"), vec![set(&["DEVELOPER"])]);
        assert!(quarantine_refusal(&p, &desired, S, P, &two, None, Ok(&idx)).is_none());

        let outside_checkout = quarantine_refusal_with_owner_reason(
            &p,
            &desired,
            S,
            P,
            OwnerJoin {
                people: &BTreeMap::new(),
                missing_reason: Some(
                    "no owner join is available because the command is not running from a repo checkout",
                ),
            },
            None,
            Err("not queried"),
        )
        .unwrap();
        assert!(outside_checkout.contains("not running from a repo checkout"));
        assert!(!outside_checkout.contains("sever the account"));
    }

    #[test]
    fn identity_shared_hash_allows_ordinary_owners_and_blocks_possible_admin() {
        let ordinary = BTreeMap::from([
            (
                "first".to_string(),
                person_baseline("shared@example.test", &["ZAGROS-DEV-DEVELOPER"]),
            ),
            (
                "second".to_string(),
                person_baseline("shared@example.test", &["ZAGROS-DEV-DEVELOPER"]),
            ),
        ]);
        let idx = ory_index("shared@example.test", &["DEVELOPER"]);
        assert!(ory_identity_quarantine_refusal(
            "shared@example.test",
            S,
            P,
            &ordinary,
            &[],
            &BTreeMap::new(),
            Ok(&idx),
        )
        .is_none());

        let mut with_admin = ordinary;
        with_admin.get_mut("second").unwrap().device = vec!["ZAGROS-DEV-PLATFORM-ADMIN".into()];
        let refusal = ory_identity_quarantine_refusal(
            "shared@example.test",
            S,
            P,
            &with_admin,
            &[],
            &BTreeMap::new(),
            Ok(&idx),
        )
        .unwrap();
        assert!(refusal.contains("one possible owner is privileged"));
        assert!(!refusal.contains("sever the account"));

        let refusal = ory_identity_quarantine_refusal(
            "shared@example.test",
            S,
            P,
            &with_admin,
            &[],
            &BTreeMap::new(),
            Err("lookup unavailable"),
        )
        .unwrap();
        assert!(refusal.contains("one possible owner is privileged"));
    }

    #[test]
    fn non_privileged_person_and_machine_keep_quarantine_workflow() {
        let desired = set(&["ZAGROS-DEV-QUARANTINED"]);
        let people = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        )]);
        let idx = ory_index("alice@example.test", &["DEVELOPER"]);
        let person = peer(
            "p1",
            "peer-alice-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-DEVELOPER"],
        );
        assert!(quarantine_refusal(&person, &desired, S, P, &people, None, Ok(&idx)).is_none());

        let machine = peer("m1", "machine-sensor-1", &["ZAGROS-DEV-SENSOR"]);
        assert!(quarantine_refusal(
            &machine,
            &desired,
            S,
            P,
            &people,
            Some(&key(&["ZAGROS-DEV-SENSOR"])),
            Err("not queried"),
        )
        .is_none());
    }

    #[test]
    fn manifest_only_person_uses_live_ory_privilege() {
        let people = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &[]),
        )]);
        let person = peer(
            "p1",
            "peer-alice-zagros-prod-2026-09-01-laptop",
            &["ZAGROS-PROD-DEVELOPER"],
        );
        let desired = set(&["ZAGROS-PROD-QUARANTINED"]);
        assert!(quarantine_refusal(
            &person,
            &desired,
            "zagros-prod",
            "ZAGROS-PROD",
            &people,
            None,
            Ok(&ory_index("alice@example.test", &["DEVELOPER"])),
        )
        .is_none());
        let privileged = quarantine_refusal(
            &person,
            &desired,
            "zagros-prod",
            "ZAGROS-PROD",
            &people,
            None,
            Ok(&ory_index("alice@example.test", &["IAM-ADMIN"])),
        )
        .unwrap();
        assert!(privileged.contains("sever the account"));
    }

    #[test]
    fn privileged_dormancy_release_is_not_a_security_transition() {
        let people = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &["ZAGROS-DEV-PLATFORM-ADMIN"]),
        )]);
        let p = peer(
            "p1",
            "peer-alice-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-PROBATION-PLATFORM-ADMIN"],
        );
        let desired = set(&["ZAGROS-DEV-PLATFORM-ADMIN"]);
        assert!(quarantine_refusal(
            &p,
            &desired,
            S,
            P,
            &people,
            Some(&key(&["ZAGROS-DEV-PLATFORM-ADMIN"])),
            Err("Ory is irrelevant to dormancy release"),
        )
        .is_none());
    }
}
