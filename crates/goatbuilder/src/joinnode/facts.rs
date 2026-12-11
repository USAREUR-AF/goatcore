//! The declared facts of a site and a class that the plan reads.

use super::*;

/// The transport's inventories (`inventories`), for `goatbuilder inputs`: the
/// goatnet's base and the override; a type's own is its declaration's.
pub(crate) fn inventories_of(via: &str) -> String {
    inventories(via, "")
}

/// The environment, site and class are declared, the class is a type this
/// checkout has, it accepts the machine's family, where that is declared, and
/// the machine declares what its type requires (a tap's mode).
pub(super) fn declared(repo: &Path, o: &Options) -> Result<()> {
    let cfg = config::load(&repo.join("ops/goatbuilder/goatbuilder.yaml"))?;
    let Some(env) = cfg.environments.iter().find(|e| e.name == o.env) else {
        return Err(goat_errors::coded(
            "GB-241",
            format!(
                "unknown environment \"{}\"; declared: {:?}",
                o.env,
                cfg.environments
                    .iter()
                    .map(|e| e.name.as_str())
                    .collect::<Vec<_>>()
            ),
        )
        .into());
    };
    if !env.sites.is_empty() {
        let Some(site) = env.sites.iter().find(|s| s.name == o.site) else {
            return Err(goat_errors::coded(
                "GB-247",
                format!(
                    "site '{}' is not declared for environment '{}' (declared: {})",
                    o.site,
                    o.env,
                    env.sites
                        .iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
            .into());
        };
        if !site.classes.is_empty() && !site.classes.contains_key(o.class) {
            return Err(goat_errors::coded(
                "GB-247",
                format!(
                    "class '{}' is not declared at site '{}' (declared: {})",
                    o.class,
                    o.site,
                    site.classes.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            )
            .into());
        }
    }
    let targets = targets::load(repo)?;
    let t = targets.require(o.class)?;
    targets.check_family(repo, t, o.site, o.node)?;
    // A network tap states its mode (listen or inline); there is no default.
    // A type's inputs are set, and not the role's placeholder (GB-414).
    targets.declarations(repo, t, o.site, o.node)?;
    obs_site_facts(repo, t, o)
}

/// GB-624: a core machine sits in the site's group and is judged on one fact,
/// the NetBird client (`netbird_version`) the site's group declares.
/// GB-460: a machine whose class has its own inventory group (every class but
/// core and phone, whose machines sit in the site's group) takes none of the
/// facts the site's group carries, and its enrolment reads two of them for the
/// machine itself: the NetBird client it enrols with (the host baseline's
/// netbird-client-pin installs nothing without `netbird_version`, so phase 9
/// found no client), and its site (`site_id`, or `join_founder_site` at a
/// joining site), by which mesh-enroll-host.yml finds the goatnet's root that a
/// LAN site's management is verified against (without it the client was given
/// no root and `netbird up` timed out at phase 10). The site is not needed
/// where the management carries a public certificate (`netbird_api_ca:
/// public`, or certificates not delivered as files). Every missing one is
/// named at once, at the run's first phase, before the node changes, for a run
/// that reaches enrolment. An obs machine is GB-454's.
pub(super) fn class_site_facts(
    repo: &Path,
    t: &targets::TargetType,
    o: &Options,
) -> Result<Option<String>> {
    // Judged only for a run that enrols the machine (phases 9 and 10): one that
    // stops before them reads neither fact, and one resumed after them has enrolled.
    if matches!(o.class, "phone" | "obs") || o.to < 9 || o.from > 10 {
        return Ok(None);
    }
    if o.class == "core" {
        // A core machine sits in the site's group, which carries its site; the
        // NetBird client is the one fact a site can leave undeclared. Read as
        // Ansible reads it: the site's group, all, the machine's host_vars. A
        // file that cannot be read (a vault, broken YAML) leaves it unjudged:
        // the checks that read those files name it.
        let group = t.group(o.site);
        let declares = |m: &serde_yaml::Mapping| {
            m.get("netbird_version").is_some_and(|v| match v {
                serde_yaml::Value::Null => false,
                serde_yaml::Value::String(s) => !s.trim().is_empty(),
                _ => true,
            })
        };
        let (Ok(own), Ok(all), Ok(host)) = (
            crate::ansible_yaml::group_vars(repo, &group),
            crate::ansible_yaml::group_vars(repo, "all"),
            crate::ansible_yaml::vars_by_file(repo, "host_vars", o.node),
        ) else {
            return Ok(None);
        };
        if declares(&own) || declares(&all) || host.iter().any(|(_, m)| declares(m)) {
            return Ok(None);
        }
        return Ok(Some(format!(
            "GB-624: the site's group, {}, does not declare netbird_version: the host baseline (phase 5) installs no NetBird client without it, and phase 9 finds none. Declare it in group_vars/{}/vars.yml. Nothing on the machine was changed",
            group, group
        )));
    }
    let resolves = |k: &str| targets::resolves(repo, t, o.site, o.node, k);
    let value = |k: &str| targets::value_of(repo, t, o.site, o.node, k);
    let mut missing = Vec::new();
    if !resolves("netbird_version")? {
        missing.push("netbird_version (the NetBird client the host baseline installs)".to_string());
    }
    let public = value("netbird_api_ca")?.as_deref() == Some("public")
        || value("dashboard_cert_delivery_mode")?.is_some_and(|m| m != "file");
    if !public && !resolves("site_id")? && !resolves("join_founder_site")? {
        missing.push("site_id, or join_founder_site at a joining site (whose CA root the NetBird client is given)".to_string());
    }
    if missing.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
            "GB-460: {}, a --class {} machine at {}, does not resolve {}: its group, {}, is not the site's group, so it takes none of the site's facts, and its enrolment reads these for the machine itself. Declare them in group_vars/{}/vars.yml. Nothing on the machine was changed",
            o.node,
            o.class,
            o.site,
            missing.join("; "),
            t.group(o.site),
            t.group(o.site)
        )))
}

