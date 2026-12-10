//! Phase 13's signal-federation steps for a joiner's core node.

use super::*;

/// Phase 13's signal-federation steps for a joiner's core node, after the Spock
/// wiring (ADR 1085 Amendment 1). A peer is present on exactly one signal
/// server, so a second management node that can take signal load needs its
/// signal and the founder's to forward offers to each other, over the mesh
/// with a relay-tunneled backup.
///
/// The gate comes first and checks what the operator's repository must hold
/// before anything changes: both sites' federation group_vars, complete and
/// crossed (each side's peer address and name are the other's), the founder's
/// relay inventory pinning each federation hostname to its own node's tunnel,
/// the hostnames resolving to the relays, and the shared token in the
/// environment. Then, in the order that never exposes an unauthenticated
/// surface: the token and proxy on the joiner and on the founder, the
/// federation routers and certificates, the joiner's relay tunnel, the relay
/// pins, and the delivery proof. A joiner that declares
/// `signal_federation_absent_reason` gets the gate and a SKIP line instead:
/// the gate passes when the founder is off too, or when the founder federates
/// with another joiner and does not name this one (a third site).
///
/// Returns whether the federation steps run, and with them the joiner's
/// front door (traefik-acme.yml); false when the site declares it off.
pub(super) fn signal_federation(
    ev: &mut Vec<Phase>,
    repo: &Path,
    gv: &Path,
    site: &str,
    founder: &str,
    pre: &str,
    inv: &str,
) -> bool {
    let (rows, on) = signal_federation_rows(
        repo,
        &repo.display().to_string(),
        gv,
        site,
        founder,
        pre,
        inv,
    );
    ev.extend(rows.into_iter().map(|(kind, label, cmd)| Phase {
        n: 13,
        kind,
        label,
        cmd,
        writes: Vec::new(),
    }));
    on
}

