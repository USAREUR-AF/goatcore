//! The site's SPIRE server: trust domain, declared hosts and phase 13 steps.

use super::*;

/// A site's SPIRE trust domain as the spire role resolves it, with the group
/// it is set in: `spire_trust_domain` from the site's group, else from
/// `group_vars/all`, else the role default `<site_id>.<site_dns_zone>`, the
/// zone falling back to the founder's group as join-node's does. `None` when
/// it is templated or cannot be derived: nothing is refused on a guess.
pub(super) fn spire_trust_domain_of(
    repo: &Path,
    group: &str,
    founder_group: &str,
) -> Option<(String, String)> {
    let lit =
        |v: String| Some(v).filter(|v| !v.is_empty() && !v.contains("{{") && !v.contains("{%"));
    if let Some(v) = group_raw(repo, group, "spire_trust_domain") {
        return lit(v).map(|v| (v, format!("group_vars/{group}")));
    }
    if let Some(v) = group_raw(repo, "all", "spire_trust_domain") {
        return lit(v).map(|v| (v, "group_vars/all".to_string()));
    }
    let site_id = lit(group_raw(repo, group, "site_id")?)?;
    let zone = lit(group_raw(repo, group, "site_dns_zone")
        .or_else(|| group_raw(repo, founder_group, "site_dns_zone"))?)?;
    Some((
        format!("{site_id}.{zone}"),
        "the spire role's default, <site_id>.<site_dns_zone>".to_string(),
    ))
}

/// ADR 1164 D1: every site runs its own SPIRE trust domain. A joining site
/// whose name resolves to the founder's would mint a second CA inside the
/// founder's trust domain, and the two sites could not federate. That is a
/// name set for the whole goatnet (in `group_vars/all`, or the same name in
/// both sites' groups), and the join is refused before any phase (GB-464).
pub(super) fn refuse_shared_spire_trust_domain(
    repo: &Path,
    site: &str,
    site_group: &str,
    founder: &str,
    founder_group: &str,
) -> Result<()> {
    let (Some((ours, from)), Some((theirs, _))) = (
        spire_trust_domain_of(repo, site_group, founder_group),
        spire_trust_domain_of(repo, founder_group, founder_group),
    ) else {
        return Ok(());
    };
    if ours != theirs {
        return Ok(());
    }
    Err(goat_errors::coded("GB-464", format!("{site} would run SPIRE under {founder}'s trust domain {ours} (set in {from}): every site runs its own (ADR 1164). Set spire_trust_domain in each site's own group_vars, or leave it unset so each derives <site_id>.<site_dns_zone>, and remove it from group_vars/all")).into())
}

