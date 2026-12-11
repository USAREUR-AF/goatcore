//! The site a stand-up builds: what it reads from the config, inventories and group_vars.

use super::*;

/// What the script reads from the site's group_vars before any phase, and the
/// derived names every command string carries.
pub(crate) struct Site {
    pub(crate) repo: String,
    pub(crate) site: String,
    pub(crate) group: String,
    pub(crate) upper: String,
    pub(crate) obs_group: String,
    pub(crate) state_dir: String,
    pub(crate) ansible_pre: String,
    pub(crate) inv: &'static str,
    pub(crate) profile: String,
    pub(crate) joiner: bool,
    pub(crate) join_founder_site: String,
    pub(crate) join_founder_group: String,
    pub(crate) acl_site: String,
    pub(crate) mgmt_fqdn: String,
    /// `traefik_acme_dns_provider` (the script's ACME_DNS_PROVIDER): `azure`
    /// changes the phase-7 ACME command; anything else is the Cloudflare path.
    pub(crate) acme_dns_provider: String,
    pub(crate) intra_pair: bool,
    /// The site's group_vars turn on a dashboard fence
    /// (dashboard_oauth2_proxy_enabled or netbird_dashboard_split_enabled), so
    /// phase 10 runs dashboard-fence-deploy.yml after the dashboard.
    pub(crate) fenced: bool,
    pub(crate) obs: bool,
    pub(crate) obs_why: String,
    pub(crate) group_vars_exists: bool,
    /// Who the bootstrap belongs to: a goatlite's declared `lite.admin`, else
    /// `$OWNER_EMAIL` for the phase's own shell to expand as it always has.
    pub(crate) owner_email: String,
    /// A goatlite run (ADR 1213): `<repo>/goatlite.yaml` is `preset: lite` and
    /// names this site. Phase 1 renders the config surface first, phase 4 mints
    /// the CA when the manifest's root is missing, the profile is LAN, no obs host.
    pub(crate) lite: bool,
    /// A LAN goatlite that names its mesh address (lite.mesh_ip): phase 1 renders
    /// ops/dns/<site>/mesh-hosts and phase 12 serves it (mesh CoreDNS).
    pub(crate) lite_mesh_ip: bool,
    /// `<UPPER>_NB_API_TOKEN` is available under the declared secrets posture,
    /// so a LAN site needs no phase-11 first-login step.
    pub(crate) nb_token_available: bool,
    /// Phase 11 mints the bootstrap NetBird identity itself (ADR 1274): the site
    /// declares `goatnet_founder: true` and the posture keeps a store copy
    /// (env-file, sops, git-crypt, 1password). Otherwise phase 11 stays the
    /// person's step.
    pub(crate) phase11_mint: bool,
    /// A joining internet site's mesh DNS (ADR 1235): the goatnet's zone it
    /// serves as its own nameserver group. `None` for a founder, a LAN site,
    /// or a joiner that names no founder.
    pub(crate) mesh_dns: Option<crate::joinnode::MeshDns>,
    /// Where a joining site's nameserver group is written when the goatnet
    /// names a hub (class 5, GB-560); None writes it through the founder's
    /// management with the site's own run.
    pub(crate) mesh_dns_hub: Option<(String, crate::joinnode::MeshDnsHub)>,
    /// The checkout's machine types (ops/goatbuilder/targets/): which group_vars
    /// key declares each optional machine, and the plays that build it.
    pub(crate) targets: Targets,
    /// The obs host's three legs, from its type's file.
    pub(crate) obs_legs: [Vec<Play>; 3],
    /// `site_dns_zone` in the site's group_vars: the zone its dashboard,
    /// management, Hydra and Kratos names sit under (`<name>.<site>.<zone>`).
    pub(crate) site_dns_zone: String,
    /// The peers besides the founder a joining site's Spock wiring subscribes
    /// to, each owed the mirror before it (island mode, [`spock_mirror_peers`]).
    pub(crate) spock_peers: Vec<String>,
}

impl Site {
    /// The founder a joining site takes its shared values from: `Some(founder)`
    /// when the site declares `goatnet_founder: false` and names
    /// `join_founder_site`, else `None` (a founder, or a joiner that names no
    /// founder). Every value a joiner shares with its founder (the secrets every
    /// site holds alike, the bootstrap NetBird token) is read from here.
    pub(crate) fn joiner_founder(&self) -> Option<&str> {
        (self.joiner && !self.join_founder_site.is_empty())
            .then_some(self.join_founder_site.as_str())
    }

    /// The founder's name for a per-site variable: `<FOUNDER, - as _, upper>_<suffix>`
    /// (`NB_API_TOKEN` gives `ALPHA_NB_API_TOKEN` for founder `alpha`), on a joiner
    /// that names its founder; `None` elsewhere.
    pub(crate) fn founder_var(&self, suffix: &str) -> Option<String> {
        self.joiner_founder()
            .map(|f| format!("{}_{suffix}", f.replace('-', "_").to_uppercase()))
    }

    /// The variables that answer for the site's bootstrap NetBird token: its own
    /// `<SITE>_NB_API_TOKEN` and, on a joining site, the founder's, which it takes
    /// (ADR 1274: NetBird's users and tokens replicate from the founder, so a
    /// joiner never mints one).
    pub(crate) fn nb_token_names(&self) -> Vec<String> {
        std::iter::once(format!("{}_NB_API_TOKEN", self.upper))
            .chain(self.founder_var("NB_API_TOKEN"))
            .collect()
    }
}

