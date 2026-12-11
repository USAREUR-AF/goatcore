//! What the site does not run yet, as the plan reports it.

use super::*;

/// One service the site does not run yet, as the plan prints it.
fn not_run_line(service: &str, reason: &str) -> String {
    format!("{service} \u{2014} {reason}")
}

/// What the plan's steps build, by the play each one runs, in the end-state
/// catalog's service names (gate row I3): the plan and the model are compared
/// name for name. The health publishers are `PUBLISHERS`; the site's
/// bootstrap play builds `BOOTSTRAP_BUILDS`. A test holds every name here to
/// the catalog and every play to the repository.
const BUILDERS: [(&str, &[&str]); 25] = [
    ("minio-bootstrap.yml", &["minio"]),
    ("portal-deploy.yml", &["portal"]),
    ("id-admin-console-deploy.yml", &["id-admin-console"]),
    ("onboard-runner-deploy.yml", &["onboard-runner"]),
    ("audit-subscriber-deploy.yml", &["audit-subscriber"]),
    ("ory-deploy.yml", &["ory", "kratos-selfservice-ui"]),
    ("signal-federation-transport.yml", &["federation-proxy"]),
    ("traefik-acme.yml", &["traefik"]),
    ("lan-traefik-routes.yml", &["traefik"]),
    ("zenoh-deploy.yml", &["zenoh-router"]),
    ("spire-deploy.yml", &["spire", "spire-agent"]),
    ("grant-keyd-deploy.yml", &["grant-keyd"]),
    ("goat-coredns.yml", &["mesh-coredns"]),
    ("dashboard-deploy.yml", &["netbird-dashboard"]),
    ("lan-coredns-deploy.yml", &["lan-coredns"]),
    ("goat-docs-deploy.yml", &["goat-docs"]),
    ("goat-logship-deploy.yml", &["goat-logship"]),
    ("isitup-deploy.yml", &["isitup"]),
    ("consistency-console-deploy.yml", &["consistency-console"]),
    ("relay-health-deploy.yml", &["relay-health"]),
    ("compliance-proxy-deploy.yml", &["compliance-proxy"]),
    // A publisher's play also runs its rollup where the site turns it on
    // (`node_net_health_rollup_enabled`, `consistency_health_rollup_enabled`);
    // the model marks the rollup present only then.
    ("node-net-health-deploy.yml", &["node-net-health-rollup"]),
    (
        "consistency-health-deploy.yml",
        &["consistency-health-rollup"],
    ),
    (
        "obs-host-bootstrap.yml",
        &["prometheus", "alertmanager", "grafana", "obs-exporters"],
    ),
    // A single-host joiner's core node; Grafana too, unless the step turns it
    // off (built_by).
    ("obs.yml", &["prometheus", "alertmanager", "obs-exporters"]),
];

/// What a site's bootstrap play (site-bootstrap.yml, through mgmt-host.yml)
/// builds: the replication core of passes 1 and 3, admit-audit (its role,
/// on unless the site sets `admit_audit_enabled: false`), and the WAL
/// retention governor, which the pgbackrest role installs.
const BOOTSTRAP_BUILDS: [&str; 7] = [
    "postgres-spock",
    "netbird-mgmt",
    "signal-server",
    "pgbackrest",
    "wal-retention-governor",
    "traefik",
    "admit-audit",
];

