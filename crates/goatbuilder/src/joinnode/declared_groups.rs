//! Checks on the mesh groups a site declares for its machines.

use super::*;

/// The groups a type of goatcore's may declare in `mesh_groups:`, each with
/// the one type it is for (a private overlay's type: see [`RESERVED_GROUPS`]):
/// - BREAKGLASS, a node-class tier whose reach its own ADR bounds, for the
///   breakglass type only (ADR 1114);
/// - INFRA, the substrate tier, for the obs type only (ADR 1275: standup's
///   phase 12 already puts a founder site's obs hosts in it);
/// - NETWORK-JUMP, the network-gear jump box's tier, for the network-jump type
///   only (ADR 1280; ADR 1131 lets nothing reach it);
/// - FUSION, the gear class of a box that publishes derived data, for the
///   goat-processors type only (ADR 1275 2d: the `goat` CLI's node classes
///   name it for that function);
/// - SIMPLE-BOUNDARY, for the simple-boundary type only, and TAP, for the
///   network-tap and goatrope types only: node classes that are never
///   delegable (ADR 1275 2a and 2b; goatrope declares TAP while it declares
///   no relay, which GB-605 refuses);
/// - FIRST-BITE, for the first-bite type only: a node class that is never
///   delegable, with KID's reach (ADR 1284);
/// - VENDOR-GATEWAY, for the vendor-gateway type only: a node class that is
///   never delegable, for a machine that sends fabric data to vendors' systems
///   (ADR 1275 2f);
/// - SCAPEGOAT, for the scapegoat type only: a node class that is never
///   delegable, with VENDOR-GATEWAY's shape, for a machine that speaks to a
///   sensor outside the mesh (ADR 1300);
/// - PEERING-EDGE, for the federation-boundary type only (ADR 1219; ADR 1275
///   Decision 4), and placed, never minted: see `PLACED_GROUPS`.
///
/// No other type may declare any of them, an overlay's included. Each is held
/// to the checks of `declared_group_problem`: the site's taxonomy has the
/// group, and a one-way rule of its rule intents declares PLATFORM-ADMIN
/// reaching it, or, for a group in UNREACHED_GROUPS, no rule reaches it at
/// all. Never PLATFORM-ADMIN or another person tier.
const DECLARABLE_GROUPS: &[(&str, &str)] = &[
    ("BREAKGLASS", "breakglass"),
    ("INFRA", "obs"),
    ("NETWORK-JUMP", "network-jump"),
    ("FUSION", "goat-processors"),
    ("SIMPLE-BOUNDARY", "simple-boundary"),
    ("TAP", "network-tap"),
    ("TAP", "goatrope"),
    ("FIRST-BITE", "first-bite"),
    ("VENDOR-GATEWAY", "vendor-gateway"),
    ("SCAPEGOAT", "scapegoat"),
    ("PEERING-EDGE", "federation-boundary"),
];

/// Each declarable group with the types that may declare it, in the order of
/// [`DECLARABLE_GROUPS`].
fn declarable_by() -> Vec<(&'static str, Vec<&'static str>)> {
    let mut out: Vec<(&str, Vec<&str>)> = Vec::new();
    for (g, t) in DECLARABLE_GROUPS {
        match out.iter_mut().find(|(o, _)| o == g) {
            Some((_, ts)) => ts.push(t),
            None => out.push((g, vec![t])),
        }
    }
    out
}

/// The declarable groups nothing on the mesh may reach (ADR 1131 §2:
/// "Reachable by Nothing"). Their machines are finished at a declared address
/// (`reach: declared`, GB-432), so no admin rule is needed, and any rule that
/// reaches the group is the fault (ADR 1280).
const UNREACHED_GROUPS: &[&str] = &["NETWORK-JUMP"];

/// Declarable groups that a setup key never carries: the membership
/// declaration places a peer in them (ADR 1219: `exact: [<P>-PEERING-EDGE]`,
/// never minted from an enrolment class). Phase 10 mints such a node's key with
/// no group, so it reaches nothing until it is placed, then waits until the
/// declaration has put it in exactly these groups, and refuses if it has not
/// (GB-456; ADR 1275 Decision 4).
pub(super) const PLACED_GROUPS: &[&str] = &["PEERING-EDGE"];

/// Why a type's declared group cannot be minted at `site`: not a node-class
/// tier a type may declare, not in the site's taxonomy (so the ACL step never
/// made it), or declared reachable from PLATFORM-ADMIN (any port, or SSH) by no rule
/// of the site's rule intents (ADR 1114 §2: no platform admin could reach a
/// node in it). It reads the declaration, not the ACL the management API
/// holds now. None when it can.
fn declared_group_problem(
    repo: &Path,
    site: &str,
    class: &str,
    overlay: bool,
    suffix: &str,
) -> Option<String> {
    if !DECLARABLE_GROUPS
        .iter()
        .any(|(g, t)| *g == suffix && *t == class)
    {
        if !overlay {
            let may = declarable_by()
                .iter()
                .map(|(g, ts)| format!("{g} for {} only", ts.join(" and ")))
                .collect::<Vec<_>>()
                .join(", ");
            return Some(format!(
                "{suffix} is not a group a {class} type may declare (only {may})"
            ));
        }
        // A private overlay's type declares a group of its site's own taxonomy
        // (ADR 1275 2e), never one of goatcore's reserved tiers; the taxonomy
        // and PLATFORM-ADMIN checks below hold it as they hold goatcore's.
        if RESERVED_GROUPS.contains(&suffix) {
            return Some(format!("{suffix} is one of goatcore's reserved tiers ({}), which an overlay's type never declares (ADR 1275 2e)", RESERVED_GROUPS.join(", ")));
        }
        if PERSON_TIERS.contains(&suffix) {
            return Some(format!("{suffix} is a tier of people or a person's capability ({}), which a machine's type never declares (ADR 1275 2e)", PERSON_TIERS.join(", ")));
        }
        if suffix.starts_with("PROBATION-") || suffix == "QUARANTINED" {
            return Some(format!("{suffix} is a holding lane the lifecycle places a peer in (ADR 1089, ADR 1091), which no type declares (ADR 1275 2e)"));
        }
    }
    // Read as Ansible reads them (a repeated key keeps its last value, as a
    // goatlite's appended block does); a file that is not YAML is the problem.
    let read = |f: &str, key: &str| -> Result<Option<serde_yaml::Value>, String> {
        Ok(
            crate::ansible_yaml::read(repo, &format!("ops/ansible/{f}"))?
                .and_then(|d| d.get(key)?.get(site).cloned()),
        )
    };
    let taxonomy = match read("netbird_acl_taxonomy.yml", "netbird_acl_taxonomy") {
        Ok(t) => t,
        Err(e) => return Some(e),
    };
    let matrix = match read("netbird_acl_matrix.yml", "netbird_acl_matrix") {
        Ok(m) => m,
        Err(e) => return Some(e),
    };
    let in_taxonomy = taxonomy
        .and_then(|e| {
            e.get("groups").and_then(|g| g.as_sequence()).map(|g| {
                g.iter()
                    .any(|x| x.get("suffix").and_then(|v| v.as_str()) == Some(suffix))
            })
        })
        .unwrap_or(false);
    if !in_taxonomy {
        return Some(format!(
            "the taxonomy of {site} has no {suffix} group, so the declared ACL never made it"
        ));
    }
    let rules: Vec<serde_yaml::Value> = matrix
        .and_then(|e| e.get("rules").and_then(|r| r.as_sequence()).cloned())
        .unwrap_or_default();
    if UNREACHED_GROUPS.contains(&suffix) {
        let into: Vec<String> = rules
            .iter()
            .filter(|x| names_as_reachable(x, suffix))
            .map(|x| {
                x.get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("(unnamed)")
                    .to_string()
            })
            .collect();
        if !into.is_empty() {
            return Some(format!("the rule intents of {site} let a peer reach {suffix} ({}), and nothing may reach it (ADR 1131 §2; a rule naming it as a destination, whatever its action, protocol or ports, or as a source of a rule that is bidirectional or leaves bidirectional out, counts)", into.join(", ")));
        }
        return None;
    }
    let reached = rules.iter().any(|x| reaches(x, REACHED_BY, suffix));
    if !reached {
        return Some(format!("no rule of the rule intents of {site} declares {REACHED_BY} reaching {suffix} (action: accept, protocol: all with no port list or tcp with port 22, bidirectional: false, {REACHED_BY} a source and {suffix} a destination; a drop rule, a rule whose ports leave out 22, a bidirectional one and a qualified name such as HOST:{suffix}, another scope's group, are not counted), so no platform admin could reach a node in it"));
    }
    if INFRA_REACHED_GROUPS.contains(&suffix)
        && !rules.iter().any(|x| infra_reaches_on_ssh(x, suffix))
    {
        return Some(format!("no rule of the rule intents of {site} lets INFRA reach {suffix} on tcp 22 (action: accept, protocol: all with no port list or tcp with port 22, INFRA a source and {suffix} a destination; a drop rule, a rule whose ports leave out 22 and a qualified name such as HOST:{suffix} are not counted), and the site's management hosts finish and tend a node in it over the mesh (ADR 1275 2d: the substrate rule infra → all gives that reach, and a site whose {suffix} rules narrow it is refused before a join is attempted)"));
    }
    None
}