/// A group's raw list value of `key`, merged as [`group_raw`] merges.
fn group_list(repo: &Path, group: &str, key: &str) -> Option<Vec<String>> {
    let gv = repo.join("ops/ansible/group_vars");
    let mut files = vec![
        gv.join(format!("{group}.yml")),
        gv.join(format!("{group}.yaml")),
    ];
    if let Ok(rd) = std::fs::read_dir(gv.join(group)) {
        let mut more: Vec<_> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml"))
            .collect();
        more.sort();
        files.extend(more);
    }
    files
        .iter()
        .rev()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .filter_map(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
        .find_map(|d| {
            d.get(key).and_then(|v| v.as_sequence()).map(|s| {
                s.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
        })
}

/// What the joining site's group_vars must declare so its data router admits
/// the SVIDs its own SPIRE server issues, and keeps admitting them as that
/// server's CA rotates: the server's CA among the router's extra trust roots,
/// and the router's trust file and container as the ones spire-trust-sync
/// writes and restarts. Each is what goatlite declares for a founder. Each
/// line it lacks, as the line to add; empty when all are declared.
fn site_spire_undeclared(repo: &Path, site_group: &str, stack: &str) -> Vec<String> {
    let data = group_raw(repo, site_group, "spire_data_dir")
        .unwrap_or_else(|| "/opt/spire/data".to_string());
    let ca = format!("{data}/server/spire-ca.pem");
    let trust = format!("/etc/{stack}/tls/ca-root-cert.pem");
    let router = format!("{stack}-router");
    let mut missing = Vec::new();
    if !group_list(repo, site_group, "goat_zenoh_extra_ca_paths").is_some_and(|l| l.contains(&ca)) {
        missing.push(format!("goat_zenoh_extra_ca_paths: [\"{ca}\"]"));
    }
    if group_raw(repo, site_group, "spire_trust_sync_router_trust_file").as_deref()
        != Some(trust.as_str())
    {
        missing.push(format!("spire_trust_sync_router_trust_file: \"{trust}\""));
    }
    if !group_list(repo, site_group, "spire_trust_sync_restart_containers")
        .is_some_and(|l| l.contains(&router))
    {
        missing.push(format!(
            "spire_trust_sync_restart_containers: [\"{router}\"]"
        ));
    }
    missing
}

/// The SPIRE federation settings a joining site carries beyond its federation
/// with its founder (ADR 1164 D2), each with the group that sets it (the
/// site's own, else `all`): a spire_federates_with entry for any trust domain
/// but the founder's (`founder_td`; when it cannot be read, every entry, since
/// none can be shown to be the founder's), and a list of federated edges, live or
/// retired, that is not empty. A templated value is counted: it cannot be shown
/// to be empty.
fn site_spire_federation_carried(
    repo: &Path,
    site_group: &str,
    founder_td: Option<&str>,
) -> Vec<String> {
    use serde_yaml::Value;
    let set = |k: &str| {
        group_value(repo, site_group, k)
            .map(|v| (v, site_group))
            .or_else(|| group_value(repo, "all", k).map(|v| (v, "all")))
    };
    let on = |v: &Value| match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(t) => !t.trim().is_empty() && !t.trim().eq_ignore_ascii_case("false"),
        Value::Sequence(l) => !l.is_empty(),
        Value::Mapping(m) => !m.is_empty(),
        _ => true,
    };
    let mut carried = Vec::new();
    if let Some((v, g)) = set("spire_federates_with") {
        match &v {
            Value::Sequence(entries) => {
                for e in entries {
                    let td = e
                        .get("trust_domain")
                        .and_then(|t| t.as_str())
                        .map(|t| t.trim().trim_start_matches("spiffe://").to_string());
                    match (td, founder_td) {
                        (Some(td), Some(f)) if td == f => {}
                        (td, None) => carried.push(format!("a spire_federates_with entry for {} (group_vars/{g}), which cannot be shown to be the founder's: the founder's SPIRE trust domain cannot be read from its group_vars", td.unwrap_or_else(|| "no trust_domain".to_string()))),
                        (td, Some(_)) => carried.push(format!("a spire_federates_with entry for {} (group_vars/{g})", td.unwrap_or_else(|| "no trust_domain".to_string()))),
                    }
                }
            }
            other if on(other) => carried.push(format!("spire_federates_with (group_vars/{g})")),
            _ => {}
        }
    }
    for k in [
        "spire_trust_sync_federated_edges",
        "spire_trust_sync_federated_edges_retired",
    ] {
        if let Some((v, g)) = set(k) {
            if on(&v) {
                carried.push(format!("{k} (group_vars/{g})"));
            }
        }
    }
    carried
}

/// The hosts of `group` in the base inventory (`inventory/mgmt-hosts.ini`),
/// in its order, each with its router_role as Ansible takes it:
/// `host_vars/<host>.yml` over its inventory line, over the group's
/// group_vars, over `group_vars/all`.
pub(super) fn site_group_hosts(repo: &Path, group: &str) -> Vec<(String, Option<String>)> {
    let a = repo.join("ops/ansible");
    let Ok(text) = std::fs::read_to_string(a.join("inventory/mgmt-hosts.ini")) else {
        return Vec::new();
    };
    let grouped = [group, "all"]
        .iter()
        .find_map(|g| group_value(repo, g, "router_role"))
        .and_then(|v| v.as_str().map(str::to_string));
    let mut section = String::new();
    let mut hosts = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(h) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = h.trim().to_string();
            continue;
        }
        if section != group {
            continue;
        }
        let mut words = line.split_whitespace();
        let Some(host) = words.next() else { continue };
        let inline = words
            .find_map(|w| w.strip_prefix("router_role="))
            .map(|r| r.trim_matches(['"', '\'']).to_string());
        let pinned = ["yml", "yaml"]
            .iter()
            .filter_map(|x| std::fs::read_to_string(a.join(format!("host_vars/{host}.{x}"))).ok())
            .filter_map(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
            .find_map(|d| {
                d.get("router_role")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            });
        hosts.push((
            host.to_string(),
            pinned.or(inline).or_else(|| grouped.clone()),
        ));
    }
    hosts
}

/// The router_role A host beside `node` when `node` is the second core of its
/// site, its streaming standby: `node`'s own router_role is B and exactly one
/// other host of `site_group` is A ([`site_group_hosts`]). None otherwise.
pub(super) fn standby_primary(repo: &Path, site_group: &str, node: &str) -> Option<String> {
    let hosts = site_group_hosts(repo, site_group);
    let role =
        |r: &Option<String>, want: &str| r.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(want));
    if !hosts.iter().any(|(h, r)| h == node && role(r, "B")) {
        return None;
    }
    let a: Vec<&String> = hosts
        .iter()
        .filter(|(h, r)| h != node && role(r, "A"))
        .map(|(h, _)| h)
        .collect();
    (a.len() == 1).then(|| a[0].clone())
}

