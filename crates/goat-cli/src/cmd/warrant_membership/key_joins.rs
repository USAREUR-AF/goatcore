//! Joining setup keys and handset keys to the people they belong to.

use super::*;

/// What a peer's `Peer added` event says about the key that minted it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyJoin {
    /// The minting key's name: the resolved key's, else the event's
    /// `meta.setup_key_name` (kept even when the key is gone, so a handset
    /// peer is still recognised).
    pub key_name: Option<String>,
    /// The resolved key's auto_groups, by name. None when the key did not
    /// resolve (deleted, ambiguous name, or interactive login).
    pub groups: Option<BTreeSet<String>>,
}

/// Peer id → what its minting setup key says. The join is the peer's `Peer
/// added` event: its initiator is the setup key id (what
/// `check-membership-reconcile.py` uses), and its `meta.setup_key_name` names
/// the key, used when the id does not resolve and the name is unambiguous.
/// When a peer has several such events the oldest that resolves a key wins
/// (the feed is newest first), matching the Python check.
pub fn key_joins(
    events: &[NbEvent],
    keys: &[SetupKeyMeta],
    groups: &[NbGroup],
) -> BTreeMap<String, KeyJoin> {
    let gname: BTreeMap<&str, &str> = groups
        .iter()
        .map(|g| (g.id.as_str(), g.name.as_str()))
        .collect();
    let by_id: BTreeMap<&str, &SetupKeyMeta> = keys.iter().map(|k| (k.id.as_str(), k)).collect();
    let mut name_count: BTreeMap<&str, usize> = BTreeMap::new();
    for k in keys {
        *name_count.entry(k.name.as_str()).or_default() += 1;
    }
    let mut out: BTreeMap<String, KeyJoin> = BTreeMap::new();
    // Oldest first: the first event that resolves a key is the one kept.
    for e in events.iter().rev() {
        let peer_added = e.activity == "Peer added" || e.activity_code == "peer.setupkey.add";
        if !peer_added || e.target_id.is_empty() {
            continue;
        }
        let meta_name = e
            .meta
            .get("setup_key_name")
            .and_then(|v| v.as_str())
            .filter(|n| !n.is_empty());
        let key = by_id.get(e.initiator_id.as_str()).copied().or_else(|| {
            let n = meta_name?;
            if name_count.get(n) == Some(&1) {
                keys.iter().find(|k| k.name == n)
            } else {
                None
            }
        });
        let slot = out.entry(e.target_id.clone()).or_default();
        if slot.groups.is_some() {
            continue;
        }
        match key {
            Some(k) => {
                slot.key_name = Some(k.name.clone());
                slot.groups = Some(
                    k.auto_groups
                        .iter()
                        .map(|id| {
                            gname
                                .get(id.as_str())
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| id.clone())
                        })
                        .collect(),
                );
            }
            None => {
                if slot.key_name.is_none() {
                    slot.key_name = meta_name.map(str::to_string);
                }
            }
        }
    }
    out.retain(|_, j| j.key_name.is_some() || j.groups.is_some());
    out
}

/// The name suffix of a person's handset setup key (`goat admin onboard`).
pub const HANDSET_KEY_SUFFIX: &str = "-handset";

/// Is this peer a handset? Its minting key's name ends `-handset`, or its own
/// name carries `-handset-`.
pub fn is_handset(peer_name: &str, join: Option<&KeyJoin>) -> bool {
    join.and_then(|j| j.key_name.as_deref())
        .map(|n| n.ends_with(HANDSET_KEY_SUFFIX))
        .unwrap_or(false)
        || peer_name.contains("-handset-")
}

/// `YYYY-MM-DD` at the start of `s`, followed by the end or `-…`.
fn starts_with_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
        && (b.len() == 10 || b[10] == b'-')
}

/// Does the remainder after `peer-<handle>` read as
/// `(-<org>)?-<scope>-<YYYY-MM-DD>(-…)?` (peer-name grammar v1.1.0; the org
/// short tag is one hyphen-free token)?
fn remainder_parses(rest: &str, scope: &str) -> bool {
    let at_scope = |r: &str| {
        r.strip_prefix('-')
            .and_then(|r| r.strip_prefix(scope))
            .and_then(|r| r.strip_prefix('-'))
            .map(starts_with_date)
            .unwrap_or(false)
    };
    if at_scope(rest) {
        return true;
    }
    let Some(r) = rest.strip_prefix('-') else {
        return false;
    };
    match r.find('-') {
        Some(n) if n > 0 => at_scope(&r[n..]),
        _ => false,
    }
}

