//! The SPIRE agent on each node of a joining site.

use super::*;

/// What a network-jump machine's agent-only SPIRE step works with (see
/// [`site_spire_agent`]); `goatbuilder inputs join-node` lists the same.
#[derive(Debug, Clone)]
pub(crate) struct SpireAgent {
    /// The site's SPIRE server: its one router_role A host.
    pub server: String,
    /// The host port it publishes its attestation port on.
    pub port: u16,
    /// The founder's management, whose API the gate reads.
    pub api: String,
    /// The variable holding the founder's management API token.
    pub token: String,
    pub on_mesh: bool,
    /// The server's spire_server_bind_address, as Ansible reads it for it.
    pub addr: String,
    /// The site whose management the gate reads, and whose root verifies it.
    pub founder: String,
    /// The site the machine joins, which the CA holder's own site_id must be.
    pub site_id: String,
    /// The server's mesh_ip_a, where Ansible reads it as an IPv4 address.
    pub mesh_ip: Option<String>,
}

/// The agent play's inventories, `-i <file> -i <file> ...`, as the gate's
/// `--inventory <file>` words: the group's hosts are judged as that play reads
/// them. Anything but strict `-i <file>` pairs, or none, is refused, so no
/// inventory the play is given is left out of the gate (GB-491).
fn gate_inventories(inv: &str, node: &str) -> Result<String> {
    let words: Vec<&str> = inv.split_whitespace().collect();
    let pairs: Option<Vec<&str>> = words
        .chunks(2)
        .map(|c| match c {
            ["-i", f] if !f.starts_with('-') => Some(*f),
            _ => None,
        })
        .collect();
    match pairs {
        Some(files) if !files.is_empty() => Ok(files.iter().map(|f| format!(" --inventory {f}")).collect()),
        _ => Err(goat_errors::coded("GB-491", format!("the SPIRE gate before {node}'s agent judges the site's network-jump group in the inventories the agent's play is given, and join-node cannot read them as '-i <file>' pairs from \"{inv}\": undecided, so the plan stops")).into()),
    }
}

/// An IPv4 address in NetBird's 100.64.0.0/10, where mesh peers' addresses lie.
fn netbird_addr(v: &str) -> bool {
    v.parse::<std::net::Ipv4Addr>()
        .is_ok_and(|ip| ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]))
}

/// Whether an inventory names `host` on any line of any group, with or
/// without an address. An unreadable file names nothing; the run-time check
/// that follows refuses one.
fn ini_names_host(path: &Path, host: &str) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with(['#', ';', '[']))
            .any(|l| l.split_whitespace().next() == Some(host))
    })
}

