//! How the operator reaches the joining machine: its inventories, mesh address,
//! dashboard sign-in, and the door and USB commands.

use super::*;

/// The inventories a play is given for each transport. Base inventory first
/// (group membership, site facts, router_role): the goatnet's, then the one
/// the node's type declares (`typed`, ` -i <file>` or empty), which names the
/// type's group and its machines; then exactly one transport override, last,
/// so the node is reached by it. Passing both overrides lets whichever loads
/// last win silently. `usb` reaches the goatnet's hosts over the mesh; the
/// node's own line, over the Android debug bridge, is added for the phases
/// before it has a mesh address (`usb_base`).
pub(super) fn inventories(via: &str, typed: &str) -> String {
    let over = match via {
        "door" => "inventory/doors-groupvars.ini",
        _ => "inventory/mgmt-hosts-mesh.ini",
    };
    format!("-i inventory/mgmt-hosts.ini{typed} -i {over}")
}

/// The inventories of phases 11 to 14 for a type reached at its declared
/// address (`reach: declared`): the type's own inventory last, after the
/// transport's override, so the node's own line there (its LAN or
/// out-of-band address) wins, and the goatnet's other hosts are still reached
/// by the transport.
pub(super) fn declared_inventories(via: &str, typed: &str) -> String {
    let over = match via {
        "door" => "inventory/doors-groupvars.ini",
        _ => "inventory/mgmt-hosts-mesh.ini",
    };
    format!("-i inventory/mgmt-hosts.ini -i {over}{typed}")
}

/// The node's line in the mesh inventory when its address is a placeholder
/// (`TBD_<SITE>_MESH_IP_A`) or anything else that is not an address, and why
/// a `--via mesh` run before enrolment is refused with it (GB-606): every phase
/// before enrolment loads the mesh inventory after the goatnet's, so the line
/// would win over the node's LAN address and the first play would fail on a
/// host name nothing resolves. Phase 10 writes the line with the enrolled
/// address (`standup-mesh-record.py --add-missing`).
pub(super) fn mesh_placeholder(repo: &Path, node: &str) -> Option<String> {
    let rel = "inventory/mgmt-hosts-mesh.ini";
    let (group, t, a) = mesh_line(repo, node)?;
    if usable_address(&a) {
        return None;
    }
    Some(format!("GB-606: ops/ansible/{rel} declares the node before it is enrolled, `{t}` under [{group}], and {a:?} is not an address. Every phase before enrolment (5 to 10) loads that inventory after the goatnet's, so the line wins over the node's LAN address and the first play fails on a host name nothing resolves. Remove the line: phase 10 writes it with the address the node enrols at. Nothing was changed."))
}

/// The node's first line in the mesh inventory that gives it an
/// `ansible_host`, as (its group, the line, the value). None when the file or
/// such a line is not there.
fn mesh_line(repo: &Path, node: &str) -> Option<(String, String, String)> {
    let text =
        std::fs::read_to_string(repo.join("ops/ansible/inventory/mgmt-hosts-mesh.ini")).ok()?;
    let mut group = String::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(name) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            group = name.to_string();
            continue;
        }
        let mut words = t.split_whitespace();
        if words.next() != Some(node) {
            continue;
        }
        if let Some(a) = words
            .find_map(|w| w.strip_prefix("ansible_host="))
            .map(|v| v.trim_matches(|c| c == '"' || c == '\''))
        {
            return Some((group, t.to_string(), a.to_string()));
        }
    }
    None
}

