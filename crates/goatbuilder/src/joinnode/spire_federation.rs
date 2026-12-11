//! SPIRE federation between the joining site and its peers.

use super::*;

/// A group's raw list of mappings under `key`, merged as [`group_raw`] merges.
fn group_maps(repo: &Path, group: &str, key: &str) -> Vec<serde_yaml::Mapping> {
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
            d.get(key)
                .and_then(|v| v.as_sequence())
                .map(|s| s.iter().filter_map(|x| x.as_mapping().cloned()).collect())
        })
        .unwrap_or_default()
}

/// The port of an `https://<host>:<port>` URL with nothing after the port but
/// an optional `/`: no path, query or fragment. None for anything else.
fn url_port(u: &str) -> Option<String> {
    let rest = u.strip_prefix("https://")?;
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.contains(['/', '?', '#']) {
        return None;
    }
    let (_, port) = authority.rsplit_once(':')?;
    (!port.is_empty() && port.chars().all(|c| c.is_ascii_digit())).then(|| port.to_string())
}

/// The host port a site publishes its bundle endpoint on: its server host's
/// `spire_federation_bundle_host_port` in host_vars when that host is known,
/// else its group's, else the spire role's default.
fn bundle_host_port(repo: &Path, group: &str, host: Option<&str>) -> Option<String> {
    let host_var = host.and_then(|h| {
        let t =
            std::fs::read_to_string(repo.join("ops/ansible/host_vars").join(format!("{h}.yml")))
                .ok()?;
        let d: serde_yaml::Value = serde_yaml::from_str(&t).ok()?;
        d.get("spire_federation_bundle_host_port").and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        })
    });
    if host_var.is_some() {
        return host_var;
    }
    let role_default = || {
        let t =
            std::fs::read_to_string(repo.join("ops/ansible/roles/spire/defaults/main.yml")).ok()?;
        let d: serde_yaml::Value = serde_yaml::from_str(&t).ok()?;
        d.get("spire_federation_bundle_host_port").and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        })
    };
    group_raw(repo, group, "spire_federation_bundle_host_port").or_else(role_default)
}

/// The lines one site's group_vars lack to federate its SPIRE server with a
/// sibling site's (ADR 1164 D2): federation on, the bundle endpoint published
/// on an address of the mesh, and ONE entry for the sibling's trust domain
/// that names its server's SPIFFE id, its bundle endpoint on the port the
/// sibling publishes it on (`sibling_port`, when known), and the inventory host
/// its bundle is bootstrapped from (a plain host name; one of `hosts` when
/// given). With the lines, the validated entry's host.
fn federation_undeclared(
    repo: &Path,
    group: &str,
    sibling_td: &str,
    sibling_port: Option<&str>,
    hosts: &[String],
    example_host: &str,
) -> (Vec<String>, Option<String>) {
    let mut missing = Vec::new();
    if group_raw_bool(repo, group, "spire_federation_enabled") != Some(true) {
        missing.push("spire_federation_enabled: true".to_string());
    }
    if group_raw_bool(repo, group, "spire_federation_publish_bundle_endpoint") != Some(true) {
        missing.push("spire_federation_publish_bundle_endpoint: true".to_string());
    }
    match group_raw(repo, group, "spire_federation_bundle_host_bind") {
        Some(b) if !["", "127.0.0.1", "localhost", "0.0.0.0", "::", "[::]"].contains(&b.trim()) => {
        }
        _ => missing.push("spire_federation_bundle_host_bind: \"{{ mesh_ip_a }}\"".to_string()),
    }
    let s =
        |m: &serde_yaml::Mapping, k: &str| m.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let id = format!("spiffe://{sibling_td}/spire/server");
    let port = sibling_port.unwrap_or("<its spire_federation_bundle_host_port>");
    let entries: Vec<serde_yaml::Mapping> = group_maps(repo, group, "spire_federates_with")
        .into_iter()
        .filter(|m| {
            s(m, "trust_domain")
                .map(|t| t.trim_start_matches("spiffe://").to_string())
                .as_deref()
                == Some(sibling_td)
        })
        .collect();
    let line = format!("spire_federates_with: [{{trust_domain: {sibling_td}, endpoint_spiffe_id: \"{id}\", bundle_endpoint_url: \"https://<{example_host}'s mesh address>:{port}\", bootstrap_from: {example_host}}}]");
    if entries.len() > 1 {
        missing.push(format!(
            "one spire_federates_with entry for {sibling_td}, not {}",
            entries.len()
        ));
        return (missing, None);
    }
    // A sibling's bundle comes from its own server (bootstrap_from), never from a
    // bundle written in group_vars.
    if entries.iter().any(|m| m.get("bundle_b64").is_some()) {
        missing.push(format!("no bundle_b64 in the spire_federates_with entry for {sibling_td} (its bundle is read from bootstrap_from)"));
        return (missing, None);
    }
    let host = entries.first().and_then(|m| {
        let url_ok = s(m, "bundle_endpoint_url")
            .and_then(|u| url_port(&u))
            .is_some_and(|port| sibling_port.is_none_or(|p| port == p));
        let host = s(m, "bootstrap_from")
            .filter(|h| plain_host(h) && (hosts.is_empty() || hosts.contains(h)));
        (s(m, "endpoint_spiffe_id").as_deref() == Some(id.as_str()) && url_ok)
            .then_some(host)
            .flatten()
    });
    if host.is_none() {
        missing.push(line);
    }
    (missing, host)
}