pub(crate) const INV: &str = "-i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini";

/// The site a standup runs for: `--site` when given; otherwise, on a goatlite
/// run, the lite goatnet's own name — from the `--mock` fixture's config when
/// there is one, else `<repo>/goatlite.yaml` — when its `lite.name` or derived
/// environment name is `env`. Anything else still needs `--site`, in the words
/// clap would have used.
pub fn site_for(
    repo: &Path,
    fixture: Option<&config::Config>,
    env: &str,
    site: Option<&str>,
) -> Result<String> {
    if let Some(s) = site {
        return Ok(s.to_string());
    }
    let lite_name = |c: &config::Config| {
        c.preset.as_deref() == Some("lite")
            && c.lite
                .as_ref()
                .map(|l| l.name == env || l.env_name() == env)
                .unwrap_or(false)
    };
    if let Some(c) = fixture.filter(|c| lite_name(c)) {
        return Ok(c.lite.as_ref().expect("checked").name.clone());
    }
    let root = repo.join("goatlite.yaml");
    if fixture.is_none() && root.is_file() {
        // A file that does not load is the cause; a missing --site would be a wrong answer.
        // The config's own code when it carries one, else GB-025 (it does not validate).
        let c = config::load(&root).map_err(|e| {
            let code = e.downcast_ref::<goat_errors::Coded>().map(|c| c.code.clone()).unwrap_or_else(|| "GB-025".into());
            goat_errors::coded(&code, format!("{e:#}\n\n(the site is derived from goatlite.yaml when --site is left out, so fix that file or pass --site)"))
        })?;
        if lite_name(&c) {
            return Ok(c.lite.expect("checked").name);
        }
    }
    Err(goat_errors::coded("GB-243", format!("the following required arguments were not provided:\n  --site <SITE>\n\n(--site may be omitted only on a goatlite run: {} with preset lite and lite.name {env})", if fixture.is_some() { "the fixture's goatbuilder.yaml" } else { "goatlite.yaml at the checkout root" })).into())
}

/// The goatlite config for a run (ADR 1213): `<repo>/goatlite.yaml`, when it
/// exists, is `preset: lite` and its `lite.name` is this site. Read with the
/// same loader as any config, so a file that does not validate refuses the run
/// rather than being skipped.
pub fn resolve_lite(repo: &Path, site: &str) -> Result<Option<config::Config>> {
    let path = repo.join("goatlite.yaml");
    if !path.is_file() {
        return Ok(None);
    }
    // A goatlite.yaml that is not lite, or names another goatnet, is not this
    // run's: it is left alone, whatever its state. One that names this site is
    // validated in full, and a malformed one refuses the run.
    let raw = config::load_value(&path)?;
    let names_this_site = raw.get("preset").and_then(|p| p.as_str()) == Some("lite")
        && raw
            .get("lite")
            .and_then(|l| l.get("name"))
            .and_then(|n| n.as_str())
            == Some(site);
    if !names_this_site {
        return Ok(None);
    }
    Ok(Some(config::load(&path)?))
}

