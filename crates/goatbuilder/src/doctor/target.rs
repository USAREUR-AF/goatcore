//! `doctor --target`: the machines of one type at a site, checked against its file.

use super::*;

/// Which models of the type's families prepare the encryption it requires,
/// and which do not, from each model's entry (design section 3.1).
fn models_delivering(
    targets: &crate::targets::Targets,
    t: &crate::targets::TargetType,
    scope: &str,
) -> String {
    let (mut yes, mut no) = (Vec::new(), Vec::new());
    for f in &t.families {
        for (m, s) in targets.models(f).map(|m| m.scopes()).unwrap_or_default() {
            if s == scope {
                yes.push(m);
            } else {
                no.push(format!("{m} ({s})"));
            }
        }
    }
    let none = |v: &Vec<String>| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.join(", ")
        }
    };
    format!(
        "Of its families' models, these prepare an encrypted {scope}: {}; these do not: {}",
        none(&yes),
        none(&no)
    )
}

/// `doctor --target <type> --site <site>`: the site's machines of one target
/// type, held to the type's file (ADR 1257; docs/design/goatbuilder-build-targets.md
/// section 3.5). The base check: the type, the platform family each machine
/// declares, and that the type's plays are in this tree. It reads the checkout
/// only and reaches no host. With `live` it also reads each machine of a type
/// that declares a tap (tap_machine.rs); any other end state is a row that says
/// it is not checked yet.
pub fn target(
    repo: &Path,
    type_name: &str,
    site: &str,
    node: Option<&str>,
    live: bool,
) -> Result<Report> {
    let targets = crate::targets::load(repo)?;
    let t = targets.require(type_name)?;
    let converged = targets.converged(t)?;
    let group = t.group(site);
    let mut checks = vec![ok(
        "target",
        format!(
            "{type_name} at {site}: inventory group [{group}], families {}{}",
            t.families.join(", "),
            if converged.name != t.name {
                format!(", converges as {}", converged.name)
            } else {
                String::new()
            }
        ),
    )];
    let machines: Vec<String> = match node {
        Some(n) => vec![n.to_string()],
        None => crate::standup::inventory_hosts(repo, &[&group], false),
    };
    if machines.is_empty() {
        checks.push(ok(
            "machines",
            format!("not checked: no machine in inventory group [{group}] yet"),
        ));
    }
    for m in &machines {
        // This machine's NetBird client, where it would make every ssh to the
        // machine open a bare connection first: a warning (joinnode.rs).
        checks.extend(crate::joinnode::operator_ssh_warning(m, &[]));
        let name = format!("family {m}");
        checks.push(match targets.declared_family(repo, t, site, m) {
            Ok(None) => ok(&name, format!("not checked: {m} declares no platform_family (host_vars, its inventory line, or its group's vars)")),
            Ok(Some((family, at))) => match targets.check_family(repo, t, site, m) {
                Ok(()) => ok(&name, format!("{m} is {family} ({at}), which {type_name} accepts")),
                Err(e) => refused(&name, format!("{e:#}"), "build this role on a machine of a family the type accepts, or correct platform_family"),
            },
            Err(e) => refused(&name, format!("{e:#}"), "correct the vars file the message names"),
        });
    }
    let is_tap = t.declares.iter().any(|d| d == crate::tap::KEY);
    // The machines whose root --live read: the encryption row is not made for them.
    let mut read_roots: std::collections::BTreeSet<String> = Default::default();
    for i in &t.inputs {
        for m in &machines {
            let name = format!("input {m} {}", i.var);
            checks.push(match crate::targets::input(repo, t, site, m, i) {
                Ok((line, at)) => ok(&name, format!("{line} ({at})")),
                Err(e) => refused(
                    &name,
                    format!("{e:#}"),
                    "set it in the site's group_vars, as the message says",
                ),
            });
        }
    }
    if is_tap {
        for m in &machines {
            let name = format!("tap {m}");
            checks.push(match crate::tap::required(repo, type_name, m) {
                Ok((tap, at)) => ok(&name, format!("{} ({at})", tap.line())),
                Err(e) => refused(&name, format!("{e:#}"), "declare the tap's mode, ports and management interface in the machine's host_vars (docs/design/goatbuilder-build-targets.md section 3.8)"),
            });
        }
    }
    if t.declares
        .iter()
        .any(|d| d == crate::goatrope_roles::DECLARES)
    {
        for m in &machines {
            let name = format!("{} {m}", crate::goatrope_roles::DECLARES);
            checks.push(match crate::goatrope_roles::required(repo, type_name, m) {
                Ok((line, at)) => ok(&name, format!("{line} ({at})")),
                Err(e) => refused(&name, format!("{e:#}"), "declare the machine's [[send]] or [[decode]] in goatrope_extra_toml in its host_vars, with no [relay] (ops/goatbuilder/targets/README.md)"),
            });
        }
    }
    if !is_tap && t.declares.iter().any(|d| d == crate::sensors::DECLARES) {
        for m in &machines {
            let name = format!("sensors {m}");
            checks.push(match targets.declarations(repo, t, site, m) {
                Ok(lines) => ok(&name, lines.into_iter().map(|(line, at)| format!("{line} ({at})")).collect::<Vec<_>>().join("; ")),
                Err(e) => refused(&name, format!("{e:#}"), "declare the machine's sensors in billie_sensors in its host_vars (docs/design/goatbuilder-build-targets.md section 3.4)"),
            });
        }
    }
    // The machines that declare the small-computer family, which the type accepts.
    let small: Vec<&String> = machines
        .iter()
        .filter(|m| matches!(targets.declared_family(repo, t, site, m), Ok(Some((f, _))) if f == crate::small_computer::FAMILY) && targets.check_family(repo, t, site, m).is_ok())
        .collect();
    // A tap's transport is required, as before; a small computer's, when it
    // cannot be decided, is a row and not the end of the report.
    let transport = match (live, is_tap, small.is_empty()) {
        (true, true, _) => Some(crate::push::transport(
            repo,
            site,
            std::slice::from_ref(&group),
            false,
        )?),
        (true, false, false) => {
            match crate::push::transport(repo, site, std::slice::from_ref(&group), false) {
                Ok(t) => Some(t),
                Err(e) => {
                    checks.push(refused(
                        "live",
                        format!("unknown: the machines were not read: {e:#}"),
                        "correct what the message names, then run this again",
                    ));
                    None
                }
            }
        }
        _ => None,
    };
    let inv = transport
        .as_ref()
        .map(crate::push::inventory_args)
        .unwrap_or_default();
    if live && is_tap {
        for m in &machines {
            // A machine whose declaration is refused above has nothing to be held to.
            if let Ok((tap, _)) = crate::tap::required(repo, type_name, m) {
                let rows = crate::tap_machine::rows(repo, &inv, m, &tap);
                if !rows.iter().any(|c| c.name == format!("tap {m} machine")) {
                    read_roots.insert(m.clone());
                }
                checks.extend(rows);
            }
        }
        checks.push(ok("tap recording's bound", "not checked: how much the recording ring keeps is its own configuration, which nothing declares".to_string()));
    }
    let updates = t.checks.iter().any(|c| c == crate::updates_machine::KEY);
    if live && updates {
        let transport = crate::push::transport(repo, site, std::slice::from_ref(&group), false)?;
        let inv = crate::push::inventory_args(&transport);
        for m in &machines {
            checks.push(crate::updates_machine::row(repo, &inv, m));
        }
    } else if updates {
        checks.push(ok(
            "automatic security updates",
            format!("not checked: {type_name} requires them; --live reads each machine"),
        ));
    }
    let boundary = t.checks.iter().any(|c| c == crate::simple_bn_machine::KEY);
    if live && boundary {
        let transport = crate::push::transport(repo, site, std::slice::from_ref(&group), false)?;
        let inv = crate::push::inventory_args(&transport);
        for m in &machines {
            checks.push(crate::simple_bn_machine::row(repo, &inv, m));
        }
    } else if boundary {
        checks.push(ok("simple boundary", format!("not checked: --live reads on each machine of {type_name} its sender, its monitor and its tunnel")));
    }
    let first_bite = t.checks.iter().any(|c| c == crate::first_bite_machine::KEY);
    if live && first_bite {
        let transport = crate::push::transport(repo, site, std::slice::from_ref(&group), false)?;
        let inv = crate::push::inventory_args(&transport);
        for m in &machines {
            checks.push(crate::first_bite_machine::row(repo, &inv, m));
        }
    } else if first_bite {
        checks.push(ok("first-bite", format!("not checked: --live reads on each machine of {type_name} its installed release, its settings against the declared interface and dictionary, and its service")));
    }
    let scapegoat = t.checks.iter().any(|c| c == crate::scapegoat_machine::KEY);
    if live && scapegoat {
        let transport = crate::push::transport(repo, site, std::slice::from_ref(&group), false)?;
        let inv = crate::push::inventory_args(&transport);
        for m in &machines {
            checks.push(crate::scapegoat_machine::row(repo, &inv, m));
        }
    } else if scapegoat {
        checks.push(ok("scapegoat", format!("not checked: --live reads on each machine of {type_name} its installed version, the release it came from, its scapegoat.toml and its service")));
    }
    let bridges = t
        .checks
        .iter()
        .any(|c| c == crate::vendor_bridges_machine::KEY);
    if live && bridges {
        let transport = crate::push::transport(repo, site, std::slice::from_ref(&group), false)?;
        let inv = crate::push::inventory_args(&transport);
        let hosts = crate::standup::inventory_hosts(repo, &[&group], false);
        for m in &machines {
            // Nothing runs as root on a name that is not one host of the group.
            if let Err(why) = crate::billie_machine::one_host(m, &group, &hosts) {
                checks.push(Check { name: format!("vendor-bridges {m}"), ok: false, detail: format!("refused: {why}"), fix: Some(format!("name one machine of inventory group [{group}] with --node, or leave --node out")) });
                continue;
            }
            checks.push(crate::vendor_bridges_machine::row(repo, &inv, m));
        }
    } else if bridges {
        checks.push(ok("vendor-bridges", format!("not checked: --live reads on each machine of {type_name}, for each bridge its vendor_bridges names, the installed version, the release it came from, its configuration files and its service")));
    }
    let billie = t.checks.iter().any(|c| c == crate::billie_machine::KEY);
    if live && billie {
        let transport = crate::push::transport(repo, site, std::slice::from_ref(&group), false)?;
        let inv = crate::push::inventory_args(&transport);
        // The platform's pin, as join-node reads it: with none, nothing is installed.
        let unpinned = match crate::release_deploy::pinned_anywhere(repo, "billie-platform", &group)
        {
            Ok(crate::release_deploy::Pinned::No(why)) => Some(why),
            _ => None,
        };
        let hosts = crate::standup::inventory_hosts(repo, &[&group], false);
        for m in &machines {
            // Nothing runs as root on a name that is not one host of the group.
            if let Err(why) = crate::billie_machine::one_host(m, &group, &hosts) {
                checks.push(Check { name: format!("billie {m}"), ok: false, detail: format!("refused: {why}"), fix: Some(format!("name one machine of inventory group [{group}] with --node, or leave --node out")) });
                continue;
            }
            let declared = crate::sensors::declared(repo, m)
                .map(|(s, _)| s.into_iter().map(|s| s.kid).collect())
                .map_err(|e| format!("{e:#}"));
            checks.extend(crate::billie_machine::rows(
                repo,
                &inv,
                m,
                declared,
                unpinned.as_deref(),
            ));
        }
    } else if billie {
        checks.push(ok("billie", format!("not checked: --live reads on each machine of {type_name} which kids run against its declared sensors, and runs billie verify")));
    }
    if transport.is_some() && !small.is_empty() {
        let model = crate::small_computer::model(targets.models(crate::small_computer::FAMILY));
        for m in &small {
            let (rows, read) = crate::small_computer::rows(repo, &inv, m, &model);
            if read {
                read_roots.insert(m.to_string());
            }
            checks.extend(rows);
        }
    }
    if live
        && !is_tap
        && !updates
        && !boundary
        && !first_bite
        && !billie
        && !bridges
        && small.is_empty()
    {
        checks.push(ok("live", format!("not checked: {type_name} declares nothing this reads on a machine, and no machine of it declares the {} family", crate::small_computer::FAMILY)));
    }
    let unread = machines.is_empty() || machines.iter().any(|m| !read_roots.contains(m));
    if let Some(scope) = t.encryption.as_ref().filter(|_| unread) {
        // Not read, so not known: an UNKNOWN is never a pass (output rule 2).
        // --live reads the root on each tap and each small computer, and then
        // this row is not made.
        checks.push(Check {
            name: "encryption".into(),
            ok: false,
            detail: format!("UNKNOWN — {type_name} requires an encrypted {scope}, and doctor --target reads the checkout, not the machine's disks, so whether each machine has it is not known. {}", models_delivering(&targets, t, scope)),
            fix: None,
        });
    }
    // Only the steps this site runs, as join-node picks them: a joining site skips
    // the steps a type keeps for a founder (obs's utility leg), so their plays are
    // never asked of it.
    let joiner = crate::joinnode::site_is_joiner(repo, site);
    // Each play once: a step may run one play twice (obs's baseline leg runs
    // mgmt-host-luks.yml before and after the baseline).
    let mut plays: Vec<&crate::targets::Play> = Vec::new();
    for p in converged
        .phases
        .iter()
        .filter(|e| e.applies(joiner))
        .flat_map(|e| &e.plays)
    {
        if !plays.iter().any(|q| q.play == p.play && q.from == p.from) {
            plays.push(p);
        }
    }
    let whose = if joiner {
        format!(" ({site} joins a goatnet: the plays a joining site runs)")
    } else {
        String::new()
    };
    checks.push(match crate::targets::missing_play_refusal(repo, &t.name, plays.iter().copied(), "") {
        Some(e) => refused("plays", format!("{e:#}"), "run from a tree that has the play, as the message says"),
        None => {
            let from_source = plays.iter().filter(|p| p.is_from_source()).count();
            match &converged.source {
                Some(s) if from_source > 0 => ok("plays", format!("{} of the type's plays are in this tree; {from_source} are in {} at {}, which a run fetches with this person's access and holds the copy to (doctor does not fetch)", plays.len() - from_source, s.repository, s.shown())),
                _ => ok("plays", format!("all {} of the type's plays are in this tree{whose}", plays.len())),
            }
        }
    });
    for c in converged
        .phases
        .iter()
        .filter_map(|e| e.component.as_deref())
    {
        let name = format!("component {c}");
        // A type's components are pinned for the goatnet's groups: its env is
        // the one that has this group as a member.
        checks.push(
            match crate::release_deploy::pinned_anywhere(repo, c, &group) {
                Ok(crate::release_deploy::Pinned::Yes { pin, .. }) => ok(
                    &name,
                    format!(
                        "pinned at {pin}; join-node fetches and verifies it, and doctor does not"
                    ),
                ),
                Ok(crate::release_deploy::Pinned::No(why)) => {
                    ok(&name, format!("not checked: not installed: {why}"))
                }
                Err(e) => refused(
                    &name,
                    format!("{e:#}"),
                    "correct the component in ops/pins/fleet-pins.yaml, then: goatbuilder pins",
                ),
            },
        );
    }
    if !t.services.is_empty() {
        let env = crate::services::goatnet_of(repo, &group);
        for c in &t.services {
            let name = format!("service {c}");
            let env = env.clone().unwrap_or_default();
            match crate::services::on(repo, type_name, c, &env, &group) {
                Ok(crate::services::Service::Absent) => checks.push(ok(&name, format!("not checked: ops/pins/fleet-pins.yaml declares {c} absent on {group}"))),
                Ok(crate::services::Service::Pinned(pin)) if !live => checks.push(ok(&name, format!("pinned at {pin}; --live reads what each machine runs"))),
                // What verify says of each machine, in verify's words.
                Ok(crate::services::Service::Pinned(_)) => {
                    for m in &machines {
                        let o = crate::push::Options { component: c, goatnet: &env, only_group: Some(&group), node: Some(m), dry_run: false, verify_only: true, ack: "", ladder: Default::default() };
                        let r = crate::push::deploy(repo, &o)?;
                        let last = |c: &Check| c.name.rsplit('/').next() == Some(m.as_str());
                        match r.checks.iter().find(|c| last(c)).or_else(|| r.checks.iter().find(|c| !c.ok)) {
                            Some(x) if x.ok && r.ok => checks.push(ok(&format!("{name} {m}"), x.detail.clone())),
                            Some(x) => checks.push(refused(&format!("{name} {m}"), x.detail.clone(), &format!("goatbuilder deploy --env {env} --component {c} --group {group} --node {m}"))),
                            None => checks.push(refused(&format!("{name} {m}"), "unknown: nothing was read back".into(), &format!("goatbuilder verify {c} --env {env} --group {group}"))),
                        }
                    }
                }
                Err(e) => checks.push(refused(&name, format!("{e:#}"), "declare the component and its pin in ops/pins/fleet-pins.yaml, then: goatbuilder pins")),
            }
        }
    }
    checks.push(ok("end state", "not checked: the machine's end state (OS version, encryption scope, chrony before docker, the docker data root, the inotify floor) is not built yet (gate J1)".to_string()));
    Ok(Report::new("doctor", checks, EXIT_REFUSED))
}