/// GB-589: a type whose phase 13 runs the agent-only SPIRE node (the
/// network-jump type's site-spire-agent) mints the machine's join token for
/// spire_trust_domain, which the spire role derives as
/// `<site_id>.<site_dns_zone>` (roles/spire/defaults/main.yml), read for the
/// machine itself. Its group is not the site's, so it takes neither from there,
/// and the task that would fail hides its output (no_log). Judged for a run
/// that reaches phase 13; every missing one is named at once, before the node
/// changes. A machine that resolves spire_trust_domain itself needs neither.
pub(super) fn spire_trust_domain_facts(
    repo: &Path,
    t: &targets::TargetType,
    o: &Options,
) -> Result<Option<String>> {
    if !t
        .phases
        .iter()
        .any(|e| e.builtin.as_deref() == Some("site-spire-agent"))
        || o.from > 13
        || o.to < 13
    {
        return Ok(None);
    }
    if targets::resolves(repo, t, o.site, o.node, "spire_trust_domain")? {
        return Ok(None);
    }
    let mut missing = Vec::new();
    for key in ["site_id", "site_dns_zone"] {
        if !targets::resolves(repo, t, o.site, o.node, key)? {
            missing.push(key);
        }
    }
    if missing.is_empty() {
        return Ok(None);
    }
    let group = t.group(o.site);
    Ok(Some(format!(
        "GB-589: {}, a {} machine at {}, does not resolve {}: phase 13 mints its SPIRE join token for spire_trust_domain, which the spire role derives as <site_id>.<site_dns_zone> for the machine itself, and its group, {group}, is not the site's group, so it takes neither from there. Declare them in group_vars/{group}/vars.yml with the site's own values (the zone the site's SPIRE server's trust domain uses), or set spire_trust_domain there to that server's trust domain. Nothing on the machine was changed",
        o.node,
        t.name,
        o.site,
        missing.join(", ")
    )))
}

/// The site facts an obs machine's own plays read: the client it enrols with
/// (netbird-client-pin does nothing without it), where it enrols and against
/// whose CA (mesh-enroll-host.yml), and the site's name and zone (the obs-host
/// role's registry row and secret names). Its LUKS entries carry their own
/// passphrases, which mgmt-host-luks.yml checks, so no LUKS name is a site fact.
const OBS_SITE_FACTS: &[&str] = &[
    "netbird_version",
    "mesh_enrollment_url",
    "site_id",
    "site_dns_zone",
    "site_enrollment_dns",
    "join_founder_site",
];

