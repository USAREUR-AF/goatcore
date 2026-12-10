//! Who the people are: operator manifests and the privileges Ory records.

use super::*;

/// One person's declared baseline in `_baseline.generated.yaml`: the full
/// managed group names a device peer and a handset peer of theirs should hold.
/// `email_hash` is populated from the top-level compatibility map after decode;
/// keeping it out of the person row lets the previous strict reader accept the
/// new file during a rolling upgrade.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonBaseline {
    /// SHA-256 of the person's lower-cased login email. This is the same
    /// privacy-preserving join key as the sanitized roster. It lets the
    /// deployed converger join a peer owner to the live Ory identity without
    /// placing an email address in the declaration.
    #[serde(skip)]
    pub email_hash: String,
    #[serde(default)]
    pub device: Vec<String>,
    #[serde(default)]
    pub handset: Vec<String>,
}

pub(super) const AMBIGUOUS_EMAIL_HASH: &str = "ambiguous-baseline-manifest-owner";

#[derive(Debug, Default, Deserialize)]
struct OperatorManifest {
    #[serde(default)]
    identity: OperatorManifestIdentity,
}

#[derive(Debug, Default, Deserialize)]
struct OperatorManifestIdentity {
    #[serde(default)]
    handle: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    status: String,
}

/// Load active person-owner joins from local, gitignored operator manifests.
/// These entries prove ownership only and never provide a group baseline;
/// group intent remains solely in the generated baseline or setup key.
pub(crate) fn people_from_manifests(
    dir: &Path,
) -> anyhow::Result<BTreeMap<String, PersonBaseline>> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| anyhow::anyhow!("read operator manifest directory {}: {e}", dir.display()))?;
    let mut paths = entries
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    let mut people = BTreeMap::new();
    for path in paths {
        if path.extension().and_then(|v| v.to_str()) != Some("yml") {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| anyhow::anyhow!("read operator manifest {}: {e}", path.display()))?;
        let manifest: OperatorManifest = serde_yaml::from_str(&text)
            .map_err(|e| anyhow::anyhow!("parse operator manifest {}: {e}", path.display()))?;
        if manifest.identity.status != "active" {
            continue;
        }
        let handle = manifest.identity.handle.trim();
        if handle.is_empty() {
            anyhow::bail!(
                "active operator manifest {} has no identity.handle",
                path.display()
            );
        }
        let email = manifest.identity.email.trim();
        if email.is_empty() {
            anyhow::bail!(
                "active operator manifest {} has no identity.email",
                path.display()
            );
        }
        if people
            .insert(
                handle.to_string(),
                PersonBaseline {
                    email_hash: email_hash(email),
                    device: Vec::new(),
                    handset: Vec::new(),
                },
            )
            .is_some()
        {
            anyhow::bail!(
                "active operator manifest {} duplicates identity.handle `{handle}`",
                path.display()
            );
        }
    }
    Ok(people)
}

/// The generated baseline owns group intent. Local manifests are ownership
/// joins only and never group baselines: they fill handles absent from the
/// generated file, while a disagreement about an existing owner is made
/// explicitly ambiguous so the quarantine guard fails closed.
pub(crate) fn merge_people(
    mut baseline: BTreeMap<String, PersonBaseline>,
    manifests: BTreeMap<String, PersonBaseline>,
) -> BTreeMap<String, PersonBaseline> {
    for (handle, manifest) in manifests {
        match baseline.get_mut(&handle) {
            Some(person)
                if !person.email_hash.is_empty() && person.email_hash != manifest.email_hash =>
            {
                person.email_hash = AMBIGUOUS_EMAIL_HASH.to_string();
            }
            Some(_) => {}
            None => {
                baseline.insert(handle, manifest);
            }
        }
    }
    baseline
}

/// Live Ory privilege indexed by the privacy-preserving email hash carried in
/// the generated baseline. More than one row for a hash is kept deliberately:
/// a duplicate identity is ambiguous and must fail closed.
#[derive(Debug, Clone, Default)]
pub(crate) struct OryPrivilegeIndex {
    pub(super) by_email_hash: BTreeMap<String, Vec<BTreeSet<String>>>,
}