/// The signal-federation rows themselves, as (kind, label, command), for
/// whichever verb runs them: join-node's phase 13 and a joiner's standup
/// (phase 9). `repo` is where plays and group_vars are read; `r` is the
/// checkout path the commands carry. Returns whether the federation steps run.
pub(crate) fn signal_federation_rows(
    repo: &Path,
    r: &str,
    gv: &Path,
    site: &str,
    founder: &str,
    pre: &str,
    inv: &str,
) -> (Vec<(&'static str, String, String)>, bool) {
    let mut ev: Vec<(&'static str, String, String)> = Vec::new();
    let site_group = format!("{}_hosts", site.replace('-', "_"));
    let founder_group = format!("{}_hosts", founder.replace('-', "_"));
    let p = |kind: &'static str, label: String, cmd: String| (kind, label, cmd);
    // The founder site is read from vars.yml: one shell word wherever it is used.
    let w = |v: String| sh_word(&v);
    ev.push(p("GATE", format!("[signal federation] the repo declares it on both sides: {site_group} and {founder_group} crossed and complete, {founder}'s relay inventory pins each federation hostname to its own node, the names resolve to the relays, the shared token is in the environment"), format!("python3 '{r}/ops/scripts/signal-federation-check.py' {site} --peer {} --resolve --require-env", w(founder.to_string()))));
    if !gv_first(gv, "signal_federation_absent_reason").is_empty() {
        ev.push(p("SKIP", format!("[signal federation] declared off at {site} (signal_federation_absent_reason in group_vars/{site_group}); the gate above proved no side expects it: {founder} is off too, or federates with another site"), format!("echo '>> signal federation: declared off for {site} (signal_federation_absent_reason); nothing to converge'")));
        return (ev, false);
    }
    let rathole = crate::standup::site_play(repo, founder, "rathole-client.yml");
    let relay_inv = w(format!("inventory/hosts-{founder}.ini"));
    let rathole = w(rathole);
    let missing = sh_quote(&format!("{founder} relay inventory inventory/hosts-{founder}.ini missing — generate it: inventory/generate-relays.sh {founder} terraform-{founder}"));
    let need_relay_inv = format!("{{ [ -f {relay_inv} ] || {{ echo {missing}; exit 1; }}; }}");
    ev.push(p("A", format!("[signal federation] token + dual-path proxy on the joiner {site} first (the token is enforced before any public path reaches it)"), format!("cd '{r}/ops/ansible' && {pre} {inv} signal-federation-transport.yml -e federation_site={site}")));
    ev.push(p("A", format!("[signal federation] token + dual-path proxy on the founder {founder} (the same change, not a follow-up: one direction alone leaves offers undeliverable)"), format!("cd '{r}/ops/ansible' && {pre} {inv} signal-federation-transport.yml -e {}", w(format!("federation_site={founder}")))));
    ev.push(p("A", "[signal federation] each node's federation router and its certificate (Traefik, DNS-01)".to_string(), format!("cd '{r}/ops/ansible' && {pre} {inv} traefik-acme.yml -e target={site_group} && {pre} {inv} traefik-acme.yml -e {}", w(format!("target={founder_group}")))));
    ev.push(p("A", format!("[signal federation] the joiner's tunnel to every {founder} relay ({rathole}, service rathole_client_service_name)"), format!("cd '{r}/ops/ansible' && {need_relay_inv} && {pre} -i {relay_inv} {inv} {rathole} -e rathole_client_target={site_group}")));
    ev.push(p("A", format!("[signal federation] {founder}'s relays: the {site} backend and its federation-hostname pin, re-rendered and post-checked (relay-ingress-add-site.yml)"), format!("cd '{r}/ops/ansible' && {need_relay_inv} && {pre} -i {relay_inv} -i {} {inv} relay-ingress-add-site.yml -e target=goat_relay_hosts -e {} -e join_site={site}", w(format!("inventory/{founder}-goat-relay-alias.ini")), w(format!("founder_site={founder}")))));
    ev.push(p("GATE", "[signal federation] proven from both nodes: transport up both ways, an offer forwarded and delivered".to_string(), format!("cd '{r}/ops/ansible' && {pre} {inv} signal-federation-verify.yml -e federation_site={site} -e {}", w(format!("federation_peer_site={founder}")))));
    (ev, true)
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;
    use std::process::Command;

    /// Gate row I3, the data router: a joiner's core node runs zenoh-deploy.yml
    /// for its site's core group, limited to the node, in phase 13 after the
    /// Spock wiring and signal federation (on, or declared off). A founder's
    /// core node and the other classes run no router step of join-node's.
    #[test]
    fn a_joiners_core_node_deploys_its_data_router_after_signal_federation() {
        let t = joiner_checkout();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let router: Vec<&Phase> = ph
            .iter()
            .filter(|p| p.cmd.contains("zenoh-deploy.yml"))
            .collect();
        assert_eq!(
            router.len(),
            1,
            "{:?}",
            router.iter().map(|p| &p.label).collect::<Vec<_>>()
        );
        assert_eq!((router[0].n, router[0].kind), (13, "A"));
        assert!(router[0].cmd.ends_with("zenoh-deploy.yml -e target=zagros_b_hosts -e zenoh_slot_fragment_bootstrap_if_unassigned=true -l node-x"), "the first-render check, as standup phase 9 asks for it: {}", router[0].cmd);
        assert!(
            !router[0].cmd.contains("zenoh_slot_fragment_bootstrap="),
            "never the role's switch itself: {}",
            router[0].cmd
        );
        let at = |needle: &str| ph.iter().position(|p| p.cmd.contains(needle)).unwrap();
        assert!(
            at("signal-federation-verify.yml") < at("zenoh-deploy.yml"),
            "after the federation proof"
        );
        assert!(ph[at("zenoh-deploy.yml") + 1..]
            .iter()
            .all(|p| p.n > 13 || !p.cmd.contains("signal-federation")));
        // Federation declared off: the router still runs, after the SKIP.
        let gv = t
            .path()
            .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml");
        let mut text = std::fs::read_to_string(&gv).unwrap();
        text.push_str("signal_federation_absent_reason: one node holds every peer\n");
        std::fs::write(&gv, text).unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let skip = ph
            .iter()
            .position(|p| p.kind == "SKIP" && p.label.starts_with("[signal federation]"))
            .unwrap();
        let router = ph
            .iter()
            .position(|p| p.cmd.contains("zenoh-deploy.yml"))
            .expect("the router runs with federation off");
        assert!(skip < router);
        // Other classes, and a founder's core node, run no router step of join-node's.
        for class in ["obs", "breakglass", "network-jump"] {
            assert!(
                plan(t.path(), &opts("zagros-b", class, "zagros"))
                    .unwrap()
                    .iter()
                    .all(|p| !p.cmd.contains("zenoh-deploy.yml")),
                "{class}"
            );
        }
        let gvf = t.path().join("ops/ansible/group_vars/zagros_hosts");
        std::fs::create_dir_all(&gvf).unwrap();
        std::fs::write(gvf.join("vars.yml"), "goatnet_founder: true\n").unwrap();
        assert!(plan(t.path(), &opts("zagros", "core", "zagros"))
            .unwrap()
            .iter()
            .all(|p| !p.cmd.contains("zenoh-deploy.yml")));
    }

    /// After the Spock wiring, a joiner's core node runs signal federation:
    /// the repo gate first, then the joiner's token and proxy before the
    /// founder's, the routers, the joiner's tunnel, the founder's relay pins,
    /// and the delivery proof last. Nothing in it names a site but the two
    /// the checkout declares.
    #[test]
    fn a_joiner_core_node_federates_signal_after_the_spock_wiring() {
        let t = joiner_checkout();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let rewire = ph
            .iter()
            .position(|p| p.label.contains("Spock wiring again"))
            .unwrap();
        let fed: Vec<&Phase> = ph
            .iter()
            .filter(|p| p.label.starts_with("[signal federation]"))
            .collect();
        assert_eq!(
            fed.len(),
            7,
            "{:?}",
            fed.iter().map(|p| &p.label).collect::<Vec<_>>()
        );
        let first = ph
            .iter()
            .position(|p| p.label.starts_with("[signal federation]"))
            .unwrap();
        assert!(
            ph[rewire + 1].cmd.contains("seed_check_phase=after"),
            "the seed check follows the Spock wiring: {}",
            ph[rewire + 1].label
        );
        let drift = ph
            .iter()
            .filter(|p| p.cmd.contains("spock-drift-watch.yml"))
            .count();
        assert!(
            ph[rewire + 2..rewire + 2 + drift]
                .iter()
                .all(|p| p.cmd.contains("spock-drift-watch.yml")),
            "drift-watch follows the seed check"
        );
        assert_eq!(
            first,
            rewire + 2 + drift,
            "federation follows the Spock wiring, its seed check and drift-watch directly"
        );
        assert!(fed.iter().all(|p| p.n == 13));
        assert_eq!(fed[0].kind, "GATE");
        assert!(
            fed[0].cmd.ends_with(
                "signal-federation-check.py' zagros-b --peer zagros --resolve --require-env"
            ),
            "{}",
            fed[0].cmd
        );
        assert!(
            fed[1]
                .cmd
                .ends_with("signal-federation-transport.yml -e federation_site=zagros-b"),
            "joiner first: {}",
            fed[1].cmd
        );
        assert!(
            fed[2]
                .cmd
                .ends_with("signal-federation-transport.yml -e federation_site=zagros"),
            "{}",
            fed[2].cmd
        );
        assert!(
            fed[3]
                .cmd
                .contains("traefik-acme.yml -e target=zagros_b_hosts")
                && fed[3]
                    .cmd
                    .contains("traefik-acme.yml -e target=zagros_hosts"),
            "{}",
            fed[3].cmd
        );
        assert!(
            fed[4].cmd.contains("-i inventory/hosts-zagros.ini")
                && fed[4]
                    .cmd
                    .contains("site-rathole-client.yml -e rathole_client_target=zagros_b_hosts"),
            "{}",
            fed[4].cmd
        );
        assert!(fed[5].cmd.contains("-i inventory/zagros-goat-relay-alias.ini") && fed[5].cmd.contains("relay-ingress-add-site.yml -e target=goat_relay_hosts -e founder_site=zagros -e join_site=zagros-b"), "{}", fed[5].cmd);
        assert_eq!(fed[6].kind, "GATE");
        assert!(fed[6].cmd.ends_with("signal-federation-verify.yml -e federation_site=zagros-b -e federation_peer_site=zagros"), "{}", fed[6].cmd);
        assert!(fed.iter().all(|p| !p.cmd.contains("-e site_id")));
        // A founder keeping its own rathole-client play gets it.
        std::fs::write(
            t.path().join("ops/ansible/zagros-rathole-client.yml"),
            "---\n",
        )
        .unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        assert!(ph.iter().any(|p| p
            .cmd
            .contains(" zagros-rathole-client.yml -e rathole_client_target=zagros_b_hosts")));
        // The missing relay inventory stops the step with how to make it.
        let step = ph
            .iter()
            .find(|p| p.cmd.contains("relay-ingress-add-site.yml"))
            .unwrap();
        let o = Command::new("bash")
            .args(["-euo", "pipefail", "-c", &step.cmd])
            .output()
            .unwrap();
        assert!(
            !o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .contains("generate-relays.sh zagros terraform-zagros")
        );
    }

    /// Gate row I3, the front door: a joiner's core node that declares signal
    /// federation off still gets its front door, after the data router, for
    /// the site's core group limited to the node. Its profile is the site's
    /// declaration: `dashboard_cert_delivery_mode: acme` is an internet site,
    /// whose door is traefik-acme.yml; anything else is a LAN site, whose door
    /// is lan-traefik-routes.yml. With federation on, the federation steps set
    /// up the door (traefik-acme.yml), and no second door step runs.
    #[test]
    fn a_joiner_gets_its_front_door_with_signal_federation_off() {
        let t = joiner_checkout();
        let gv = t
            .path()
            .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml");
        let base = std::fs::read_to_string(&gv).unwrap();
        fn door(ph: &[Phase]) -> Vec<&Phase> {
            ph.iter()
                .filter(|p| p.label.starts_with("[front door]"))
                .collect()
        }
        // Federation on: the federation steps own the door.
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        assert!(
            door(&ph).is_empty(),
            "{:?}",
            door(&ph).iter().map(|p| &p.label).collect::<Vec<_>>()
        );
        assert_eq!(
            ph.iter()
                .filter(|p| p.cmd.contains("traefik-acme.yml"))
                .count(),
            1
        );
        // Federation off, a LAN site: the LAN routes, after the router.
        std::fs::write(
            &gv,
            format!("{base}signal_federation_absent_reason: one node holds every peer\n"),
        )
        .unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let d = door(&ph);
        assert_eq!(
            d.len(),
            1,
            "{:?}",
            d.iter().map(|p| &p.label).collect::<Vec<_>>()
        );
        assert_eq!((d[0].n, d[0].kind), (13, "A"));
        // No console's Traefik run is planned at this site: the door asks the LAN DNS itself.
        assert!(
            d[0].cmd.ends_with(
                "lan-traefik-routes.yml -e target=zagros_b_hosts -e site_id=zagros-b -l node-x"
            ),
            "{}",
            d[0].cmd
        );
        let at = |needle: &str| ph.iter().position(|p| p.cmd.contains(needle)).unwrap();
        assert!(
            at("zenoh-deploy.yml") < at("lan-traefik-routes.yml"),
            "after the router"
        );
        // Federation off, an internet site: traefik-acme.yml, limited to the node.
        std::fs::write(&gv, format!("{base}signal_federation_absent_reason: one node holds every peer\ndashboard_cert_delivery_mode: acme\n")).unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let d = door(&ph);
        assert_eq!(d.len(), 1);
        assert!(
            d[0].cmd
                .ends_with("traefik-acme.yml -e target=zagros_b_hosts -l node-x"),
            "{}",
            d[0].cmd
        );
        assert!(ph.iter().all(|p| !p.cmd.contains("lan-traefik-routes.yml")));
        // Other classes, and a founder's core node, get no door step here.
        for class in ["obs", "breakglass", "network-jump"] {
            assert!(
                door(&plan(t.path(), &opts("zagros-b", class, "zagros")).unwrap()).is_empty(),
                "{class}"
            );
        }
        let gvf = t.path().join("ops/ansible/group_vars/zagros_hosts");
        std::fs::create_dir_all(&gvf).unwrap();
        std::fs::write(gvf.join("vars.yml"), "goatnet_founder: true\n").unwrap();
        assert!(door(&plan(t.path(), &opts("zagros", "core", "zagros")).unwrap()).is_empty());
    }
}
