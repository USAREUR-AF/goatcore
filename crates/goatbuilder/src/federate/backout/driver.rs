//! The driver's core: its route, plan, survey and apply.

use super::*;

/// The variables that name the deployment's own route to our core. When one
/// is set, admission works on the driver (admit.rs: the org fragment at
/// FED_CORE_ACL_ORG, the seed and assembled output at FED_CORE_ACL_SEED and
/// FED_CORE_ACL_OUT, a dry run, then FED_CORE_RESTART or FED_CORE_PLAY on
/// FED_CORE_GROUP), and the back-out follows the same route there.
const CORE_ROUTE: [&str; 4] = [
    "FED_CORE_PLAY",
    "FED_CORE_RESTART",
    "FED_CORE_GROUP",
    "FED_CORE_ACL_ORG",
];

/// Our core, reached the way the deployment names: what admission placed, on
/// the driver, and how it restarted the core router.
pub struct DriverCore {
    pub(super) core: crate::federate::admit::Core,
    tool: PathBuf,
    /// The peering's working folder: phase 8's leaves and admission's backups
    /// are here, and the play admission ran is passed it as fed_work.
    work: PathBuf,
    pub(super) leaf: CoreLeaf,
}

/// The deployment's own route to our core, read with `var` the way admission
/// reads it (admit.rs `Core::from_vars`). `None` when none of its variables is
/// set: the core is the play's to survey (a goat-zenoh role core). A route
/// named but incomplete is refused (GB-221), naming what is missing.
pub fn driver_core(
    repo: &Path,
    partner: &str,
    env_name: &str,
    work: &Path,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Option<DriverCore>> {
    let set = |k: &str| var(k).is_some_and(|v| !v.trim().is_empty());
    if !CORE_ROUTE.iter().any(|k| set(k)) {
        return Ok(None);
    }
    // The role core exactly as admission decides it (admit.rs `role_core`).
    let role = crate::federate::admit::role_core(repo, partner, &var)
        .map_err(|e| anyhow::Error::from(goat_errors::coded("GB-221", format!("{e} (GB-221)"))))?;
    let core = crate::federate::admit::Core::from_vars(repo, partner, env_name, role, &var).map_err(|missing| {
        anyhow::Error::from(goat_errors::coded(
            "GB-221",
            format!(
                "the deployment names its own route to our core ({}), but not all of it: set {} (GB-221)",
                CORE_ROUTE.iter().filter(|k| set(k)).copied().collect::<Vec<_>>().join(", "),
                missing.join("; ")
            ),
        ))
    })?;
    // Without FED_CORE_ACL_ORG, admission placed the org fragment on the role
    // core's host: the play surveys it there, as it does with no route named.
    if core.org.is_none() {
        return Ok(None);
    }
    let leaf = CoreLeaf::new(work, core.cert.clone(), core.key.clone());
    Ok(Some(DriverCore {
        core,
        tool: repo.join("ops/federation/standup/backout_core.py"),
        work: work.to_path_buf(),
        leaf,
    }))
}

/// backout_core.py's plan of the org fragment alone, for a deployment that
/// names no seed or assembled output (the host assembles them): the same
/// `plan()`, without the proof that the output is seed plus org.
const ORG_ONLY_PLAN: &str = r#"import importlib.util, json, sys
spec = importlib.util.spec_from_file_location("backout_core", sys.argv[1])
bc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bc)
org = open(sys.argv[2], encoding="utf-8").read()
try:
    cand, rep = bc.plan(org, sys.argv[3])
    rep["refused"] = None
except ValueError as e:
    cand, rep = None, {"refused": str(e)}
if cand is not None:
    open(sys.argv[4] + "/org.candidate", "w", encoding="utf-8").write(cand)
    rep["org_candidate_sha256"] = bc.sha256(cand)
    rep["candidate_sha256"] = rep["org_candidate_sha256"]
rep["proof"] = "org fragment only: the host assembles it"
print(json.dumps(rep, sort_keys=True))
"#;