impl OryPrivilegeIndex {
    pub(crate) fn groups_for(&self, email_hash: &str) -> anyhow::Result<&BTreeSet<String>> {
        match self.by_email_hash.get(email_hash).map(Vec::as_slice) {
            Some([groups]) => Ok(groups),
            Some(rows) => anyhow::bail!(
                "the owner join matched {} Ory identities; ownership is ambiguous",
                rows.len()
            ),
            None => anyhow::bail!("the owner join matched no live Ory identity"),
        }
    }

    #[cfg(test)]
    pub(crate) fn one(email: &str, groups: &[&str]) -> Self {
        Self {
            by_email_hash: BTreeMap::from([(
                email_hash(email),
                vec![groups.iter().map(|g| (*g).to_string()).collect()],
            )]),
        }
    }
}

#[derive(Default, Deserialize)]
struct OryIdentityTraits {
    email: Option<String>,
}

#[derive(Default, Deserialize)]
struct OryIdentityMetadata {
    groups: Option<Vec<String>>,
}

/// Deliberately narrow Kratos projection. Recovery addresses and credential
/// metadata are discarded by serde during decoding and never enter the model.
#[derive(Deserialize)]
struct OryIdentityProjection {
    #[serde(default)]
    traits: OryIdentityTraits,
    #[serde(default)]
    metadata_public: Option<OryIdentityMetadata>,
}

pub(crate) fn email_hash(email: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(email.trim().to_lowercase().as_bytes())
    )
}

fn absorb_ory_page(index: &mut OryPrivilegeIndex, body: &str) -> anyhow::Result<usize> {
    let identities: Vec<OryIdentityProjection> = serde_json::from_str(body)
        .map_err(|e| anyhow::anyhow!("decode Ory identity lookup: {e}"))?;
    let count = identities.len();
    for identity in identities {
        let Some(email) = identity
            .traits
            .email
            .as_deref()
            .filter(|v| !v.trim().is_empty())
        else {
            continue;
        };
        // Login groups come only from admin-managed metadata_public; traits are
        // self-editable through the settings flow and are never read as groups
        // (GHSA-9v3v). An identity without metadata_public.groups holds none.
        let groups = identity
            .metadata_public
            .and_then(|m| m.groups)
            .unwrap_or_default()
            .into_iter()
            .collect();
        index
            .by_email_hash
            .entry(email_hash(email))
            .or_default()
            .push(groups);
    }
    Ok(count)
}

