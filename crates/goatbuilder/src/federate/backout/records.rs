//! The core's files and play, the backout records and their summary.

use super::*;

/// The files of a goat-zenoh role core, resolved by the code admission uses
/// (`admit_role::find` and `role_value`), so the back-out reads and replaces
/// exactly what admission wrote. Nothing is set without a role core: the
/// core's own group vars decide, as before. A role core whose paths do not
/// resolve is refused (GB-221), never surveyed at a guessed path.
pub fn core_files(repo: &Path, t: &mut Target) -> Result<()> {
    let refuse = |e: String| -> anyhow::Error {
        goat_errors::coded(
            "GB-221",
            format!(
                "the back-out cannot find our core's files the way admission did: {e} (GB-221)"
            ),
        )
        .into()
    };
    // The role core exactly as admission decides it (admit.rs `role_core`):
    // FED_CORE_GROUP's group when it is set, else <partner>_core's.
    let Some(core) = crate::federate::admit::role_core(repo, &t.partner, |k| {
        crate::federate::runenv::var(k).ok()
    })
    .map_err(refuse)?
    else {
        return Ok(());
    };
    // A slot-pool core of the role keeps no org fragment: none is read. The
    // play reads the live configuration instead, at the path the core machine
    // resolves, for any rule of the partner still in it (by its rule ids, and
    // by the CN its entry declares, when one does).
    if core.slot_pool(repo) {
        let file = crate::federate::admit_role::peerings_file(repo, &core.group);
        let declared = std::fs::read_to_string(&file).unwrap_or_default();
        // Any entry's value the role renders raw stops the back-out (the
        // role's run would render it); the refusal names the file, the
        // entry and the field to correct.
        crate::federate::admit_role::check_peerings(&declared, &t.partner).map_err(|e| {
            refuse(format!(
                "in {}: {e}; correct that field of that entry there, since the role renders it as written",
                file.display()
            ))
        })?;
        let cfg = core
            .resolved(repo, "goat_zenoh_config_path")
            .map_err(refuse)?;
        let cn = crate::federate::admit_role::declared_cn(repo, &core.group, &t.partner);
        for (k, v) in [
            ("goat_zenoh_config_path", Some(&cfg)),
            ("the partner's CN", cn.as_ref()),
        ] {
            if let Some(v) = v.filter(|v| !plain(v)) {
                return Err(refuse(format!(
                    "{k} '{v}' holds characters a plan line cannot carry safely"
                )));
            }
        }
        t.core_files
            .push(("peering_backout_core_slot_pool", "true".into()));
        t.core_files.push(("peering_backout_core_config", cfg));
        if let Some(cn) = cn {
            t.core_files.push(("peering_backout_core_partner_cn", cn));
        }
        return Ok(());
    }
    for (var, key) in [
        ("peering_backout_core_seed", "goat_zenoh_acl_seed_path"),
        ("peering_backout_core_org", "goat_zenoh_acl_org_path"),
        ("peering_backout_core_config", "goat_zenoh_config_path"),
    ] {
        let v = core.role_value(repo, key).map_err(refuse)?;
        if !plain(&v) {
            return Err(refuse(format!(
                "{key} '{v}' holds characters a plan line cannot carry safely"
            )));
        }
        t.core_files.push((var, v));
    }
    Ok(())
}

/// The play line, the way the peering plays run (federate/mod.rs `play_on`):
/// this peering's two groups and the forwarders, and nothing of another peering.
pub fn play_cmd(repo: &Path, t: &Target, extra: &[(&str, String)]) -> String {
    let r = repo.display();
    let aws = crate::settings::aws_profile(repo);
    // A value that could not sit inside single quotes falls back to the default.
    let counterparty = Some(env_or("FED_COUNTERPARTY", String::new()))
        .filter(|v| plain(v))
        .unwrap_or_else(|| format!("{}/theirs.canonical.json", t.work));
    let mut e = format!(
        "-e peering_backout_id='{}' -e fed_edge_group='{}' -e fed_work='{}' -e fed_counterparty='{}'",
        t.partner, t.edge_group, t.work, counterparty
    );
    for (k, v) in t
        .core_files
        .iter()
        .map(|(k, v)| (*k, v))
        .chain(extra.iter().map(|(k, v)| (*k, v)))
    {
        e.push_str(&format!(" -e {k}='{v}'"));
    }
    // The inventories the forward path reads (plan::inventory_args): on a site
    // whose inventory allocate renders, the hosts are in peering-<group>.ini.
    let inventories = crate::federate::plan::inventory_args(repo);
    format!(
        "cd '{r}/ops/ansible' && OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/with-aws {aws} -- ../scripts/ansible-preflight.sh {inventories} --limit '{}:{}:peering_forwarders' {e} peering-backout.yml",
        t.edge_group, t.core_group
    )
}