pub(crate) fn spire_agent_values(
    repo: &Path,
    site: &str,
    site_group: &str,
    founder_site: &str,
    node: &str,
    machine: &str,
) -> Result<SpireAgent> {
    let hosts = site_group_hosts(repo, site_group);
    let a: Vec<&str> = hosts
        .iter()
        .filter(|(_, r)| r.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("A")))
        .map(|(h, _)| h.as_str())
        .collect();
    let server = match (a.as_slice(), hosts.as_slice()) {
        ([one], _) => one.to_string(),
        ([], [(only, None)]) => only.clone(),
        _ => {
            let listed = hosts
                .iter()
                .map(|(h, r)| format!("{h} (router_role {})", r.as_deref().unwrap_or("unset")))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(goat_errors::coded("GB-483", format!("{node}'s SPIRE agent attests to {site}'s one SPIRE server, on the host of {site_group} whose router_role is A, and inventory/mgmt-hosts.ini holds {}: set router_role on each host's line or in host_vars so exactly one host of {site_group} is A", if listed.is_empty() { "no host of it".to_string() } else { listed })).into());
        }
    };
    // The server's own values, as Ansible reads them for it in the plays:
    // its host_vars, its inventory lines, its group's group_vars, then all.
    let types = targets::load(repo)?;
    let core = types.require("core")?;
    let read = |k: &str| targets::scalar_of(repo, core, site, &server, k);
    let addr = read("spire_server_bind_address")?.unwrap_or_default();
    let on_mesh = read("spire_server_bind_on_mesh")?.is_some_and(|v| {
        ["true", "yes", "on", "1"].contains(&v.trim().to_ascii_lowercase().as_str())
    });
    let ipv4 = |v: &str| v.parse::<std::net::Ipv4Addr>().is_ok();
    let mesh_ip = read("mesh_ip_a")?.filter(|v| ipv4(v));
    // What tasks/server-bind.yml accepts, and what reaches past the host: an
    // IPv4 address, not every interface, not loopback, and the switch set
    // exactly when the address is the server's own mesh address. A mesh_ip_a
    // outside NetBird's 100.64.0.0/10 (a goatlite's is its LAN address) is no
    // mesh address apart from the LAN one: a bind there without the switch is
    // the LAN path.
    let mesh_ref = addr.replace(' ', "") == "{{mesh_ip_a}}";
    let declared = if on_mesh {
        mesh_ref || (ipv4(&addr) && mesh_ip.as_deref() == Some(addr.as_str()))
    } else {
        ipv4(&addr)
            && addr != "0.0.0.0"
            && !addr.starts_with("127.")
            && (mesh_ip.as_deref() != Some(addr.as_str()) || !netbird_addr(&addr))
    };
    if !declared {
        let now = format!(
            "spire_server_bind_address is {} and spire_server_bind_on_mesh is {on_mesh}",
            if addr.is_empty() {
                "unset".to_string()
            } else {
                format!("\"{addr}\"")
            }
        );
        return Err(goat_errors::coded("GB-490", format!("{node}, {machine} of {site}, runs a SPIRE agent that attests to its site's own SPIRE server on {server} (ADR 1164), and for {server} {now}, as Ansible reads them (its host_vars, its inventory line, group_vars/{site_group}, group_vars/all): no path to its attestation port that tasks/server-bind.yml accepts and another machine reaches. Declare one: by default a LAN IPv4 address the machine shares with the server, in spire_server_bind_address, neither loopback nor 0.0.0.0; or the server's own mesh address, with spire_server_bind_address: \"{{{{ mesh_ip_a }}}}\" and spire_server_bind_on_mesh: true, behind the one-way NetBird rule from this site's network-jump peers to the server, tcp on that port alone")).into());
    }
    let port = match read("spire_server_host_port")? {
        Some(v) => v.trim().parse::<u16>().map_err(|_| goat_errors::coded("GB-490", format!("{server}'s spire_server_host_port is \"{v}\", which join-node cannot read as a port: the gate before {node}'s SPIRE agent judges the live NetBird rule on that port, and the agent dials it. Set it to a number where Ansible reads it for {server}")))?,
        None => std::fs::read_to_string(repo.join("ops/ansible/roles/spire/defaults/main.yml")).ok().and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok()).and_then(|d| match d.get("spire_server_host_port") {
            Some(serde_yaml::Value::Number(n)) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
            Some(serde_yaml::Value::String(t)) => t.trim().parse().ok(),
            _ => None,
        }).unwrap_or(8081),
    };
    // The founder's management API, as the founder's own configuration names
    // it: never a name the joining site's configuration gives.
    let founder = if founder_site.is_empty() {
        site
    } else {
        founder_site
    };
    let founder_us = founder.replace('-', "_");
    let founder_group = format!("{founder_us}_hosts");
    let plain = |g: &str, k: &str| {
        group_value(repo, g, k)
            .and_then(|v| v.as_str().map(|t| t.trim().to_string()))
            .filter(|v| !v.is_empty() && !v.contains("{{"))
    };
    let Some(api) = plain(&founder_group, "public_mgmt_fqdn")
        .or_else(|| plain(&founder_group, "site_dns_zone"))
    else {
        return Err(goat_errors::coded("GB-491", format!("{node}'s SPIRE attestation path is checked against the live NetBird policy before its agent attests, through {founder}'s management API, and group_vars/{founder_group} names it neither by public_mgmt_fqdn nor by site_dns_zone. Declare one there, then run join-node again")).into());
    };
    let token = format!("{}_NB_API_TOKEN", founder_us.to_uppercase());
    let site_id = crate::federate::preflight::group_var(repo, site_group, "site_id")
        .unwrap_or_else(|| site.to_string());
    Ok(SpireAgent {
        server,
        port,
        api,
        token,
        on_mesh,
        addr,
        founder: founder.to_string(),
        site_id,
        mesh_ip,
    })
}