/// The declarable groups the site's INFRA tier must reach on tcp 22 (ADR 1275
/// 2d): a goat-processors node (FUSION) keeps `reach: mesh`, finished and
/// tended over the mesh by the substrate rule `infra → all`, so a site whose
/// rule intents narrow that reach is refused at the run's first phase, before
/// a join is attempted, rather than found out in phases 11 to 14.
const INFRA_REACHED_GROUPS: &[&str] = &["FUSION"];

/// Whether one rule of a site's rule intents lets the site's own INFRA group
/// reach its own `to` group on tcp 22: `action: accept`, `protocol: all` with
/// no port list or `protocol: tcp` with "22" listed, INFRA a source and `to` a
/// destination. Either direction flag counts: a bidirectional rule gives INFRA
/// the reach as well. A drop rule, a rule whose ports leave out SSH and a
/// scope-qualified name do not count.
fn infra_reaches_on_ssh(rule: &serde_yaml::Value, to: &str) -> bool {
    let is = |k: &str, want: &str| rule.get(k).and_then(|v| v.as_str()) == Some(want);
    let ssh = rule
        .get("ports")
        .and_then(|v| v.as_sequence())
        .is_some_and(|v| v.iter().any(|x| x.as_str() == Some("22")));
    let any_port = is("protocol", "all") && rule.get("ports").is_none();
    let has = |k: &str, name: &str| {
        rule.get(k)
            .and_then(|v| v.as_sequence())
            .is_some_and(|v| v.iter().any(|x| x.as_str() == Some(name)))
    };
    is("action", "accept")
        && (any_port || (is("protocol", "tcp") && ssh))
        && has("sources", "INFRA")
        && has("destinations", to)
}

/// Why the groups a type declares cannot be minted for a `class` node at
/// `site`; empty when they can (or when it declares none). A class that takes
/// the founder peer's groups (core, phone) declares none: a declaration there
/// is refused rather than left unread.
pub(super) fn declared_groups_problems(
    repo: &Path,
    site: &str,
    class: &str,
    overlay: bool,
    groups_from_founder: bool,
    declared: &[String],
) -> Vec<String> {
    if groups_from_founder && !declared.is_empty() {
        return vec![format!("a --class {class} node takes the groups of the founder's own peer, so its type declares none")];
    }
    declared
        .iter()
        .filter_map(|g| declared_group_problem(repo, site, class, overlay, g))
        .collect()
}

/// goatcore's reserved tiers (ADR 1275 2e): the groups only goatcore's own
/// types declare, each for one type ([`DECLARABLE_GROUPS`]). A private
/// overlay's type may declare any other group of its site's own taxonomy, only
/// where the site's rule intents let PLATFORM-ADMIN reach it on SSH one way.
const RESERVED_GROUPS: &[&str] = &[
    "INFRA",
    "BREAKGLASS",
    "NETWORK-JUMP",
    "FUSION",
    "SIMPLE-BOUNDARY",
    "TAP",
    "FIRST-BITE",
    "VENDOR-GATEWAY",
    "SCAPEGOAT",
    "PEERING-EDGE",
];

/// The taxonomy's tiers of people, and the capabilities and device attributes
/// that belong to a person (ADR 1275 2e): a machine's type never joins one. The
/// taxonomy carries no classification that marks them (its `family:` marks
/// gear classes only), so they are listed by name: PLATFORM-ADMIN (human
/// admins), MONITOR, DEVELOPER and OBSERVER (participant roles), CREW (people
/// with accounts), P2P (a person's graduated lateral reach) and HANDSET (a
/// person's phone). The holding lanes (PROBATION-*, QUARANTINED) are refused
/// beside them.
const PERSON_TIERS: &[&str] = &[
    "PLATFORM-ADMIN",
    "MONITOR",
    "DEVELOPER",
    "OBSERVER",
    "CREW",
    "P2P",
    "HANDSET",
];

/// The tier every declarable group must be reachable from: platform admins
/// reach a break-glass node on any port (ADR 1114 §2).
const REACHED_BY: &str = "PLATFORM-ADMIN";

/// Whether one rule of a site's rule intents declares the site's own `from`
/// group reaching its own `to` group as ADR 1114 §2 puts it for
/// PLATFORM-ADMIN and BREAKGLASS: on any port (`protocol: all`, no port
/// list) or, join-node's own minimum, at least on SSH (`protocol: tcp` with
/// the port string "22" listed, as the ACL play sends it to the API),
/// `action: accept`, one way only (`bidirectional: false`, stated:
/// the ACL play applies a rule that leaves it out as bidirectional, and a
/// bidirectional rule would let the break-glass node open connections to
/// admins' devices, which §2 does not grant), `from` a source and `to` a
/// destination. A drop rule, a mention as a source only, a rule whose ports
/// leave out SSH and a scope-qualified name (`HOST:<suffix>`, another scope's group) do not
/// count.
fn reaches(rule: &serde_yaml::Value, from: &str, to: &str) -> bool {
    let is = |k: &str, want: &str| rule.get(k).and_then(|v| v.as_str()) == Some(want);
    let ssh = || {
        rule.get("ports")
            .and_then(|v| v.as_sequence())
            .is_some_and(|v| v.iter().any(|x| x.as_str() == Some("22")))
    };
    let any_port = is("protocol", "all") && rule.get("ports").is_none();
    if !is("action", "accept") || !(any_port || (is("protocol", "tcp") && ssh())) {
        return false;
    }
    if rule.get("bidirectional").and_then(|v| v.as_bool()) != Some(false) {
        return false;
    }
    let has = |k: &str, name: &str| {
        rule.get(k)
            .and_then(|v| v.as_sequence())
            .is_some_and(|v| v.iter().any(|x| x.as_str() == Some(name)))
    };
    has("sources", from) && has("destinations", to)
}

/// Whether one rule of a site's rule intents names the site's own `group` as
/// something a peer may open a connection to: as a destination, whatever the
/// rule's action, protocol or ports (a declaration that names the group there
/// is not the one ADR 1131 describes), or as a source of a rule that is
/// bidirectional or leaves `bidirectional` out (the ACL play applies such a
/// rule both ways). A scope-qualified name (`HOST:<suffix>`) is another
/// scope's group and does not count.
fn names_as_reachable(rule: &serde_yaml::Value, group: &str) -> bool {
    let has = |k: &str| {
        rule.get(k)
            .and_then(|v| v.as_sequence())
            .is_some_and(|v| v.iter().any(|x| x.as_str() == Some(group)))
    };
    has("destinations")
        || (has("sources") && rule.get("bidirectional").and_then(|v| v.as_bool()) != Some(false))
}

