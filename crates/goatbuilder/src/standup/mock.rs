//! `standup --mock`: a scripted stand-up that changes nothing.

use super::*;

// ---------------------------------------------------------------------------
// The rehearsal on a fixture.
// ---------------------------------------------------------------------------

/// `standup:` in the fixture's converger.yaml: the site, its classes'
/// machines, and the doctrine's phase order as class → components.
#[derive(Debug, Deserialize)]
pub(super) struct MockScript {
    pub(super) standup: MockStandup,
}

#[derive(Debug, Deserialize)]
pub(super) struct MockStandup {
    pub(super) env: String,
    pub(super) site: String,
    /// Class → machines. A key `<site>/<class>` names another site's class: a
    /// joiner's standup changes its founder (the founder-side mirror, phase 7),
    /// and the rehearsal records that on the founder's machines.
    pub(super) classes: BTreeMap<String, Vec<String>>,
    pub(super) phases: Vec<MockPhase>,
    /// Records an earlier standup left on this environment that `status` must
    /// still expect, as component → machines — a joiner's rehearsal starts from
    /// a goatnet whose founder already converged.
    #[serde(default)]
    carried: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub(super) struct MockPhase {
    pub(super) phase: u32,
    pub(super) class: String,
    pub(super) components: Vec<String>,
}

/// What a fixture rehearsal honours from the command line, as a real run does.
#[derive(Clone, Copy)]
pub struct MockRun {
    pub dry_run: bool,
    pub from: u32,
    pub to: u32,
}

impl MockRun {
    /// A real rehearsal of every phase.
    #[cfg(test)]
    pub const ALL: MockRun = MockRun {
        dry_run: false,
        from: 1,
        to: u32::MAX,
    };
}

/// Observations per machine before a pending machine is called not converged.
const MOCK_MAX_TICKS: u32 = 8;

/// The class scope a fixture declares, as component → the machines that carry
/// it; `None` when the fixture rehearses no standup (every machine carries
/// every component, as `fixtures/basic/` does). `status` reads this so a
/// component declared for one class is never reported pending on another.
pub fn class_scope(root: &Path) -> Option<BTreeMap<String, Vec<String>>> {
    let text = std::fs::read_to_string(root.join("converger.yaml")).ok()?;
    let script: MockScript = serde_yaml::from_str(&text).ok()?;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (c, machines) in &script.standup.carried {
        let e = out.entry(c.clone()).or_default();
        for m in machines {
            if !e.contains(m) {
                e.push(m.clone());
            }
        }
    }
    for ph in &script.standup.phases {
        let machines = script
            .standup
            .classes
            .get(&ph.class)
            .cloned()
            .unwrap_or_default();
        for c in &ph.components {
            let e = out.entry(c.clone()).or_default();
            for m in &machines {
                if !e.contains(m) {
                    e.push(m.clone());
                }
            }
        }
    }
    Some(out)
}

/// `standup --mock <fixture>`: declare every component for every class, in
/// the phase order the fixture states, converge each through the scripted
/// converger, verify every record, and report declared → verified time.
pub fn mock(
    fixture: &mut Fixture,
    env: &str,
    site: &str,
    actor: &str,
    run: MockRun,
) -> Result<Report> {
    let text = std::fs::read_to_string(fixture.root.join("converger.yaml")).map_err(|e| {
        goat_errors::coded(
            "GB-254",
            format!(
                "{}: {e}",
                std::path::Path::new(&(fixture.root.join("converger.yaml"))).display()
            ),
        )
    })?;
    let script: MockScript = serde_yaml::from_str(&text)
        .map_err(|e| goat_errors::coded("GB-024", format!("converger.yaml has no standup: section (goatbuilder-conformance.md §\"Rehearsing a standup on the fixture\"): {e}")))?;
    let m = script.standup;
    if m.env != env {
        return Err(goat_errors::coded(
            "GB-249",
            format!("the fixture rehearses environment '{}', not '{env}'", m.env),
        )
        .into());
    }
    if m.site != site {
        return Err(goat_errors::coded(
            "GB-249",
            format!("the fixture rehearses site '{}', not '{site}'", m.site),
        )
        .into());
    }
    let declared_site = fixture
        .config
        .environments
        .iter()
        .find(|e| e.name == env)
        .and_then(|e| e.sites.iter().find(|s| s.name == site));
    let Some(declared_site) = declared_site else {
        return Err(goat_errors::coded(
            "GB-247",
            format!("site '{site}' is not declared for environment '{env}' in goatbuilder.yaml"),
        )
        .into());
    };
    let env_sites = &fixture
        .config
        .environments
        .iter()
        .find(|e| e.name == env)
        .expect("found above")
        .sites;
    for ph in &m.phases {
        if let Some((other, class)) = ph.class.split_once('/') {
            // Another site's class: only the founder this joiner attaches to.
            if declared_site.joins.as_deref() != Some(other) {
                return Err(goat_errors::coded("GB-249", format!("phase {}: class '{}' names site '{other}', but '{site}' joins {} — a standup may touch only the founder it attaches to", ph.phase, ph.class, declared_site.joins.as_deref().map(|j| format!("'{j}'")).unwrap_or_else(|| "no site".into()))).into());
            }
            let Some(founder) = env_sites.iter().find(|s| s.name == other) else {
                return Err(goat_errors::coded(
                    "GB-247",
                    format!(
                        "phase {}: site '{other}' is not declared for environment '{env}'",
                        ph.phase
                    ),
                )
                .into());
            };
            if !founder.classes.contains_key(class) {
                return Err(goat_errors::coded("GB-247", format!("phase {}: class '{class}' is not declared at site '{other}' in goatbuilder.yaml", ph.phase)).into());
            }
        } else if !declared_site.classes.contains_key(&ph.class) {
            return Err(goat_errors::coded(
                "GB-247",
                format!(
                    "phase {}: class '{}' is not declared at site '{site}' in goatbuilder.yaml",
                    ph.phase, ph.class
                ),
            )
            .into());
        }
        if !m.classes.contains_key(&ph.class) {
            return Err(goat_errors::coded(
                "GB-249",
                format!(
                    "phase {}: class '{}' has no machines in converger.yaml standup.classes",
                    ph.phase, ph.class
                ),
            )
            .into());
        }
    }
    // A dry run records nothing, so it needs no actor.
    if !run.dry_run {
        crate::verbs::attributed(actor)?;
    }
    let started = std::time::Instant::now();
    let mut checks = Vec::new();
    let mut all_converged = true;
    let mut machines_touched = std::collections::BTreeSet::new();
    let mut components = 0usize;
    for ph in m
        .phases
        .iter()
        .filter(|ph| ph.phase >= run.from && ph.phase <= run.to)
    {
        let machines = &m.classes[&ph.class];
        checks.push(row(
            "phase",
            format!(
                "=== Phase {} [{}] {} ===",
                ph.phase,
                ph.class,
                ph.components.join(", ")
            ),
        ));
        for component in &ph.components {
            components += 1;
            let declared = fixture.declared_ref(env, component)?;
            if !declared.contains("@sha256:") {
                checks.push(Check {
                    name: format!("{env}/{site}/{}/{component}/declaration", ph.class),
                    ok: false,
                    detail: format!("{declared} is a mutable tag; a standup declares digests (C1)"),
                    fix: Some(
                        "pin the declaration to <image>@sha256:<digest> in declared/pins.yaml"
                            .into(),
                    ),
                });
                all_converged = false;
                continue;
            }
            if run.dry_run {
                machines_touched.extend(machines.iter().cloned());
                checks.push(row(
                    &format!("{env}/{site}/{}/{component}/plan", ph.class),
                    format!(
                        "DRY: would publish {} and observe {} machine(s)",
                        crate::verbs::short(&declared),
                        machines.len()
                    ),
                ));
                continue;
            }
            let serial = fixture
                .converger
                .publish(env, component, &declared, actor)?;
            checks.push(row(
                &format!("{env}/{site}/{}/{component}/publish", ph.class),
                format!(
                    "serial {serial}: {} by {actor}",
                    crate::verbs::short(&declared)
                ),
            ));
            let mut ticks = 0;
            loop {
                ticks += 1;
                let observed =
                    fixture
                        .converger
                        .observe_on(env, component, &declared, Some(machines))?;
                let pending = observed
                    .values()
                    .any(|o| *o == crate::converger::Outcome::Pending);
                if !pending || ticks >= MOCK_MAX_TICKS {
                    break;
                }
            }
            for machine in machines {
                machines_touched.insert(machine.clone());
                let name = format!("{env}/{site}/{}/{machine}/{component}", ph.class);
                match fixture.converger.read_record(env, machine, component) {
                    Ok(Some(r)) if r.reference == declared => checks.push(row(
                        &name,
                        format!(
                            "converged on {} after {ticks} observation{}",
                            crate::verbs::short(&declared),
                            if ticks == 1 { "" } else { "s" }
                        ),
                    )),
                    Ok(_) => {
                        all_converged = false;
                        checks.push(Check {
                            name,
                            ok: false,
                            detail: format!("pending after {ticks} observations"),
                            fix: None,
                        });
                    }
                    Err(e) => {
                        all_converged = false;
                        checks.push(Check {
                            name,
                            ok: false,
                            detail: format!("unknown: {e}"),
                            fix: None,
                        });
                    }
                }
            }
        }
    }
    let elapsed = started.elapsed();
    if run.dry_run {
        checks.push(row(
            "plan",
            format!(
                "DRY: {components} component(s) on {} machine(s); nothing was published or read",
                machines_touched.len()
            ),
        ));
    } else {
        checks.push(row(
            "measured",
            format!(
                "declared → verified: {} component{} on {} machine{} in {} ms{}",
                components,
                if components == 1 { "" } else { "s" },
                machines_touched.len(),
                if machines_touched.len() == 1 { "" } else { "s" },
                elapsed.as_millis(),
                if all_converged {
                    " — every record names its declared ref"
                } else {
                    " — NOT every record names its declared ref (exit 3)"
                }
            ),
        ));
    }
    let exit = if checks.iter().any(|c| c.fix.is_some()) {
        EXIT_REFUSED
    } else if all_converged {
        EXIT_OK
    } else {
        EXIT_NOT_CONVERGED
    };
    let mut r = Report::new("standup", checks, exit);
    r.exit = exit;
    r.ok = exit == EXIT_OK;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// A burn-down on the fixture: reverse phase order, every converged record
    /// gains a teardown row, nothing earlier is removed, and a second run
    /// changes nothing (C5).
    #[test]
    fn mock_teardown_appends_in_reverse_and_keeps_history() {
        let mut f = fixture("teardown");
        let up = mock(&mut f, "dev", "alpha", "A Person", MockRun::ALL).unwrap();
        assert_eq!(up.exit, EXIT_OK);
        let before =
            std::fs::read_to_string(f.root.join("records/dev/alpha-core-1.jsonl")).unwrap();
        let down = teardown_mock(&mut f, "dev", "alpha", MockRun::ALL).unwrap();
        assert_eq!(
            down.exit,
            EXIT_OK,
            "{:?}",
            down.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| &c.detail)
                .collect::<Vec<_>>()
        );
        let phases: Vec<&str> = down
            .checks
            .iter()
            .filter(|c| c.name == "phase")
            .map(|c| c.detail.as_str())
            .collect();
        assert!(phases.first().unwrap().contains("phase 14"), "{phases:?}");
        assert!(phases.last().unwrap().contains("phase 5"), "{phases:?}");
        let after = std::fs::read_to_string(f.root.join("records/dev/alpha-core-1.jsonl")).unwrap();
        assert!(after.starts_with(&before), "history must be kept");
        assert!(after
            .lines()
            .last()
            .unwrap()
            .contains("\"action\":\"teardown\""));
        let again = teardown_mock(&mut f, "dev", "alpha", MockRun::ALL).unwrap();
        assert!(
            again
                .checks
                .iter()
                .any(|c| c.detail.contains("0 records appended")),
            "a second teardown changes nothing"
        );
    }

    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap() {
            let e = e.unwrap();
            let dst = to.join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                copy_dir(&e.path(), &dst);
            } else {
                std::fs::copy(e.path(), dst).unwrap();
            }
        }
    }

    fn fixture(tag: &str) -> crate::testdir::Held<Fixture> {
        let src = repo().join("ops/goatbuilder/fixtures/standup");
        let dst = crate::testdir::path(&format!("goatbuilder-standup-{tag}-"));
        copy_dir(&src, &dst);
        let f = Fixture::open(&dst).unwrap();
        crate::testdir::Held::with(dst, f)
    }

    /// The rehearsal: every class in phase order, every record verified, exit 0,
    /// and the declared → verified time reported.
    #[test]
    fn mock_standup_converges_every_class_in_phase_order() {
        let mut f = fixture("order");
        let r = mock(&mut f, "dev", "alpha", "A Person", MockRun::ALL).unwrap();
        assert_eq!(
            r.exit,
            EXIT_OK,
            "{:?}",
            r.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| &c.detail)
                .collect::<Vec<_>>()
        );
        let phases: Vec<&str> = r
            .checks
            .iter()
            .filter(|c| c.name == "phase")
            .map(|c| c.detail.as_str())
            .collect();
        assert_eq!(phases.len(), 5);
        assert!(phases[0].starts_with("=== Phase 5 [core]"), "{}", phases[0]);
        assert!(
            phases[4].starts_with("=== Phase 14 [breakglass]"),
            "{}",
            phases[4]
        );
        // Publications carry the phase order as their serials.
        let pubs = std::fs::read_to_string(f.root.join("declared/publications.jsonl")).unwrap();
        let comps: Vec<String> = pubs
            .lines()
            .map(|l| {
                serde_json::from_str::<serde_json::Value>(l).unwrap()["component"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            comps,
            [
                "netbird-mgmt",
                "zenoh-router",
                "obs-stack",
                "portal",
                "breakglass-node"
            ]
        );
        // The after:2 core machine converged inside the run, on its second observation.
        let core2 = r
            .checks
            .iter()
            .find(|c| c.name == "dev/alpha/core/alpha-core-2/netbird-mgmt")
            .unwrap();
        assert!(
            core2.ok && core2.detail.contains("after 2 observations"),
            "{}",
            core2.detail
        );
        // Records exist only for the class each component belongs to.
        assert!(
            !f.root.join("records/dev/alpha-obs-1.jsonl").exists()
                || !std::fs::read_to_string(f.root.join("records/dev/alpha-obs-1.jsonl"))
                    .unwrap()
                    .contains("netbird-mgmt")
        );
        assert!(r
            .checks
            .last()
            .unwrap()
            .detail
            .starts_with("declared → verified: 5 components on 4 machines in "));
        // status afterwards: every machine converged for every component its class carries, exit 0.
        let s = crate::verbs::status(&f, "dev", None).unwrap();
        assert_eq!(
            s.exit,
            EXIT_OK,
            "{:?}",
            s.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| &c.name)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            s.checks.len(),
            2 + 2 + 1 + 2 + 1,
            "one row per machine per component of its class"
        );
    }

    /// C5: a second rehearsal over a converged site writes no new record.
    #[test]
    fn mock_standup_is_idempotent() {
        let mut f = fixture("idem");
        mock(&mut f, "dev", "alpha", "A Person", MockRun::ALL).unwrap();
        let before =
            std::fs::read_to_string(f.root.join("records/dev/alpha-core-1.jsonl")).unwrap();
        let r = mock(&mut f, "dev", "alpha", "A Person", MockRun::ALL).unwrap();
        assert_eq!(r.exit, EXIT_OK);
        assert_eq!(
            before,
            std::fs::read_to_string(f.root.join("records/dev/alpha-core-1.jsonl")).unwrap()
        );
    }

    /// C4: a standup declares every component; without an actor it is
    /// refused before anything is published.
    #[test]
    fn mock_standup_without_an_actor_is_refused() {
        let mut f = fixture("c4");
        let e = mock(&mut f, "dev", "alpha", "", MockRun::ALL).unwrap_err();
        assert!(e.to_string().contains("--ack"), "{e}");
        assert!(!f.root.join("declared/publications.jsonl").exists());
    }

    #[test]
    fn mock_standup_refuses_a_site_the_fixture_does_not_rehearse() {
        let mut f = fixture("site");
        assert!(mock(&mut f, "dev", "bravo", "A Person", MockRun::ALL).is_err());
        assert!(mock(&mut f, "preprod", "alpha", "A Person", MockRun::ALL).is_err());
    }

    fn goatnet_from_scratch(step: &str, tag: &str) -> crate::testdir::Held<Fixture> {
        let src = repo()
            .join("ops/goatbuilder/fixtures/goatnet-from-scratch")
            .join(step);
        let dst = crate::testdir::path(&format!("goatbuilder-hello-galaxy-{tag}-"));
        copy_dir(&src, &dst);
        let f = Fixture::open(&dst).unwrap();
        crate::testdir::Held::with(dst, f)
    }

    /// Tutorial 1's rehearsal: a new goatnet's founder site converges and
    /// `status` agrees afterwards.
    #[test]
    fn goatnet_from_scratch_tutorial_1_founder_converges() {
        let mut f = goatnet_from_scratch("01-founder", "t1");
        let r = mock(&mut f, "zagros", "alpha", "A Platform Admin", MockRun::ALL).unwrap();
        assert_eq!(
            r.exit,
            EXIT_OK,
            "{:?}",
            r.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| &c.detail)
                .collect::<Vec<_>>()
        );
        let s = crate::verbs::status(&f, "zagros", None).unwrap();
        assert_eq!(
            s.exit,
            EXIT_OK,
            "{:?}",
            s.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| &c.detail)
                .collect::<Vec<_>>()
        );
    }

    /// goatlite's rehearsal (ADR 1213, goatlite.md §10 phase A): the four-line
    /// config derives environment `pasture`, site `pasture`, class `core`; every
    /// tier-1 component converges on the one machine and `status` agrees.
    #[test]
    fn goatnet_from_scratch_00_goatlite_mock_converges() {
        let mut f = goatnet_from_scratch("00-goatlite", "t0");
        assert!(
            f.config.lite.is_some() && f.config.environments.len() == 1,
            "the environment is derived, not declared"
        );
        let r = mock(&mut f, "pasture", "pasture", "A Learner", MockRun::ALL).unwrap();
        assert_eq!(
            r.exit,
            EXIT_OK,
            "{:?}",
            r.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| &c.detail)
                .collect::<Vec<_>>()
        );
        for c in [
            "netbird-mgmt",
            "ory",
            "zenoh-router",
            "spire",
            "portal",
            "grant-keyd",
        ] {
            let row = r
                .checks
                .iter()
                .find(|x| x.name == format!("pasture/pasture/core/pasture-core-1/{c}"))
                .unwrap_or_else(|| panic!("no row for {c}"));
            assert!(
                row.ok && row.detail.starts_with("converged on"),
                "{c}: {}",
                row.detail
            );
        }
        assert!(
            r.checks
                .last()
                .unwrap()
                .detail
                .starts_with("declared → verified: 6 components on 1 machine in "),
            "{}",
            r.checks.last().unwrap().detail
        );
        let s = crate::verbs::status(&f, "pasture", None).unwrap();
        assert_eq!(
            s.exit,
            EXIT_OK,
            "{:?}",
            s.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| &c.detail)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            s.checks.len(),
            6,
            "one row per component on the one machine"
        );
    }

    /// Tutorial 2's rehearsal starts from tutorial 1's end state: the joiner
    /// converges, the founder-side mirror is recorded on the FOUNDER's machines,
    /// publication serials continue tutorial 1's, and `status` expects the
    /// carried founder records as well as the joiner's.
    #[test]
    fn goatnet_from_scratch_tutorial_2_joiner_converges_and_records_the_mirror_on_the_founder() {
        let mut f = goatnet_from_scratch("02-first-federated-node", "t2");
        let r = mock(&mut f, "zagros", "beta", "A Platform Admin", MockRun::ALL).unwrap();
        assert_eq!(
            r.exit,
            EXIT_OK,
            "{:?}",
            r.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| &c.detail)
                .collect::<Vec<_>>()
        );
        assert!(r
            .checks
            .iter()
            .any(|c| c.name == "zagros/beta/alpha/core/alpha-core-1/spock-mesh-wire" && c.ok));
        assert!(
            r.checks.iter().any(|c| c.detail.starts_with("serial 6:")),
            "serials must continue tutorial 1's"
        );
        let s = crate::verbs::status(&f, "zagros", None).unwrap();
        assert_eq!(
            s.exit,
            EXIT_OK,
            "{:?}",
            s.checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| &c.detail)
                .collect::<Vec<_>>()
        );
        assert!(
            s.checks
                .iter()
                .any(|c| c.name == "zagros/alpha-obs-1/obs-stack"),
            "the carried founder records stay in scope"
        );
    }

    /// A standup touches only the founder it attaches to: naming any other
    /// site's class is refused before anything is published.
    #[test]
    fn a_phase_naming_a_site_this_one_does_not_join_is_refused() {
        let mut f = goatnet_from_scratch("02-first-federated-node", "refuse");
        let p = f.root.join("converger.yaml");
        let text = std::fs::read_to_string(&p)
            .unwrap()
            .replace("alpha/core", "gamma/core");
        std::fs::write(&p, text).unwrap();
        let e = mock(&mut f, "zagros", "beta", "A Platform Admin", MockRun::ALL)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("names site 'gamma'") && e.contains("joins 'alpha'"),
            "{e}"
        );
        assert!(
            !f.root.join("declared/publications.jsonl").exists()
                || std::fs::read_to_string(f.root.join("declared/publications.jsonl"))
                    .unwrap()
                    .lines()
                    .count()
                    == 5,
            "nothing published"
        );
    }

    /// A dry run of the rehearsal records nothing, so it needs no actor; it
    /// plans only the phases in its range.
    #[test]
    fn a_mock_dry_run_needs_no_actor_and_keeps_to_its_range() {
        let mut f = fixture("dry");
        let dry = |from: u32, to: u32| MockRun {
            dry_run: true,
            from,
            to,
        };
        let r = mock(&mut f, "dev", "alpha", "", dry(1, u32::MAX)).unwrap();
        assert!(r.ok && r.exit == EXIT_OK, "{:?}", r.checks);
        assert_eq!(
            r.checks.last().unwrap().detail,
            "DRY: 5 component(s) on 4 machine(s); nothing was published or read"
        );
        assert!(
            !f.root.join("declared/publications.jsonl").exists(),
            "nothing published"
        );
        let only = mock(&mut f, "dev", "alpha", "", dry(14, 14)).unwrap();
        let phases: Vec<&str> = only
            .checks
            .iter()
            .filter(|c| c.name == "phase")
            .map(|c| c.detail.as_str())
            .collect();
        assert_eq!(phases.len(), 1, "{phases:?}");
        assert!(
            phases[0].starts_with("=== Phase 14 [breakglass]"),
            "{phases:?}"
        );
        let real = mock(&mut f, "dev", "alpha", "A Person", MockRun::ALL).unwrap();
        assert!(real.ok && real.exit == EXIT_OK);
    }

    /// The mock teardown refuses a site the fixture does not rehearse, keeps
    /// to its range, appends nothing on a dry run, and counts what it appends.
    #[test]
    fn a_mock_teardown_counts_what_it_appends_and_keeps_to_its_range() {
        let mut f = fixture("down-count");
        mock(&mut f, "dev", "alpha", "A Person", MockRun::ALL).unwrap();
        assert_eq!(
            code_of(teardown_mock(&mut f, "dev", "beta", MockRun::ALL)).as_deref(),
            Some("GB-249"),
            "the right environment, another site"
        );
        let record = f.root.join("records/dev/alpha-core-1.jsonl");
        let before = std::fs::read_to_string(&record).unwrap();
        let dry = teardown_mock(
            &mut f,
            "dev",
            "alpha",
            MockRun {
                dry_run: true,
                from: 1,
                to: u32::MAX,
            },
        )
        .unwrap();
        let would = dry
            .checks
            .iter()
            .filter(|c| c.detail == "DRY: would tear down; nothing changed")
            .count();
        assert!(would > 1, "{:?}", dry.checks);
        assert_eq!(
            dry.checks.last().unwrap().detail,
            format!("DRY: {would} records would be appended; nothing changed")
        );
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            before,
            "a dry run appends nothing"
        );
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let only = teardown_mock(
            &mut f,
            "dev",
            "alpha",
            MockRun {
                dry_run: false,
                from: 14,
                to: 14,
            },
        )
        .unwrap();
        let phases: Vec<&str> = only
            .checks
            .iter()
            .filter(|c| c.name == "phase")
            .map(|c| c.detail.as_str())
            .collect();
        assert_eq!(phases.len(), 1, "{phases:?}");
        assert!(
            phases[0].starts_with("=== Teardown of phase 14 "),
            "{phases:?}"
        );
        let n14 = only
            .checks
            .iter()
            .filter(|c| c.detail == "torn down; earlier rows kept")
            .count();
        assert!(n14 > 0);
        assert!(
            only.checks.last().unwrap().detail.starts_with(&format!(
                "verified → torn down: {n14} record{} appended in ",
                plural(n14)
            )),
            "{}",
            only.checks.last().unwrap().detail
        );
        let down = teardown_mock(&mut f, "dev", "alpha", MockRun::ALL).unwrap();
        assert!(down.ok && down.exit == EXIT_OK, "{:?}", down.checks);
        let n = down
            .checks
            .iter()
            .filter(|c| c.detail == "torn down; earlier rows kept")
            .count();
        assert!(n > 1);
        assert!(
            down.checks
                .last()
                .unwrap()
                .detail
                .starts_with(&format!("verified → torn down: {n} records appended in ")),
            "{}",
            down.checks.last().unwrap().detail
        );
        assert!(
            down.checks
                .iter()
                .any(|c| c.detail == "already torn down — nothing to do (C5)"),
            "phase 14 came down already"
        );
    }
}