/// The catalog services the plan's steps build. A gate, a SKIP line and a
/// person's step build nothing, so a step the site declares off (signal
/// federation, a publisher marked absent) is not counted.
fn built_by(repo: &Path, site: &str, phases: &[Phase]) -> std::collections::BTreeSet<&'static str> {
    let own = crate::standup::bootstrap_play(repo, site);
    let own = own.split_whitespace().next().unwrap_or("").to_string();
    let re = regex::Regex::new(r"[A-Za-z0-9_.-]+\.yml\b").expect("a valid pattern");
    let mut built = std::collections::BTreeSet::new();
    for ph in phases.iter().filter(|p| p.kind == "A" || p.kind == "T") {
        for m in re.find_iter(&ph.cmd) {
            let play = m.as_str();
            if play == own || play == "site-bootstrap.yml" {
                built.extend(BOOTSTRAP_BUILDS);
            }
            built.extend(
                BUILDERS
                    .iter()
                    .filter(|(p, _)| *p == play)
                    .flat_map(|(_, s)| s.iter().copied()),
            );
            built.extend(
                PUBLISHERS
                    .iter()
                    .filter(|(_, p)| *p == play)
                    .map(|(s, _)| *s),
            );
            if play == "obs.yml" && !ph.cmd.contains("grafana_enabled=false") {
                built.insert("grafana");
            }
        }
    }
    built
}

/// Each service the model marks present on this node that no step of the
/// run's plan builds and the catalog does not already name as a gap (gate row
/// I3): at a site with its own obs host (`has_obs_host: true`), one the same
/// verb builds for the node's other class (core, obs) names that run; one no
/// step builds names gate row I3. A single-host site's obs stack, which the
/// model places on its core node, is never sent to an obs run: that run would
/// re-enrol a node already built; the core run's own `obs.yml` step builds it
/// (`single_host_obs`), Grafana aside. A node the model's hosts do not
/// list is read by class: a core run answers for the mgmt-class services, an
/// obs run for the obs-class ones. Only a joining site's core and obs nodes;
/// a founder's is standup's to build.
fn unbuilt(
    repo: &Path,
    o: &Options,
    phases: &[Phase],
    services: &serde_json::Map<String, serde_json::Value>,
) -> Vec<Check> {
    let gv = repo
        .join("ops/ansible/group_vars")
        .join(format!("{}_hosts", o.site.replace('-', "_")))
        .join("vars.yml");
    let targets = targets::load(repo).ok();
    let (here, other) = match targets
        .as_ref()
        .and_then(|t| t.get(o.class))
        .map(TargetType::converges_as)
    {
        Some("core") => ("mgmt", "obs"),
        Some("obs") => ("obs", "core"),
        _ => return Vec::new(),
    };
    if !gv_matches(&gv, "goatnet_founder", "false") {
        return Vec::new();
    }
    let built = built_by(repo, o.site, phases);
    let by_other = if gv_matches(&gv, "has_obs_host", "true") {
        plan(repo, &Options { class: other, ..*o })
            .map(|p| built_by(repo, o.site, &p))
            .unwrap_or_default()
    } else {
        Default::default()
    };
    let on = |s: &serde_json::Value| {
        s.get("hosts")
            .and_then(|h| h.as_array())
            .is_some_and(|h| h.iter().any(|n| n.as_str() == Some(o.node)))
    };
    let placed = services.values().any(on);
    let mut rows = Vec::new();
    for (name, s) in services {
        if s.get("present") != Some(&serde_json::Value::Bool(true))
            || s.get("gap").is_some_and(|g| g.is_object())
            || built.contains(name.as_str())
        {
            continue;
        }
        let here_too = if placed {
            on(s)
        } else {
            s.get("class").and_then(|c| c.as_str()) == Some(here)
        };
        if !here_too {
            continue;
        }
        let why = if by_other.contains(name.as_str()) {
            format!(
                "declared at {}, built by `join-node --class {other}`, not by this run",
                o.node
            )
        } else {
            format!(
                "declared at {}, and no join-node step builds it yet (gate row I3)",
                o.node
            )
        };
        rows.push(row("not-run", not_run_line(name, &why)));
    }
    rows
}