/// Read every host record a stage wrote.
pub fn read_records(dir: &Path) -> Result<Vec<HostRecord>> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(out);
    };
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false))
        .collect();
    paths.sort();
    for p in paths {
        let text = std::fs::read_to_string(&p).map_err(|e| {
            goat_errors::coded(
                "GB-321",
                format!("cannot read the back-out host record {}: {e}", p.display()),
            )
        })?;
        let rec: HostRecord = serde_json::from_str(&text).map_err(|e| {
            goat_errors::coded(
                "GB-321",
                format!("{} is not a back-out host record ({e})", p.display()),
            )
        })?;
        out.push(rec);
    }
    Ok(out)
}

/// What a survey says, summed up.
#[derive(Debug, Default, PartialEq)]
pub struct Summary {
    pub to_remove: usize,
    pub absent: usize,
    pub kept: Vec<String>,
    pub refused: Vec<String>,
    /// Our core router's leaf paths that hold this peering's leaf, where
    /// nothing records what was there before (GB-293): the back-out stops,
    /// and a person decides whether to put something back or remove it.
    pub undecided: Vec<String>,
    /// The core candidate digest when the core will restart.
    pub core_candidate: Option<String>,
    /// The partner is still admitted by the deployment's configuration.
    pub role_declared: bool,
}

pub fn summarize(recs: &[HostRecord], partner: &str) -> Summary {
    let mut s = Summary::default();
    for rec in recs {
        for row in &rec.rows {
            match (row.state.as_str(), row.action.as_str()) {
                ("not-ours" | "refused", _) => s
                    .refused
                    .push(format!("{}: {} ({})", rec.host, row.resource, row.note)),
                // Our core's leaf where nothing records what was there before:
                // a stop of its own, which a person decides (GB-293).
                ("unknown", _) if row.component == "core leaf" => s
                    .undecided
                    .push(format!("{}: {} ({})", rec.host, row.resource, row.note)),
                // A row a host could not read is not one that is absent: the
                // resource may still be there (the core may still admit the
                // partner), so the back-out stops.
                ("unknown", _) => s
                    .refused
                    .push(format!("{}: {} ({})", rec.host, row.resource, row.note)),
                (_, "remove" | "restart") => s.to_remove += 1,
                ("present", "kept") => s
                    .kept
                    .push(format!("{}: {} ({})", rec.host, row.resource, row.note)),
                _ => s.absent += 1,
            }
            if row.resource.starts_with("router restart") && row.action == "restart" {
                s.core_candidate = row
                    .note
                    .split_whitespace()
                    .find(|w| w.starts_with("sha256:"))
                    .map(|w| w.trim_end_matches(';').to_string());
            }
            if row
                .resource
                .starts_with(&format!("zenoh_sovereign_peerings[sovereign={partner}]"))
            {
                s.role_declared = true;
            }
        }
    }
    s
}

/// The plan as a person reads it: per host, what goes and what stays.
pub fn plan_view(t: &Target, recs: &[HostRecord], extra: &[(String, String)]) -> String {
    let mut s = format!("Back-out plan: peering {}\nNothing has changed. Every resource below was found by this peering's id and its own group values.\n\n", t.partner);
    s.push_str(&format!(
        "  Working folder: {}\n  Groups:         {}, {}, peering_forwarders\n",
        t.work, t.edge_group, t.core_group
    ));
    if recs.is_empty() {
        s.push_str("\nNo host answered for these groups: nothing of this peering is deployed where the inventory points.\n");
    }
    for rec in recs {
        s.push_str(&format!("\n{}\n", rec.host));
        let mut by: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
        for r in &rec.rows {
            by.entry(r.component.as_str()).or_default().push(r);
        }
        for (comp, rows) in by {
            for r in rows {
                let verb = match (r.state.as_str(), r.action.as_str()) {
                    ("not-ours" | "refused", _) => "REFUSED",
                    ("unknown", _) => "unknown",
                    (_, "remove") => "remove",
                    (_, "restart") => "restart",
                    (_, "removed") => "removed",
                    (_, "restarted") => "restarted",
                    ("present", "kept") => "keep",
                    _ => "absent",
                };
                let note = if r.note.is_empty() || r.note == "ours" {
                    String::new()
                } else {
                    format!("  ({})", r.note)
                };
                s.push_str(&format!("  {verb:<9} {comp:<15} {}{note}\n", r.resource));
            }
        }
    }
    for (k, v) in extra {
        s.push_str(&format!("\n{k}\n  {v}\n"));
    }
    s
}