/// The sign-in step a joining site's run ends with once it has deployed the
/// site's read-only NetBird dashboard (phase 13's `dashboard-deploy.yml`
/// step): the dashboard's address, the founder's login (accounts replicate
/// from the founder; no bootstrap password is made at a joiner), and the
/// one /etc/hosts line with the four names a sign-in resolves
/// (standup::dashboard_host_names) at the node's mesh address, the one phase
/// 10 records in the mesh inventory. Before that address is recorded (a dry
/// run, or a node not yet enrolled), the line names where it comes from.
/// None when the plan deploys no dashboard.
pub(super) fn dashboard_sign_in(repo: &Path, o: &Options, phases: &[Phase]) -> Option<String> {
    if !phases
        .iter()
        .any(|p| p.n == 13 && p.cmd.contains("dashboard-deploy.yml"))
    {
        return None;
    }
    let site_group = format!("{}_hosts", o.site.replace('-', "_"));
    let var = |k: &str| {
        crate::federate::preflight::group_var(repo, &site_group, k)
            .or_else(|| crate::federate::preflight::group_var(repo, "all", k))
    };
    let id = var("site_id").unwrap_or_else(|| o.site.to_string());
    let zone = var("site_dns_zone").unwrap_or_default();
    let founder = var("join_founder_site").unwrap_or_else(|| "the founder".to_string());
    let names = crate::standup::dashboard_host_names(&id, &zone);
    let dashboard = names.split(' ').next().unwrap_or_default();
    let node = o.node;
    let addr = mesh_line(repo, node).map(|(_, _, a)| a).filter(|a| usable_address(a) && a.parse::<std::net::IpAddr>().is_ok()).unwrap_or_else(|| format!("<{node}'s mesh address, which phase 10 records in ops/ansible/inventory/mgmt-hosts-mesh.ini>"));
    Some(format!("sign in to {}'s NetBird dashboard at https://{dashboard}/ with the login you use at {founder}: accounts replicate from the founder, so this site has no bootstrap password and no first login. Where this machine does not resolve the four names a sign-in uses, pin them in /etc/hosts as one line: '{addr} {names}'", o.site))
}

/// An address join-node may put in a command as it is: an IP address or a
/// host name, no shell or ssh option in it.
fn usable_address(a: &str) -> bool {
    !a.is_empty()
        && !a.starts_with('-')
        && a.len() <= 253
        && a.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-'))
}

/// The address a machine nothing may reach over the mesh is reached at once
/// it is enrolled, and why a run is refused without one (GB-432): the type's
/// inventory gives the node none, gives it one that is not an address, gives
/// it one --address contradicts, or gives it the node's own mesh address.
pub(super) fn declared_reach(
    repo: &Path,
    target: &TargetType,
    o: &Options,
) -> std::result::Result<String, String> {
    let group = target.group(o.site);
    let Some(rel) = target.inventory(o.site) else {
        return Err(format!("GB-432: --class {} is reached after enrolment at the address its site declares for it, and its type declares no inventory to declare it in. Nothing was changed.", o.class));
    };
    let Some(a) = target.declared_address(repo, o.site, o.node) else {
        return Err(format!("GB-432: --class {} is reached after enrolment (phases 11 to 14) at its LAN or out-of-band address, never over the mesh, and ops/ansible/{rel} declares none for {} under [{group}]: add the line `{} ansible_host=<its LAN or out-of-band address>` there. Nothing was changed.", o.class, o.node, o.node));
    };
    if !usable_address(&a) {
        return Err(format!("GB-432: ops/ansible/{rel} declares {} at {a:?} under [{group}], which is not an IP address or a host name. Nothing was changed.", o.node));
    }
    if let Some(given) = o.address.filter(|g| *g != a) {
        return Err(format!("GB-432: --address {given} is not the address ops/ansible/{rel} declares for {} under [{group}] ({a}): a --class {} node is reached at one address before and after enrolment; correct one of them. Nothing was changed.", o.node, o.class));
    }
    let mesh = targets::ini_address(
        &repo.join("ops/ansible/inventory/mgmt-hosts-mesh.ini"),
        &group,
        o.node,
    );
    if mesh.as_deref() == Some(a.as_str()) {
        return Err(format!("GB-432: ops/ansible/{rel} declares {} at {a}, the address the mesh inventory records for it: a --class {} node is reached at its LAN or out-of-band address, never over the mesh. Nothing was changed.", o.node, o.class));
    }
    Ok(a)
}

/// The step that opens the env door, printed first in a `--via door` plan and
/// run before the first phase (door-open.sh reuses a door already open).
pub(super) fn door_open_cmd(repo: &Path, env: &str) -> String {
    format!("'{}/ops/scripts/door-open.sh' {env}", repo.display())
}