/// What the site does not run yet (docs/design/goatbuilder.md, `join-node`
/// (d)), under one heading: each gap the end-state model names here ("declared,
/// not yet built at this site", with the gate row that closes it), then each
/// service the site turns off, with the model's reason. Every site is declared
/// to run every service (ADR 1165, gate group I), so a service a joining site
/// does not run yet is a gap, never a design. The model is read, never
/// re-derived, so this list and `goatbuilder endstate`'s GAP and N/A rows
/// cannot disagree. A model that cannot be read is one `not read` line naming
/// what is missing; the run does not stop for it, and no list is guessed.
/// With the run's plan, each declared service it does not build follows
/// (`unbuilt`).
pub(super) fn not_run(repo: &Path, o: &Options, phases: Option<&[Phase]>) -> Vec<Check> {
    let site = o.site;
    let shown = format!("{MODEL} model {site}");
    let mut rows = vec![row("not-run-heading", format!("What {site} does not run yet: each gap the end-state model names, with the gate row that closes it, each service the site turns off, and each declared service this run does not build ({shown})"))];
    let services = match model_services(repo, site) {
        Ok(s) => s,
        Err(why) => {
            rows.push(row(
                "not-run",
                format!("not read: {why}; this list of what the site does not run yet is left out"),
            ));
            return rows;
        }
    };
    let before = rows.len();
    // The gaps first: declared here, not yet built at this site.
    for (name, s) in &services {
        let Some(g) = s.get("gap").filter(|g| g.is_object()) else {
            continue;
        };
        let field = |k: &str| g.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        // What closes it: its gate rows, or the decision it waits on
        // (endstate.py, `gap_closes`).
        let closes = if field("row").is_empty() {
            field("decision")
        } else {
            format!("gate row {}", field("row"))
        };
        rows.push(row(
            "not-run",
            not_run_line(
                name,
                &format!(
                    "declared, not yet built at this site: {} ({closes})",
                    field("why"),
                ),
            ),
        ));
    }
    // Then what the site turns off itself.
    for (name, s) in &services {
        if s.get("present") != Some(&serde_json::Value::Bool(false)) {
            continue;
        }
        let reason = s
            .get("reason")
            .and_then(|r| r.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                // A model from before the reason field: its declarations, verbatim.
                let decls = s
                    .get("declarations")
                    .and_then(|d| d.as_array())
                    .cloned()
                    .unwrap_or_default();
                decls
                    .iter()
                    .filter_map(|d| d.get("why").and_then(|w| w.as_str()))
                    .collect::<Vec<_>>()
                    .join("; ")
            });
        rows.push(row("not-run", not_run_line(name, &reason)));
    }
    // Last, what the site declares on this node that this run does not build.
    if let Some(phases) = phases {
        rows.extend(unbuilt(repo, o, phases, &services));
    }
    if rows.len() == before {
        rows.push(row(
            "not-run",
            "nothing: the model names no gap here, and the site turns nothing off".into(),
        ));
    }
    rows
}

/// The refusal for a play phase 13 runs that this tree does not have (GB-377).
pub(super) fn missing_play(repo: &Path, o: &Options) -> Result<Option<anyhow::Error>> {
    let targets: Targets = targets::load(repo)?;
    let t = targets.converged(targets.require(o.class)?)?;
    let joiner = declares_joiner(
        &repo
            .join("ops/ansible/group_vars")
            .join(format!("{}_hosts", o.site.replace('-', "_")))
            .join("vars.yml"),
    );
    let plays = || {
        t.phases
            .iter()
            .filter(|e| e.applies(joiner))
            .flat_map(|e| &e.plays)
    };
    if let Some(e) = targets::missing_play_refusal(
        repo,
        &t.name,
        plays(),
        ". Phases 1 to 12 run without it: --to 12",
    ) {
        return Ok(Some(e));
    }
    Ok(targets::source_refusal(repo, t, plays()))
}