/// A machine's agent-only SPIRE node, attesting to its own site's server
/// (ADR 1164, and the decision on the attestation port). The site declares
/// in its group_vars the path the port is reached on: a LAN address
/// (`spire_server_bind_address`, neither loopback nor every interface) by
/// default, or the server's own mesh address with `spire_server_bind_on_mesh`.
/// With neither, the plan is refused (GB-490). join-node reads group_vars
/// only, as for the key service. The server is the site's one router_role A
/// host, or its one host when none sets router_role (GB-483 otherwise).
///
/// Before the agent attests, a gate reads the live NetBird policy through the
/// founder's management API (GB-491): on the mesh path, the one rule from
/// this site's network-jump peers to the server peer, tcp on the port alone,
/// one-way; on the LAN path (`--absent`), no rule left that lets them reach
/// it. Both mesh addresses are read at run time from the mesh inventory phase
/// 12 filled. A server that is no mesh peer by its configuration (mesh_ip_a
/// outside 100.64.0.0/10 and no line for it in the mesh inventory, as on a
/// goatlite) cannot be reached by a mesh rule: on the LAN path the policy is
/// not read, and the run checks again that the mesh inventory names it nowhere.
pub(super) fn site_spire_agent(cx: &Converge, ev: &mut Vec<Phase>) -> Result<()> {
    let Converge {
        r,
        site_group,
        group,
        pre,
        inv,
        ..
    } = *cx;
    let (site, node) = (cx.o.site, cx.o.node);
    let SpireAgent {
        server,
        port,
        api,
        token,
        on_mesh,
        addr,
        founder,
        site_id,
        mesh_ip,
    } = spire_agent_values(
        cx.repo,
        site,
        site_group,
        cx.founder_site,
        node,
        "a network-jump machine",
    )?;
    // On the mesh path the server binds its mesh_ip_a: the gate judges rules
    // toward that address, and refuses when phase 12 recorded another.
    let bind = match (&mesh_ip, on_mesh) {
        (Some(ip), true) => format!(" --server-bind-ip {ip}"),
        _ => String::new(),
    };
    let named = gate_inventories(inv, node)?;
    // A server that is no mesh peer by its declared configuration (mesh_ip_a
    // outside NetBird's range, no mesh address recorded for it) cannot be
    // reached by a mesh rule, so the LAN path's live-policy check is not run.
    // The run checks again that no address is recorded, and stops if one is.
    let mesh_ini = cx.repo.join("ops/ansible/inventory/mgmt-hosts-mesh.ini");
    if let Some(ip) = mesh_ip
        .as_deref()
        .filter(|ip| !on_mesh && !netbird_addr(ip) && !ini_names_host(&mesh_ini, &server))
    {
        let stop = sh_quote(&format!("GB-491: inventory/mgmt-hosts-mesh.ini names {server}, or cannot be read: {server} may be a mesh peer, so plan again and the live-policy check of the LAN path runs"));
        ev.push(p13("GATE", &format!("[spire, agent-only] {server} is no mesh peer, no mesh rule can reach it: its mesh_ip_a {ip} lies outside NetBird's 100.64.0.0/10 and inventory/mgmt-hosts-mesh.ini records no mesh address for it, so the live NetBird policy is not read; the run checks again that none is recorded (GB-491)"), format!("cd '{r}/ops/ansible' && test -r inventory/mgmt-hosts-mesh.ini && awk -v h={} '$1 ~ /^[;#[]/ || NF == 0 {{ next }} $1 == h {{ f = 1 }} END {{ exit f }}' inventory/mgmt-hosts-mesh.ini || {{ echo {stop} >&2; exit 2; }}", sh_word(&server))));
        let path = format!("the LAN address {addr}");
        ev.push(spire_agent_step(
            r, pre, inv, group, node, site, &server, &path, port, &site_id,
        ));
        return Ok(());
    }
    let (absent, what) = if on_mesh {
        ("", format!("the one rule of the mesh path is in the live NetBird policy: from {site}'s network-jump peers alone to {server}'s mesh address alone, tcp {port} alone, one-way, and nothing broader reaches that port or a network-jump peer"))
    } else {
        (" --absent", format!("no rule of the live NetBird policy lets {site}'s network-jump peers reach {server}'s mesh address on tcp {port}: the site attests over its declared LAN address, so the mesh path's rule is gone"))
    };
    ev.push(p13("GATE", &format!("[spire, agent-only] {what} (read-only, through {founder}'s management API with {token}; GB-491 names each rule at fault)"), format!("cd '{r}/ops/ansible' && '{r}/ops/scripts/with-secrets' python3 ../scripts/spire-mesh-rule-check.py {} --url https://{api} --token-env {token} --ca-site {} --jump-group {} --server-host {} --inventory-dir inventory{named} --port {port}{bind}{absent}", sh_word(site), sh_word(&founder), sh_word(group), sh_word(&server))));
    let path = if on_mesh {
        format!("{server}'s mesh address")
    } else {
        format!("the LAN address {addr}")
    };
    ev.push(spire_agent_step(
        r, pre, inv, group, node, site, &server, &path, port, &site_id,
    ));
    Ok(())
}