/// The machine-type and platform-family files under ops/goatbuilder/, read by
/// targets::load, the function standup and join-node read them with. A checkout
/// newer than this goatbuilder can change their format; the doctor then refuses
/// with the standup's own error (GB-374) instead of passing a checkout the
/// standup refuses.
pub(super) fn targets_check(repo: &Path) -> Check {
    match crate::targets::load(repo) {
        Ok(t) => ok(
            "targets",
            format!(
                "goatbuilder {} reads this checkout's {} machine types and their families",
                env!("CARGO_PKG_VERSION"),
                t.names().len()
            ),
        ),
        Err(e) => targets_refused(&e),
    }
}

/// The refused `targets` row for an error of targets::load. It names the
/// error's own code when the error carries one, and invents none when it does not.
fn targets_refused(e: &anyhow::Error) -> Check {
    let tag = format!("goatbuilder/v{}", env!("CARGO_PKG_VERSION"));
    let build = format!(
        "when this checkout is newer than goatbuilder {}, check out this release's own tag, whose files are in its format: git fetch origin tag {tag} && git checkout {tag}; or build goatbuilder from the checkout: cd crates && cargo build --release --locked -p goatbuilder",
        env!("CARGO_PKG_VERSION")
    );
    match e.downcast_ref::<goat_errors::Coded>() {
        Some(c) => refused(
            "targets",
            format!("{e:#} ({})", c.code),
            &format!("goatbuilder explain {}; {build}", c.code),
        ),
        None => refused("targets", format!("{e:#}"), &build),
    }
}