/// GB-421 for a service the type lists whose rollout needs an acknowledgement
/// that this run was not given: before phase 1, not at phase 13 once the node
/// has changed.
pub(super) fn unacked_service(repo: &Path, o: &Options) -> Result<Option<anyhow::Error>> {
    let targets: Targets = targets::load(repo)?;
    let t = targets.require(o.class)?;
    let group = t.group(o.site);
    for c in &t.services {
        if let crate::services::Service::Pinned(_) =
            crate::services::on(repo, &t.name, c, o.env, &group)?
        {
            if let (_, Some(why)) = crate::services::deploy_command(
                repo,
                &repo.display().to_string(),
                "join-node",
                c,
                &crate::services::Onto {
                    goatnet: o.env,
                    group: &group,
                    node: Some(o.node),
                },
                o.ack,
            ) {
                return Ok(Some(crate::services::ack_refusal(why)));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// One line per service the site does not run yet: its name, a dash, and the
    /// model's reason verbatim. A checkout with no model gets one `not read`
    /// line under the heading, naming the missing script, and no list.
    #[test]
    fn what_the_site_does_not_run_reads_as_the_models_reason() {
        assert_eq!(
            not_run_line("isitup", "`isitup_enabled` is false in group_vars"),
            "isitup \u{2014} `isitup_enabled` is false in group_vars"
        );
        let t = tempfile::tempdir().unwrap();
        let rows = not_run(t.path(), &opts("zagros-b", "core", "zagros"), None);
        assert_eq!(
            rows.len(),
            2,
            "{:?}",
            rows.iter().map(|r| &r.detail).collect::<Vec<_>>()
        );
        assert_eq!(rows[0].name, "not-run-heading");
        assert!(
            rows[0]
                .detail
                .starts_with("What zagros-b does not run yet:")
                && rows[0]
                    .detail
                    .contains("ops/goatbuilder/endstate/endstate.py model zagros-b"),
            "{}",
            rows[0].detail
        );
        assert_eq!(rows[1].name, "not-run");
        assert_eq!(rows[1].detail, "not read: ops/goatbuilder/endstate/endstate.py is not in this checkout; this list of what the site does not run yet is left out");
        assert!(
            rows.iter().all(|r| r.ok),
            "a missing list is a stated line, not a refusal"
        );
    }

    /// A gap names what closes it: its gate rows, or, when no gate row does,
    /// the decision it waits on (a site's own SPIRE server: ADR 1164).
    #[test]
    fn a_gap_names_its_gate_row_or_the_decision_it_waits_on() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("ops/goatbuilder/endstate");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("endstate.py"), "import json\nprint(json.dumps({'services': {'portal': {'present': True, 'gap': {'row': 'I1, I4', 'why': 'w1'}}, 'spire': {'present': True, 'gap': {'row': '', 'why': 'w2', 'decision': 'ADR 1164'}}}}))\n").unwrap();
        let rows: Vec<String> = not_run(t.path(), &opts("zagros-b", "core", "zagros"), None)
            .into_iter()
            .filter(|r| r.name == "not-run")
            .map(|r| r.detail)
            .collect();
        assert_eq!(
            rows,
            vec![
                "portal \u{2014} declared, not yet built at this site: w1 (gate row I1, I4)"
                    .to_string(),
                "spire \u{2014} declared, not yet built at this site: w2 (ADR 1164)".to_string(),
            ]
        );
    }

    /// Each service a plan step is held to build is an end-state catalog
    /// service, and each play named is in this repository.
    #[test]
    fn each_built_service_is_a_catalog_service_with_its_play() {
        let text =
            std::fs::read_to_string(repo().join("ops/goatbuilder/endstate/catalog.yaml")).unwrap();
        let catalog: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        for (play, services) in BUILDERS
            .iter()
            .chain([("site-bootstrap.yml", &BOOTSTRAP_BUILDS[..])].iter())
        {
            assert!(
                repo().join("ops/ansible").join(play).is_file(),
                "no ops/ansible/{play}"
            );
            for s in *services {
                assert!(
                    catalog["services"].get(*s).is_some(),
                    "{s} is not an end-state catalog service"
                );
            }
        }
    }
}