/// The A step that installs the agent-only SPIRE node on `node`.
#[allow(clippy::too_many_arguments)]
pub(super) fn spire_agent_step(
    r: &str,
    pre: &str,
    inv: &str,
    group: &str,
    node: &str,
    site: &str,
    server: &str,
    path: &str,
    port: u16,
    site_id: &str,
) -> Phase {
    p13("A", &format!("[spire, agent-only] a SPIRE agent on {node} (spire-agent-deploy.yml), attesting to {site}'s own SPIRE server on {server} at {path}, the bundle pinned and the join token minted on {server} over Ansible's connection (ADR 1164); it holds no CA"), format!("cd '{r}/ops/ansible' && {pre} {inv} spire-agent-deploy.yml -e target={group} -l {node} -e spire_agent_ca_holder={server} -e {} -e 'spire_agent_server_address={{{{ hostvars[\"{server}\"].spire_server_bind_address }}}}' -e spire_agent_server_port={port}", sh_quote(&serde_json::json!({ "spire_agent_site_id": site_id }).to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gate reads the inventories the agent's play is given, from join-node's
    /// `-i <file>` words: strict pairs, or the plan is refused (GB-491).
    #[test]
    fn the_gate_takes_the_plays_inventories_as_strict_pairs_or_refuses() {
        assert_eq!(gate_inventories("-i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini -i inventory/zagros-b-network-jump.ini", "n").unwrap(),
                   " --inventory inventory/mgmt-hosts.ini --inventory inventory/mgmt-hosts-mesh.ini --inventory inventory/zagros-b-network-jump.ini");
        assert_eq!(
            gate_inventories("  -i a.ini   -i b.ini ", "n").unwrap(),
            " --inventory a.ini --inventory b.ini"
        );
        // A word outside a pair would shift every later file out of its pair:
        // refused, never a shorter list.
        for bad in [
            "",
            "-i",
            "x -i a.ini -i b.ini",
            "-i a.ini x -i b.ini",
            "-i a.ini -e v -i b.ini",
            "-i a.ini -i",
            "-i -i b.ini",
            "-i a.ini --inventory b.ini",
        ] {
            let e = gate_inventories(bad, "node-x").expect_err(bad);
            assert_eq!(
                e.downcast_ref::<goat_errors::Coded>()
                    .map(|c| c.code.as_str()),
                Some("GB-491"),
                "{bad:?}: {e}"
            );
            assert!(
                e.to_string().contains("node-x") && e.to_string().contains("undecided"),
                "{e}"
            );
        }
    }
}