/// The bundle endpoint URL a site's entry declares for a sibling's trust domain.
fn entry_url(repo: &Path, group: &str, td: &str) -> Option<String> {
    group_maps(repo, group, "spire_federates_with")
        .into_iter()
        .find_map(|m| {
            let t = m
                .get("trust_domain")
                .and_then(|v| v.as_str())?
                .trim_start_matches("spiffe://")
                .to_string();
            (t == td)
                .then(|| {
                    m.get("bundle_endpoint_url")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .flatten()
        })
}

/// An inventory host name and nothing an Ansible host pattern reads as more:
/// no glob, range, group operator, `@` file or colon.
fn plain_host(h: &str) -> bool {
    !h.is_empty()
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        && !h.starts_with(['-', '.'])
}

/// A group's raw boolean value of `key`.
fn group_raw_bool(repo: &Path, group: &str, key: &str) -> Option<bool> {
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
        .find_map(|d| d.get(key).and_then(|v| v.as_bool()))
}

/// Phase 13's SPIRE federation between a joining site and its founder (ADR
/// 1164 D2), after the site's own SPIRE server: the founder's server is
/// deployed again so it federates with the joining site's, and takes that
/// server's bundle from it over the control path. The joining site's own run
/// has already taken the founder's. Recognition only: what a sibling's SVIDs
/// may do is a separate grant. Refused when the plan is made (GB-467) unless
/// both sites' group_vars declare the federation with each other; not judged
/// when either trust domain cannot be read.
#[allow(clippy::too_many_arguments)]
pub(super) fn site_spire_federation(
    ev: &mut Vec<Phase>,
    repo: &Path,
    site: &str,
    site_group: &str,
    founder: &str,
    founder_group: &str,
    node: &str,
    pre: &str,
    inv: &str,
) -> Result<()> {
    if founder.is_empty() || founder_group.is_empty() {
        return Ok(());
    }
    let (Some((ours, _)), Some((theirs, _))) = (
        spire_trust_domain_of(repo, site_group, founder_group),
        spire_trust_domain_of(repo, founder_group, founder_group),
    ) else {
        // A site that declares federation must have it wired: refused. Neither
        // declaring it: not judged, and said so.
        // Declared between these two sites: by the joining site at all, or by
        // the founder in an entry whose bootstrap host is this node or one of
        // the joining site's hosts (the founder's entries for other sites do
        // not count).
        let site_hosts = crate::standup::inventory_hosts(repo, &[site_group], false);
        let toward_site = group_maps(repo, founder_group, "spire_federates_with")
            .iter()
            .any(|m| {
                m.get("bootstrap_from")
                    .and_then(|v| v.as_str())
                    .is_some_and(|h| h == node || site_hosts.iter().any(|x| x == h))
            });
        // The site's own group, else `all`, as GB-482 reads them.
        let from = |k: &str| {
            if group_value(repo, site_group, k).is_some() {
                site_group
            } else {
                "all"
            }
        };
        let declared = group_raw_bool(
            repo,
            from("spire_federation_enabled"),
            "spire_federation_enabled",
        ) == Some(true)
            || !group_maps(repo, from("spire_federates_with"), "spire_federates_with").is_empty()
            || toward_site;
        let unread: Vec<&str> = [(site, site_group), (founder, founder_group)]
            .iter()
            .filter(|(_, g)| spire_trust_domain_of(repo, g, founder_group).is_none())
            .map(|(n, _)| *n)
            .collect();
        if declared {
            return Err(goat_errors::coded("GB-468", format!("{site} and {founder} declare SPIRE federation (ADR 1164 D2), and the trust domain of {} cannot be read from group_vars: spire_trust_domain is templated, or there is no site_id and site_dns_zone to derive it from, so join-node cannot check or wire the federation. Set spire_trust_domain plainly in that site's group_vars, or its site_id and site_dns_zone", unread.join(" and "))).into());
        }
        let why = format!("[spire] {site}'s and {founder}'s SPIRE servers are not federated by this run: neither site's group_vars declares SPIRE federation with the other, and the trust domain of {} cannot be read from group_vars (ADR 1164 D2)", unread.join(" and "));
        ev.push(p13(
            "SKIP",
            &why,
            format!("echo {}", sh_quote(&format!(">> {why}"))),
        ));
        return Ok(());
    };
    let founder_hosts = crate::standup::inventory_hosts(repo, &[founder_group], false);
    let founder_host = format!("<the inventory host of {founder}'s SPIRE server>");
    // The founder's server host as this site's entry names it, for its host_vars.
    let named = group_maps(repo, site_group, "spire_federates_with")
        .into_iter()
        .find_map(|m| {
            let t = m
                .get("trust_domain")
                .and_then(|v| v.as_str())?
                .trim_start_matches("spiffe://")
                .to_string();
            (t == theirs)
                .then(|| {
                    m.get("bootstrap_from")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .flatten()
        });
    let (founder_port, site_port) = (
        bundle_host_port(
            repo,
            founder_group,
            named.as_deref().filter(|h| plain_host(h)),
        ),
        bundle_host_port(repo, site_group, Some(node)),
    );
    let (ours_missing, declared_server) = federation_undeclared(
        repo,
        site_group,
        &theirs,
        founder_port.as_deref(),
        &founder_hosts,
        &founder_host,
    );
    // Each entry's host is held to the other site's inventory when it can be
    // read; at run time the bootstrap refuses a bundle whose certificates do
    // not name that site's trust domain, whichever host it came from.
    let site_hosts = crate::standup::inventory_hosts(repo, &[site_group], false);
    let (theirs_missing, _) = federation_undeclared(
        repo,
        founder_group,
        &ours,
        site_port.as_deref(),
        &site_hosts,
        node,
    );
    if !ours_missing.is_empty() || !theirs_missing.is_empty() {
        let mut parts = Vec::new();
        if !ours_missing.is_empty() {
            parts.push(format!(
                "to group_vars/{site_group}/spire.yml: {}",
                ours_missing.join("; ")
            ));
        }
        if !theirs_missing.is_empty() {
            parts.push(format!(
                "to group_vars/{founder_group}/spire.yml: {}",
                theirs_missing.join("; ")
            ));
        }
        return Err(goat_errors::coded("GB-467", format!("{site}'s SPIRE server ({ours}) and {founder}'s ({theirs}) must recognise each other by SPIRE federation (ADR 1164 D2), and their group_vars do not declare it. Add {}", parts.join(", and "))).into());
    }
    // The founder's SPIRE server host, the one this site's validated entry
    // names for the bootstrap: the play runs there alone, never on the
    // founder's whole group, where a second host would mint a second CA.
    let server = declared_server.unwrap_or(founder_host);
    let ctx = format!("{} {inv}", pre);
    let r = repo.display().to_string();
    let fu = founder.replace('-', "_").to_uppercase();
    let check = format!("python3 ../scripts/inventory-hosts.py {founder_group} --inventory inventory/mgmt-hosts.ini --inventory inventory/mgmt-hosts-mesh.ini --match {} --require GB-355 >/dev/null", sh_word(&server));
    // The deploy below passes spire_enabled=true, as standup's does: it runs
    // only after this gate proves the host already runs the founder's server.
    ev.push(p13("GATE", &format!("[spire] {server} runs {founder}'s SPIRE server ({theirs}), before that server is deployed again"), format!("cd '{r}/ops/ansible' && {check} && {ctx} spire-server-check.yml -e target={founder_group} -l {} -e spire_expected_trust_domain={} -e spire_ca_as_held_by={}", sh_word(&server), sh_word(&theirs), sh_word(node))));
    let fdb = format!("{fu}_SPIRE_DB_PASS");
    ev.push(p13("GATE", &format!("[spire] {founder}'s SPIRE datastore password ({fdb}) resolves, before its SPIRE server is deployed again"), format!("'{r}/ops/scripts/with-secrets' '{r}/ops/scripts/require-secret.sh' GB-466 {} {}", sh_word(&fdb), sh_quote(SITE_SPIRE_DB_FOR))));
    ev.push(p13("A", &format!("[spire] {founder}'s SPIRE server ({server}) federates with {site}'s ({ours}) and takes its bundle from {node} over the control path (ADR 1164 D2): recognition only. Deploys {founder}'s server again: it restarts to load the new federation, and is recreated when its bundle endpoint is newly published"), format!("cd '{r}/ops/ansible' && {check} && {ctx} spire-deploy.yml -e target={founder_group} -l {} -e spire_enabled=true -e 'postgres_superuser_password={{{{ lookup(\"env\", \"{fu}_PG_PASS\") }}}}' -e 'spire_db_password={{{{ lookup(\"env\", \"{fdb}\") }}}}'", sh_word(&server))));
    // Each server now holds the other's bundle, and reaches the other's bundle
    // endpoint, which its refresh needs, or the federation did not take.
    let reach = |url: Option<String>| {
        url.map(|u| format!(" -e spire_check_bundle_endpoint_url={}", sh_word(&u)))
            .unwrap_or_default()
    };
    let (to_founder, to_site) = (
        reach(entry_url(repo, site_group, &theirs)),
        reach(entry_url(repo, founder_group, &ours)),
    );
    ev.push(p13("GATE", &format!("[spire] {site}'s and {founder}'s SPIRE servers each hold the other's bundle and reach the other's bundle endpoint"), format!("cd '{r}/ops/ansible' && {ctx} spire-server-check.yml -e target={site_group} -l {} -e spire_expected_trust_domain={} -e spire_expected_federated_bundle={}{to_founder} && {check} && {ctx} spire-server-check.yml -e target={founder_group} -l {} -e spire_expected_trust_domain={} -e spire_expected_federated_bundle={}{to_site}", sh_word(node), sh_word(&ours), sh_word(&theirs), sh_word(&server), sh_word(&theirs), sh_word(&ours))));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// A joining site's SPIRE server federates with its founder's (ADR 1164
    /// D2) and with nothing else from this step: a joining site whose
    /// group_vars (its own group, else `all`) name another trust domain in
    /// spire_federates_with, or federated edges (live or retired), as a
    /// spire.yml copied from a founder that federates with a partner does, is
    /// refused (GB-482) before its server is planned. The founder's own entry
    /// and the switch pass to GB-467's check.
    #[test]
    fn a_joiner_carrying_spire_federation_keys_is_refused() {
        let t = joiner_checkout();
        let gv = t.path().join("ops/ansible/group_vars");
        std::fs::write(gv.join("zagros_b_hosts/site.yml"), "site_id: zagros-b\n").unwrap();
        std::fs::create_dir_all(gv.join("zagros_hosts")).unwrap();
        std::fs::write(
            gv.join("zagros_hosts/vars.yml"),
            "site_id: zagros\nsite_dns_zone: zagros.example.org\n",
        )
        .unwrap();
        let core = || plan(t.path(), &opts("zagros-b", "core", "zagros"));
        let code = |r: Result<Vec<Phase>>| {
            r.err().and_then(|e| {
                e.downcast_ref::<goat_errors::Coded>()
                    .map(|c| (c.code.clone(), c.to_string()))
            })
        };
        let founders = "spire_federates_with:\n  - trust_domain: zagros.zagros.example.org\n    endpoint_spiffe_id: \"spiffe://zagros.zagros.example.org/spire/server\"\n";
        // The switch and the founder's own entry: not this check's (GB-467 judges them).
        for text in ["spire_federation_enabled: true\n", founders, "spire_federation_enabled: false\nspire_federates_with: []\nspire_trust_sync_federated_edges: []\n"] {
            std::fs::write(gv.join("zagros_b_hosts/spire.yml"), text).unwrap();
            assert_ne!(code(core()).map(|c| c.0).as_deref(), Some("GB-482"), "{text}");
        }
        let partner_beside =
            format!("{founders}  - trust_domain: \"spiffe://partner.example.org\"\n");
        for (key, text) in [
            ("partner.example.org", "spire_federates_with:\n  - trust_domain: partner.example.org\n    bundle_b64: \"AAAA\"\n"),
            ("partner.example.org", partner_beside.as_str()),
            ("spire_trust_sync_federated_edges", "spire_trust_sync_federated_edges:\n  - {name: edge-a}\n"),
            ("spire_trust_sync_federated_edges_retired", "spire_trust_sync_federated_edges_retired:\n  - {name: edge-b}\n"),
        ] {
            for file in ["zagros_b_hosts/spire.yml", "all.yml"] {
                // The site's own group sets nothing when `all` carries it: its value would win.
                std::fs::write(gv.join("zagros_b_hosts/spire.yml"), "").unwrap();
                std::fs::write(gv.join(file), text).unwrap();
                let (c, m) = code(core()).unwrap_or_else(|| panic!("{key} in {file}: not refused"));
                assert_eq!(c, "GB-482", "{key} in {file}: {m}");
                assert!(m.contains(key) && m.contains(&format!("group_vars/{}", file.trim_end_matches("/spire.yml").trim_end_matches(".yml"))), "{key} in {file}: {m}");
                if file == "all.yml" {
                    std::fs::remove_file(gv.join(file)).unwrap();
                }
            }
        }
        // The site's own empty list wins over `all`.
        std::fs::write(
            gv.join("all.yml"),
            "spire_trust_sync_federated_edges:\n  - {name: edge-a}\n",
        )
        .unwrap();
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            "spire_trust_sync_federated_edges: []\n",
        )
        .unwrap();
        assert_ne!(
            code(core()).map(|c| c.0).as_deref(),
            Some("GB-482"),
            "the site's own empty list wins"
        );
        std::fs::remove_file(gv.join("all.yml")).unwrap();
        // Only the core node runs the site's server, so only its plan is judged.
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            "spire_trust_sync_federated_edges:\n  - {name: edge-a}\n",
        )
        .unwrap();
        assert!(plan(t.path(), &opts("zagros-b", "obs", "zagros")).is_ok());
    }

    /// A joining site whose federation entries are in `group_vars/all` is
    /// judged as one whose entries are in its own group: with the founder's
    /// trust domain readable, an entry for another trust domain is refused
    /// (GB-482); with it templated, every entry is refused (GB-482), since none
    /// can be shown to be the founder's, and the switch alone in `all` is
    /// refused (GB-468) like the switch in the site's group.
    #[test]
    fn a_joiners_federation_declared_in_all_is_judged_as_its_own() {
        let t = joiner_checkout();
        let gv = t.path().join("ops/ansible/group_vars");
        std::fs::write(
            gv.join("zagros_b_hosts/site.yml"),
            "site_id: zagros-b\nsite_dns_zone: zagros.example.org\n",
        )
        .unwrap();
        std::fs::create_dir_all(gv.join("zagros_hosts")).unwrap();
        let core = || plan(t.path(), &opts("zagros-b", "core", "zagros"));
        let code = |r: Result<Vec<Phase>>| {
            r.err().and_then(|e| {
                e.downcast_ref::<goat_errors::Coded>()
                    .map(|c| (c.code.clone(), c.to_string()))
            })
        };
        let partner = "spire_federation_enabled: true\nspire_federates_with:\n  - trust_domain: partner.example.org\n    bundle_b64: \"AAAA\"\n";
        let founder = "spire_federates_with:\n  - trust_domain: zagros.zagros.example.org\n    endpoint_spiffe_id: \"spiffe://zagros.zagros.example.org/spire/server\"\n    bundle_endpoint_url: \"https://100.127.0.9:8444\"\n    bootstrap_from: mgmt-zagros-01\n";
        for (founder_vars, why) in [
            (
                "site_id: zagros\nsite_dns_zone: zagros.example.org\n",
                "the founder's trust domain readable",
            ),
            (
                "site_id: zagros\nspire_trust_domain: \"{{ goatnet_name }}.zagros.lan\"\n",
                "the founder's trust domain templated",
            ),
        ] {
            std::fs::write(gv.join("zagros_hosts/vars.yml"), founder_vars).unwrap();
            std::fs::write(gv.join("all.yml"), partner).unwrap();
            let (c, m) = code(core())
                .unwrap_or_else(|| panic!("a partner entry in all, {why}: not refused"));
            assert_eq!(c, "GB-482", "{why}: {m}");
            assert!(m.contains("group_vars/all"), "{why}: {m}");
        }
        // The founder's trust domain templated: its own entry cannot be judged
        // its founder's, and the message says how to make it judgeable.
        std::fs::write(gv.join("all.yml"), founder).unwrap();
        let (c, m) = code(core()).expect("an entry beside a templated founder name");
        assert_eq!(c, "GB-482", "{m}");
        assert!(m.contains("set spire_trust_domain plainly in the founder's group_vars, or its site_id and site_dns_zone"), "{m}");
        // The switch alone in all, the founder's trust domain templated: GB-468, as in the site's group.
        std::fs::write(gv.join("all.yml"), "spire_federation_enabled: true\n").unwrap();
        let (c, m) = code(core()).expect("the switch in all: not refused");
        assert_eq!(c, "GB-468", "{m}");
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            "spire_federation_enabled: true\n",
        )
        .unwrap();
        std::fs::remove_file(gv.join("all.yml")).unwrap();
        assert_eq!(
            code(core()).map(|c| c.0).as_deref(),
            Some("GB-468"),
            "the switch in the site's group"
        );
        // The site's own false wins over all, and nothing is declared: not judged, a SKIP.
        std::fs::write(gv.join("all.yml"), "spire_federation_enabled: true\n").unwrap();
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            "spire_federation_enabled: false\n",
        )
        .unwrap();
        assert!(core()
            .unwrap()
            .iter()
            .any(|p| p.kind == "SKIP" && p.label.contains("not federated by this run")));
    }

    /// The checks above read group_vars files; Ansible also applies host_vars,
    /// the inventory line and parent groups. So phase 13 judges the same rules
    /// again on the node's effective values (`ansible-inventory --host`), as a
    /// gate before the site's own spire-deploy.yml: with the founder's trust
    /// domain when both can be read, else naming the sites that cannot.
    #[test]
    fn a_joiners_spire_federation_is_judged_again_on_the_nodes_effective_values() {
        let t = joiner_checkout();
        let gv = t.path().join("ops/ansible/group_vars");
        let gate = |ph: &[Phase]| {
            let g = ph
                .iter()
                .position(|p| {
                    p.kind == "GATE" && p.cmd.contains("spire-federation-effective-check.py")
                })
                .expect("the effective-values gate");
            let d = ph
                .iter()
                .position(|p| p.cmd.contains("spire-deploy.yml -e target=zagros_b_hosts"))
                .expect("the site's spire-deploy");
            assert!(
                g < d,
                "the gate runs before the site's own SPIRE server is deployed"
            );
            assert!(ph[g].cmd.contains("cd '") && ph[g].cmd.contains("/ops/ansible' && python3 ../scripts/spire-federation-effective-check.py zagros-b "), "{}", ph[g].cmd);
            assert!(
                ph[g].cmd.contains(" -i inventory/mgmt-hosts.ini"),
                "{}",
                ph[g].cmd
            );
            assert!(
                ph[g].label.contains("GB-482") && ph[g].label.contains("GB-468"),
                "{}",
                ph[g].label
            );
            ph[g].cmd.clone()
        };
        let core = || plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let cmd = gate(&core());
        assert!(
            cmd.contains("--unread zagros") && !cmd.contains("--founder-td"),
            "{cmd}"
        );
        std::fs::create_dir_all(gv.join("zagros_hosts")).unwrap();
        std::fs::write(
            gv.join("zagros_hosts/vars.yml"),
            "site_id: zagros\nsite_dns_zone: zagros.example.org\n",
        )
        .unwrap();
        std::fs::write(gv.join("zagros_b_hosts/site.yml"), "site_id: zagros-b\n").unwrap();
        // Both trust domains read: the two sites declare their federation (GB-467).
        let decl = |td: &str, host: &str| {
            format!("spire_federation_enabled: true\nspire_federation_publish_bundle_endpoint: true\nspire_federation_bundle_host_bind: \"{{{{ mesh_ip_a }}}}\"\nspire_federates_with:\n  - trust_domain: {td}\n    endpoint_spiffe_id: \"spiffe://{td}/spire/server\"\n    bundle_endpoint_url: \"https://100.127.0.9:8444\"\n    bootstrap_from: {host}\n")
        };
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            decl("zagros.zagros.example.org", "mgmt-zagros-01"),
        )
        .unwrap();
        std::fs::write(
            gv.join("zagros_hosts/spire.yml"),
            decl("zagros-b.zagros.example.org", "node-x"),
        )
        .unwrap();
        let cmd = gate(&core());
        assert!(
            cmd.contains("--founder-td zagros.zagros.example.org") && !cmd.contains("--unread"),
            "{cmd}"
        );
    }

    /// A sibling's federation entry takes its bundle from `bootstrap_from`
    /// alone: an entry that also carries `bundle_b64` is refused (GB-467) in
    /// either site's group_vars.
    #[test]
    fn a_sibling_entry_carrying_a_pasted_bundle_is_refused() {
        let t = joiner_checkout();
        let gv = t.path().join("ops/ansible/group_vars");
        std::fs::create_dir_all(gv.join("zagros_hosts")).unwrap();
        std::fs::write(
            gv.join("zagros_hosts/vars.yml"),
            "site_id: zagros\nsite_dns_zone: zagros.example.org\n",
        )
        .unwrap();
        std::fs::write(gv.join("zagros_b_hosts/site.yml"), "site_id: zagros-b\n").unwrap();
        let decl = |td: &str, host: &str, extra: &str| {
            format!("spire_federation_enabled: true\nspire_federation_publish_bundle_endpoint: true\nspire_federation_bundle_host_bind: \"{{{{ mesh_ip_a }}}}\"\nspire_federates_with:\n  - trust_domain: {td}\n    endpoint_spiffe_id: \"spiffe://{td}/spire/server\"\n    bundle_endpoint_url: \"https://100.127.0.9:8444\"\n    bootstrap_from: {host}\n{extra}")
        };
        let code = || {
            plan(t.path(), &opts("zagros-b", "core", "zagros"))
                .err()
                .and_then(|e| {
                    e.downcast_ref::<goat_errors::Coded>()
                        .map(|c| (c.code.clone(), c.to_string()))
                })
        };
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            decl("zagros.zagros.example.org", "mgmt-zagros-01", ""),
        )
        .unwrap();
        std::fs::write(
            gv.join("zagros_hosts/spire.yml"),
            decl("zagros-b.zagros.example.org", "node-x", ""),
        )
        .unwrap();
        assert_eq!(code(), None, "declared on both sides: planned");
        for (file, td, host) in [
            (
                "zagros_b_hosts",
                "zagros.zagros.example.org",
                "mgmt-zagros-01",
            ),
            ("zagros_hosts", "zagros-b.zagros.example.org", "node-x"),
        ] {
            std::fs::write(
                gv.join(format!("{file}/spire.yml")),
                decl(td, host, "    bundle_b64: \"AAAA\"\n"),
            )
            .unwrap();
            let (c, m) = code().unwrap_or_else(|| panic!("bundle_b64 in {file}: not refused"));
            assert_eq!(c, "GB-467", "{file}: {m}");
            assert!(
                m.contains("bundle_b64") && m.contains(&format!("group_vars/{file}")),
                "{file}: {m}"
            );
            std::fs::write(gv.join(format!("{file}/spire.yml")), decl(td, host, "")).unwrap();
        }
    }

    /// ADR 1164 D2: a joining site's SPIRE server and its founder's recognise
    /// each other by federation. With both trust domains readable, the plan
    /// is refused (GB-467) until both sites' group_vars declare it, naming
    /// each line per group; declared, the founder's server is deployed again,
    /// on the host the joining site names for its bundle, after the site's
    /// own SPIRE step and before the router. Not judged when a trust domain
    /// cannot be read.
    #[test]
    fn a_joiner_and_its_founder_federate_their_spire_servers() {
        let t = joiner_checkout();
        let gv = t.path().join("ops/ansible/group_vars");
        let core = || plan(t.path(), &opts("zagros-b", "core", "zagros"));
        // No founder trust domain to read and no federation declared: a SKIP
        // line, no founder step.
        let ph = core().unwrap();
        assert!(ph.iter().all(|p| !p.label.contains("federates with")));
        assert!(ph.iter().any(|p| p.kind == "SKIP"
            && p.label
                .contains("neither site's group_vars declares SPIRE federation with the other")));
        // Federation declared by the joining site, the founder's trust domain unreadable: refused.
        std::fs::write(
            gv.join("zagros_b_hosts/fed.yml"),
            "spire_federation_enabled: true\n",
        )
        .unwrap();
        let e = core().expect_err("refused");
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-468"),
            "{e}"
        );
        assert!(e.to_string().contains("trust domain of zagros"), "{e}");
        std::fs::remove_file(gv.join("zagros_b_hosts/fed.yml")).unwrap();
        // The founder's entry naming this node counts; one for another site does not.
        std::fs::create_dir_all(gv.join("zagros_hosts")).unwrap();
        std::fs::write(gv.join("zagros_hosts/fed.yml"), "spire_federates_with:\n  - {trust_domain: other.example.org, bootstrap_from: other-core-1}\n").unwrap();
        assert!(core().is_ok());
        std::fs::write(gv.join("zagros_hosts/fed.yml"), "spire_federates_with:\n  - {trust_domain: zagros-b.example.org, bootstrap_from: node-x}\n").unwrap();
        assert_eq!(
            core()
                .err()
                .and_then(|e| e
                    .downcast_ref::<goat_errors::Coded>()
                    .map(|c| c.code.clone()))
                .as_deref(),
            Some("GB-468")
        );
        std::fs::remove_file(gv.join("zagros_hosts/fed.yml")).unwrap();
        std::fs::create_dir_all(gv.join("zagros_hosts")).unwrap();
        std::fs::write(
            gv.join("zagros_hosts/vars.yml"),
            "site_id: zagros\nsite_dns_zone: zagros.example.org\n",
        )
        .unwrap();
        std::fs::write(gv.join("zagros_b_hosts/site.yml"), "site_id: zagros-b\n").unwrap();
        let refused = || {
            core()
                .err()
                .and_then(|e| {
                    e.downcast_ref::<goat_errors::Coded>()
                        .map(|c| (c.code.clone(), c.to_string()))
                })
                .expect("refused")
        };
        let (code, m) = refused();
        assert_eq!(code, "GB-467", "{m}");
        for want in [
            "to group_vars/zagros_b_hosts/spire.yml",
            "to group_vars/zagros_hosts/spire.yml",
            "spire_federation_enabled: true",
            "trust_domain: zagros.zagros.example.org",
            "trust_domain: zagros-b.zagros.example.org",
            "bootstrap_from: node-x",
            "spiffe://zagros.zagros.example.org/spire/server",
        ] {
            assert!(m.contains(want), "{want:?} in {m}");
        }
        let decl = |td: &str, host: &str| {
            format!("spire_federation_enabled: true\nspire_federation_publish_bundle_endpoint: true\nspire_federation_bundle_host_bind: \"{{{{ mesh_ip_a }}}}\"\nspire_federates_with:\n  - trust_domain: {td}\n    endpoint_spiffe_id: \"spiffe://{td}/spire/server\"\n    bundle_endpoint_url: \"https://100.127.0.9:8444\"\n    bootstrap_from: {host}\n")
        };
        // Only the joining site declares it: the founder's lines are named.
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            decl("zagros.zagros.example.org", "mgmt-zagros-01"),
        )
        .unwrap();
        let (code, m) = refused();
        assert_eq!(code, "GB-467", "{m}");
        assert!(
            !m.contains("to group_vars/zagros_b_hosts")
                && m.contains("to group_vars/zagros_hosts/spire.yml"),
            "{m}"
        );
        // A bundle endpoint left on loopback.
        std::fs::write(
            gv.join("zagros_hosts/spire.yml"),
            decl("zagros-b.zagros.example.org", "node-x").replace("{{ mesh_ip_a }}", "127.0.0.1"),
        )
        .unwrap();
        assert_eq!(refused().0, "GB-467");
        // Both declare it: the founder's server is deployed again on the host
        // the joining site names, after the site's own server, before the router.
        std::fs::write(
            gv.join("zagros_hosts/spire.yml"),
            decl("zagros-b.zagros.example.org", "node-x"),
        )
        .unwrap();
        let ph = core().unwrap();
        let at = |f: &dyn Fn(&Phase) -> bool| ph.iter().position(f).expect("planned");
        let own = at(&|p| p.cmd.contains("spire-deploy.yml -e target=zagros_b_hosts"));
        let founder = at(&|p| p.cmd.contains("spire-deploy.yml -e target=zagros_hosts"));
        let router = at(&|p| p.cmd.contains("zenoh-deploy.yml"));
        // Before it, a gate proves the host already runs the founder's server;
        // after it, a gate proves each server holds the other's bundle.
        assert!(
            own < founder - 2 && founder + 2 == router,
            "{own} {founder} {router}"
        );
        let (before, password, after) = (&ph[founder - 2], &ph[founder - 1], &ph[founder + 1]);
        assert_eq!(
            (before.kind, password.kind, after.kind),
            ("GATE", "GATE", "GATE")
        );
        assert!(
            password.cmd.contains("GB-466") && password.cmd.contains("ZAGROS_SPIRE_DB_PASS"),
            "{}",
            password.cmd
        );
        assert!(
            ph[founder]
                .cmd
                .contains("'spire_db_password={{ lookup(\"env\", \"ZAGROS_SPIRE_DB_PASS\") }}'"),
            "{}",
            ph[founder].cmd
        );
        assert!(before.cmd.contains("spire-server-check.yml -e target=zagros_hosts -l mgmt-zagros-01 -e spire_expected_trust_domain=zagros.zagros.example.org"), "{}", before.cmd);
        for want in ["-l node-x -e spire_expected_trust_domain=zagros-b.zagros.example.org -e spire_expected_federated_bundle=zagros.zagros.example.org -e spire_check_bundle_endpoint_url=https://100.127.0.9:8444", "-l mgmt-zagros-01 -e spire_expected_trust_domain=zagros.zagros.example.org -e spire_expected_federated_bundle=zagros-b.zagros.example.org"] {
            assert!(after.cmd.contains(want), "{want:?} in {}", after.cmd);
        }
        let c = &ph[founder].cmd;
        for want in [
            "--match mgmt-zagros-01 --require GB-355",
            "spire-deploy.yml -e target=zagros_hosts -l mgmt-zagros-01 -e spire_enabled=true",
            "ZAGROS_PG_PASS",
        ] {
            assert!(c.contains(want), "{want:?} in {c}");
        }
        // A host pattern is not a host name.
        std::fs::write(
            gv.join("zagros_b_hosts/spire.yml"),
            decl("zagros.zagros.example.org", "mgmt-*"),
        )
        .unwrap();
        assert_eq!(refused().0, "GB-467");
        // Two entries for one trust domain.
        let one = decl("zagros.zagros.example.org", "mgmt-zagros-01");
        let entry = &one[one.find("  - trust_domain").unwrap()..];
        std::fs::write(gv.join("zagros_b_hosts/spire.yml"), format!("{one}{entry}")).unwrap();
        let (code, m) = refused();
        assert!(
            code == "GB-467"
                && m.contains(
                    "one spire_federates_with entry for zagros.zagros.example.org, not 2"
                ),
            "{m}"
        );
        // A URL whose port is not the endpoint's, behind a fragment or a path.
        for url in [
            "https://100.127.0.9:8443/#:8444",
            "https://100.127.0.9:8443/x:8444",
        ] {
            std::fs::write(
                gv.join("zagros_b_hosts/spire.yml"),
                one.replace("https://100.127.0.9:8444", url),
            )
            .unwrap();
            std::fs::write(
                gv.join("zagros_hosts/port.yml"),
                "spire_federation_bundle_host_port: \"8444\"\n",
            )
            .unwrap();
            assert_eq!(refused().0, "GB-467", "{url}");
        }
        // The founder publishes on another port than the entry names.
        std::fs::write(gv.join("zagros_b_hosts/spire.yml"), one.clone()).unwrap();
        std::fs::write(
            gv.join("zagros_hosts/port.yml"),
            "spire_federation_bundle_host_port: \"9443\"\n",
        )
        .unwrap();
        let (code, m) = refused();
        assert!(code == "GB-467" && m.contains(":9443"), "{m}");
        std::fs::remove_file(gv.join("zagros_hosts/port.yml")).unwrap();
        assert!(core().is_ok());
    }
}