/// A port a site's host publishes: the site's group's value, else `all`'s,
/// else `default`. None when it is templated or not a port number.
fn site_port(repo: &Path, site_group: &str, key: &str, default: Option<String>) -> Option<u16> {
    let v = group_value(repo, site_group, key).or_else(|| group_value(repo, "all", key));
    let text = match v {
        Some(serde_yaml::Value::Number(n)) => n.to_string(),
        Some(serde_yaml::Value::String(t)) => t,
        Some(_) => return None,
        None => default?,
    };
    text.trim().parse().ok()
}

/// What the gate before a joining site's SPIRE step says its datastore
/// password is for.
pub(super) const SITE_SPIRE_DB_FOR: &str = "the site's own SPIRE server keeps its registration entries and CA journal in a spire database on the site's Postgres, under this role password";

/// Phase 13's SPIRE step for a joining site's core node (gate row I3, ADR
/// 1164). The site runs its own SPIRE server and agent under its own trust
/// domain, so a site cut off from the others still issues its workloads'
/// SVIDs. It runs before the data router, so the router starts with the
/// server's CA among its trust roots. Refused when the plan is made unless
/// the site's group_vars wire that CA into the site's own router (GB-465;
/// not judged when the router's stack name cannot be read); a gate before it
/// refuses an unset or unresolved datastore password (GB-466).
#[allow(clippy::too_many_arguments)]
pub(super) fn site_spire(
    ev: &mut Vec<Phase>,
    repo: &Path,
    site: &str,
    site_group: &str,
    founder: &str,
    founder_group: &str,
    node: &str,
    upper: &str,
    pre: &str,
    inv: &str,
) -> Result<()> {
    // One SPIRE server per site, on its router_role A host (a second server at
    // a site is ADR 1236's): refused when another host of the site's group is
    // A, or when this node's own role is set and is not A.
    let hosts = site_group_hosts(repo, site_group);
    let is_a = |r: &Option<String>| r.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("A"));
    let other_a: Vec<&str> = hosts
        .iter()
        .filter(|(h, r)| h != node && is_a(r))
        .map(|(h, _)| h.as_str())
        .collect();
    let mine = hosts
        .iter()
        .find(|(h, _)| h == node)
        .and_then(|(_, r)| r.clone());
    if !other_a.is_empty() || mine.as_ref().is_some_and(|r| !r.eq_ignore_ascii_case("A")) {
        let listed = hosts
            .iter()
            .map(|(h, r)| format!("{h} (router_role {})", r.as_deref().unwrap_or("unset")))
            .collect::<Vec<_>>()
            .join(", ");
        let mine = mine.unwrap_or_else(|| "unset".to_string());
        return Err(goat_errors::coded("GB-483", format!("{site}'s group {site_group} holds {listed} in inventory/mgmt-hosts.ini, and {node} (router_role {mine}) is not the site's one router_role A host. A site runs one SPIRE server, one CA in its trust domain (ADR 1164; a second server at a site is ADR 1236's, proposed and not built), on the host whose router_role is A: a second core node would start a second CA. Run join-node for the site's A host; set router_role on each host's line or in host_vars so exactly one host of {site_group} is A. A second core of the site is its streaming standby: give it router_role B, and join-node builds it as one (GB-645, GB-644)")).into());
    }
    // The server's host port and the NetBird management container's are both
    // published on the core node: the same port fails phase 13 at docker's bind.
    let spire_default =
        std::fs::read_to_string(repo.join("ops/ansible/roles/spire/defaults/main.yml"))
            .ok()
            .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
            .and_then(|d| match d.get("spire_server_host_port") {
                Some(serde_yaml::Value::Number(n)) => Some(n.to_string()),
                Some(serde_yaml::Value::String(t)) => Some(t.clone()),
                _ => None,
            });
    // mgmt-host.yml's own default for the management container's port.
    let (spire_port, mgmt_port) = (
        site_port(repo, site_group, "spire_server_host_port", spire_default),
        site_port(
            repo,
            site_group,
            "mgmt_container_host_port",
            Some("8080".to_string()),
        ),
    );
    if let (Some(sp), Some(mp)) = (spire_port, mgmt_port) {
        if sp == mp {
            return Err(goat_errors::coded("GB-484", format!("{site}'s SPIRE server would publish host port {sp} (spire_server_host_port), which the NetBird management container on the same node already publishes (mgmt_container_host_port): phase 13 would stop at docker's bind. Set spire_server_host_port in group_vars/{site_group} to a free port, as goatlite does (8083)")).into());
        }
    }
    let founder_td = spire_trust_domain_of(repo, founder_group, founder_group).map(|(t, _)| t);
    let carried = site_spire_federation_carried(repo, site_group, founder_td.as_deref());
    if !carried.is_empty() {
        return Err(goat_errors::coded("GB-482", format!("{site} carries SPIRE federation settings beyond its federation with its founder: {}. A joining site's own SPIRE server federates with its founder's (ADR 1164 D2) and with nothing else in this step: with these, it would take other goatnets' bundles under a trust domain they do not federate with, and its trust sync would write trust files for edge routers only the founder runs. Remove them from the site's group_vars (a spire.yml copied from the founder carries them), keeping only the entry for the founder's trust domain{}", carried.join(", "), if founder_td.is_none() { ". The founder's SPIRE trust domain cannot be read, so no entry can be shown to be its: set spire_trust_domain plainly in the founder's group_vars, or its site_id and site_dns_zone, then run join-node again" } else { "" })).into());
    }
    let r = repo.display().to_string();
    let site_id = crate::federate::preflight::group_var(repo, site_group, "site_id")
        .unwrap_or_else(|| site.to_string());
    // A templated stack name, or a checkout without the router role's
    // defaults, gives no verdict here, as for GB-361: the plays decide.
    if let Some(stack) = crate::zenoh_stack::router_stack(repo, site_group, &site_id) {
        let missing = site_spire_undeclared(repo, site_group, &stack);
        if !missing.is_empty() {
            return Err(goat_errors::coded("GB-465", format!("{site} runs its own SPIRE server (ADR 1164), and its data router {stack}-router must trust that server's CA and be kept trusting it as the CA rotates; group_vars/{site_group}/ does not declare it. Add to group_vars/{site_group}/spire.yml: {}", missing.join("; "))).into());
        }
    }
    let td = spire_trust_domain_of(repo, site_group, founder_group)
        .map(|(t, _)| t)
        .unwrap_or_else(|| "<site_id>.<site_dns_zone>".to_string());
    // The same rules on the values Ansible resolves for the node: host_vars,
    // its inventory line and parent groups as well as the files read above.
    let founder_name = if founder.is_empty() {
        "the founder"
    } else {
        founder
    };
    let unread: Vec<&str> = [
        (
            site,
            spire_trust_domain_of(repo, site_group, founder_group).is_none(),
        ),
        (founder_name, founder_td.is_none()),
    ]
    .iter()
    .filter(|(_, u)| *u)
    .map(|(n, _)| *n)
    .collect();
    let mut how = founder_td
        .as_deref()
        .map(|t| format!(" --founder-td {}", sh_word(t)))
        .unwrap_or_default();
    if !unread.is_empty() {
        how.push_str(&format!(" --unread {}", sh_word(&unread.join(","))));
    }
    ev.push(p13("GATE", &format!("[spire] {node} carries no SPIRE federation beyond its founder's, on the values Ansible resolves for it (ansible-inventory --host: host_vars, its inventory line, its groups and all; GB-482, GB-468), before the site's SPIRE server is deployed"), format!("cd '{r}/ops/ansible' && python3 ../scripts/spire-federation-effective-check.py {} {}{how} {inv}", sh_word(site), sh_word(node))));
    let db = format!("{upper}_SPIRE_DB_PASS");
    ev.push(p13("GATE", &format!("[spire] the site's SPIRE datastore password ({db}) resolves, before its SPIRE server is deployed"), format!("'{r}/ops/scripts/with-secrets' '{r}/ops/scripts/require-secret.sh' GB-466 {} {}", sh_word(&db), sh_quote(SITE_SPIRE_DB_FOR))));
    ev.push(p13("A", &format!("[spire] the site's own SPIRE server and agent (spire-deploy.yml), limited to the node, under its own trust domain {td} (ADR 1164): a site cut off from the others still issues its workloads' identities. Before the data router, which trusts the server's CA"), format!("cd '{r}/ops/ansible' && {pre} {inv} spire-deploy.yml -e target={site_group} -l {node} -e spire_enabled=true -e 'postgres_superuser_password={{{{ lookup(\"env\", \"{upper}_PG_PASS\") }}}}' -e 'spire_db_password={{{{ lookup(\"env\", \"{db}\") }}}}'")));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// The site's SPIRE server publishes its host port beside the NetBird
    /// management container's on the same host: the same port is refused
    /// when the plan is made (GB-484), not left to a docker bind error in
    /// phase 13. Each port is the site's group's, else `all`'s, else its
    /// default (the spire role's, and mgmt-host.yml's 8080); a templated one
    /// is not judged.
    #[test]
    fn a_joiners_spire_port_on_the_management_port_is_refused() {
        let t = joiner_checkout();
        let a = t.path().join("ops/ansible");
        std::fs::write(
            a.join("group_vars/zagros_b_hosts/site.yml"),
            "site_id: zagros-b\n",
        )
        .unwrap();
        std::fs::create_dir_all(a.join("roles/spire/defaults")).unwrap();
        std::fs::write(
            a.join("roles/spire/defaults/main.yml"),
            "spire_server_host_port: \"8081\"\n",
        )
        .unwrap();
        let ports = |text: &str| {
            std::fs::write(a.join("group_vars/zagros_b_hosts/ports.yml"), text).unwrap();
            plan(t.path(), &opts("zagros-b", "core", "zagros"))
        };
        let code = |r: Result<Vec<Phase>>| {
            r.err().and_then(|e| {
                e.downcast_ref::<goat_errors::Coded>()
                    .map(|c| (c.code.clone(), c.to_string()))
            })
        };
        for (why, text) in [
            (
                "the management port on the spire role's default",
                "mgmt_container_host_port: \"8081\"\n",
            ),
            (
                "both set, one a number",
                "mgmt_container_host_port: 8083\nspire_server_host_port: \"8083\"\n",
            ),
            (
                "the spire port on the management default",
                "spire_server_host_port: \"8080\"\n",
            ),
        ] {
            let (c, m) = code(ports(text)).unwrap_or_else(|| panic!("{why}: not refused"));
            assert_eq!(c, "GB-484", "{why}: {m}");
            assert!(
                m.contains("spire_server_host_port") && m.contains("mgmt_container_host_port"),
                "{why}: {m}"
            );
        }
        for (why, text) in [
            ("defaults apart", ""),
            (
                "moved apart, as goatlite does",
                "mgmt_container_host_port: \"8081\"\nspire_server_host_port: \"8083\"\n",
            ),
            (
                "templated",
                "mgmt_container_host_port: \"{{ mgmt_port }}\"\n",
            ),
        ] {
            assert!(ports(text).is_ok(), "{why}");
        }
        // group_vars/all counts where the site's group sets nothing.
        std::fs::write(
            a.join("group_vars/all.yml"),
            "mgmt_container_host_port: \"8081\"\n",
        )
        .unwrap();
        assert_eq!(code(ports("")).map(|c| c.0).as_deref(), Some("GB-484"));
        std::fs::remove_file(a.join("group_vars/all.yml")).unwrap();
    }

    /// A site runs one SPIRE server, so one CA in its trust domain (a second
    /// server at a site is ADR 1236's, proposed and not built), on its
    /// router_role A host (its inventory line, or host_vars). A core node is
    /// refused (GB-483) before any phase when another host of the site's group
    /// in the base inventory is A, or when its own role is set and is not A.
    #[test]
    fn a_second_core_node_at_a_joining_site_runs_no_second_spire_server() {
        let t = joiner_checkout();
        let a = t.path().join("ops/ansible");
        std::fs::write(
            a.join("group_vars/zagros_b_hosts/site.yml"),
            "site_id: zagros-b\n",
        )
        .unwrap();
        std::fs::create_dir_all(a.join("inventory")).unwrap();
        std::fs::create_dir_all(a.join("host_vars")).unwrap();
        let core = |inv: &str| {
            std::fs::write(a.join("inventory/mgmt-hosts.ini"), inv).unwrap();
            plan(t.path(), &opts("zagros-b", "core", "zagros"))
        };
        let code = |r: Result<Vec<Phase>>| {
            r.err().and_then(|e| {
                e.downcast_ref::<goat_errors::Coded>()
                    .map(|c| (c.code.clone(), c.to_string()))
            })
        };
        // The node alone in its group, with or without a role: planned.
        assert!(core("[zagros_b_hosts]\nnode-x\n")
            .unwrap()
            .iter()
            .any(|p| p.cmd.contains("spire-deploy.yml")));
        // Other machines of the group with no role (a phone), the node not listed yet: planned.
        assert!(
            core("[zagros_b_hosts]\nzagros-b-phone-1\nzagros-b-core-1\n")
                .unwrap()
                .iter()
                .any(|p| p.cmd.contains("spire-deploy.yml"))
        );
        // The site's A host beside a B host: planned.
        assert!(core("[zagros_hosts]\nmgmt-a router_role=A\n[zagros_b_hosts]\nnode-x router_role=A site_name=zagros-b-a\nnode-y router_role=B\n").unwrap().iter().any(|p| p.cmd.contains("spire-deploy.yml")));
        for (why, inv) in [
            (
                "another host is A, the node has no role",
                "[zagros_b_hosts]\nnode-y router_role=A\nnode-x\n",
            ),
            (
                "another host is A, the node is not listed yet",
                "[zagros_b_hosts]\nnode-y router_role=A\n",
            ),
            (
                "the node is B, no host is A",
                "[zagros_b_hosts]\nnode-x router_role=B\nnode-y\n",
            ),
            (
                "two A hosts",
                "[zagros_b_hosts]\nnode-x router_role=A\nnode-y router_role=A\n",
            ),
        ] {
            let (c, m) = code(core(inv)).unwrap_or_else(|| panic!("{why}: not refused"));
            assert_eq!(c, "GB-483", "{why}: {m}");
            assert!(
                m.contains("node-y") && m.contains("router_role"),
                "{why}: {m}"
            );
        }
        // A role the site's group_vars (else all) give every host: two A hosts, refused;
        // the node alone with it: planned.
        for file in ["group_vars/zagros_b_hosts/roles.yml", "group_vars/all.yml"] {
            std::fs::write(a.join(file), "router_role: A\n").unwrap();
            let (c, m) = code(core("[zagros_b_hosts]\nnode-y\nnode-x\n"))
                .unwrap_or_else(|| panic!("role from {file}: not refused"));
            assert_eq!(c, "GB-483", "role from {file}: {m}");
            assert!(
                core("[zagros_b_hosts]\nnode-x\n").is_ok(),
                "role from {file}, one host"
            );
            std::fs::remove_file(a.join(file)).unwrap();
        }
        // The node is the site's B host beside its one A host: its streaming
        // standby, which runs no SPIRE server (the standby test below).
        assert!(
            !core("[zagros_b_hosts]\nnode-y router_role=A\nnode-x router_role=B\n")
                .unwrap()
                .iter()
                .any(|p| p.cmd.contains("spire-deploy.yml"))
        );
        // host_vars names the role over the inventory line.
        std::fs::write(a.join("host_vars/node-x.yml"), "router_role: A\n").unwrap();
        std::fs::write(a.join("host_vars/node-y.yml"), "router_role: B\n").unwrap();
        assert!(core("[zagros_b_hosts]\nnode-y router_role=A\nnode-x router_role=B\n").is_ok());
        std::fs::remove_file(a.join("host_vars/node-x.yml")).unwrap();
        std::fs::remove_file(a.join("host_vars/node-y.yml")).unwrap();
        // Other classes run no SPIRE, so are not judged.
        std::fs::write(
            a.join("inventory/mgmt-hosts.ini"),
            "[zagros_b_hosts]\nnode-y router_role=A\nnode-x router_role=B\n",
        )
        .unwrap();
        assert!(plan(t.path(), &opts("zagros-b", "obs", "zagros")).is_ok());
    }

    /// ADR 1164 D1: a joining site runs SPIRE under its own trust domain. A
    /// name that resolves to the founder's (set in group_vars/all, or the same
    /// name in both sites' groups) is refused before any phase (GB-464); a name
    /// of each site's own, derived or pinned, passes; a templated name is not
    /// judged; only the core node is.
    #[test]
    fn a_joiner_under_the_founders_spire_trust_domain_is_refused() {
        let t = joiner_checkout();
        let gv = t.path().join("ops/ansible/group_vars");
        let core = || plan(t.path(), &opts("zagros-b", "core", "zagros"));
        let code = |r: Result<Vec<Phase>>| {
            r.err().and_then(|e| {
                e.downcast_ref::<goat_errors::Coded>()
                    .map(|c| (c.code.clone(), c.to_string()))
            })
        };
        // Passing GB-464; GB-467 (the two servers' federation) may still refuse.
        let not_464 = |r: Result<Vec<Phase>>| {
            assert!(code(r).is_none_or(|(c, m)| c != "GB-464" || panic!("{m}")))
        };
        // Derived per site: site_id differs, so the names differ.
        std::fs::create_dir_all(gv.join("zagros_hosts")).unwrap();
        std::fs::write(
            gv.join("zagros_hosts/vars.yml"),
            "site_id: zagros\nsite_dns_zone: zagros.example.org\n",
        )
        .unwrap();
        std::fs::write(gv.join("zagros_b_hosts/site.yml"), "site_id: zagros-b\n").unwrap();
        not_464(core());
        // Each site pins its own name.
        std::fs::write(
            gv.join("zagros_hosts/spire.yml"),
            "spire_trust_domain: zagros.zagros.lan\n",
        )
        .unwrap();
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            "spire_trust_domain: zagros-b.zagros.lan\n",
        )
        .unwrap();
        not_464(core());
        // The same name in both sites' groups.
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            "spire_trust_domain: zagros.zagros.lan\n",
        )
        .unwrap();
        let (c, m) = code(core()).expect("refused");
        assert_eq!(c, "GB-464", "{m}");
        assert!(
            m.contains("zagros.zagros.lan") && m.contains("group_vars/zagros_b_hosts"),
            "{m}"
        );
        // Set once for the whole goatnet in group_vars/all.
        for f in ["zagros_hosts/spire.yml", "zagros_b_hosts/spire.yml"] {
            std::fs::remove_file(gv.join(f)).unwrap();
        }
        std::fs::create_dir_all(gv.join("all")).unwrap();
        std::fs::write(
            gv.join("all/spire.yml"),
            "spire_trust_domain: zagros.zagros.lan\n",
        )
        .unwrap();
        let (c, m) = code(core()).expect("refused");
        assert_eq!(c, "GB-464", "{m}");
        assert!(m.contains("set in group_vars/all"), "{m}");
        // Only the core node runs a site's SPIRE server; other classes are not judged.
        not_464(plan(t.path(), &opts("zagros-b", "obs", "zagros")));
        // A templated name is not resolved here, so it is not judged.
        std::fs::write(
            gv.join("all/spire.yml"),
            "spire_trust_domain: \"{{ goatnet_name }}.zagros.lan\"\n",
        )
        .unwrap();
        core().unwrap();
    }
}