/// A machine class whose node is the Linux VM on an Android phone: `phone`,
/// the full core joiner, and `phone-peer`, a mesh peer of a site that is not a
/// replication member (docs/design/phone-peer-profile.md). Both are reached
/// over USB until enrolled, and phase 2 prepares the VM for both.
pub(crate) fn on_phone(class: &str) -> bool {
    matches!(class, "phone" | "phone-peer")
}

/// Where a `--via usb` run keeps what it writes for the node, in the state
/// directory: `<base>.ssh` (the SSH configuration), `<base>.ini` (the Ansible
/// inventory line) and `<base>.known_hosts`.
pub(crate) fn usb_base(repo: &Path, site: &str, node: &str) -> String {
    format!(
        "{}/join-node-{site}-{node}-usb",
        crate::settings::state_dir_abs(repo)
    )
}

/// The step that writes the node's SSH configuration and inventory line,
/// printed first in a `--via usb` plan and run before the first phase (it
/// writes the same two files every time).
pub(super) fn usb_setup_cmd(repo: &Path, o: &Options) -> String {
    format!(
        "'{}/ops/scripts/phone-node-ssh.sh' --write {} --node {}",
        repo.display(),
        sh_quote(&usb_base(repo, o.site, o.node)),
        o.node
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// Gate rows H3 to H5, the plan of a phone node over USB. Phase 1 is
    /// attaching the phone and is the one manual step; phase 2 prepares the VM
    /// and then gates on its integrity checks, and reads no password; the
    /// config preflight judges the site with the class's declarations at
    /// phases 3, 7 and 12; the node is in the site's core group and converges
    /// as a core joiner; until phase 12 ssh names the configuration the run
    /// wrote and the plays its inventory line, after the goatnet's own; from
    /// phase 12 the plays use the mesh inventories alone.
    #[test]
    fn a_phone_node_is_prepared_checked_and_reached_over_usb_until_enrolled() {
        let t = joiner_checkout();
        let o = Options {
            via: "usb",
            ..opts("zagros-b", "phone", "zagros")
        };
        let ph = plan1(t.path(), &o).unwrap();
        let base = usb_base(t.path(), "zagros-b", "node-x");
        assert_eq!(ph.iter().filter(|p| p.kind == "MANUAL").count(), 0);
        assert!(
            ph[0].kind == "GATE"
                && ph[0].label.contains("the phone answers over USB")
                && ph[0].cmd.ends_with("/ops/scripts/join-node-reach.sh' usb"),
            "{}",
            ph[0].cmd
        );
        let p2: Vec<&Phase> = ph.iter().filter(|p| p.n == 2).collect();
        assert_eq!(
            p2.iter().map(|p| p.kind).collect::<Vec<_>>(),
            vec!["T", "GATE"]
        );
        let script = format!("/ops/scripts/phone-node-provision.sh' --node node-x --user <deploy.ssh_user> --base '{base}' ");
        assert!(
            p2[0].cmd.contains(&script) && p2[0].cmd.ends_with("--prepare"),
            "{}",
            p2[0].cmd
        );
        assert!(
            p2[1].cmd.contains(&script) && p2[1].cmd.ends_with("--check"),
            "{}",
            p2[1].cmd
        );
        assert!(
            ph.iter()
                .all(|p| !p.cmd.contains("seed-ssh-key.sh") && !p.cmd.contains("_NODE_PASS")),
            "a phone node reads no first-login password"
        );
        for n in [3, 7, 12] {
            let gate = &ph.iter().find(|p| p.n == n).unwrap().cmd;
            assert!(
                gate.contains("standup-config-preflight.py' zagros_b_hosts --class phone"),
                "phase {n}: {gate}"
            );
        }
        // A core joiner's converge, in the site's core group.
        assert_eq!(
            ph.iter()
                .filter(|p| p.label.contains("[core, joiner]")
                    && p.kind != "GATE"
                    && !p.cmd.contains("spock-drift-watch.yml"))
                .count(),
            7
        );
        assert_eq!(
            ph.iter()
                .filter(|p| p.cmd.contains("spock-drift-watch.yml"))
                .count(),
            2,
            "drift-watch at the founder and the node"
        );
        assert_eq!(
            ph.iter()
                .filter(|p| p.cmd.contains("spock-seed-current-check.yml"))
                .count(),
            2,
            "a phone joiner's seed is checked too"
        );
        assert_eq!(
            targets::load(t.path())
                .unwrap()
                .require("phone")
                .unwrap()
                .group("zagros-b"),
            "zagros_b_hosts"
        );
        let ssh = format!("ssh -F '{base}.ssh' <deploy.ssh_user>@node-x ");
        let usb_inv = format!(
            "-i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini -i '{base}.ini' "
        );
        for p in ph
            .iter()
            .filter(|p| (4..=11).contains(&p.n) && p.kind != "T" || p.n == 4)
        {
            if p.cmd.contains("ansible-preflight.sh") {
                assert!(p.cmd.contains(&usb_inv), "phase {}: {}", p.n, p.cmd);
            } else if p.cmd.contains("ssh ") {
                assert!(p.cmd.contains(&ssh), "phase {}: {}", p.n, p.cmd);
            }
        }
        assert!(
            ph.iter().filter(|p| p.cmd.contains(&ssh)).count() >= 3,
            "phases 4, 9 and 10 reach the node over USB"
        );
        for p in ph.iter().filter(|p| p.n >= 12) {
            assert!(
                !p.cmd.contains("-usb."),
                "phase {} is after enrolment: {}",
                p.n,
                p.cmd
            );
        }
        let p14 = ph.iter().find(|p| p.n == 14).unwrap();
        assert!(p14.cmd.contains("inventory-hosts.py zagros_b_hosts --inventory inventory/mgmt-hosts-mesh.ini --ssh-target --user <deploy.ssh_user> --host node-x") && p14.cmd.contains("ssh \"$t\" 'sudo systemctl unmask"), "{}", p14.cmd);
        // Every other class and transport plans as before: no phone script, no USB file.
        for class in ["core", "obs"] {
            for via in ["mesh", "door"] {
                let ph = plan1(
                    t.path(),
                    &Options {
                        via,
                        ..opts("zagros-b", class, "zagros")
                    },
                )
                .unwrap();
                assert!(
                    ph.iter().all(|p| !p.cmd.contains("phone-node-")
                        && !p.cmd.contains("-usb.")
                        && !p.cmd.contains("--class phone")),
                    "{class} {via}"
                );
            }
        }
    }

    /// An address goes into a command as it is only when it is an IP address
    /// or a host name: never empty, never an option (`-o...`), at most 253
    /// characters, and only letters, digits, `.`, `:` and `-`.
    #[test]
    fn only_an_ip_address_or_a_host_name_is_a_usable_address() {
        for a in [
            "192.0.2.30",
            "2001:db8::1",
            "node-x.zagros.example.org",
            "a",
        ] {
            assert!(usable_address(a), "{a}");
        }
        let longest = format!("{}.org", "a".repeat(249));
        assert_eq!(longest.len(), 253);
        assert!(usable_address(&longest));
        for a in [
            "",
            "-oProxyCommand=sh",
            "node x",
            "node;reboot",
            "node_x",
            "TBD_ZAGROS_B_MESH_IP_A",
            "nöde",
        ] {
            assert!(!usable_address(a), "{a:?}");
        }
        assert!(
            !usable_address(&format!("{}.org", "a".repeat(250))),
            "254 characters"
        );
    }

    /// A type reached at its declared address loads its own inventory last,
    /// after the transport's override; the door and the mesh each name theirs.
    #[test]
    fn a_declared_address_inventory_is_loaded_after_the_transports() {
        assert_eq!(
            declared_inventories("door", " -i inventory/zagros-b-network-jump.ini"),
            "-i inventory/mgmt-hosts.ini -i inventory/doors-groupvars.ini -i inventory/zagros-b-network-jump.ini"
        );
        assert_eq!(
            declared_inventories("mesh", " -i inventory/zagros-b-network-jump.ini"),
            "-i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini -i inventory/zagros-b-network-jump.ini"
        );
        assert_eq!(
            inventories("door", " -i t.ini"),
            "-i inventory/mgmt-hosts.ini -i t.ini -i inventory/doors-groupvars.ini"
        );
        assert_eq!(
            inventories("usb", ""),
            "-i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini"
        );
    }

    /// GB-432: a network-jump machine is reached after enrolment at the
    /// address its type's inventory declares for it. That address is used
    /// when it is an address, agrees with --address and is not the node's
    /// mesh address; every other case is refused, naming why.
    #[test]
    fn a_declared_address_is_used_only_when_it_is_usable_and_agreed() {
        let t = joiner_checkout();
        let types = targets::load(t.path()).unwrap();
        let nj = types.require("network-jump").unwrap();
        let group = nj.group("zagros-b");
        let inv = t
            .path()
            .join("ops/ansible")
            .join(nj.inventory("zagros-b").unwrap());
        let o = opts("zagros-b", "network-jump", "zagros");
        let reach = |o: &Options| declared_reach(t.path(), nj, o);

        let e = reach(&o).unwrap_err();
        assert!(
            e.starts_with("GB-432: --class network-jump")
                && e.contains("declares none for node-x")
                && e.contains("`node-x ansible_host=<its LAN or out-of-band address>`"),
            "{e}"
        );

        std::fs::write(&inv, format!("[{group}]\nnode-x ansible_host=192.0.2.30\n")).unwrap();
        assert_eq!(reach(&o).as_deref(), Ok("192.0.2.30"));
        let same = Options {
            address: Some("192.0.2.30"),
            ..opts("zagros-b", "network-jump", "zagros")
        };
        assert_eq!(reach(&same).as_deref(), Ok("192.0.2.30"));
        let other = Options {
            address: Some("192.0.2.31"),
            ..opts("zagros-b", "network-jump", "zagros")
        };
        let e = reach(&other).unwrap_err();
        assert!(
            e.starts_with("GB-432: --address 192.0.2.31 is not the address")
                && e.contains("(192.0.2.30)"),
            "{e}"
        );

        // The mesh inventory records another address for the node: still its own.
        let mesh = t.path().join("ops/ansible/inventory/mgmt-hosts-mesh.ini");
        std::fs::write(
            &mesh,
            format!("[{group}]\nnode-x ansible_host=100.127.0.21\n"),
        )
        .unwrap();
        assert_eq!(reach(&o).as_deref(), Ok("192.0.2.30"));
        // It records the same one: that is the mesh, never the declared address.
        std::fs::write(
            &mesh,
            format!("[{group}]\nnode-x ansible_host=192.0.2.30\n"),
        )
        .unwrap();
        let e = reach(&o).unwrap_err();
        assert!(
            e.contains("the address the mesh inventory records for it"),
            "{e}"
        );

        std::fs::write(
            &inv,
            format!("[{group}]\nnode-x ansible_host=-oProxyCommand=sh\n"),
        )
        .unwrap();
        let e = reach(&o).unwrap_err();
        assert!(
            e.contains("which is not an IP address or a host name"),
            "{e}"
        );

        // A type with no inventory of its own declares no address at all.
        let core = types.require("core").unwrap();
        let e = declared_reach(t.path(), core, &opts("zagros-b", "core", "zagros")).unwrap_err();
        assert!(
            e.contains("its type declares no inventory to declare it in"),
            "{e}"
        );
    }

    /// The USB transport's files live in the state directory under the
    /// site's and node's names, and the setup step writes them there.
    #[test]
    fn the_usb_files_are_named_for_the_site_and_node_in_the_state_directory() {
        let t = joiner_checkout();
        let base = usb_base(t.path(), "zagros-b", "node-x");
        assert_eq!(
            base,
            format!(
                "{}/join-node-zagros-b-node-x-usb",
                crate::settings::state_dir_abs(t.path())
            )
        );
        let o = Options {
            via: "usb",
            ..opts("zagros-b", "phone", "zagros")
        };
        assert_eq!(
            usb_setup_cmd(t.path(), &o),
            format!(
                "'{}/ops/scripts/phone-node-ssh.sh' --write '{base}' --node node-x",
                t.path().display()
            )
        );
    }

    /// GB-606: a mesh inventory line that gives the node a value that is not
    /// an address, before it is enrolled, is named; an address, quoted either
    /// way, or no line at all is not.
    #[test]
    fn a_placeholder_mesh_line_is_named_and_an_address_is_not() {
        let t = joiner_checkout();
        let mesh = t.path().join("ops/ansible/inventory/mgmt-hosts-mesh.ini");
        assert_eq!(mesh_placeholder(t.path(), "node-x"), None, "no file");
        std::fs::write(
            &mesh,
            "[zagros_b_hosts]\nnode-x ansible_host=TBD_ZAGROS_B_MESH_IP_A\n",
        )
        .unwrap();
        let e = mesh_placeholder(t.path(), "node-x").expect("a placeholder");
        assert!(
            e.starts_with("GB-606: ops/ansible/inventory/mgmt-hosts-mesh.ini")
                && e.contains(
                    "`node-x ansible_host=TBD_ZAGROS_B_MESH_IP_A` under [zagros_b_hosts]"
                )
                && e.contains("\"TBD_ZAGROS_B_MESH_IP_A\" is not an address"),
            "{e}"
        );
        for line in [
            "node-x ansible_host=100.127.0.21",
            "node-x ansible_host='100.127.0.21'",
            "node-x ansible_host=\"100.127.0.21\"",
        ] {
            std::fs::write(&mesh, format!("[zagros_b_hosts]\n{line}\n")).unwrap();
            assert_eq!(mesh_placeholder(t.path(), "node-x"), None, "{line}");
        }
        std::fs::write(&mesh, "[zagros_b_hosts]\nnode-y ansible_host=TBD\n").unwrap();
        assert_eq!(
            mesh_placeholder(t.path(), "node-x"),
            None,
            "another node's line"
        );
    }

    /// A joiner whose plan deploys its read-only dashboard ends with the
    /// sign-in step: the dashboard's name, the founder's login, and the
    /// /etc/hosts line at the node's mesh IP address once one is recorded.
    /// A host name in the mesh inventory is not an IP address for that line.
    #[test]
    fn the_dashboard_sign_in_pins_the_names_at_the_nodes_mesh_ip() {
        let t = joiner_checkout();
        let o = opts("zagros-b", "core", "zagros");
        let phase = |n: u32, cmd: &str| Phase {
            n,
            kind: "A",
            label: format!("phase {n}"),
            cmd: cmd.into(),
            writes: vec![],
        };
        let deploy = [phase(13, "ansible-playbook dashboard-deploy.yml")];
        assert_eq!(
            dashboard_sign_in(t.path(), &o, &[phase(13, "ansible-playbook other.yml")]),
            None
        );
        assert_eq!(
            dashboard_sign_in(
                t.path(),
                &o,
                &[phase(12, "ansible-playbook dashboard-deploy.yml")]
            ),
            None
        );
        let names = "dashboard.zagros-b.zagros.example.org mgmt.zagros-b.zagros.example.org oauth2.zagros-b.zagros.example.org auth.zagros-b.zagros.example.org";
        let s = dashboard_sign_in(t.path(), &o, &deploy).expect("a sign-in step");
        assert!(
            s.starts_with("sign in to zagros-b's NetBird dashboard at https://dashboard.zagros-b.zagros.example.org/ with the login you use at zagros:")
                && s.ends_with(&format!("'<node-x's mesh address, which phase 10 records in ops/ansible/inventory/mgmt-hosts-mesh.ini> {names}'")),
            "{s}"
        );
        let mesh = t.path().join("ops/ansible/inventory/mgmt-hosts-mesh.ini");
        std::fs::write(
            &mesh,
            "[zagros_b_hosts]\nnode-x ansible_host=100.127.0.21\n",
        )
        .unwrap();
        let s = dashboard_sign_in(t.path(), &o, &deploy).unwrap();
        assert!(s.ends_with(&format!("'100.127.0.21 {names}'")), "{s}");
        std::fs::write(
            &mesh,
            "[zagros_b_hosts]\nnode-x ansible_host=node-x.mesh.example.org\n",
        )
        .unwrap();
        let s = dashboard_sign_in(t.path(), &o, &deploy).unwrap();
        assert!(
            s.contains("'<node-x's mesh address"),
            "a host name is no IP address: {s}"
        );
    }
}