/// Read every Ory identity once and retain only the email hash and login-group
/// set needed by the quarantine gate. Raw identity data never reaches output.
pub(crate) async fn read_ory_privileges(
    cfg: &crate::cmd::admin::OryEnvConfig,
) -> anyhow::Result<OryPrivilegeIndex> {
    const PAGE_SIZE: usize = 250;
    const SAFETY_CAP: usize = 5000;
    let mut out = OryPrivilegeIndex::default();
    let mut total = 0usize;
    for page in 0.. {
        let query = format!(
            "curl -sS --max-time 60 -w '\\n%{{http_code}}' \
             '{}/admin/identities?page={page}&per_page={PAGE_SIZE}'",
            cfg.kratos_admin_url
        );
        let (code, body) = crate::cmd::admin::run_ssh_curl(cfg, &query, None).await?;
        if code != 200 {
            anyhow::bail!("Ory identity lookup page {page} returned HTTP {code}");
        }
        let count = absorb_ory_page(&mut out, &body)?;
        total += count;
        if count < PAGE_SIZE {
            return Ok(out);
        }
        if total >= SAFETY_CAP {
            anyhow::bail!(
                "Ory identity lookup reached its {SAFETY_CAP}-row safety limit; completeness \
                 cannot be proved"
            );
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn local_manifests_supply_only_active_owner_joins() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("alice.yml"),
            "identity:\n  handle: alice\n  email: Alice@Example.Test\n  status: active\nnetbird:\n  auto_groups: [DEVELOPER]\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("inactive.yml"),
            "identity:\n  handle: inactive\n  email: inactive@example.test\n  status: inactive\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("revoked.yml"),
            "identity:\n  handle: revoked\n  email: revoked@example.test\n  status: revoked\n",
        )
        .unwrap();
        let people = people_from_manifests(dir.path()).unwrap();
        assert_eq!(people.len(), 1);
        let alice = &people["alice"];
        assert_eq!(alice.email_hash, email_hash("alice@example.test"));
        assert!(alice.device.is_empty() && alice.handset.is_empty());
    }

    #[test]
    fn local_manifest_missing_email_or_malformed_yaml_is_refused() {
        let missing = tempfile::tempdir().unwrap();
        std::fs::write(
            missing.path().join("alice.yml"),
            "identity:\n  handle: alice\n  status: active\n",
        )
        .unwrap();
        assert!(people_from_manifests(missing.path())
            .unwrap_err()
            .to_string()
            .contains("no identity.email"));

        let malformed = tempfile::tempdir().unwrap();
        std::fs::write(malformed.path().join("alice.yml"), "identity: [not: valid").unwrap();
        assert!(people_from_manifests(malformed.path())
            .unwrap_err()
            .to_string()
            .contains("parse operator manifest"));
    }

    #[test]
    fn generated_baseline_wins_and_conflicting_manifest_join_is_ambiguous() {
        let baseline = BTreeMap::from([(
            "alice".to_string(),
            person_baseline("alice@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        )]);
        let same = merge_people(
            baseline.clone(),
            BTreeMap::from([
                (
                    "alice".to_string(),
                    PersonBaseline {
                        email_hash: email_hash("alice@example.test"),
                        ..Default::default()
                    },
                ),
                (
                    "bob".to_string(),
                    PersonBaseline {
                        email_hash: email_hash("bob@example.test"),
                        ..Default::default()
                    },
                ),
            ]),
        );
        assert_eq!(same["alice"].device, vec!["ZAGROS-DEV-DEVELOPER"]);
        assert!(same["bob"].device.is_empty() && same["bob"].handset.is_empty());

        let conflicted = merge_people(
            baseline,
            BTreeMap::from([(
                "alice".to_string(),
                PersonBaseline {
                    email_hash: email_hash("other@example.test"),
                    ..Default::default()
                },
            )]),
        );
        let peer = peer(
            "p1",
            "peer-alice-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-DEVELOPER"],
        );
        let refusal = quarantine_refusal(
            &peer,
            &set(&["ZAGROS-DEV-QUARANTINED"]),
            S,
            P,
            &conflicted,
            None,
            Ok(&ory_index("alice@example.test", &["DEVELOPER"])),
        )
        .unwrap();
        assert!(refusal.contains("join is ambiguous"));
    }

    #[test]
    fn malformed_ory_groups_fail_closed() {
        let mut index = OryPrivilegeIndex::default();
        assert!(absorb_ory_page(
            &mut index,
            r#"[{"traits":{"email":"alice@example.test"},"metadata_public":{"groups":"PLATFORM-ADMIN"}}]"#,
        )
        .is_err());
        assert!(absorb_ory_page(
            &mut index,
            r#"[{"traits":{"email":"alice@example.test"},"metadata_public":{"groups":["DEVELOPER",7]}}]"#,
        )
        .is_err());
    }

    #[test]
    fn ory_projection_discards_sensitive_fields_and_indexes_each_page() {
        let mut index = OryPrivilegeIndex::default();
        let body = r#"[
          {
            "traits":{"email":"Alice@Example.Test","groups":["ADMINS"]},
            "metadata_public":{"groups":["PLATFORM-ADMIN"]},
            "credentials":{"totp":{"config":{"secret":"must-not-survive"}}},
            "recovery_addresses":[{"value":"alice@example.test"}]
          }
        ]"#;
        assert_eq!(absorb_ory_page(&mut index, body).unwrap(), 1);
        assert_eq!(
            index.groups_for(&email_hash("alice@example.test")).unwrap(),
            &set(&["PLATFORM-ADMIN"])
        );
    }

    #[test]
    fn ory_projection_ignores_self_edited_trait_groups() {
        let mut index = OryPrivilegeIndex::default();
        let body = r#"[
          {"traits":{"email":"nometa@example.test","groups":["PLATFORM-ADMIN"]}},
          {"traits":{"email":"nogroups@example.test","groups":["IAM-ADMIN"]},
           "metadata_public":{"external_subjects":[]}}
        ]"#;
        assert_eq!(absorb_ory_page(&mut index, body).unwrap(), 2);
        assert!(index
            .groups_for(&email_hash("nometa@example.test"))
            .unwrap()
            .is_empty());
        assert!(index
            .groups_for(&email_hash("nogroups@example.test"))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn doubled_handle_owner_allows_ordinary_quarantine() {
        let p = peer(
            "p1",
            "peer-user371x-user371x-zagros-2026-06-16-JL-2.local",
            &["ZAGROS-DEVELOPER"],
        );
        let people = BTreeMap::from([(
            "user371x".to_string(),
            PersonBaseline {
                email_hash: email_hash("jonas@example.test"),
                device: vec!["ZAGROS-DEVELOPER".into()],
                handset: vec!["ZAGROS-OBSERVER".into()],
            },
        )]);
        let idx = ory_index("jonas@example.test", &["DEVELOPER"]);
        assert!(quarantine_refusal(
            &p,
            &set(&["ZAGROS-QUARANTINED"]),
            "zagros",
            "ZAGROS",
            &people,
            None,
            Ok(&idx),
        )
        .is_none());
    }

    #[test]
    fn doubled_handle_owner_refuses_privileged_quarantine() {
        let p = peer(
            "p1",
            "peer-user371x-user371x-zagros-2026-06-16-JL-2.local",
            &["ZAGROS-DEVELOPER"],
        );
        let desired = set(&["ZAGROS-QUARANTINED"]);
        for role in ["PLATFORM-ADMIN", "IAM-ADMIN", "ADMINS"] {
            let people = BTreeMap::from([(
                "user371x".to_string(),
                PersonBaseline {
                    email_hash: email_hash("jonas@example.test"),
                    device: vec!["ZAGROS-DEVELOPER".into()],
                    handset: vec!["ZAGROS-OBSERVER".into()],
                },
            )]);
            let idx = ory_index("jonas@example.test", &[role]);
            let refusal =
                quarantine_refusal(&p, &desired, "zagros", "ZAGROS", &people, None, Ok(&idx))
                    .unwrap();
            assert!(refusal.contains("sever the account"), "role {role}");
            assert!(
                !refusal.contains("Privilege cannot be ruled out"),
                "role {role}"
            );
        }

        let people = BTreeMap::from([(
            "user371x".to_string(),
            PersonBaseline {
                email_hash: email_hash("jonas@example.test"),
                device: vec!["ZAGROS-PLATFORM-ADMIN".into()],
                handset: vec!["ZAGROS-OBSERVER".into()],
            },
        )]);
        let idx = ory_index("jonas@example.test", &["DEVELOPER"]);
        let refusal =
            quarantine_refusal(&p, &desired, "zagros", "ZAGROS", &people, None, Ok(&idx)).unwrap();
        assert!(refusal.contains("sever the account"));
        assert!(!refusal.contains("Privilege cannot be ruled out"));
    }

    #[test]
    fn ambiguous_owner_candidates_fail_closed_unless_all_are_proven_ordinary() {
        let p = peer(
            "p1",
            "peer-maintainer-smith-zagros-dev-2026-09-01-laptop",
            &["ZAGROS-DEV-DEVELOPER"],
        );
        let desired = set(&["ZAGROS-DEV-QUARANTINED"]);
        let ordinary = person_baseline("maintainer@example.test", &["ZAGROS-DEV-DEVELOPER"]);
        let privileged = person_baseline(
            "maintainer-smith@example.test",
            &["ZAGROS-DEV-PLATFORM-ADMIN"],
        );
        let people = BTreeMap::from([
            ("maintainer".to_string(), ordinary.clone()),
            ("maintainer-smith".to_string(), privileged),
        ]);
        let mut idx = ory_index("maintainer@example.test", &["DEVELOPER"]);
        idx.by_email_hash.insert(
            email_hash("maintainer-smith@example.test"),
            vec![set(&["DEVELOPER"])],
        );
        let refusal = quarantine_refusal(&p, &desired, S, P, &people, None, Ok(&idx)).unwrap();
        assert!(refusal.contains("one possible owner is privileged"));
        assert!(refusal.contains("Privilege cannot be ruled out"));
        assert!(!refusal.contains("sever the account"));

        let mut unproven_before_privileged = people.clone();
        unproven_before_privileged
            .get_mut("maintainer")
            .unwrap()
            .email_hash = String::new();
        let refusal = quarantine_refusal(
            &p,
            &desired,
            S,
            P,
            &unproven_before_privileged,
            None,
            Ok(&idx),
        )
        .unwrap();
        assert!(refusal.contains("one possible owner is privileged"));

        let mut unavailable = people.clone();
        unavailable.insert(
            "maintainer-smith".into(),
            person_baseline("missing@example.test", &["ZAGROS-DEV-DEVELOPER"]),
        );
        assert!(
            quarantine_refusal(&p, &desired, S, P, &unavailable, None, Ok(&idx))
                .unwrap()
                .contains("lookup was unavailable or ambiguous")
        );

        for (bad_hash, expected) in [
            (String::new(), "no deployable Ory identity join"),
            (
                AMBIGUOUS_EMAIL_HASH.to_string(),
                "baseline and local operator manifest disagree",
            ),
        ] {
            let mut unproven = unavailable.clone();
            unproven.get_mut("maintainer-smith").unwrap().email_hash = bad_hash;
            let refusal =
                quarantine_refusal(&p, &desired, S, P, &unproven, None, Ok(&idx)).unwrap();
            assert!(refusal.contains("Privilege cannot be ruled out"));
            assert!(refusal.contains(expected));
        }
    }

    #[test]
    fn real_handle_prefix_shape_allows_two_proven_ordinary_candidates() {
        let p = peer(
            "p1",
            "peer-user162x-zagros-2026-09-01-laptop",
            &["ZAGROS-DEVELOPER"],
        );
        let desired = set(&["ZAGROS-QUARANTINED"]);
        let people = BTreeMap::from([
            (
                "user253x".to_string(),
                PersonBaseline {
                    email_hash: email_hash("user253x@example.test"),
                    device: vec!["ZAGROS-DEVELOPER".into()],
                    handset: vec!["ZAGROS-OBSERVER".into()],
                },
            ),
            (
                "user162x".to_string(),
                PersonBaseline {
                    email_hash: email_hash("user162x@example.test"),
                    device: vec!["ZAGROS-DEVELOPER".into()],
                    handset: vec!["ZAGROS-OBSERVER".into()],
                },
            ),
        ]);
        let mut idx = ory_index("user253x@example.test", &["DEVELOPER"]);
        idx.by_email_hash.insert(
            email_hash("user162x@example.test"),
            vec![set(&["DEVELOPER"])],
        );
        assert!(
            quarantine_refusal(&p, &desired, "zagros", "ZAGROS", &people, None, Ok(&idx)).is_none()
        );
    }

    #[test]
    fn declared_match_is_anchored_on_org_scope_and_date() {
        let only = |h: &str| {
            BTreeMap::from([(
                h.to_string(),
                PersonBaseline {
                    email_hash: email_hash(&format!("{h}@example.test")),
                    device: vec!["ZAGROS-DEV-DEVELOPER".into()],
                    handset: vec![],
                },
            )])
        };
        // An undeclared longer handle does not fall to the shorter one when
        // the remainder does not parse as (-org)?-scope-date.
        let p = only("maintainer");
        assert_eq!(
            declared_handle("peer-maintainer-smith-jones-zagros-dev-2026-09-01-x", S, &p),
            None
        );
        assert_eq!(
            declared_handle("peer-maintainer-smith-2026-09-01-x", S, &p),
            None
        );
        // ...but with a one-token org the grammar says it IS that person's.
        assert_eq!(
            declared_handle("peer-maintainer-smith-zagros-dev-2026-09-01-x", S, &p),
            Some("maintainer")
        );
        // Both declared: the longer handle wins.
        let mut both = only("maintainer");
        both.extend(only("maintainer-smith"));
        assert_eq!(
            declared_handle("peer-maintainer-smith-zagros-dev-2026-09-01-x", S, &both),
            Some("maintainer-smith")
        );
        // No hostname, and a bad date.
        assert_eq!(
            declared_handle("peer-maintainer-zagros-dev-2026-09-01", S, &p),
            Some("maintainer")
        );
        assert_eq!(
            declared_handle("peer-maintainer-zagros-dev-2026-09-0x-mac", S, &p),
            None
        );
        assert_eq!(
            declared_handle("maintainer-zagros-dev-2026-09-01", S, &p),
            None
        );
    }
}