/// The candidate the driver's files give without `partner`: backout_core.py
/// plans it, from the seed, org fragment and assembled output when the
/// deployment names all three (proving the output is seed plus org), else
/// from the org fragment alone (the host assembles it). Writes into `dir`;
/// returns the plan.
fn driver_plan(dc: &DriverCore, partner: &str, dir: &Path) -> Result<serde_json::Value> {
    let _ = std::fs::create_dir_all(dir);
    let org = dc.core.org.as_ref().expect("driver_core requires it");
    let out = match (&dc.core.seed, &dc.core.out) {
        (Some(seed), Some(live)) => crate::federate::runenv::command("python3")
            .arg(&dc.tool)
            .args(["plan", "--partner", partner, "--seed"])
            .arg(seed)
            .arg("--org")
            .arg(org)
            .arg("--live")
            .arg(live)
            .arg("--out-dir")
            .arg(dir)
            .output(),
        // The org fragment alone: the same plan, without the assembled proof.
        _ => crate::federate::runenv::command("python3")
            .args(["-c", ORG_ONLY_PLAN])
            .arg(&dc.tool)
            .arg(org)
            .arg(partner)
            .arg(dir)
            .output(),
    }
    .map_err(|e| {
        goat_errors::coded(
            "GB-320",
            format!("could not start {}: {e}", dc.tool.display()),
        )
    })?;
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(text.trim()).map_err(|_| {
        goat_errors::coded(
            "GB-315",
            format!(
                "{} gave no plan: {}",
                dc.tool.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        )
        .into()
    })
}

/// The driver's part of the survey, as one more host record (`driver`): the
/// partner's subjects, rules and policies in the org fragment, and the restart
/// it needs, with the candidate's digest; or why the fragment cannot be shown
/// to change by this peering alone (refused).
pub fn driver_survey(dc: &DriverCore, partner: &str, dir: &Path) -> Result<HostRecord> {
    let plan = driver_plan(dc, partner, dir)?;
    let leaf_rows = dc.leaf.rows();
    let org = dc.core.org.as_ref().expect("checked").display().to_string();
    let r = |component: &str, resource: String, state: &str, action: &str, note: String| Row {
        component: component.into(),
        resource,
        state: state.into(),
        action: action.into(),
        note,
    };
    let mut rows = Vec::new();
    if let Some(why) = plan["refused"].as_str() {
        rows.push(r(
            "core admission",
            format!("fragment {org}"),
            "refused",
            "kept",
            why.to_string(),
        ));
    } else if plan["absent"].as_bool().unwrap_or(true) {
        rows.push(r(
            "core admission",
            format!("fragment {org}"),
            "absent",
            "none",
            format!("no block of {partner} is spliced; no restart"),
        ));
    } else {
        let list = |k: &str| -> Vec<String> {
            plan["removed"][k]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        for (k, what) in [
            ("subjects", "subject"),
            ("rules", "rule"),
            ("policies", "policy for"),
        ] {
            for id in list(k) {
                rows.push(r(
                    "core admission",
                    format!("{what} {id}"),
                    "present",
                    "remove",
                    String::new(),
                ));
            }
        }
        let digest = plan["candidate_sha256"].as_str().unwrap_or_default();
        rows.push(r(
            "core admission",
            format!("router restart through {}", dc.core.route()),
            "present",
            "restart",
            format!(
                "{} lines leave; candidate {digest}; stays admitted: {}",
                plan["removed_lines"].as_u64().unwrap_or(0),
                plan["others"]
                    .as_array()
                    .map(|a| a
                        .iter()
                        .filter_map(|v| v.as_str())
                        .collect::<Vec<_>>()
                        .join(", "))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "no other peering".into())
            ),
        ));
    }
    rows.extend(leaf_rows);
    Ok(HostRecord {
        host: "driver".into(),
        peering: partner.into(),
        rows,
    })
}

/// Take `partner` out of the driver's files and restart our core the way
/// admission did: plan again and refuse unless the candidate is the reviewed
/// one (`expect`), place the org fragment (and the assembled output) with
/// backups, dry-run, then restart; a failed dry run puts every file back.
/// Commands run through `exec`, as the plays do.
pub fn driver_apply(
    repo: &Path,
    dc: &DriverCore,
    partner: &str,
    dir: &Path,
    expect: &str,
    exec: &mut dyn FnMut(&Path, &str) -> Result<bool>,
) -> Result<()> {
    let plan = driver_plan(dc, partner, &dir.join("plan"))?;
    let got = plan["candidate_sha256"].as_str().unwrap_or_default();
    if got != expect {
        return Err(goat_errors::coded(
            "GB-224",
            format!("our core's files changed since the survey: the candidate is now {got}, and {expect} was reviewed; nothing was placed (GB-224)"),
        )
        .into());
    }
    let mut placed = vec![(
        std::fs::read(dir.join("plan").join("org.candidate")).map_err(|e| {
            goat_errors::coded(
                "GB-254",
                format!(
                    "{}: {e}",
                    std::path::Path::new(&(dir.join("plan").join("org.candidate"))).display()
                ),
            )
        })?,
        dc.core.org.clone().expect("checked"),
    )];
    if let Some(out) = &dc.core.out {
        placed.push((
            std::fs::read(dir.join("plan").join("live.candidate")).map_err(|e| {
                goat_errors::coded(
                    "GB-254",
                    format!(
                        "{}: {e}",
                        std::path::Path::new(&(dir.join("plan").join("live.candidate"))).display()
                    ),
                )
            })?,
            out.clone(),
        ));
    }
    let mut backups = Vec::new();
    let bdir = dir.join("backup");
    for (bytes, to) in &placed {
        if let Err(e) = crate::federate::admit::publish(bytes, to, &mut backups, &bdir) {
            let back = crate::federate::admit::put_back(&backups);
            return Err(goat_errors::coded(
                "GB-224",
                format!("cannot place {} ({e}); {back} (GB-224)", to.display()),
            )
            .into());
        }
    }
    // The router leaf, under the same backups: put back, or removed.
    if let Err(e) = dc.leaf.take_back(&mut backups, &bdir) {
        let back = crate::federate::admit::put_back(&backups);
        return Err(goat_errors::coded("GB-224", format!("{e}; {back} (GB-224)")).into());
    }
    // The play admission ran is passed the peering's working folder, as
    // admission passes it; it converges the core to what the files now hold.
    let work = dc.work.as_path();
    let dry = match (
        dc.core.play_cmd(repo, work, true),
        dc.core.dry_run.as_deref(),
    ) {
        (Some(cmd), _) => Some(cmd),
        (None, Some("skip")) | (None, None) => None,
        (None, Some(cmd)) => Some(cmd.to_string()),
    };
    if let Some(cmd) = dry {
        if !exec(repo, &cmd)? {
            let back = crate::federate::admit::put_back(&backups);
            return Err(goat_errors::coded(
                "GB-224",
                format!("the core router's dry run failed; {back} (GB-224)"),
            )
            .into());
        }
    }
    let restart = dc
        .core
        .play_cmd(repo, work, false)
        .or_else(|| dc.core.restart.clone())
        .unwrap_or_default();
    if !exec(repo, &restart)? {
        return Err(goat_errors::coded(
            "GB-224",
            format!("the core restart through {} failed; the candidate is in place, and what was there before is in {} (GB-224)", dc.core.route(), bdir.display()),
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// Our core serves one leaf to every peering. While another peering is
    /// still set up from this machine (its working folder beside ours holds
    /// its agreement), the leaf it reaches our core through is never taken
    /// back by this peering's back-out: not removed on an absent record, not
    /// put back from a backup, and not a stop when nothing recorded what was
    /// there. The back-out goes on and the plan says why the leaf is kept.
    #[test]
    fn a_leaf_another_peering_still_set_up_here_reaches_us_through_is_kept() {
        let set_up_beside = |c: &RouteCase| {
            let other = c.dir.path().join("peerings/xac");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::write(other.join("agreement.json"), "{}").unwrap();
        };
        let kept_row = |c: &RouteCase| {
            let var = |k: &str| c.vars.get(k).cloned();
            let core = driver_core(&c.repo, "xab", "zagros", &c.work(), var)
                .unwrap()
                .unwrap();
            let rec = driver_survey(&core, "xab", &c.dir.path().join("probe")).unwrap();
            let rows: Vec<Row> = rec
                .rows
                .into_iter()
                .filter(|r| r.component == "core leaf")
                .collect();
            assert_eq!(rows.len(), 2, "{rows:?}");
            for r in &rows {
                assert_eq!(
                    (r.state.as_str(), r.action.as_str()),
                    ("present", "kept"),
                    "{r:?}"
                );
                assert!(
                    r.note.contains("peerings/xac"),
                    "names the other peering: {r:?}"
                );
            }
        };
        // Placed where nothing was (an absent record): kept, not removed.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, None);
        set_up_beside(&c);
        kept_row(&c);
        back_out(&c);
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"CERT-OF-XAB"
        );
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_KEY"]).unwrap(),
            b"KEY-OF-XAB"
        );
        // Placed over an earlier leaf (a backup): kept, not put back.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, Some(b"EARLIER"));
        set_up_beside(&c);
        back_out(&c);
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"CERT-OF-XAB"
        );
        // Placed by hand, so no admission run recorded what was there (the
        // shape of two peerings admitted by hand): kept, and not a stop.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, None);
        std::fs::remove_dir_all(c.work().join("admission")).unwrap();
        set_up_beside(&c);
        kept_row(&c);
        back_out(&c);
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"CERT-OF-XAB"
        );
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_KEY"]).unwrap(),
            b"KEY-OF-XAB"
        );
    }

    /// The same leaf with nothing that records what was there, and no other
    /// peering set up here: a stop of its own (GB-293), not GB-221, and the
    /// summary keeps it apart from another peering's resources.
    #[test]
    fn an_undecided_core_leaf_is_its_own_stop() {
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, None);
        std::fs::remove_dir_all(c.work().join("admission")).unwrap();
        let var = |k: &str| c.vars.get(k).cloned();
        let core = driver_core(&c.repo, "xab", "zagros", &c.work(), var)
            .unwrap()
            .unwrap();
        let rec = driver_survey(&core, "xab", &c.dir.path().join("probe")).unwrap();
        let s = summarize(&[rec], "xab");
        assert!(s.refused.is_empty(), "{s:?}");
        assert_eq!(s.undecided.len(), 2, "{s:?}");
        assert!(s.undecided[0].contains("router-cert.pem"), "{s:?}");
    }

    #[test]
    fn without_a_route_of_its_own_the_role_core_is_the_plays_to_survey() {
        assert!(driver_core(
            &real(),
            "xab",
            "zagros",
            Path::new("/nonexistent/w"),
            |_| None
        )
        .unwrap()
        .is_none());
        // A route named but incomplete is refused, naming what is missing.
        let e = driver_core(&real(), "xab", "zagros", Path::new("/nonexistent/w"), |k| {
            (k == "FED_CORE_RESTART").then(|| "x".into())
        })
        .err()
        .unwrap();
        assert!(e.to_string().contains("FED_CORE_ACL_ORG"), "{e}");
    }
}