/// The taxonomy prefix of a site's NetBird groups (`site_prefix` in
/// ops/ansible/netbird_acl_taxonomy.yml, read as Ansible reads it), as the ACL
/// plays name them; the site's name upper-cased when the taxonomy has no entry
/// for it. A taxonomy that is not YAML is an error, never the fallback.
pub(super) fn taxonomy_prefix(repo: &Path, site: &str) -> Result<String, String> {
    let doc = crate::ansible_yaml::read(repo, "ops/ansible/netbird_acl_taxonomy.yml")?;
    Ok(doc
        .and_then(|d| {
            d.get("netbird_acl_taxonomy")?
                .get(site)?
                .get("site_prefix")?
                .as_str()
                .map(String::from)
        })
        .unwrap_or_else(|| site.to_uppercase()))
}

/// GB-440: a core joined to the founder's own site, which declares no standby;
/// GB-645 (`joiner`): a joining site's B core beside its A host, likewise.
pub(super) fn standby_refusal(site: &str, site_group: &str, node: &str, joiner: bool) -> String {
    if joiner {
        return format!("GB-645: {node} is the second core of {site}, a joining site, beside its router_role A host: the site's streaming standby, which its group_vars (group_vars/{site_group}) do not declare: intra_site_pair: true, with the values the postgres-streaming-replication role's README lists, and spock_node_name, the name of the Spock node the A host runs. Without it {node} would come up as a second primary with its own NetBird database. Declare the pair, or give {node} router_role A at a site of its own. Nothing was changed.");
    }
    format!("GB-440: {site} is the founder's site, and its first core is standup's: a core joined to it is the site's streaming standby, which its group_vars (group_vars/{site_group}) do not declare: intra_site_pair: true, with the values the postgres-streaming-replication role's README lists. Without it {node} would come up as a second primary with its own NetBird database. Declare the pair, or join {node} as the first core of a new site, one that declares goatnet_founder: false. Nothing was changed.")
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// Only a core node, and a phone node (which converges as core), takes the
    /// groups of the founder's own peer (the site's INFRA group); a type that
    /// declares `mesh_groups:` takes those. Every other class is refused (GB-430): at phase 1, before
    /// the node changes, when the run reaches phase 10, and at phase 10 itself.
    /// No class gains a group it could not get before.
    #[test]
    fn only_a_core_node_enrols_with_the_founder_peers_groups() {
        let t = joiner_checkout();
        let ph = plan1(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        assert!(ph
            .iter()
            .any(|p| p.n == 10 && p.cmd.contains("-e mesh_enroll_groups_from_peer=true")));
        assert!(!ph.iter().any(|p| p.cmd.contains("GB-430")));
        let phone = plan1(
            t.path(),
            &Options {
                via: "usb",
                ..opts("zagros-b", "phone", "zagros")
            },
        )
        .unwrap();
        assert!(
            phone
                .iter()
                .any(|p| p.n == 10 && p.cmd.contains("-e mesh_enroll_groups_from_peer=true")),
            "a phone node takes core's groups"
        );
        assert!(!phone.iter().any(|p| p.cmd.contains("GB-430")));
        // breakglass declares BREAKGLASS (ADR 1114). Where the site's taxonomy or
        // ACL lacks it, the run is refused at its first phase (GB-431).
        let acl = t.path().join("ops/ansible");
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZAGROS\n    groups:\n    - suffix: INFRA\n").unwrap();
        let gb431 = plan1(t.path(), &opts("zagros-b", "breakglass", "zagros")).unwrap();
        assert!(
            gb431[0].n == 1
                && gb431[0]
                    .cmd
                    .contains("GB-431: --class breakglass declares the NetBird groups BREAKGLASS")
                && gb431[0]
                    .cmd
                    .contains("the taxonomy of zagros has no BREAKGLASS group"),
            "{}",
            gb431[0].cmd
        );
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: BREAKGLASS\n").unwrap();
        let no_rule = plan1(t.path(), &opts("zagros-b", "breakglass", "zagros")).unwrap();
        assert!(no_rule[0].cmd.contains("no rule of the rule intents of zagros declares PLATFORM-ADMIN reaching BREAKGLASS (action: accept"), "{}", no_rule[0].cmd);
        // Only a one-way accept rule from PLATFORM-ADMIN to the group counts:
        // on any port (ADR 1114 §2), or at least on SSH as a port string, the
        // form the ACL play sends the management API (join-node's minimum).
        // Each of these rules is refused.
        let matrix = |rule: &str| {
            std::fs::write(acl.join("netbird_acl_matrix.yml"), format!("netbird_acl_matrix:\n  zagros:\n    site_prefix: ZAGROS\n    rules:\n    - {rule}\n")).unwrap()
        };
        for (why, rule) in [
            ("a mention as source only", "{name: out, sources: [BREAKGLASS], destinations: [INFRA], protocol: all, action: accept, bidirectional: false}"),
            ("a drop rule from PLATFORM-ADMIN", "{name: drop, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: all, action: drop, bidirectional: false}"),
            ("a rule with no action", "{name: bare, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: all, bidirectional: false}"),
            ("an accept from another tier", "{name: infra, sources: [INFRA], destinations: [BREAKGLASS], protocol: all, action: accept, bidirectional: false}"),
            ("a reversed one-way rule", "{name: back, sources: [BREAKGLASS], destinations: [PLATFORM-ADMIN], protocol: all, action: accept, bidirectional: false}"),
            ("a bidirectional rule", "{name: both, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: all, action: accept, bidirectional: true}"),
            ("a reversed bidirectional rule", "{name: both, sources: [BREAKGLASS], destinations: [PLATFORM-ADMIN], protocol: all, action: accept, bidirectional: true}"),
            ("a rule that leaves bidirectional out (applied as bidirectional)", "{name: both, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: all, action: accept}"),
            ("a tcp rule that leaves out 22", "{name: web, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: tcp, ports: ['443'], action: accept, bidirectional: false}"),
            ("port 22 written as a number, which the management API does not take", "{name: n, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: tcp, ports: [22], action: accept, bidirectional: false}"),
            ("a udp rule on 22", "{name: u, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: udp, ports: ['22'], action: accept, bidirectional: false}"),
            ("a rule with a port list under all", "{name: web, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: all, ports: ['443'], action: accept, bidirectional: false}"),
            ("another scope's group (HOST:BREAKGLASS)", "{name: host, sources: [PLATFORM-ADMIN], destinations: ['HOST:BREAKGLASS'], protocol: all, action: accept, bidirectional: false}"),
        ] {
            matrix(rule);
            let ph = plan1(t.path(), &opts("zagros-b", "breakglass", "zagros")).unwrap();
            assert!(ph[0].n == 1 && ph[0].cmd.contains("GB-431") && ph[0].cmd.contains("no rule of the rule intents of zagros declares PLATFORM-ADMIN reaching BREAKGLASS (action: accept"), "{why}: {}", ph[0].cmd);
        }
        // SSH alone is enough: a tcp rule that lists port 22.
        matrix("{name: ssh, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: tcp, ports: ['22'], action: accept, bidirectional: false}");
        let ph = plan1(t.path(), &opts("zagros-b", "breakglass", "zagros")).unwrap();
        assert!(!ph.iter().any(|p| p.cmd.contains("GB-43")), "{}", ph[0].cmd);
        matrix("{name: in, sources: [PLATFORM-ADMIN], destinations: [BREAKGLASS], protocol: all, action: accept, bidirectional: false}");
        let ph = plan1(t.path(), &opts("zagros-b", "breakglass", "zagros")).unwrap();
        let p10 = ph
            .iter()
            .find(|p| p.n == 10 && p.cmd.contains("mesh-enroll-host.yml"))
            .expect("breakglass enrols");
        // Named under the taxonomy's prefix, not the site's name upper-cased.
        assert!(
            p10.cmd
                .contains("-e '{\"mesh_enroll_group_names\":[\"ZG-BREAKGLASS\"]}'"),
            "{}",
            p10.cmd
        );
        assert!(!ph
            .iter()
            .any(|p| p.cmd.contains("mesh_enroll_groups_from_peer") || p.cmd.contains("GB-43")));
        // A core type takes the founder peer's groups: a declaration of its own
        // is refused, not left unread.
        let declared = vec!["BREAKGLASS".to_string()];
        let core = declared_groups_problems(t.path(), "zagros", "core", false, true, &declared);
        assert!(
            core.len() == 1
                && core[0]
                    .contains("a --class core node takes the groups of the founder's own peer"),
            "{core:?}"
        );
        assert!(declared_groups_problems(t.path(), "zagros", "core", false, true, &[]).is_empty());
        assert!(declared_groups_problems(
            t.path(),
            "zagros",
            "breakglass",
            false,
            false,
            &declared
        )
        .is_empty());
        // Through the whole plan: a checkout whose core type file declares
        // groups is refused at phase 1 and at phase 10, and mints nothing.
        let types = t.path().join("ops/goatbuilder/targets");
        std::fs::create_dir_all(&types).unwrap();
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/goatbuilder/targets");
        for e in std::fs::read_dir(&shipped).unwrap() {
            let e = e.unwrap();
            if e.path().extension().is_some_and(|x| x == "yaml") {
                std::fs::copy(e.path(), types.join(e.file_name())).unwrap();
            }
        }
        // A core or phone joiner replicates with the founder: its ACL lets
        // INFRA reach INFRA (GB-442), so the groups are what is judged here.
        let m = acl.join("netbird_acl_matrix.yml");
        let held = std::fs::read_to_string(&m).unwrap();
        std::fs::write(&m, format!("{held}    - {{name: infra, sources: [INFRA], destinations: [INFRA], protocol: all, action: accept, bidirectional: true}}\n")).unwrap();
        let core_file = types.join("core.yaml");
        let core_text = std::fs::read_to_string(&core_file).unwrap();
        std::fs::write(
            &core_file,
            format!("{core_text}\nmesh_groups: [BREAKGLASS]\n"),
        )
        .unwrap();
        for class in ["core", "phone"] {
            let o = if class == "phone" {
                Options {
                    via: "usb",
                    ..opts("zagros-b", class, "zagros")
                }
            } else {
                opts("zagros-b", class, "zagros")
            };
            let ph = match plan1(t.path(), &o) {
                Ok(ph) => ph,
                Err(e) => panic!("{class}: {e:#}"),
            };
            if class == "core" {
                assert!(ph[0].n == 1 && ph[0].kind == "GATE" && ph[0].cmd.contains("GB-431: --class core declares the NetBird groups BREAKGLASS, and a --class core node takes the groups of the founder"), "{}", ph[0].cmd);
                assert!(ph
                    .iter()
                    .any(|p| p.n == 10 && p.kind == "GATE" && p.cmd.contains("GB-431")));
                assert!(
                    !ph.iter().any(|p| p.cmd.contains("mesh-enroll-host.yml")),
                    "a core type with declared groups mints nothing"
                );
            } else {
                // phone's own type file declares none: still the founder peer's groups.
                assert!(
                    ph.iter().any(
                        |p| p.n == 10 && p.cmd.contains("-e mesh_enroll_groups_from_peer=true")
                    ),
                    "phone"
                );
            }
        }
        std::fs::remove_dir_all(&types).unwrap();
        // Never a person tier, whatever a type file says; BREAKGLASS for the
        // breakglass type alone, and the substrate tier only for the type a
        // decision puts there (INFRA, obs: ADR 1275). An overlay's type takes
        // neither.
        let not = declared_group_problem(t.path(), "zagros", "breakglass", false, "INFRA").unwrap();
        assert!(not.contains("INFRA is not a group a breakglass type may declare (only BREAKGLASS for breakglass only, INFRA for obs only, NETWORK-JUMP for network-jump only, FUSION for goat-processors only, SIMPLE-BOUNDARY for simple-boundary only, TAP for network-tap and goatrope only, FIRST-BITE for first-bite only, VENDOR-GATEWAY for vendor-gateway only, SCAPEGOAT for scapegoat only, PEERING-EDGE for federation-boundary only)"), "{not}");
        assert!(
            declared_group_problem(t.path(), "zagros", "acme", false, "INFRA").is_some(),
            "an overlay's type"
        );
        assert!(
            declared_group_problem(t.path(), "zagros", "breakglass", false, "PLATFORM-ADMIN")
                .is_some()
        );
        assert!(
            declared_group_problem(t.path(), "zagros", "obs", false, "PLATFORM-ADMIN").is_some()
        );
        assert!(declared_group_problem(t.path(), "zagros", "obs", false, "P2P").is_some());
        for other in ["obs", "network-jump", "acme"] {
            let not =
                declared_group_problem(t.path(), "zagros", other, false, "BREAKGLASS").unwrap();
            assert!(
                not.contains(&format!(
                    "BREAKGLASS is not a group a {other} type may declare"
                )),
                "{not}"
            );
        }
        assert!(
            declared_group_problem(t.path(), "zagros", "breakglass", false, "BREAKGLASS").is_none()
        );
        let mut judged = 0;
        for class in ["octo-pod"] {
            let ph = match plan1(t.path(), &opts("zagros-b", class, "zagros")) {
                Ok(ph) => ph,
                Err(_) => continue,
            };
            judged += 1;
            assert!(
                !ph.iter()
                    .any(|p| p.cmd.contains("mesh_enroll_groups_from_peer")),
                "{class}"
            );
            assert!(
                ph[0].n == 1
                    && ph[0].kind == "GATE"
                    && ph[0].cmd.contains("GB-430: join-node enrols a --class")
                    && ph[0].cmd.ends_with("exit 1"),
                "{class}: {} {}",
                ph[0].label,
                ph[0].cmd
            );
            assert!(
                ph.iter()
                    .any(|p| p.n == 10 && p.kind == "GATE" && p.cmd.contains("GB-430")),
                "{class}"
            );
            let mut early = opts("zagros-b", class, "zagros");
            early.to = 9;
            let ph = plan1(t.path(), &early).unwrap();
            assert!(
                !ph.iter().any(|p| p.n == 1 && p.cmd.contains("GB-430")),
                "{class}: a run that stops before enrolment is not refused at phase 1"
            );
            let mut resume = opts("zagros-b", class, "zagros");
            resume.from = 5;
            let ph = plan1(t.path(), &resume).unwrap();
            assert!(
                ph[0].n == 5 && ph[0].cmd.contains("GB-430"),
                "{class}: a resume from 5 is refused at 5, before the baseline"
            );
        }
        assert!(judged > 0, "no class that declares no groups was planned");
    }

    /// A network-jump machine joins its account's NETWORK-JUMP group alone
    /// (ADR 1280), and only where the site's taxonomy has the group and no rule
    /// of its rule intents lets a peer reach it (ADR 1131 §2: reachable by
    /// nothing). No admin rule is asked for: it is finished at its declared
    /// address (GB-432). Any rule naming the group as a destination, and a
    /// rule that runs both ways from it, is refused (GB-431).
    #[test]
    fn a_network_jump_node_joins_network_jump_alone_where_nothing_reaches_it() {
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ops/goatbuilder/targets/network-jump.yaml");
        let text = std::fs::read_to_string(shipped).unwrap();
        assert!(
            text.contains("\nmesh_groups: [NETWORK-JUMP]\n")
                && text.contains("\nreach: declared\n"),
            "{text}"
        );
        let t = joiner_checkout();
        let acl = t.path().join("ops/ansible");
        std::fs::create_dir_all(&acl).unwrap();
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n").unwrap();
        let matrix = |rule: &str| {
            std::fs::write(acl.join("netbird_acl_matrix.yml"), format!("netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules:\n    - {rule}\n")).unwrap()
        };
        let out = "{name: gear, sources: [NETWORK-JUMP], destinations: [NETWORK], protocol: tcp, ports: ['22'], action: accept, bidirectional: false}";
        matrix(out);
        let no = declared_group_problem(t.path(), "zagros", "network-jump", false, "NETWORK-JUMP")
            .unwrap();
        assert!(
            no.contains("the taxonomy of zagros has no NETWORK-JUMP group"),
            "{no}"
        );
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: NETWORK-JUMP\n").unwrap();
        // Its own outbound rule reaches nothing into it; no admin rule is needed.
        assert_eq!(
            declared_group_problem(t.path(), "zagros", "network-jump", false, "NETWORK-JUMP"),
            None
        );
        std::fs::write(
            acl.join("netbird_acl_matrix.yml"),
            "netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules: []\n",
        )
        .unwrap();
        assert_eq!(
            declared_group_problem(t.path(), "zagros", "network-jump", false, "NETWORK-JUMP"),
            None,
            "a group with no rules"
        );
        for (why, rule) in [
            ("an admin accept on any port", "{name: adm, sources: [PLATFORM-ADMIN], destinations: [NETWORK-JUMP], protocol: all, action: accept, bidirectional: false}"),
            ("an INFRA accept on one port", "{name: ctl, sources: [INFRA], destinations: [NETWORK-JUMP], protocol: tcp, ports: ['8443'], action: accept, bidirectional: false}"),
            ("a drop rule naming it as a destination", "{name: drop, sources: [P2P], destinations: [NETWORK-JUMP], protocol: all, action: drop, bidirectional: false}"),
            ("a bidirectional rule from it", "{name: both, sources: [NETWORK-JUMP], destinations: [NETWORK], protocol: tcp, ports: ['22'], action: accept, bidirectional: true}"),
            ("a rule from it that leaves bidirectional out (applied as bidirectional)", "{name: bare, sources: [NETWORK-JUMP], destinations: [INFRA], protocol: udp, ports: ['5353'], action: accept}"),
        ] {
            matrix(rule);
            let p = declared_group_problem(t.path(), "zagros", "network-jump", false, "NETWORK-JUMP").unwrap_or_default();
            assert!(p.contains("the rule intents of zagros let a peer reach NETWORK-JUMP (") && p.contains("nothing may reach it (ADR 1131"), "{why}: {p}");
        }
        // Another scope's group of that name is not this site's.
        matrix("{name: host, sources: [PLATFORM-ADMIN], destinations: ['HOST:NETWORK-JUMP'], protocol: all, action: accept, bidirectional: false}");
        assert_eq!(
            declared_group_problem(t.path(), "zagros", "network-jump", false, "NETWORK-JUMP"),
            None
        );
        // Only the network-jump type may declare it; it may declare nothing else.
        for other in ["breakglass", "obs", "core", "acme"] {
            let not =
                declared_group_problem(t.path(), "zagros", other, false, "NETWORK-JUMP").unwrap();
            assert!(
                not.contains(&format!(
                    "NETWORK-JUMP is not a group a {other} type may declare"
                )),
                "{not}"
            );
        }
        for g in ["INFRA", "BREAKGLASS", "NETWORK", "PLATFORM-ADMIN", "P2P"] {
            assert!(
                declared_group_problem(t.path(), "zagros", "network-jump", false, g).is_some(),
                "{g}"
            );
        }
    }

    /// A federation-boundary node is placed in PEERING-EDGE by the membership
    /// declaration, never minted (ADR 1219; ADR 1275 Decision 4), where before
    /// it was refused at phases 1 and 10 (GB-430), at a joining site and at the
    /// founder's own site. Phase 10 mints a key with no group and waits for the
    /// placement (GB-456 otherwise). The same checks as for any declared group:
    /// the taxonomy has PEERING-EDGE, and a one-way rule lets PLATFORM-ADMIN
    /// reach it on SSH (ADR 1219's only reach in). PEERING-EDGE is the
    /// federation-boundary type's alone.
    #[test]
    fn a_federation_boundary_node_is_placed_in_peering_edge_not_minted() {
        let t = joiner_checkout();
        let acl = t.path().join("ops/ansible");
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: PLATFORM-ADMIN\n").unwrap();
        let ph = plan1(t.path(), &opts("zagros-b", "federation-boundary", "zagros")).unwrap();
        assert!(
            ph[0].n == 1
                && ph[0].cmd.contains(
                    "GB-431: --class federation-boundary declares the NetBird groups PEERING-EDGE"
                )
                && ph[0]
                    .cmd
                    .contains("the taxonomy of zagros has no PEERING-EDGE group"),
            "{}",
            ph[0].cmd
        );
        assert!(
            !ph.iter().any(|p| p.cmd.contains("mesh-enroll-host.yml")),
            "nothing minted"
        );
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: PEERING-EDGE\n    - suffix: PLATFORM-ADMIN\n").unwrap();
        std::fs::write(acl.join("netbird_acl_matrix.yml"), "netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules:\n    - {name: shell, sources: [PLATFORM-ADMIN], destinations: [PEERING-EDGE], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: false}\n").unwrap();
        // Its group is its own, so it declares the site facts its enrolment reads (GB-460).
        let ph = plan1(t.path(), &opts("zagros-b", "federation-boundary", "zagros")).unwrap();
        assert!(
            ph[0].n == 1
                && ph[0]
                    .cmd
                    .contains("GB-460: node-x, a --class federation-boundary machine at zagros-b"),
            "{}",
            ph[0].cmd
        );
        for (site, g) in [
            ("zagros-b", "zagros_b_federation_boundary_hosts"),
            ("zagros", "zagros_federation_boundary_hosts"),
        ] {
            let d = acl.join("group_vars").join(g);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("vars.yml"),
                format!("netbird_version: \"0.75.1\"\nsite_id: {site}\n"),
            )
            .unwrap();
        }
        for site in ["zagros-b", "zagros"] {
            let ph = plan1(t.path(), &opts(site, "federation-boundary", "zagros")).unwrap();
            assert!(
                !ph.iter()
                    .any(|p| p.cmd.contains("GB-430") || p.cmd.contains("GB-431")),
                "{site}: phases 1 and 10 pass: {:#?}",
                ph.iter()
                    .filter(|p| p.n <= 10)
                    .map(|p| (&p.n, &p.cmd))
                    .collect::<Vec<_>>()
            );
            assert!(
                !ph.iter()
                    .any(|p| p.n == 1 && p.kind == "GATE" && p.cmd.ends_with("exit 1")),
                "{site}: no refusal at phase 1"
            );
            let p10 = ph
                .iter()
                .find(|p| p.n == 10 && p.cmd.contains("mesh-enroll-host.yml"))
                .unwrap_or_else(|| panic!("{site}: a federation-boundary node enrols"));
            assert_eq!(p10.kind, "A", "{site}");
            assert!(
                p10.cmd
                    .contains("-e '{\"mesh_enroll_placed_group_names\":[\"ZG-PEERING-EDGE\"]}'"),
                "{site}: {}",
                p10.cmd
            );
            assert!(
                !p10.cmd.contains("mesh_enroll_group_names")
                    && !p10.cmd.contains("mesh_enroll_groups_from_peer")
                    && !names(&t, &p10.cmd, "P2P"),
                "{site}: the key carries no group: {}",
                p10.cmd
            );
            assert!(
                p10.label.contains("with no group") && p10.label.contains("GB-456"),
                "{site}: {}",
                p10.label
            );
        }
        for other in ["obs", "breakglass", "core", "acme", "simple-boundary"] {
            let not =
                declared_group_problem(t.path(), "zagros", other, false, "PEERING-EDGE").unwrap();
            assert!(
                not.contains(&format!(
                    "PEERING-EDGE is not a group a {other} type may declare"
                )),
                "{not}"
            );
        }
        assert!(
            declared_group_problem(t.path(), "zagros", "federation-boundary", false, "INFRA")
                .is_some(),
            "never the substrate tier"
        );
        assert!(
            PLACED_GROUPS
                .iter()
                .all(|g| DECLARABLE_GROUPS.iter().any(|(d, _)| d == g)),
            "a placed group is a declarable one"
        );
    }

    /// A simple-boundary node joins its account's SIMPLE-BOUNDARY group and a
    /// network-tap node its TAP group, each alone (ADR 1275 2a and 2b), where
    /// before both were refused at phase 10 (GB-430). Each class is its own
    /// type's: no other type, an overlay's included, may declare it. The same
    /// checks as for any declared group: the taxonomy has the class, and a
    /// one-way rule lets PLATFORM-ADMIN reach it at least on SSH.
    #[test]
    fn a_simple_boundary_and_a_network_tap_node_join_their_own_class() {
        for (class, suffix) in [
            ("simple-boundary", "SIMPLE-BOUNDARY"),
            ("network-tap", "TAP"),
        ] {
            let t = joiner_checkout();
            let acl = t.path().join("ops/ansible");
            std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: PLATFORM-ADMIN\n").unwrap();
            let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
            assert!(
                ph[0].n == 1
                    && ph[0].cmd.contains(&format!(
                        "GB-431: --class {class} declares the NetBird groups {suffix}"
                    ))
                    && ph[0]
                        .cmd
                        .contains(&format!("the taxonomy of zagros has no {suffix} group")),
                "{class}: {}",
                ph[0].cmd
            );
            assert!(
                !ph.iter().any(|p| p.cmd.contains("mesh-enroll-host.yml")),
                "{class}: nothing minted"
            );
            std::fs::write(acl.join("netbird_acl_taxonomy.yml"), format!("netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: {suffix}\n    - suffix: PLATFORM-ADMIN\n")).unwrap();
            let matrix = |rule: String| {
                std::fs::write(acl.join("netbird_acl_matrix.yml"), format!("netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules:\n    - {rule}\n")).unwrap()
            };
            // A rule from the class to PLATFORM-ADMIN is not the admin reaching the node.
            matrix(format!("{{name: out, sources: [{suffix}], destinations: [PLATFORM-ADMIN], protocol: all, action: accept, bidirectional: false}}"));
            let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
            assert!(ph[0].n == 1 && ph[0].cmd.contains(&format!("no rule of the rule intents of zagros declares PLATFORM-ADMIN reaching {suffix}")), "{class}: {}", ph[0].cmd);
            matrix(format!("{{name: ssh, sources: [PLATFORM-ADMIN], destinations: [{suffix}], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: false}}"));
            let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
            assert!(
                !ph.iter().any(|p| p.cmd.contains("GB-43")),
                "{class}: {}",
                ph[0].cmd
            );
            let p10 = ph
                .iter()
                .find(|p| p.n == 10 && p.cmd.contains("mesh-enroll-host.yml"))
                .unwrap_or_else(|| panic!("{class} enrols"));
            assert!(
                p10.cmd.contains(&format!(
                    "-e '{{\"mesh_enroll_group_names\":[\"ZG-{suffix}\"]}}'"
                )),
                "{class}: {}",
                p10.cmd
            );
            assert!(
                !ph.iter()
                    .any(|p| p.cmd.contains("mesh_enroll_groups_from_peer")
                        || names(&t, &p.cmd, "P2P")),
                "{class}: never the founder peer's groups, never P2P"
            );
            for other in [
                "obs",
                "breakglass",
                "core",
                "acme",
                "simple-boundary",
                "network-tap",
                "vendor-gateway",
            ]
            .into_iter()
            .filter(|o| *o != class)
            {
                let not = declared_group_problem(t.path(), "zagros", other, false, suffix).unwrap();
                assert!(
                    not.contains(&format!(
                        "{suffix} is not a group a {other} type may declare"
                    )),
                    "{not}"
                );
            }
            assert!(
                declared_group_problem(t.path(), "zagros", class, false, "INFRA").is_some(),
                "{class}: never the substrate tier"
            );
        }
    }

    /// A vendor-gateway node joins its account's VENDOR-GATEWAY group alone
    /// (ADR 1275 2f), where before it was refused at phase 10 (GB-430). The
    /// class is never delegable and is its own type's: no other type may
    /// declare it, and an overlay's type never does (a reserved tier, 2e). The
    /// same checks as for any declared group: the taxonomy has the class, and a
    /// one-way rule lets PLATFORM-ADMIN reach it at least on SSH.
    #[test]
    fn a_vendor_gateway_node_joins_vendor_gateway_alone() {
        let (class, suffix) = ("vendor-gateway", "VENDOR-GATEWAY");
        let t = joiner_checkout();
        let acl = t.path().join("ops/ansible");
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: PLATFORM-ADMIN\n").unwrap();
        let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
        assert!(
            ph[0].n == 1
                && ph[0].cmd.contains(&format!(
                    "GB-431: --class {class} declares the NetBird groups {suffix}"
                ))
                && ph[0]
                    .cmd
                    .contains(&format!("the taxonomy of zagros has no {suffix} group")),
            "{}",
            ph[0].cmd
        );
        assert!(
            !ph.iter().any(|p| p.cmd.contains("mesh-enroll-host.yml")),
            "nothing minted"
        );
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), format!("netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: {suffix}\n    - suffix: PLATFORM-ADMIN\n")).unwrap();
        let matrix = |rule: String| {
            std::fs::write(acl.join("netbird_acl_matrix.yml"), format!("netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules:\n    - {rule}\n")).unwrap()
        };
        // A rule from the class to PLATFORM-ADMIN is not the admin reaching the node.
        matrix(format!("{{name: out, sources: [{suffix}], destinations: [PLATFORM-ADMIN], protocol: all, action: accept, bidirectional: false}}"));
        let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
        assert!(ph[0].n == 1 && ph[0].cmd.contains(&format!("no rule of the rule intents of zagros declares PLATFORM-ADMIN reaching {suffix}")), "{}", ph[0].cmd);
        // A bidirectional SSH rule would let the node open connections to admins' devices.
        matrix(format!("{{name: ssh, sources: [PLATFORM-ADMIN], destinations: [{suffix}], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: true}}"));
        let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
        assert!(
            ph[0].n == 1 && ph[0].cmd.contains("GB-431"),
            "{}",
            ph[0].cmd
        );
        matrix(format!("{{name: ssh, sources: [PLATFORM-ADMIN], destinations: [{suffix}], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: false}}"));
        let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
        assert!(!ph.iter().any(|p| p.cmd.contains("GB-43")), "{}", ph[0].cmd);
        let p10 = ph
            .iter()
            .find(|p| p.n == 10 && p.cmd.contains("mesh-enroll-host.yml"))
            .expect("vendor-gateway enrols");
        assert!(
            p10.cmd.contains(&format!(
                "-e '{{\"mesh_enroll_group_names\":[\"ZG-{suffix}\"]}}'"
            )),
            "{}",
            p10.cmd
        );
        assert!(!ph.iter().any(|p| p.cmd.contains("mesh_enroll_groups_from_peer") || names(&t, &p.cmd, "P2P")), "never the founder peer's groups, never P2P");
        for other in [
            "obs",
            "breakglass",
            "core",
            "simple-boundary",
            "network-tap",
            "first-bite",
            "goat-processors",
        ] {
            let not = declared_group_problem(t.path(), "zagros", other, false, suffix).unwrap();
            assert!(
                not.contains(&format!(
                    "{suffix} is not a group a {other} type may declare"
                )),
                "{not}"
            );
        }
        let not = declared_group_problem(t.path(), "zagros", "acme", true, suffix).unwrap();
        assert!(
            not.contains(&format!("{suffix} is one of goatcore's reserved tiers")),
            "an overlay's type: {not}"
        );
        for other in ["INFRA", "TAP", "SIMPLE-BOUNDARY", "PLATFORM-ADMIN"] {
            assert!(
                declared_group_problem(t.path(), "zagros", class, false, other).is_some(),
                "{other}: not vendor-gateway's"
            );
        }
    }

    /// A goatrope node declares TAP, network-tap's class (ADR 1275 2b as its
    /// amendment reads: goatrope declares TAP while it declares no relay, and
    /// GB-605 refuses one that does), held to the same checks: the taxonomy
    /// has TAP, and a one-way rule lets PLATFORM-ADMIN reach it at least on
    /// SSH. No other type may declare TAP, an overlay's included, and goatrope
    /// declares no other class.
    #[test]
    fn a_goatrope_node_may_declare_tap_and_no_other_class() {
        let t = joiner_checkout();
        let acl = t.path().join("ops/ansible");
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: PLATFORM-ADMIN\n").unwrap();
        assert!(
            declared_group_problem(t.path(), "zagros", "goatrope", false, "TAP")
                .unwrap()
                .contains("the taxonomy of zagros has no TAP group")
        );
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: TAP\n    - suffix: PLATFORM-ADMIN\n").unwrap();
        std::fs::write(acl.join("netbird_acl_matrix.yml"), "netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules:\n    - {name: ssh, sources: [PLATFORM-ADMIN], destinations: [TAP], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: false}\n").unwrap();
        assert_eq!(
            declared_group_problem(t.path(), "zagros", "goatrope", false, "TAP"),
            None
        );
        assert_eq!(
            declared_group_problem(t.path(), "zagros", "network-tap", false, "TAP"),
            None
        );
        for other in ["first-bite", "obs", "vendor-gateway", "acme"] {
            let not = declared_group_problem(t.path(), "zagros", other, false, "TAP").unwrap();
            assert!(
                not.contains(&format!("TAP is not a group a {other} type may declare"))
                    && not.contains("TAP for network-tap and goatrope only"),
                "{not}"
            );
        }
        assert!(
            declared_group_problem(t.path(), "zagros", "acme", true, "TAP")
                .unwrap()
                .contains("TAP is one of goatcore's reserved tiers")
        );
        for g in ["INFRA", "FIRST-BITE", "SIMPLE-BOUNDARY", "VENDOR-GATEWAY"] {
            assert!(
                declared_group_problem(t.path(), "zagros", "goatrope", false, g)
                    .unwrap()
                    .contains(&format!("{g} is not a group a goatrope type may declare")),
                "{g}"
            );
        }
    }

    /// A scapegoat node joins its account's SCAPEGOAT group alone (ADR 1300),
    /// where before it was refused at phase 1 (GB-430). The class has
    /// VENDOR-GATEWAY's shape: never delegable, its own type's alone, and a
    /// reserved tier no overlay's type declares. The same checks as for any
    /// declared group: the taxonomy has the class, and a one-way rule lets
    /// PLATFORM-ADMIN reach it at least on SSH.
    #[test]
    fn a_scapegoat_node_joins_scapegoat_alone() {
        let (class, suffix) = ("scapegoat", "SCAPEGOAT");
        let t = joiner_checkout();
        let acl = t.path().join("ops/ansible");
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: PLATFORM-ADMIN\n").unwrap();
        let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
        assert!(
            ph[0].n == 1
                && ph[0].cmd.contains(&format!(
                    "GB-431: --class {class} declares the NetBird groups {suffix}"
                ))
                && ph[0]
                    .cmd
                    .contains(&format!("the taxonomy of zagros has no {suffix} group")),
            "{}",
            ph[0].cmd
        );
        assert!(
            !ph.iter().any(|p| p.cmd.contains("mesh-enroll-host.yml")),
            "nothing minted"
        );
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), format!("netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: {suffix}\n    - suffix: PLATFORM-ADMIN\n")).unwrap();
        let matrix = |rule: String| {
            std::fs::write(acl.join("netbird_acl_matrix.yml"), format!("netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules:\n    - {rule}\n")).unwrap()
        };
        matrix(format!("{{name: ssh, sources: [PLATFORM-ADMIN], destinations: [{suffix}], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: true}}"));
        let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
        assert!(
            ph[0].n == 1 && ph[0].cmd.contains("GB-431"),
            "a bidirectional rule: {}",
            ph[0].cmd
        );
        matrix(format!("{{name: ssh, sources: [PLATFORM-ADMIN], destinations: [{suffix}], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: false}}"));
        let ph = plan1(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
        assert!(!ph.iter().any(|p| p.cmd.contains("GB-43")), "{}", ph[0].cmd);
        let p10 = ph
            .iter()
            .find(|p| p.n == 10 && p.cmd.contains("mesh-enroll-host.yml"))
            .expect("scapegoat enrols");
        assert!(
            p10.cmd.contains(&format!(
                "-e '{{\"mesh_enroll_group_names\":[\"ZG-{suffix}\"]}}'"
            )),
            "{}",
            p10.cmd
        );
        assert!(!ph.iter().any(|p| p.cmd.contains("mesh_enroll_groups_from_peer") || names(&t, &p.cmd, "P2P")), "never the founder peer's groups, never P2P");
        for other in [
            "obs",
            "breakglass",
            "core",
            "simple-boundary",
            "network-tap",
            "first-bite",
            "goat-processors",
            "vendor-gateway",
            "goatrope",
        ] {
            let not = declared_group_problem(t.path(), "zagros", other, false, suffix).unwrap();
            assert!(
                not.contains(&format!(
                    "{suffix} is not a group a {other} type may declare"
                )),
                "{not}"
            );
        }
        let not = declared_group_problem(t.path(), "zagros", "acme", true, suffix).unwrap();
        assert!(
            not.contains(&format!("{suffix} is one of goatcore's reserved tiers")),
            "an overlay's type: {not}"
        );
        for other in ["INFRA", "VENDOR-GATEWAY", "TAP", "PLATFORM-ADMIN"] {
            assert!(
                declared_group_problem(t.path(), "zagros", class, false, other).is_some(),
                "{other}: not scapegoat's"
            );
        }
    }

    /// A private overlay's type declares a group of its site's own taxonomy
    /// (ADR 1275 2e): only one the site's taxonomy has, never one of
    /// goatcore's reserved tiers, and only where a one-way rule lets
    /// PLATFORM-ADMIN reach it at least on SSH, the checks GB-431 makes of
    /// goatcore's own classes. The same group from a type of goatcore's is
    /// refused, as before.
    #[test]
    fn a_private_overlays_type_declares_a_group_of_its_sites_own_taxonomy() {
        let t = joiner_checkout();
        let acl = t.path().join("ops/ansible");
        let overlay = t.path().join("ops/goatbuilder/overlay/targets");
        std::fs::create_dir_all(&overlay).unwrap();
        let declare = |group: &str| {
            std::fs::write(overlay.join("acme-gauge.yaml"), format!("schema: goatbuilder-target/v1\ntype: acme-gauge\nfamilies: [host-class]\nmesh_groups: [{group}]\nphases:\n  - label: the gauge\n    skip: \"nothing to install here\"\n")).unwrap();
        };
        let gate = || plan1(t.path(), &opts("zagros-b", "acme-gauge", "zagros")).unwrap();
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: PLATFORM-ADMIN\n    - suffix: SENSOR-FEED\n    - suffix: FUSION\n").unwrap();
        let matrix = |rule: &str| {
            std::fs::write(acl.join("netbird_acl_matrix.yml"), format!("netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules:\n    - {rule}\n")).unwrap()
        };
        // A group of the site's own taxonomy, with no rule letting PLATFORM-ADMIN in: refused.
        declare("SENSOR-FEED");
        matrix("{name: out, sources: [SENSOR-FEED], destinations: [INFRA], protocol: all, action: accept, bidirectional: false}");
        let ph = gate();
        assert!(ph[0].n == 1 && ph[0].cmd.contains("GB-431: --class acme-gauge declares the NetBird groups SENSOR-FEED") && ph[0].cmd.contains("no rule of the rule intents of zagros declares PLATFORM-ADMIN reaching SENSOR-FEED"), "{}", ph[0].cmd);
        // With the one-way SSH rule: minted with that group alone.
        matrix("{name: ssh, sources: [PLATFORM-ADMIN], destinations: [SENSOR-FEED, FUSION], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: false}");
        let ph = gate();
        assert!(!ph.iter().any(|p| p.cmd.contains("GB-43")), "{}", ph[0].cmd);
        let p10 = ph
            .iter()
            .find(|p| p.n == 10 && p.cmd.contains("mesh-enroll-host.yml"))
            .expect("it enrols");
        assert!(
            p10.cmd
                .contains("-e '{\"mesh_enroll_group_names\":[\"ZG-SENSOR-FEED\"]}'"),
            "{}",
            p10.cmd
        );
        // A group the site's taxonomy lacks: refused.
        declare("SENSOR-TASKING");
        assert!(gate()[0]
            .cmd
            .contains("the taxonomy of zagros has no SENSOR-TASKING group"));
        // A reserved tier, even one the taxonomy has and the rules reach: refused.
        for reserved in RESERVED_GROUPS {
            declare(reserved);
            let ph = gate();
            assert!(
                ph[0].n == 1
                    && ph[0]
                        .cmd
                        .contains(&format!("{reserved} is one of goatcore"))
                    && ph[0].cmd.contains("reserved tiers (INFRA, BREAKGLASS"),
                "{reserved}: {}",
                ph[0].cmd
            );
            assert!(
                !ph.iter().any(|p| p.cmd.contains("mesh-enroll-host.yml")),
                "{reserved}: nothing minted"
            );
        }
        // A tier of people, a person's capability or device, or a holding lane: refused.
        for person in PERSON_TIERS.iter().copied().chain([
            "PROBATION-DEVELOPER",
            "PROBATION-POD",
            "QUARANTINED",
        ]) {
            declare(person);
            let ph = gate();
            assert!(
                ph[0].n == 1
                    && ph[0].cmd.contains(&format!("{person} is a"))
                    && ph[0].cmd.contains("ADR 1275 2e"),
                "{person}: {}",
                ph[0].cmd
            );
            assert!(
                !ph.iter().any(|p| p.cmd.contains("mesh-enroll-host.yml")),
                "{person}: nothing minted"
            );
        }
        // The reserved tiers are exactly the groups goatcore's own types declare.
        let mut own: Vec<&str> = DECLARABLE_GROUPS.iter().map(|(g, _)| *g).collect();
        own.sort_unstable();
        own.dedup();
        let mut reserved = RESERVED_GROUPS.to_vec();
        reserved.sort_unstable();
        assert_eq!(own, reserved);
        // A type of goatcore's declaring the same site group is still refused.
        assert!(
            declared_group_problem(t.path(), "zagros", "obs", false, "SENSOR-FEED")
                .unwrap()
                .contains("is not a group a obs type may declare")
        );
        assert_eq!(
            declared_group_problem(t.path(), "zagros", "acme-gauge", true, "SENSOR-FEED"),
            None
        );
    }

    /// A goat-processors node joins its account's FUSION group and no other
    /// (ADR 1275 2d), where before it was refused at phase 10 (GB-430). The
    /// same checks as for any declared group: the taxonomy has FUSION, and a
    /// rule declares PLATFORM-ADMIN reaching it one way, at least on SSH,
    /// which is how join-node finishes the node in phases 11 to 14. FUSION is
    /// goat-processors' alone: obs, breakglass and an overlay's type may not
    /// declare it.
    #[test]
    fn a_goat_processors_node_joins_fusion_and_no_other_group() {
        let t = joiner_checkout();
        let acl = t.path().join("ops/ansible");
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: PLATFORM-ADMIN\n").unwrap();
        let ph = plan1(t.path(), &opts("zagros-b", "goat-processors", "zagros")).unwrap();
        assert!(
            ph[0].n == 1
                && ph[0]
                    .cmd
                    .contains("GB-431: --class goat-processors declares the NetBird groups FUSION")
                && ph[0]
                    .cmd
                    .contains("the taxonomy of zagros has no FUSION group"),
            "{}",
            ph[0].cmd
        );
        assert!(
            !ph.iter().any(|p| p.cmd.contains("mesh-enroll-host.yml")),
            "nothing minted"
        );
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: FUSION\n    - suffix: PLATFORM-ADMIN\n").unwrap();
        let matrix = |rule: &str| {
            std::fs::write(acl.join("netbird_acl_matrix.yml"), format!("netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules:\n    - {rule}\n")).unwrap()
        };
        // A rule whose ports leave out SSH is not the admin reaching the node.
        matrix("{name: web, sources: [PLATFORM-ADMIN], destinations: [FUSION], protocol: tcp, ports: [\"443\"], action: accept, bidirectional: false}");
        let ph = plan1(t.path(), &opts("zagros-b", "goat-processors", "zagros")).unwrap();
        assert!(
            ph[0].n == 1
                && ph[0].cmd.contains(
                    "no rule of the rule intents of zagros declares PLATFORM-ADMIN reaching FUSION"
                ),
            "{}",
            ph[0].cmd
        );
        let admin = "{name: ssh, sources: [PLATFORM-ADMIN], destinations: [FUSION], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: false}";
        // The admin reaching it is not enough: INFRA must reach it on tcp 22
        // too (ADR 1275 2d), so a site whose FUSION rules narrow that reach is
        // refused before the node changes. A rule whose ports leave out SSH, a
        // drop rule and another tier reaching it do not count.
        for infra in ["", "\n    - {name: web, sources: [INFRA], destinations: [FUSION], protocol: tcp, ports: [\"443\"], action: accept, bidirectional: false}", "\n    - {name: drop, sources: [INFRA], destinations: [FUSION], protocol: tcp, ports: [\"22\"], action: drop, bidirectional: false}", "\n    - {name: dev, sources: [DEVELOPER], destinations: [FUSION], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: false}"] {
            matrix(&format!("{admin}{infra}"));
            let ph = plan1(t.path(), &opts("zagros-b", "goat-processors", "zagros")).unwrap();
            assert!(ph[0].n == 1 && ph[0].cmd.contains("GB-431: --class goat-processors declares the NetBird groups FUSION") && ph[0].cmd.contains("no rule of the rule intents of zagros lets INFRA reach FUSION on tcp 22"), "{infra}: {}", ph[0].cmd);
            assert!(!ph.iter().any(|p| p.cmd.contains("mesh-enroll-host.yml")), "nothing minted");
        }
        // INFRA on any port, or on SSH (either direction flag: the rule gives
        // INFRA the reach both ways or one), is the reach.
        for infra in ["{name: infra-ssh, sources: [INFRA], destinations: [FUSION], protocol: tcp, ports: [\"22\"], action: accept, bidirectional: false}", "{name: infra-all, sources: [INFRA], destinations: [PLATFORM-ADMIN, FUSION], protocol: all, action: accept, bidirectional: true}"] {
            matrix(&format!("{admin}\n    - {infra}"));
            let ph = plan1(t.path(), &opts("zagros-b", "goat-processors", "zagros")).unwrap();
            assert!(!ph.iter().any(|p| p.cmd.contains("GB-43")), "{infra}: {}", ph[0].cmd);
            assert!(ph.iter().any(|p| p.n == 10 && p.cmd.contains("mesh-enroll-host.yml")), "{infra}: enrols");
        }
        let ph = plan1(t.path(), &opts("zagros-b", "goat-processors", "zagros")).unwrap();
        let p10 = ph
            .iter()
            .find(|p| p.n == 10 && p.cmd.contains("mesh-enroll-host.yml"))
            .expect("goat-processors enrols");
        assert!(
            p10.cmd
                .contains("-e '{\"mesh_enroll_group_names\":[\"ZG-FUSION\"]}'"),
            "{}",
            p10.cmd
        );
        assert!(!ph.iter().any(|p| p.cmd.contains("mesh_enroll_groups_from_peer") || names(&t, &p.cmd, "P2P")), "never the founder peer's groups, never P2P");
        for other in ["obs", "breakglass", "core", "acme"] {
            let not = declared_group_problem(t.path(), "zagros", other, false, "FUSION").unwrap();
            assert!(
                not.contains(&format!("FUSION is not a group a {other} type may declare")),
                "{not}"
            );
        }
        assert!(
            declared_group_problem(t.path(), "zagros", "goat-processors", false, "INFRA").is_some(),
            "never the substrate tier"
        );
        assert!(declared_group_problem(
            t.path(),
            "zagros",
            "goat-processors",
            false,
            "PLATFORM-ADMIN"
        )
        .is_some());
    }
}