#[cfg(test)]
mod targets_tests {
    use super::*;

    /// An error with no code is shown as it is: the row names no code it
    /// does not have and sends the reader to no `goatbuilder explain`.
    #[test]
    fn an_uncoded_error_is_shown_without_an_invented_code() {
        let c = targets_refused(&anyhow::anyhow!("the targets directory cannot be read"));
        assert!(!c.ok, "{c:?}");
        assert_eq!(c.detail, "the targets directory cannot be read");
        let fix = c.fix.as_deref().unwrap_or("");
        assert!(
            !fix.contains("explain")
                && !fix.contains("GB-")
                && fix.contains("cargo build --release --locked -p goatbuilder"),
            "{fix}"
        );
    }

    /// A checkout whose machine-type files this goatbuilder cannot read (one
    /// written for a newer release) refuses the doctor with the standup's own
    /// GB-374 message: the row calls targets::load, the function standup calls.
    #[test]
    fn the_doctor_refuses_target_files_the_standup_refuses() {
        let t = crate::testdir::path("gb-doctor-targets-");
        let c = targets_check(&t);
        assert!(c.ok, "{c:?}");
        let shipped = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/goatbuilder/targets/billie.yaml"),
        )
        .unwrap();
        assert!(
            shipped.contains("checks: [billie]"),
            "the fixture edits this line"
        );
        let f = t.join("ops/goatbuilder/targets/billie.yaml");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(
            &f,
            shipped.replace("checks: [billie]", "checks: [a-check-of-a-newer-release]"),
        )
        .unwrap();
        let standup = crate::targets::load(&t).map(|_| ()).unwrap_err();
        let c = targets_check(&t);
        assert!(!c.ok, "{c:?}");
        assert!(
            c.detail.contains("GB-374") && c.detail.contains(&format!("{standup:#}")),
            "{}",
            c.detail
        );
        let fix = c.fix.as_deref().unwrap_or("");
        assert!(
            fix.contains("cargo build --release --locked -p goatbuilder"),
            "{c:?}"
        );
        // A release binary's other way out: the checkout of its own release tag,
        // whose files are in its own format.
        let tag = format!("goatbuilder/v{}", env!("CARGO_PKG_VERSION"));
        assert!(
            fix.contains(&format!("git fetch origin tag {tag} && git checkout {tag}")),
            "{fix}"
        );
    }
}