/// Accept the pre-v1.1.0 `peer-H-H-<scope>-<date>` migration form.
/// This retires with the dual accept in `panoscope_core::peername::belongs_to`.
fn doubled_remainder_parses(rest: &str, handle: &str, scope: &str) -> bool {
    rest.strip_prefix('-')
        .and_then(|rest| rest.strip_prefix(handle))
        .map(|rest| remainder_parses(rest, scope))
        .unwrap_or(false)
}

/// The handle a person peer's name is keyed by, among the declared people,
/// ANCHORED on the scope being converged: the name resolves to handle `H`
/// only when it is `peer-H(-<org>)?-<scope>-<YYYY-MM-DD>(-…)?`. Among the
/// declared handles that satisfy that, the longest wins. So
/// `peer-jane-smith-acme-2030-01-05-x` resolves to `jane` only if `smith`
/// reads as the org (it does here) and `jane-smith` is not also declared;
/// and it never resolves when the remainder does not parse (a name minted for
/// another scope falls back to the key baseline).
pub fn declared_handle<'a>(
    peer_name: &str,
    scope: &str,
    people: &'a BTreeMap<String, PersonBaseline>,
) -> Option<&'a str> {
    let rest = panoscope_core::peername::rest(peer_name)?;
    people
        .keys()
        .map(String::as_str)
        .filter(|h| !h.is_empty())
        .filter(|h| {
            rest.strip_prefix(*h)
                .map(|r| remainder_parses(r, scope))
                .unwrap_or(false)
        })
        .max_by_key(|h| h.len())
}

pub(super) fn declared_person_candidates<'a>(
    peer_name: &str,
    scope: &str,
    people: &'a BTreeMap<String, PersonBaseline>,
) -> Vec<(&'a str, &'a PersonBaseline)> {
    let Some(rest) = panoscope_core::peername::rest(peer_name) else {
        return Vec::new();
    };
    people
        .iter()
        .filter(|(handle, _)| {
            !handle.is_empty()
                && rest
                    .strip_prefix(handle.as_str())
                    .map(|tail| {
                        remainder_parses(tail, scope)
                            || doubled_remainder_parses(tail, handle, scope)
                    })
                    .unwrap_or(false)
        })
        .map(|(handle, baseline)| (handle.as_str(), baseline))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn baselines_join_through_peer_added() {
        let groups = vec![
            NbGroup {
                id: "g1".into(),
                name: "ZAGROS-DEV-DEVELOPER".into(),
                peers: vec![],
            },
            NbGroup {
                id: "g2".into(),
                name: "ZAGROS-DEV-OBSERVER".into(),
                peers: vec![],
            },
        ];
        let keys = vec![
            SetupKeyMeta {
                id: "k1".into(),
                name: "peer-a".into(),
                auto_groups: vec!["g1".into()],
                revoked: false,
            },
            SetupKeyMeta {
                id: "k2".into(),
                name: "peer-b".into(),
                auto_groups: vec!["g2".into()],
                revoked: false,
            },
        ];
        let ev = |act: &str, init: &str, target: &str, meta: serde_json::Value| NbEvent {
            activity: act.into(),
            initiator_id: init.into(),
            target_id: target.into(),
            meta,
            ..Default::default()
        };
        let events = vec![
            ev("Peer added", "k1", "pa", serde_json::json!({})),
            // initiator not a key id; resolved through meta.setup_key_name
            ev(
                "Peer added",
                "user-1",
                "pb",
                serde_json::json!({"setup_key_name": "peer-b"}),
            ),
            // interactive login: no key
            ev("Peer added", "user-2", "pc", serde_json::json!({})),
            ev("Group added to peer", "k1", "pc", serde_json::json!({})),
            // deleted handset key: only its name survives
            ev(
                "Peer added",
                "gone",
                "pd",
                serde_json::json!({"setup_key_name": "peer-d-handset"}),
            ),
        ];
        let b = key_joins(&events, &keys, &groups);
        assert_eq!(b["pa"].groups, Some(set(&["ZAGROS-DEV-DEVELOPER"])));
        assert_eq!(b["pa"].key_name.as_deref(), Some("peer-a"));
        assert_eq!(b["pb"].groups, Some(set(&["ZAGROS-DEV-OBSERVER"])));
        assert!(!b.contains_key("pc"));
        assert_eq!(b["pd"].groups, None);
        assert!(is_handset(
            "peer-d-zagros-dev-2026-09-01-iPhone",
            b.get("pd")
        ));
    }
}