/// `gv_value` in the script: one group_vars value read as YAML, folded
/// scalars included, whitespace collapsed; None when the key is absent.
pub(crate) fn gv_value(file: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let doc: serde_yaml::Value = serde_yaml::from_str(&text).ok()?;
    let v = doc.get(key)?;
    let s = match v {
        serde_yaml::Value::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::Null => return None,
        other => serde_yaml::to_string(other).unwrap_or_default(),
    };
    Some(s.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The sites besides `founder` a joining `site` names as its Spock peers in
/// island mode (`inter_site_spock_topology: explicit`, `inter_site_spock_peers`
/// in its group_vars). Its own wiring at phase 6 asserts each one's reverse
/// subscription, so each is owed the mirror the founder gets. Any other
/// topology, or no such list, owes none beyond the founder.
pub(crate) fn spock_mirror_peers(gv: &Path, site: &str, founder: &str) -> Vec<String> {
    let doc: Option<serde_yaml::Value> = std::fs::read_to_string(gv)
        .ok()
        .and_then(|t| serde_yaml::from_str(&t).ok());
    let Some(doc) = doc.filter(|d| {
        d.get("inter_site_spock_topology").and_then(|v| v.as_str()) == Some("explicit")
    }) else {
        return Vec::new();
    };
    doc.get("inter_site_spock_peers")
        .and_then(|v| v.as_sequence())
        .map(|peers| {
            peers
                .iter()
                .filter_map(|p| p.as_str())
                .filter(|p| *p != site && *p != founder && !p.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The site's first host, as inputs::standup lists it (`FOUNDER_HOST`): the
/// host of the site's group whose inventory line declares `router_role=A` (the
/// core pair's A side, ADR 1282's `core-a-...`), else, where no host declares
/// it, the hosts named `mgmt-<site>-01*`. The plays that run on that host alone
/// are limited to it (`-l`, [`FOUNDER_LIMIT`]), and [`founder_check`] finds it.
pub(crate) fn founder_limit(site: &str) -> String {
    format!("the host declaring router_role=A, else mgmt-{site}-01*")
}

/// The `-l` value of a founder-limited play: the host [`founder_check`] found,
/// earlier in the same command.
pub(super) const FOUNDER_LIMIT: &str = "\"$FOUNDER_HOST\"";

/// The check a founder-limited play runs first, in its own command, from
/// ops/ansible: it reads the two management inventories for the site's first
/// host ([`founder_limit`]) into FOUNDER_HOST, which the play is limited to, or
/// GB-355 refuses the play. The host is found by its declared role, not its
/// name, so a founder named by ADR 1282 is found as one named mgmt-<site>-01.
/// Without the check, a limit that selects no host of the group let ansible
/// print "skipping: no hosts matched" and exit 0 having done nothing. It runs
/// when the play does, not when the plan is made: before phase 1 a site may
/// have no hosts in the inventory yet.
pub(super) fn founder_check(group: &str, site: &str) -> String {
    format!("FOUNDER_HOST=\"$(python3 ../scripts/inventory-hosts.py {group} --inventory inventory/mgmt-hosts.ini --inventory inventory/mgmt-hosts-mesh.ini --first-host {site} --require GB-355)\"")
}

/// `python3 ops/scripts/inventory-hosts.py <groups...> [--ssh-target]`, one line per host.
pub(crate) fn inventory_hosts(repo: &Path, groups: &[&str], ssh_target: bool) -> Vec<String> {
    let mut c = Cmd::new("python3");
    c.arg(repo.join("ops/scripts/inventory-hosts.py"))
        .args(groups);
    if ssh_target {
        c.arg("--ssh-target")
            .arg("--inventory")
            .arg(repo.join("ops/ansible/inventory/mgmt-hosts.ini"))
            .arg("--inventory")
            .arg(repo.join("ops/ansible/inventory/mgmt-hosts-mesh.ini"));
    }
    c.output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Why the obs leg cannot run in this tree, when its utility play is absent.
pub(crate) fn obs_play_missing(repo: &Path) -> Option<String> {
    if repo
        .join("ops/ansible/utility-host-bootstrap.yml")
        .is_file()
    {
        return None;
    }
    Some("has_obs_host: true, but ops/ansible/utility-host-bootstrap.yml is not in this tree, so the obs leg cannot run.".to_string())
}

/// What reading a site takes from this process's environment, passed in so a
/// test can fix it rather than read what another test is changing.
pub(super) struct SiteEnv {
    /// `GOAT_AWS_PROFILE`, when set and not empty.
    pub(super) aws_profile: Option<String>,
    /// The home directory a declared `~/` state directory is under.
    pub(super) home: String,
}

impl SiteEnv {
    pub(super) fn process() -> Self {
        SiteEnv {
            aws_profile: std::env::var("GOAT_AWS_PROFILE")
                .ok()
                .filter(|s| !s.is_empty()),
            home: std::env::var("HOME").unwrap_or_default(),
        }
    }
}

pub(crate) fn read_site(repo: &Path, o: &Options) -> Result<Site> {
    read_site_in(repo, o, &SiteEnv::process())
}

fn read_site_in(repo: &Path, o: &Options, env: &SiteEnv) -> Result<Site> {
    let site = o.site.to_string();
    let site_us = site.replace('-', "_");
    let group = format!("{site_us}_hosts");
    let obs_group = format!("{site_us}_obs_hosts");
    let upper = site_us.to_uppercase();
    let gv = repo
        .join("ops/ansible/group_vars")
        .join(&group)
        .join("vars.yml");
    let lite_cfg = resolve_lite(repo, &site)?;
    let lite = lite_cfg.is_some();
    // A goatlite grown to the internet (goatlite.md §6) declares its own AWS profile,
    // lite.internet.aws_profile or else its name, read after GOAT_AWS_PROFILE and
    // before the project's (the script reads the same order).
    let lite_internet_aws = lite_cfg
        .as_ref()
        .and_then(|c| c.lite.as_ref())
        .and_then(|l| {
            l.internet.as_ref().map(|i| {
                i.aws_profile
                    .clone()
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| l.name.clone())
            })
        });
    let aws = env
        .aws_profile
        .clone()
        .or_else(|| lite_internet_aws.clone())
        .or_else(|| crate::settings::declared_aws_profile(repo))
        .unwrap_or_else(|| "default".to_string());
    // A goatlite declares its administrator (lite.admin), so the run uses that
    // rather than an OWNER_EMAIL the person must remember to export: phase 5
    // expanded "$OWNER_EMAIL" in its arguments and died before Ansible, and
    // phase 11 named a file on the host after it.
    // A goatlite grown into a full config carries that administrator as
    // deploy.owner (goatlite-growth.md §6); an exported OWNER_EMAIL wins over it.
    let owner_email = bootstrap_owner(
        lite_cfg
            .as_ref()
            .and_then(|c| c.lite.as_ref())
            .map(|l| l.admin.clone()),
        std::env::var("OWNER_EMAIL").is_ok_and(|v| !v.is_empty()),
        crate::settings::deploy_owner(repo),
    );

    let targets = targets::load(repo)?;
    let obs_flag = targets
        .require("obs")?
        .site
        .as_ref()
        .map(|k| k.declared_by.clone())
        .unwrap_or_default();
    let obs_legs = [
        targets.obs_leg("baseline")?.plays.clone(),
        targets.obs_leg("utility")?.plays.clone(),
        targets.obs_leg("stack")?.plays.clone(),
    ];
    let (obs, obs_why) = if o.skip_obs {
        (false, "--skip-obs".to_string())
    } else if lite {
        (
            false,
            "goatlite: a lite site has no observability host (ADR 1213)".to_string(),
        )
    } else if !gv_matches(&gv, &obs_flag, "true") {
        (
            false,
            format!("{obs_flag} is not true in group_vars/{group}/vars.yml"),
        )
    } else if !repo
        .join("ops/ansible/group_vars")
        .join(&obs_group)
        .is_dir()
    {
        (false, format!("{obs_flag}: true but no config surface at group_vars/{obs_group}/ (scaffold: standup-config-preflight.py {obs_group} --scaffold-plan)"))
    } else if inventory_hosts(repo, &[&obs_group], false).is_empty() {
        (
            false,
            format!("{obs_flag}: true but no host in inventory group [{obs_group}] yet"),
        )
    } else {
        (true, String::new())
    };
    if o.obs_only && !obs {
        return Err(goat_errors::coded(
            "GB-248",
            format!("--obs-only: no obs leg to run — {obs_why}"),
        )
        .into());
    }
    // Refuse here rather than at phase 2, after the core leg has started beside it.
    if obs {
        if let Some(missing) = obs_play_missing(repo) {
            return Err(goat_errors::coded(
                "GB-248",
                format!(
                    "{missing} Re-run with --skip-obs to stand up the site without its obs host."
                ),
            )
            .into());
        }
    }

    let profile = match o.profile {
        Some(p) => p.to_string(),
        None if lite => {
            if lite_internet_aws.is_some() {
                "internet".to_string()
            } else {
                "lan".to_string()
            }
        }
        None => {
            if gv_matches(&gv, "dashboard_cert_delivery_mode", "acme") {
                "internet".to_string()
            } else {
                "lan".to_string()
            }
        }
    };
    if profile != "lan" && profile != "internet" {
        return Err(goat_errors::coded(
            "GB-242",
            format!("bad --profile '{profile}' (want lan|internet)"),
        )
        .into());
    }
    let joiner = gv_matches(&gv, "goatnet_founder", "false");
    // The posture is asked only where it decides phase 11: a declared founder
    // that is not also declared a joiner. A posture that cannot answer plans
    // the person's step (fails closed).
    let founder = declares_founder(&gv, lite);
    let phase11_mint = !joiner
        && founder
        && crate::secrets::store_declared(repo).is_some_and(|st| phase11_mints(founder, &st));
    let join_founder_site = if joiner {
        gv_first(&gv, "join_founder_site")
    } else {
        String::new()
    };
    if joiner && join_founder_site.is_empty() {
        return Err(goat_errors::coded("GB-250", format!("group_vars/{group}/vars.yml declares goatnet_founder: false and no join_founder_site — a joiner must name the founder it takes its shared values from")).into());
    }
    let join_founder_group = if join_founder_site.is_empty() {
        String::new()
    } else {
        format!("{}_hosts", join_founder_site.replace('-', "_"))
    };
    let acl_site = if joiner {
        join_founder_site.clone()
    } else {
        site.clone()
    };
    // The ACL site names the token variable phase 12 reads (<SITE>_NB_API_TOKEN),
    // so a founder site that cannot make a variable name is refused here.
    let upper_acl = acl_site.replace('-', "_").to_uppercase();
    if !acl_site.is_empty()
        && !upper_acl
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        // A joiner's ACL site is its founder's (join_founder_site); a founder's is itself.
        let source = if joiner {
            format!("join_founder_site {acl_site:?} in group_vars/{group}/vars.yml")
        } else {
            format!("the site {acl_site:?}")
        };
        return Err(goat_errors::coded("GB-263", format!("{source} is not a site id: phase 12 reads the token variable {upper_acl}_NB_API_TOKEN named after it, so it may hold only letters, digits, - and _")).into());
    }
    // A joining internet site serves the goatnet's mesh zone as its own
    // nameserver group (ADR 1235); a site with no zone to serve is refused
    // here, before any phase (GB-280).
    let mesh_dns = if joiner && profile == "internet" && !join_founder_site.is_empty() {
        Some(crate::joinnode::mesh_dns_values(
            repo,
            &gv,
            &site,
            &join_founder_site,
        )?)
    } else {
        None
    };
    let mesh_dns_hub = match &mesh_dns {
        Some(m) => match crate::joinnode::declared_hub(repo, &group) {
            Some((hub, hub_group)) => Some((
                hub.clone(),
                crate::joinnode::mesh_dns_at_hub(
                    repo,
                    &site,
                    &group,
                    &join_founder_group,
                    m,
                    &hub,
                    &hub_group,
                )?,
            )),
            None => None,
        },
        None => None,
    };
    let spock_peers = if joiner {
        spock_mirror_peers(&gv, &site, &join_founder_site)
    } else {
        Vec::new()
    };
    let mut s = Site {
        targets,
        obs_legs,
        mesh_dns,
        mesh_dns_hub,
        repo: repo.display().to_string(),
        group_vars_exists: repo.join("ops/ansible/group_vars").join(&group).is_dir(),
        owner_email,
        site,
        group,
        upper,
        obs_group,
        state_dir: crate::settings::expand_under(&crate::settings::state_dir(repo), &env.home),
        // A LAN goatlite reaches its one box directly at its inventory address and
        // declares no cloud, so no play needs AWS. with-aws defaults to
        // aws-vault whenever aws-vault is installed (ADR 1204), so without this
        // every play asked the operator's keychain, once per play. On the internet
        // profile the relay plays reach AWS (SSM, Secrets Manager), so it stays.
        ansible_pre: format!("OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES {}../scripts/with-aws {} -- ../scripts/ansible-preflight.sh",
                             // A grown goatlite declares the same as deploy.cloud: none.
                             if (lite || crate::settings::declares_no_cloud(repo)) && profile == "lan" { "GOAT_AWS_MODE=none " } else { "" }, sh_word(&aws)),
        inv: INV,
        profile,
        joiner,
        join_founder_site,
        join_founder_group,
        acl_site,
        mgmt_fqdn: mgmt_fqdn(&gv, lite_cfg.as_ref().and_then(|c| c.lite.as_ref())),
        acme_dns_provider: gv_first(&gv, "traefik_acme_dns_provider"),
        site_dns_zone: gv_first(&gv, "site_dns_zone"),
        spock_peers,
        intra_pair: gv_matches(&gv, "intra_site_pair", "true"),
        fenced: gv_matches(&gv, "dashboard_oauth2_proxy_enabled", "true") || gv_matches(&gv, "netbird_dashboard_split_enabled", "true"),
        obs,
        obs_why,
        lite,
        lite_mesh_ip: lite_cfg
            .as_ref()
            .and_then(|c| c.lite.as_ref())
            .is_some_and(|l| l.internet.is_none() && l.mesh_ip.as_deref().is_some_and(|m| !m.trim().is_empty())),
        nb_token_available: false,
        phase11_mint,
    };
    // A LAN site pauses for the first login (phase 11) only while the bootstrap
    // NetBird token is not available under the declared posture (ADR 1204). A
    // joining site, on either profile, takes the founder's (ADR 1274), so its
    // pause waits on the founder's token, or its own where it holds one.
    s.nb_token_available = (s.profile == "lan" || s.joiner) && {
        let names = s.nb_token_names();
        let have = crate::secrets::available(repo, &names);
        names.iter().any(|n| have.contains(n))
    };
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;
    use std::process::Command;

    /// The peers owed a mirror, as read_site reads them from the joiner's
    /// group_vars: in island mode the sites it names other than itself and its
    /// founder (whose mirror is always planned); in any other topology none.
    #[test]
    fn the_peers_owed_a_mirror_are_the_ones_an_island_mode_joiner_names() {
        let t = crate::testdir::path("gb-spock-peers-");
        std::fs::create_dir_all(&t).unwrap();
        let gv = t.join("vars.yml");
        std::fs::write(&gv, "site_id: zagros\ninter_site_spock_topology: explicit\ninter_site_spock_peers:\n  - alpha\n  - gamma-c\n  - zagros\n  - delta\n").unwrap();
        assert_eq!(
            spock_mirror_peers(&gv, "zagros", "alpha"),
            vec!["gamma-c".to_string(), "delta".to_string()]
        );
        std::fs::write(
            &gv,
            "inter_site_spock_topology: explicit\ninter_site_spock_peers: [alpha]\n",
        )
        .unwrap();
        assert!(spock_mirror_peers(&gv, "zagros", "alpha").is_empty());
        std::fs::write(
            &gv,
            "inter_site_spock_topology: full_mesh\ninter_site_spock_peers: [alpha, gamma-c]\n",
        )
        .unwrap();
        assert!(spock_mirror_peers(&gv, "zagros", "alpha").is_empty());
        assert!(spock_mirror_peers(&t.join("absent.yml"), "zagros", "alpha").is_empty());
        let _ = std::fs::remove_dir_all(&t);
    }

    /// An obs leg whose play is absent is named before anything runs.
    #[test]
    fn a_missing_obs_play_is_named() {
        let dir = crate::testdir::path("goatbuilder-obs-play-");
        std::fs::create_dir_all(dir.join("ops/ansible")).unwrap();
        let why = obs_play_missing(&dir).expect("an absent play is reported");
        assert!(why.contains("utility-host-bootstrap.yml"), "{why}");
        std::fs::write(dir.join("ops/ansible/utility-host-bootstrap.yml"), "---\n").unwrap();
        assert_eq!(obs_play_missing(&dir), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Declared values a phase's command line carries (the state directory, the
    /// CA audit log beside it, the AWS profile) reach the phase's shell as one word
    /// each, passed on as declared: `~/` still means the home directory, and
    /// nothing else in the value is interpreted.
    #[test]
    fn declared_paths_and_profiles_reach_the_phases_without_shell_interpolation() {
        let state = "~/a b$(x)'q`y`\"z/state";
        let profile = "p$(x) 'q\"r";
        let dir = crate::testdir::path("gb-declared-words-");
        std::fs::create_dir_all(dir.join("ops/goatbuilder")).unwrap();
        let cfg = format!(
            "schema: goatbuilder/v1\nrepo: {{source: example-org/x, image_namespace: ghcr.io/example-org}}\ncomponents: {{svc: {{declared_in: ops/pins/fleet-pins.yaml}}}}\n\
             environments: [{{name: dev, converger: push-ansible, sites: [{{name: alpha, role: founder, classes: {{core: {{}}}}}}]}}]\n\
             promotion: {{path: [{{name: dev, kind: rung, environment: dev}}]}}\ndeploy: {{state_dir: {}, aws_profile: {}}}\n",
            serde_json::to_string(state).unwrap(),
            serde_json::to_string(profile).unwrap()
        );
        std::fs::write(dir.join("ops/goatbuilder/goatbuilder.yaml"), cfg).unwrap();
        // Fixed here, not read from the process: other tests change its environment.
        let home = "/home/a-test-user".to_string();
        let env = SiteEnv {
            aws_profile: None,
            home: home.clone(),
        };
        let abs = |p: &str| {
            p.strip_prefix("~/")
                .map(|r| format!("{home}/{r}"))
                .unwrap_or_else(|| p.to_string())
        };
        let eval = |w: &str| {
            let out = Command::new("bash")
                .args(["-euo", "pipefail", "-c", &format!("printf '%s' {w}")])
                .env("HOME", &home)
                .output()
                .unwrap();
            assert!(out.status.success(), "the shell takes {w} as one word");
            String::from_utf8(out.stdout).unwrap()
        };
        let between = |cmd: &str, a: &str, b: &str| -> Option<String> {
            Some(cmd.split_once(a)?.1.split_once(b)?.0.to_string())
        };
        let mut seen = 0;
        for profile_name in ["lan", "internet"] {
            let o = Options {
                ack: "",
                env: "dev",
                site: "alpha",
                profile: Some(profile_name),
                from: 1,
                to: 14,
                skip_obs: true,
                obs_only: false,
                dry_run: true,
                parallel: false,
                graph: GraphView::Main,
                bundle: None,
                check: false,
            };
            let site = read_site_in(&dir, &o, &env).unwrap();
            for ph in phases_of(&plan(&dir, &site, &o, "R")) {
                let c = &ph.cmd;
                if let Some(w) = between(c, "../scripts/with-aws ", " -- ") {
                    assert_eq!(eval(&w), profile, "{}", ph.label);
                    seen |= 1;
                }
                if let Some(w) = between(c, "--root-key ", " --age-identity") {
                    assert_eq!(eval(&w), abs(&format!("{state}/alpha-ca/ca.key.age")));
                    seen |= 2;
                }
                if let Some(w) = between(c, "--audit-log ", " )") {
                    assert_eq!(eval(&w), abs("~/a b$(x)'q`y`\"z/ca-audit.jsonl"));
                    seen |= 4;
                }
                if let Some((_, w)) = c.split_once("mesh_ips_out=") {
                    // The relay-health box's enrolment carries its own file, inside a conditional.
                    match w.split_once(" ; else ") {
                        Some((w, _)) => assert_eq!(
                            eval(w),
                            abs(&format!("{state}/standup-alpha-relay-health-mesh-ips.json"))
                        ),
                        None => assert_eq!(
                            eval(w),
                            abs(&format!("{state}/standup-alpha-mesh-ips.json"))
                        ),
                    }
                    seen |= 8;
                }
                if let Some(w) = between(c, "model alpha > ", " && ") {
                    assert_eq!(eval(&w), abs(&format!("{state}/endstate-alpha.json")));
                    seen |= 16;
                }
            }
        }
        assert_eq!(seen, 31, "every declared word was found in the plan");
    }

    /// The ACL site names an environment variable (`<SITE>_NB_API_TOKEN`), so a
    /// joiner whose join_founder_site cannot make a variable name is refused by
    /// name before anything is planned; an ordinary one is read as before.
    #[test]
    fn a_join_founder_site_that_cannot_name_a_variable_is_refused() {
        for (jfs, ok) in [
            ("alpha", true),
            ("alpha-b", true),
            ("a$(x)", false),
            ("a;b", false),
            ("a`b`", false),
        ] {
            let repo = crate::testdir::path("gb-acl-site-");
            std::fs::create_dir_all(repo.join("ops/ansible/group_vars/pasture_hosts")).unwrap();
            std::fs::write(
                repo.join("ops/ansible/group_vars/pasture_hosts/vars.yml"),
                format!("goatnet_founder: false\njoin_founder_site: {jfs}\n"),
            )
            .unwrap();
            let o = Options {
                ack: "",
                env: "pasture",
                site: "pasture",
                profile: Some("lan"),
                from: 1,
                to: 14,
                skip_obs: true,
                obs_only: false,
                dry_run: true,
                parallel: false,
                graph: GraphView::Main,
                bundle: None,
                check: false,
            };
            match (read_site(&repo, &o), ok) {
                (Ok(s), true) => assert_eq!(s.acl_site, jfs),
                (Err(e), false) => {
                    assert!(
                        e.to_string().contains("join_founder_site") && e.to_string().contains(jfs),
                        "{e}"
                    );
                    assert_eq!(
                        e.downcast_ref::<goat_errors::Coded>()
                            .map(|c| c.code.as_str()),
                        Some("GB-263"),
                        "{jfs}: {e}"
                    );
                }
                (r, _) => panic!("{jfs}: {:?}", r.map(|s| s.acl_site)),
            }
        }
    }

    /// A joiner that names no founder has no one to take the shared values
    /// from, so it is refused before anything is planned, with join-node's code.
    #[test]
    fn a_joiner_that_names_no_founder_is_refused_with_gb_250() {
        let repo = crate::testdir::path("gb-no-founder-");
        std::fs::create_dir_all(repo.join("ops/ansible/group_vars/pasture_hosts")).unwrap();
        std::fs::write(
            repo.join("ops/ansible/group_vars/pasture_hosts/vars.yml"),
            "goatnet_founder: false\n",
        )
        .unwrap();
        let o = Options {
            ack: "",
            env: "pasture",
            site: "pasture",
            profile: Some("lan"),
            from: 1,
            to: 14,
            skip_obs: true,
            obs_only: false,
            dry_run: true,
            parallel: false,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        };
        let e = read_site(&repo, &o).err().expect("refused");
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-250"),
            "{e}"
        );
        assert!(e.to_string().contains("join_founder_site"), "{e}");
    }

    /// For a founder the ACL site is the site itself, so a site name that cannot
    /// make a variable name is refused naming the site, not join_founder_site.
    #[test]
    fn a_founder_site_that_cannot_name_a_variable_is_refused_naming_the_site() {
        for (site, ok) in [
            ("pasture", true),
            ("pasture-b", true),
            ("a;b", false),
            ("a$(x)", false),
        ] {
            let repo = crate::testdir::path("gb-acl-founder-");
            let o = Options {
                ack: "",
                env: "pasture",
                site,
                profile: Some("lan"),
                from: 1,
                to: 14,
                skip_obs: true,
                obs_only: false,
                dry_run: true,
                parallel: false,
                graph: GraphView::Main,
                bundle: None,
                check: false,
            };
            match (read_site(&repo, &o), ok) {
                (Ok(s), true) => assert_eq!(s.acl_site, site),
                (Err(e), false) => {
                    assert_eq!(
                        e.downcast_ref::<goat_errors::Coded>()
                            .map(|c| c.code.as_str()),
                        Some("GB-263"),
                        "{site}: {e}"
                    );
                    let e = e.to_string();
                    assert!(
                        e.contains(&format!("the site {site:?}"))
                            && !e.contains("join_founder_site"),
                        "{e}"
                    );
                }
                (r, _) => panic!("{site}: {:?}", r.map(|s| s.acl_site)),
            }
        }
    }

    /// The first host's description, as the inputs list prints it.
    #[test]
    fn the_founder_limit_names_the_router_role_and_the_hosts_by_name() {
        assert_eq!(
            founder_limit("pasture-b"),
            "the host declaring router_role=A, else mgmt-pasture-b-01*"
        );
    }

    /// A goatlite file in its four facts, for the site named `name`.
    fn four_facts(name: &str) -> String {
        format!("schema: goatbuilder/v1\npreset: lite\nlite:\n  name: {name}\n  host: 192.0.2.50\n  ssh_user: ubuntu\n  admin: admin@example.org\n")
    }

    /// --site wins; left out, a goatlite's name stands in when its lite.name or
    /// derived environment name is the environment, read from the fixture's
    /// config on a mock run and from the checkout's goatlite.yaml otherwise;
    /// anything else still needs --site (GB-243).
    #[test]
    fn the_site_is_the_goatlites_name_when_site_is_left_out() {
        let repo = crate::testdir::path("gb-site-for-");
        assert_eq!(
            site_for(&repo, None, "anything", Some("given")).unwrap(),
            "given"
        );
        assert_eq!(
            code_of(site_for(&repo, None, "pasture-b", None)).as_deref(),
            Some("GB-243"),
            "no goatlite.yaml"
        );
        std::fs::write(repo.join("goatlite.yaml"), four_facts("pasture-b")).unwrap();
        assert_eq!(
            site_for(&repo, None, "pasture-b", None).unwrap(),
            "pasture-b"
        );
        assert_eq!(
            site_for(&repo, None, "pasture_b", None).unwrap(),
            "pasture-b",
            "the derived environment name"
        );
        let e = site_for(&repo, None, "meadow", None).unwrap_err();
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-243"),
            "{e}"
        );
        assert!(
            e.to_string().contains("goatlite.yaml at the checkout root"),
            "{e}"
        );
        // On a mock run the fixture's config answers; the checkout's file is not read.
        let fx = crate::testdir::path("gb-site-for-fixture-");
        std::fs::write(fx.join("goatlite.yaml"), four_facts("meadow")).unwrap();
        let cfg = config::load(&fx.join("goatlite.yaml")).unwrap();
        assert_eq!(
            site_for(&repo, Some(&cfg), "meadow", None).unwrap(),
            "meadow"
        );
        let e = site_for(&repo, Some(&cfg), "pasture-b", None).unwrap_err();
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-243"),
            "{e}"
        );
        assert!(
            e.to_string().contains("the fixture's goatbuilder.yaml"),
            "{e}"
        );
    }

    /// goatlite.yaml is this run's only when it is preset lite and names this
    /// site; then it is validated in full. Any other file is left alone.
    #[test]
    fn only_a_goatlite_that_names_this_site_is_the_runs() {
        let repo = crate::testdir::path("gb-resolve-lite-");
        assert!(resolve_lite(&repo, "pasture").unwrap().is_none(), "no file");
        std::fs::write(repo.join("goatlite.yaml"), four_facts("pasture")).unwrap();
        assert_eq!(
            resolve_lite(&repo, "pasture")
                .unwrap()
                .and_then(|c| c.lite)
                .map(|l| l.name)
                .as_deref(),
            Some("pasture")
        );
        assert!(
            resolve_lite(&repo, "meadow").unwrap().is_none(),
            "it names another goatnet"
        );
        std::fs::write(
            repo.join("goatlite.yaml"),
            "preset: full\nlite: {name: pasture}\n",
        )
        .unwrap();
        assert!(
            resolve_lite(&repo, "pasture").unwrap().is_none(),
            "not lite: left alone, whatever its state"
        );
        std::fs::write(
            repo.join("goatlite.yaml"),
            "preset: lite\nlite: {name: pasture}\n",
        )
        .unwrap();
        assert!(
            resolve_lite(&repo, "pasture").is_err(),
            "one that names this site and does not validate refuses the run"
        );
    }

    /// A checkout for read_site with a stand-in secrets posture: the store is
    /// env-file, and of the names asked for, PASTURE_NB_API_TOKEN is available.
    fn read_site_tree(
        vars: Option<&str>,
        goatlite: Option<&str>,
    ) -> crate::testdir::Held<std::path::PathBuf> {
        let repo = crate::testdir::path("gb-read-site-");
        std::fs::create_dir_all(repo.join("ops/secrets")).unwrap();
        std::fs::write(
            repo.join("ops/secrets/posture.py"),
            "import sys\nargs = sys.argv[1:]\nif args[:1] == ['store']:\n    print('env-file')\nelif args[:1] == ['available']:\n    for n in args[1:]:\n        if n == 'PASTURE_NB_API_TOKEN':\n            print(n)\nelse:\n    sys.exit(2)\n",
        )
        .unwrap();
        if let Some(text) = vars {
            std::fs::create_dir_all(repo.join("ops/ansible/group_vars/pasture_hosts")).unwrap();
            std::fs::write(
                repo.join("ops/ansible/group_vars/pasture_hosts/vars.yml"),
                text,
            )
            .unwrap();
        }
        if let Some(text) = goatlite {
            std::fs::write(repo.join("goatlite.yaml"), text).unwrap();
        }
        repo
    }

    fn read_site_options(profile: Option<&'static str>, obs_only: bool) -> Options<'static> {
        Options {
            ack: "",
            env: "pasture",
            site: "pasture",
            profile,
            from: 1,
            to: 14,
            skip_obs: false,
            obs_only,
            dry_run: true,
            parallel: false,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        }
    }

    /// What read_site derives from the group_vars and the posture: the profile
    /// from dashboard_cert_delivery_mode, why there is no obs leg, the fence,
    /// phase 11's mint on a declared founder under a store copy, and the
    /// bootstrap token's availability on a LAN site only.
    #[test]
    fn read_site_derives_the_profile_the_obs_leg_the_fence_and_phase_11() {
        let env = SiteEnv {
            aws_profile: None,
            home: "/h".into(),
        };
        let repo = read_site_tree(Some("goatnet_founder: true\ndashboard_cert_delivery_mode: acme\ndashboard_oauth2_proxy_enabled: true\n"), None);
        let s = read_site_in(&repo, &read_site_options(None, false), &env).unwrap();
        assert_eq!(s.profile, "internet", "acme is the internet profile");
        assert!(!s.obs);
        assert_eq!(
            s.obs_why,
            "has_obs_host is not true in group_vars/pasture_hosts/vars.yml"
        );
        assert!(s.fenced, "the oauth2 fence alone turns the fence on");
        assert!(
            s.phase11_mint,
            "a declared founder under env-file mints at phase 11"
        );
        assert!(
            !s.nb_token_available,
            "an internet founder does not take the LAN token rule"
        );
        assert!(!s.lite);

        let repo = read_site_tree(
            Some("has_obs_host: true\ndashboard_cert_delivery_mode: file\n"),
            None,
        );
        let s = read_site_in(&repo, &read_site_options(Some("lan"), false), &env).unwrap();
        assert_eq!(s.profile, "lan");
        assert!(!s.obs);
        assert!(
            s.obs_why.starts_with(
                "has_obs_host: true but no config surface at group_vars/pasture_obs_hosts/"
            ),
            "{}",
            s.obs_why
        );
        assert!(!s.fenced);
        assert!(
            !s.phase11_mint,
            "a site that does not declare itself the founder keeps the person's step"
        );
        assert!(
            s.nb_token_available,
            "a LAN site whose token the posture has"
        );
        let e = read_site_in(&repo, &read_site_options(Some("lan"), true), &env)
            .err()
            .expect("--obs-only with no obs leg");
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-248"),
            "{e}"
        );
        assert!(
            e.to_string().contains("--obs-only: no obs leg to run"),
            "{e}"
        );
    }

    /// A goatlite grown to the internet takes the internet profile and its own
    /// AWS profile when neither is given, and names its management by the render.
    #[test]
    fn a_goatlite_grown_to_the_internet_reads_its_profile_and_aws_profile_from_goatlite_yaml() {
        let env = SiteEnv {
            aws_profile: None,
            home: "/h".into(),
        };
        let lite = format!(
            "{}  internet:\n    zone: pasture.example.org\n    aws_profile: lite-prof\n",
            four_facts("pasture")
        );
        let repo = read_site_tree(None, Some(lite.as_str()));
        let s = read_site_in(&repo, &read_site_options(None, false), &env).unwrap();
        assert!(s.lite);
        assert_eq!(s.profile, "internet");
        assert_eq!(s.ansible_pre, "OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/with-aws lite-prof -- ../scripts/ansible-preflight.sh");
        assert_eq!(s.mgmt_fqdn, "netbird.pasture.example.org");
        assert_eq!(s.owner_email, "admin@example.org");
    }

    /// A joining internet site serves the mesh zone, so one with no zone to
    /// serve is refused before any phase (GB-280).
    #[test]
    fn a_joining_internet_site_with_no_mesh_zone_is_refused() {
        let env = SiteEnv {
            aws_profile: None,
            home: "/h".into(),
        };
        let repo = read_site_tree(
            Some("goatnet_founder: false\njoin_founder_site: alpha\n"),
            None,
        );
        let e = read_site_in(&repo, &read_site_options(Some("internet"), false), &env)
            .err()
            .expect("refused");
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-280"),
            "{e}"
        );
    }
}