/// The generated partner record in the checkout. Deleted only when it is the
/// file `goat federate apply` writes for exactly this partner; a hand-written
/// file or another partner's is never touched.
pub fn partner_record(repo: &Path, partner: &str) -> (PathBuf, Option<bool>) {
    let p = repo.join(format!("ops/federation/partners/{partner}.yaml"));
    match std::fs::read_to_string(&p) {
        Err(_) => (p, None),
        Ok(text) => {
            // The header render writes, in either wording (goat-federation render::GENERATED_MARKERS).
            let first = text.lines().next().unwrap_or_default();
            let generated = goat_federation::render::GENERATED_MARKERS
                .iter()
                .any(|m| first.starts_with(&format!("# {m}")));
            let named = text
                .lines()
                .any(|l| l.trim() == format!("sovereign_id: {partner}"));
            (p, Some(generated && named))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// One of two peerings on the same edge and core: xab and xac share
    /// pasture's edge and core. A survey of xac, as the play records it.
    fn xac_survey() -> Vec<HostRecord> {
        vec![
            rec(
                "core-xac",
                "xac",
                &[
                    (
                        "republisher",
                        "container goat-fed-republisher-xac",
                        "present",
                        "remove",
                        "Up",
                    ),
                    ("core admission", "subject fed-xac", "present", "remove", ""),
                    (
                        "core admission",
                        "subject fed-rp-xac",
                        "present",
                        "remove",
                        "",
                    ),
                    ("core admission", "rule fed-w-xac", "present", "remove", ""),
                    (
                        "core admission",
                        "router restart on /etc/xaa-zenoh/config.json5",
                        "present",
                        "restart",
                        "89 lines leave; candidate sha256:abc123; stays admitted: xab",
                    ),
                ],
            ),
            rec(
                "edge-xac",
                "xac",
                &[
                    ("tunnel", "interface wg-fed1", "present", "remove", "ours"),
                    (
                        "tunnel",
                        "nft table inet goat_peering_wg_fed1",
                        "present",
                        "remove",
                        "ours",
                    ),
                    (
                        "spire",
                        "unit goat-peering-bundle-in-xac.socket",
                        "present",
                        "remove",
                        "",
                    ),
                    (
                        "spire",
                        "unit goat-peering-bundle-in.socket",
                        "present",
                        "kept",
                        "fixed name, another peering's addresses or unproven",
                    ),
                    (
                        "edge router",
                        "container goat-zenoh-edge-xac",
                        "present",
                        "remove",
                        "",
                    ),
                ],
            ),
            rec(
                "fwd",
                "xac",
                &[
                    (
                        "forwarder",
                        "carrier wg-carry1",
                        "present",
                        "remove",
                        "public 51826, carrier 51827",
                    ),
                    (
                        "forwarder",
                        "declaration peering_forwarder_peerings[name=xac]",
                        "present",
                        "kept",
                        "configuration",
                    ),
                ],
            ),
        ]
    }

    #[test]
    fn the_dry_run_view_shows_this_peering_per_host_and_nothing_of_the_other() {
        let t = target(&opts("xac")).unwrap();
        let recs = xac_survey();
        let v = plan_view(
            &t,
            &recs,
            &[(
                "Core router".into(),
                "restarts on candidate sha256:abc123".into(),
            )],
        );
        assert!(v.contains("Nothing has changed"));
        for host in ["core-xac", "edge-xac", "fwd"] {
            assert!(v.contains(&format!("\n{host}\n")), "{v}");
        }
        assert!(
            v.contains("remove    tunnel          interface wg-fed1"),
            "{v}"
        );
        assert!(
            v.contains("restart   core admission  router restart"),
            "{v}"
        );
        assert!(
            v.contains("keep      spire           unit goat-peering-bundle-in.socket"),
            "{v}"
        );
        // Every line that removes something names xac's resources; xab is named only
        // where the plan says it stays admitted.
        for line in v.lines().filter(|l| {
            l.trim_start().starts_with("remove") || l.trim_start().starts_with("restart ")
        }) {
            let resource = line.split("  (").next().unwrap();
            assert!(
                !resource.contains("xab")
                    && !resource.contains("wg-fed0")
                    && !resource.contains("wg-carry0"),
                "{line}"
            );
        }
        let s = summarize(&recs, "xac");
        assert_eq!(s.to_remove, 10);
        assert_eq!(s.core_candidate.as_deref(), Some("sha256:abc123"));
        assert_eq!(s.kept.len(), 2);
        assert!(s.refused.is_empty());
        assert!(!s.role_declared);
    }

    #[test]
    fn a_resource_another_peering_holds_refuses_the_back_out() {
        let recs = vec![rec(
            "edge-xac",
            "xac",
            &[(
                "tunnel",
                "interface wg-fed0",
                "not-ours",
                "kept",
                "other:xab",
            )],
        )];
        let s = summarize(&recs, "xac");
        assert_eq!(s.refused.len(), 1);
        assert!(s.refused[0].contains("other:xab"));
        assert_eq!(s.to_remove, 0);
    }

    #[test]
    fn a_second_run_finds_nothing_and_restarts_nothing() {
        let recs = vec![
            rec(
                "core-xac",
                "xac",
                &[(
                    "core admission",
                    "fragment /etc/xaa-zenoh/acl-org-fragment.json5",
                    "absent",
                    "none",
                    "no block of xac is spliced; no restart",
                )],
            ),
            rec(
                "edge-xac",
                "xac",
                &[("tunnel", "interface wg-fed1", "absent", "none", "ours")],
            ),
        ];
        let s = summarize(&recs, "xac");
        assert_eq!(s.to_remove, 0);
        assert_eq!(s.core_candidate, None);
    }

    #[test]
    fn a_role_declared_core_is_seen() {
        let recs = vec![rec(
            "core-xac",
            "xac",
            &[(
                "core admission",
                "zenoh_sovereign_peerings[sovereign=xac]",
                "present",
                "kept",
                "configuration",
            )],
        )];
        assert!(summarize(&recs, "xac").role_declared);
        assert!(!summarize(&recs, "xa").role_declared);
    }

    #[test]
    fn only_the_generated_record_of_exactly_this_partner_is_deleted() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("ops/federation/partners");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("xac.yaml"), "# GENERATED by `goat federate apply` from the composed agreement\n# sha256:00\nsovereign_id: xac\nlevel: 1\n").unwrap();
        std::fs::write(
            dir.join("xab.yaml"),
            "# GENERATED by `goat federate apply` from the composed agreement\nsovereign_id: xab\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("xad.yaml"),
            "# written by hand\nsovereign_id: xad\n",
        )
        .unwrap();
        assert_eq!(partner_record(d.path(), "xac").1, Some(true));
        assert_eq!(partner_record(d.path(), "xad").1, Some(false));
        assert_eq!(partner_record(d.path(), "xa").1, None);
        std::fs::write(dir.join("xaf.yaml"), "# GENERATED by `goatbuilder federate apply` from the composed agreement\nsovereign_id: xaf\n").unwrap();
        assert_eq!(
            partner_record(d.path(), "xaf").1,
            Some(true),
            "the goatbuilder wording is recognized too"
        );
        std::fs::write(
            dir.join("xae.yaml"),
            "# GENERATED by `goat federate apply` from the composed agreement\nsovereign_id: xab\n",
        )
        .unwrap();
        assert_eq!(
            partner_record(d.path(), "xae").1,
            Some(false),
            "a generated file naming another partner is not this one's"
        );
    }

    /// A row the survey could not decide reads as undecided in the plan a
    /// person reads, never as absent.
    #[test]
    fn an_undecided_row_is_shown_as_unknown_in_the_plan() {
        let t = Target {
            partner: "hello-ally".into(),
            work: "/w".into(),
            edge_group: "hello-ally_edge".into(),
            core_group: "hello-ally_core".into(),
            core_files: Vec::new(),
        };
        let recs = vec![HostRecord {
            host: "driver".into(),
            peering: "hello-ally".into(),
            rows: vec![Row {
                component: "core leaf".into(),
                resource: "/state/zagros-leaves/router-cert.pem".into(),
                state: "unknown".into(),
                action: "kept".into(),
                note: "decide by hand".into(),
            }],
        }];
        let view = plan_view(&t, &recs, &[]);
        let line = view
            .lines()
            .find(|l| l.contains("router-cert.pem"))
            .unwrap_or_else(|| panic!("{view}"));
        assert!(line.trim_start().starts_with("unknown"), "{line}");
        assert!(!line.contains("absent"), "{line}");
    }

    #[test]
    fn a_role_cores_files_are_the_ones_admission_wrote() {
        let r = role_core_checkout();
        let mut t = target(&opts("xab")).unwrap();
        core_files(r.path(), &mut t).unwrap();
        let cmd = play_cmd(r.path(), &t, &[]);
        for (k, v) in [
            (
                "peering_backout_core_seed",
                "/etc/xaa-zenoh/config.seed.json5",
            ),
            (
                "peering_backout_core_org",
                "/etc/xaa-zenoh/acl-org-fragment.json5",
            ),
            ("peering_backout_core_config", "/etc/xaa-zenoh/config.json5"),
        ] {
            assert!(cmd.contains(&format!("-e {k}='{v}'")), "{cmd}");
        }
        // Without a role core, nothing is added: the core's own vars decide, as before.
        let plain_repo = tempfile::tempdir().unwrap();
        let mut t = target(&opts("xab")).unwrap();
        core_files(plain_repo.path(), &mut t).unwrap();
        assert!(!play_cmd(plain_repo.path(), &t, &[]).contains("peering_backout_core_org"));
    }

    #[test]
    fn a_core_admission_that_could_not_be_read_stops_the_back_out() {
        let recs = vec![rec(
            "core-x",
            "xab",
            &[(
                "core admission",
                "/etc/-zenoh/config.json5",
                "unknown",
                "kept",
                "not readable: /etc/-zenoh/config.seed.json5",
            )],
        )];
        let s = summarize(&recs, "xab");
        assert!(
            s.refused.iter().any(|r| r.contains("not readable")),
            "an unreadable core admission is not 'absent': {s:?}"
        );
    }

    /// Any row a host could not read is a refusal, whatever its component:
    /// the SPIRE row that could not read the server included.
    #[test]
    fn every_row_a_host_could_not_read_stops_the_back_out() {
        let recs = vec![rec(
            "edge-x",
            "xab",
            &[
                ("spire", "federation (trust domain unknown)", "unknown", "none", "no agreement or rendered trust domain, or no peering_spire_server_host: the server was not read"),
                ("tunnel", "interface wg-fed1", "absent", "none", "ours"),
            ],
        )];
        let s = summarize(&recs, "xab");
        assert_eq!(s.refused.len(), 1, "{s:?}");
        assert!(s.refused[0].contains("trust domain unknown"), "{s:?}");
        assert_eq!(s.absent, 1);
    }

    /// The probe contract the roles follow (ops/ansible/filter_plugins/
    /// backout_probe.py): a probe that could not read gives `unknown`, and
    /// every such row, for each of the five probes, stops the back-out.
    #[test]
    fn every_probe_that_could_not_read_stops_the_back_out() {
        let unknown = [
            ("edge router", "container goat-zenoh-edge-xab"),
            ("republisher", "container goat-fed-republisher-xab"),
            ("forwarder", "carrier wg-carry0"),
            ("spire", "federation xab.fed.test"),
            ("spire", "bundle xab.fed.test"),
        ];
        for (component, resource) in unknown {
            let recs = vec![rec(
                "h",
                "xab",
                &[(
                    component,
                    resource,
                    "unknown",
                    "none",
                    "rc 1: permission denied",
                )],
            )];
            let s = summarize(&recs, "xab");
            assert_eq!(s.refused.len(), 1, "{component} {resource}: {s:?}");
            assert_eq!((s.to_remove, s.absent), (0, 0), "{component} {resource}");
        }
    }

    #[test]
    fn a_leaf_is_removed_only_on_an_explicit_absent_record_of_its_path() {
        let route = [("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")];
        let unknown = |c: &RouteCase, why: &str| {
            let rows = leaf_rows(c);
            for var in ["FED_CORE_CERT", "FED_CORE_KEY"] {
                let r = &rows[&c.vars[var]];
                assert_eq!(r.state, "unknown", "{why}: {rows:?}");
                assert!(r.note.contains("admission"), "{why}: {}", r.note);
                assert!(
                    Path::new(&c.vars[var]).exists(),
                    "{why}: nothing is deleted"
                );
            }
            let recs: Vec<HostRecord> = vec![HostRecord {
                host: "driver".into(),
                peering: "xab".into(),
                rows: rows.into_values().collect(),
            }];
            // A stop of its own (GB-293), not another peering's resource.
            let s = summarize(&recs, "xab");
            assert!(
                s.refused.is_empty() && s.undecided.len() == 2,
                "{why}: the back-out stops: {s:?}"
            );
        };
        // No record at all: admission's placing was not recorded.
        let mut c = admitted(true, &route);
        place_leaf(&mut c, None);
        std::fs::remove_dir_all(c.work().join("admission")).unwrap();
        unknown(&c, "no record");
        // A corrupt record.
        let mut c = admitted(true, &route);
        place_leaf(&mut c, None);
        let bdir = c.work().join("admission/run-20261112T000000Z-1/backup");
        for (n, var) in [(0, "FED_CORE_CERT"), (1, "FED_CORE_KEY")] {
            let name = Path::new(&c.vars[var])
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string();
            std::fs::write(
                bdir.join(format!("{n}-{name}.target")),
                format!("{}\nabsen\n", c.vars[var]),
            )
            .unwrap();
        }
        unknown(&c, "a corrupt record");
        // A record of another path only.
        let mut c = admitted(true, &route);
        place_leaf(&mut c, None);
        let bdir = c.work().join("admission/run-20261112T000000Z-1/backup");
        for (n, var) in [(0, "FED_CORE_CERT"), (1, "FED_CORE_KEY")] {
            let name = Path::new(&c.vars[var])
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string();
            std::fs::write(
                bdir.join(format!("{n}-{name}.target")),
                "/elsewhere/router.pem\nabsent\n",
            )
            .unwrap();
        }
        unknown(&c, "a record of another path");
        // An unreadable backup.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut c = admitted(true, &route);
            place_leaf(&mut c, Some(b"THE-LEAF-BEFORE"));
            let bdir = c.work().join("admission/run-20261112T000000Z-1/backup");
            for n in [0, 1] {
                let name = if n == 0 {
                    "router-cert.pem"
                } else {
                    "router-key.pem"
                };
                let b = bdir.join(format!("{n}-{name}"));
                std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o000)).unwrap();
            }
            // Not when this runs with rights to read it anyway.
            if std::fs::read(bdir.join("0-router-cert.pem")).is_err() {
                unknown(&c, "an unreadable backup");
            }
        }
        // An older admission's backup without a record is still put back.
        let mut c = admitted(true, &route);
        place_leaf(&mut c, Some(b"THE-LEAF-BEFORE"));
        let bdir = c.work().join("admission/run-20261112T000000Z-1/backup");
        for f in ["0-router-cert.pem.target", "1-router-key.pem.target"] {
            std::fs::remove_file(bdir.join(f)).unwrap();
        }
        back_out(&c);
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"THE-LEAF-BEFORE"
        );
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_KEY"]).unwrap(),
            b"THE-LEAF-BEFORE"
        );
    }

    #[test]
    fn records_are_read_from_the_stage_directory() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("edge-xac.json"), r#"{"schema":"goat-federation-backout-host/v1","host":"edge-xac","peering":"xac","stage":"survey","rows":[{"component":"tunnel","resource":"interface wg-fed1","state":"absent","action":"none","note":"ours"}]}"#).unwrap();
        std::fs::write(d.path().join("ignore.txt"), "x").unwrap();
        let r = read_records(d.path()).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].rows[0].resource, "interface wg-fed1");
        assert!(read_records(&d.path().join("missing")).unwrap().is_empty());
    }
}