/// GB-454: an obs machine at a joining site sits in its own group, not under
/// the site's (obs-host-bootstrap.yml keeps it out of [mgmt_hosts]), so it
/// takes none of the facts the site's core group carries. Each one its plays
/// read must resolve for the machine itself; every missing one is named at
/// once, before anything runs. A founder site's obs host is built by standup's
/// obs leg, which enrols it through the site, and is not judged here.
fn obs_site_facts(repo: &Path, t: &targets::TargetType, o: &Options) -> Result<()> {
    let site_vars = repo
        .join("ops/ansible/group_vars")
        .join(format!("{}_hosts", o.site.replace('-', "_")))
        .join("vars.yml");
    if o.class != "obs" || !declares_joiner(&site_vars) {
        return Ok(());
    }
    let mut missing = Vec::new();
    for key in OBS_SITE_FACTS {
        if !targets::resolves(repo, t, o.site, o.node, key)? {
            missing.push(*key);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    Err(goat_errors::coded(
        "GB-454",
        format!(
            "{}, an obs machine at the joining site {}, does not resolve {}: its group is not under the site's group, so it takes none of the site's facts; declare them in group_vars/{} (the client it enrols with, where it enrols, the founder whose CA it enrols against, the site's name and zone). Nothing on the machine was changed",
            o.node,
            o.site,
            missing.join(", "),
            t.group(o.site)
        ),
    )
    .into())
}

/// What the node declares about its disk encryption, for phase 5 and GB-481.
#[derive(Debug, PartialEq)]
pub(super) enum NodeLuks {
    /// It declares at least one LUKS entry: phase 5 runs mgmt-host-luks.yml.
    Entries,
    /// It declares none, and `luks_volumes_mgmt_host: []` (where) excludes it.
    Excluded(String),
    /// It declares none, and its family does not require any.
    None,
    /// It declares none, and every model of its family (named) encrypts with LUKS.
    Missing(String),
    /// A LUKS list is set to text that is neither a list nor a template (an
    /// inventory line `luks_encrypted_lvs=[]`): refused, GB-481.
    NotAList {
        key: &'static str,
        at: String,
        value: String,
    },
}

const LUKS_LISTS: [&str; 3] = [
    "luks_installer_partitions",
    "luks_encrypted_lvs",
    "luks_volumes_mgmt_host",
];

pub(super) fn node_luks(
    repo: &Path,
    targets: &Targets,
    t: &TargetType,
    site: &str,
    node: &str,
) -> Result<NodeLuks> {
    let mut entries = 0;
    for key in LUKS_LISTS {
        match targets::list_entries(repo, t, site, node, key)? {
            Some((n, _)) => entries += n,
            // Not a list as written. A template (`"{{ site_lvs }}"`) is
            // declared: Ansible resolves it and the LUKS play reads it. Any
            // other text cannot be read as entries, and is refused.
            None => match targets::text_of(repo, t, site, node, key)? {
                Some((v, _)) if v.contains("{{") => return Ok(NodeLuks::Entries),
                Some((value, at)) => return Ok(NodeLuks::NotAList { key, at, value }),
                None => {}
            },
        }
    }
    if entries > 0 {
        return Ok(NodeLuks::Entries);
    }
    if let Some((0, at)) = targets::list_entries(repo, t, site, node, "luks_volumes_mgmt_host")? {
        return Ok(NodeLuks::Excluded(at));
    }
    // A node that names no family is not judged, as `doctor --target` does not.
    let Some((family, _)) = targets.declared_family(repo, t, site, node)? else {
        return Ok(NodeLuks::None);
    };
    Ok(match targets.models(&family) {
        Some(m) if m.every_model_uses_luks() => NodeLuks::Missing(family),
        _ => NodeLuks::None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// An obs machine at a joining site sits in its own group, not under the
    /// site's, so the site facts its plays read must resolve for it: each
    /// missing one is named in one refusal (GB-454), before anything runs. A
    /// founder site's obs host (standup's obs leg) and other classes are not
    /// judged, and a value from the machine's own host_vars counts.
    #[test]
    fn an_obs_machine_at_a_joining_site_needs_the_site_facts_its_plays_read() {
        let t = joiner_checkout();
        let targets = targets::load(t.path()).unwrap();
        let obs = targets.require("obs").unwrap();
        let ogv = t.path().join("ops/ansible/group_vars/zagros_b_obs_hosts");
        std::fs::create_dir_all(&ogv).unwrap();
        std::fs::write(
            ogv.join("vars.yml"),
            "obs_scrape_targets:\n  - {name: core, addr: \"192.0.2.10:9100\", job: node}\n",
        )
        .unwrap();
        let err = obs_site_facts(t.path(), obs, &opts("zagros-b", "obs", "zagros")).unwrap_err();
        assert_eq!(
            err.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-454")
        );
        let e = err.to_string();
        assert!(
            e.contains("node-x, an obs machine at the joining site zagros-b"),
            "{e}"
        );
        for k in OBS_SITE_FACTS {
            assert!(e.contains(k), "{k} named: {e}");
        }
        // The LUKS play checks each entry's own passphrase, so no variable name
        // or router_role is a site fact the machine must carry.
        assert!(
            !e.contains("luks_passphrase_envvar") && !e.contains("router_role"),
            "{e}"
        );
        assert!(e.contains("group_vars/zagros_b_obs_hosts"), "{e}");
        // Five in the group, the sixth in the machine's own host_vars: nothing missing.
        std::fs::write(
            ogv.join("vars.yml"),
            "obs_scrape_targets:\n  - {name: core, addr: \"192.0.2.10:9100\", job: node}\nnetbird_version: \"0.75.1\"\nmesh_enrollment_url: \"https://netbird.example.net:443\"\nsite_enrollment_dns: netbird.example.net\njoin_founder_site: zagros\nsite_dns_zone: zagros.example.org\n",
        )
        .unwrap();
        let e = obs_site_facts(t.path(), obs, &opts("zagros-b", "obs", "zagros"))
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("does not resolve site_id:"),
            "only the one left: {e}"
        );
        std::fs::create_dir_all(t.path().join("ops/ansible/host_vars")).unwrap();
        std::fs::write(
            t.path().join("ops/ansible/host_vars/node-x.yml"),
            "site_id: zagros-b\n",
        )
        .unwrap();
        obs_site_facts(t.path(), obs, &opts("zagros-b", "obs", "zagros")).unwrap();
        // An empty value is not a value.
        std::fs::write(
            t.path().join("ops/ansible/host_vars/node-x.yml"),
            "site_id: \"\"\n",
        )
        .unwrap();
        assert!(
            obs_site_facts(t.path(), obs, &opts("zagros-b", "obs", "zagros"))
                .unwrap_err()
                .to_string()
                .contains("site_id")
        );
        // Not judged: a core at the same site, and an obs host at a founder site.
        let core = targets.require("core").unwrap();
        obs_site_facts(t.path(), core, &opts("zagros-b", "core", "zagros")).unwrap();
        obs_site_facts(t.path(), obs, &opts("zagros", "obs", "zagros")).unwrap();
    }

    /// A network-jump machine's phase 13 mints its SPIRE join token for
    /// spire_trust_domain, which the spire role derives from site_id and
    /// site_dns_zone read for the machine itself; its group is not the site's,
    /// so it takes neither from there. A run that reaches phase 13 is refused
    /// at its first phase (GB-589), naming each one it does not resolve, unless
    /// the machine resolves spire_trust_domain itself.
    #[test]
    fn a_network_jump_machine_needs_its_spire_trust_domain_before_any_phase() {
        let t = joiner_checkout();
        let targets = targets::load(t.path()).unwrap();
        let nj = targets.require("network-jump").unwrap();
        let g = t
            .path()
            .join("ops/ansible/group_vars/zagros_network_jump_hosts");
        std::fs::create_dir_all(&g).unwrap();
        std::fs::write(g.join("vars.yml"), "site_id: zagros\n").unwrap();
        let o = opts("zagros", "network-jump", "zagros");
        let e = spire_trust_domain_facts(t.path(), nj, &o)
            .unwrap()
            .expect("refused");
        assert!(
            e.starts_with(
                "GB-589: node-x, a network-jump machine at zagros, does not resolve site_dns_zone"
            ),
            "{e}"
        );
        assert!(
            !e.contains("site_id,") && e.contains("group_vars/zagros_network_jump_hosts/vars.yml"),
            "{e}"
        );
        assert!(e.contains("spire_trust_domain"), "names the other way: {e}");
        std::fs::write(g.join("vars.yml"), "herd_connector_image: x\n").unwrap();
        let e = spire_trust_domain_facts(t.path(), nj, &o)
            .unwrap()
            .expect("refused");
        assert!(
            e.contains("does not resolve site_id, site_dns_zone"),
            "both named at once: {e}"
        );
        std::fs::write(
            g.join("vars.yml"),
            "site_id: zagros\nsite_dns_zone: zagros.example.org\n",
        )
        .unwrap();
        assert_eq!(spire_trust_domain_facts(t.path(), nj, &o).unwrap(), None);
        std::fs::write(
            g.join("vars.yml"),
            "spire_trust_domain: zagros.zagros.example.org\n",
        )
        .unwrap();
        assert_eq!(spire_trust_domain_facts(t.path(), nj, &o).unwrap(), None);
        // Not judged: a run that does not reach phase 13, and a class with no SPIRE agent.
        std::fs::write(g.join("vars.yml"), "site_id: zagros\n").unwrap();
        assert_eq!(
            spire_trust_domain_facts(
                t.path(),
                nj,
                &Options {
                    to: 12,
                    ..opts("zagros", "network-jump", "zagros")
                }
            )
            .unwrap(),
            None
        );
        assert_eq!(
            spire_trust_domain_facts(
                t.path(),
                nj,
                &Options {
                    from: 14,
                    ..opts("zagros", "network-jump", "zagros")
                }
            )
            .unwrap(),
            None
        );
        assert!(spire_trust_domain_facts(
            t.path(),
            nj,
            &Options {
                from: 13,
                to: 13,
                ..opts("zagros", "network-jump", "zagros")
            }
        )
        .unwrap()
        .is_some());
        let bg = targets.require("breakglass").unwrap();
        assert_eq!(
            spire_trust_domain_facts(t.path(), bg, &opts("zagros", "breakglass", "zagros"))
                .unwrap(),
            None
        );
    }

    /// Gate rows I3 and C1: a node that declares LUKS entries is encrypted in
    /// phase 5, before the baseline installs Docker, so Docker's data-root is
    /// on the mounted encrypted LV (#1823). The step is mgmt-host-luks.yml
    /// narrowed to the node.
    #[test]
    fn a_node_with_luks_entries_is_encrypted_before_the_baseline() {
        let t = joiner_checkout();
        host_vars(&t, LUKS_NODE);
        for class in ["core", "obs"] {
            let ph = plan(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
            let luks = ph
                .iter()
                .position(|p| p.cmd.contains(" mgmt-host-luks.yml "))
                .unwrap_or_else(|| panic!("{class}: no LUKS step"));
            let base = ph
                .iter()
                .position(|p| p.cmd.contains(" mgmt-host-baseline.yml "))
                .unwrap();
            assert_eq!((ph[luks].n, ph[luks].kind), (5, "A"), "{class}");
            assert!(
                luks < base && ph[base].n == 5,
                "{class}: LUKS before the baseline"
            );
            let group = if class == "core" {
                "zagros_b_hosts"
            } else {
                "zagros_b_obs_hosts"
            };
            // apt reaches the site cache before the LUKS role installs its
            // packages: the baseline's own site-cache-client role, as a play of
            // its own, is phase 5's first step.
            let cache = ph
                .iter()
                .position(|p| p.cmd.contains(" site-cache-client.yml "))
                .unwrap_or_else(|| panic!("{class}: no site-cache step"));
            assert_eq!(
                (ph[cache].n, ph[cache].kind, cache + 1),
                (5, "A", luks),
                "{class}: the cache step, then LUKS"
            );
            assert!(
                ph[cache].cmd.contains(&format!(
                    "site-cache-client.yml -e target={group} -l node-x"
                )),
                "{class}: {}",
                ph[cache].cmd
            );
            assert!(
                ph[luks].cmd.contains(&format!(
                    "mgmt-host-luks.yml -e target={group} -e site_id=zagros-b -l node-x"
                )),
                "{class}: {}",
                ph[luks].cmd
            );
            // And again right after the baseline, whose reboot locks a volume
            // that does not unlock at boot; only the LUKS play reopens it.
            assert_eq!((ph[base + 1].n, ph[base + 1].kind), (5, "A"), "{class}");
            assert_eq!(
                ph[base + 1].cmd,
                ph[luks].cmd,
                "{class}: LUKS again after the baseline"
            );
        }
    }

    /// A LUKS list set to text that is not a template (an inventory line
    /// `luks_encrypted_lvs=[]`) is not a list the plan can read: refused at the
    /// run's first phase (GB-481), not counted as declared.
    #[test]
    fn a_luks_list_set_to_plain_text_is_refused() {
        let t = joiner_checkout();
        let inv = t.path().join("ops/ansible/inventory");
        std::fs::create_dir_all(&inv).unwrap();
        std::fs::write(
            inv.join("mgmt-hosts.ini"),
            "[zagros_b_hosts]\nnode-x luks_encrypted_lvs=[]\n",
        )
        .unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let gate = ph
            .iter()
            .find(|p| p.cmd.contains("GB-481"))
            .expect("refused");
        assert_eq!((gate.n, gate.kind), (1, "GATE"));
        assert!(
            gate.cmd.contains("luks_encrypted_lvs") && gate.cmd.contains("not a list"),
            "{}",
            gate.cmd
        );
        assert!(
            !ph.iter().any(|p| p.cmd.contains(" mgmt-host-luks.yml ")),
            "no LUKS step from it"
        );
    }

    /// A node that declares no LUKS entry gets a SKIP row in phase 5 saying so,
    /// and one whose site declares `luks_volumes_mgmt_host: []` says that is the
    /// declared exclusion.
    #[test]
    fn a_node_without_luks_entries_skips_the_step_and_says_why() {
        let t = joiner_checkout();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let skip = ph
            .iter()
            .find(|p| p.n == 5 && p.kind == "SKIP")
            .expect("a SKIP row in phase 5");
        assert!(
            skip.cmd.contains("node-x declares no LUKS entry"),
            "{}",
            skip.cmd
        );
        assert!(!ph.iter().any(|p| p.cmd.contains(" mgmt-host-luks.yml ")));
        assert!(
            !ph.iter().any(|p| p.cmd.contains(" site-cache-client.yml ")),
            "the baseline's own role points apt at the cache, as before"
        );
        std::fs::write(
            t.path()
                .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml"),
            format!(
                "{}luks_volumes_mgmt_host: []\n",
                std::fs::read_to_string(
                    t.path()
                        .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml")
                )
                .unwrap()
            ),
        )
        .unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let skip = ph
            .iter()
            .find(|p| p.n == 5 && p.kind == "SKIP")
            .expect("a SKIP row in phase 5");
        assert!(skip.cmd.contains("the declared exclusion"), "{}", skip.cmd);
    }

    /// A LUKS list given as a template (`luks_encrypted_lvs: "{{ site_lvs }}"`)
    /// is declared: Ansible resolves it, so phase 5 runs the LUKS step and
    /// GB-481 does not refuse the node.
    #[test]
    fn a_templated_luks_list_counts_as_declared() {
        let t = joiner_checkout();
        host_vars(
            &t,
            "platform_family: host-class\nluks_encrypted_lvs: \"{{ site_lvs }}\"\n",
        );
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        assert!(
            ph.iter()
                .any(|p| p.n == 5 && p.cmd.contains(" mgmt-host-luks.yml ")),
            "the LUKS step runs"
        );
        assert!(!ph.iter().any(|p| p.cmd.contains("GB-481")));
    }
}
