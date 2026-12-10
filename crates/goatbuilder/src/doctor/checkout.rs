//! Checks on the checkout and the machines it reaches: the checkout itself, the
//! assembled tree, reach, the pull agent and the playbook.

use super::*;

pub(super) fn checkout_check(repo: &Path, frozen: bool, offline: bool) -> Check {
    // An assembled tree (goatcore at the overlay's goatcore.ref with the overlay
    // copied over it) is on a detached HEAD by construction, and only its marker
    // says so. Without the marker a detached HEAD is the F-586 case below.
    match crate::fresh::marker(repo) {
        Ok(Some(m)) => return assembled_check(repo, &m),
        Ok(None) => {}
        Err(e) => {
            return refused(
                "checkout",
                format!(
                    "{e:#}: this tree carries {} but it does not say what the tree was built from",
                    crate::fresh::MARKER
                ),
                "re-assemble the tree from the overlay (its assemble step writes the marker)",
            )
        }
    }
    let branch = git(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default();
    // A checkout at this build's release tag (a detached HEAD, or a branch of
    // the operator's own other than main) is the release this goatbuilder is;
    // the run's fresh-source check judges it against the tag on the trunk
    // remote (C3), and refuses an upstream file that differs from the tag.
    let tag = crate::fresh::release_tag();
    let off_main = branch != "main" && branch != "master";
    if off_main && crate::fresh::at_release_tag(repo) {
        if !crate::fresh::script_takes_release_tag(repo) {
            return ok("checkout", format!("on the release tag {tag}, the release of this goatbuilder, but this checkout's ops/scripts/fresh-source.sh predates the release-tag option, so a run is judged against the trunk remote's main, not the tag (C3)"));
        }
        return ok("checkout", format!("on the release tag {tag}, the release of this goatbuilder: a run is judged against the tag, not origin/main (C3)"));
    }
    // On top of it, with only its own commits (a site's group_vars committed on
    // the release checkout): the same release, those commits deployed with it.
    if off_main && crate::fresh::script_takes_release_tag(repo) {
        if let Some(n) = crate::fresh::on_top_of_release_tag(repo) {
            return ok("checkout", format!("on top of the release tag {tag}, the release of this goatbuilder, with {n} commit(s) of its own: a run is judged against the tag, not origin/main, and refused if a file it reads from upstream (ops/ansible, ops/pins outside the site's own config) differs from the tag (C3)"));
        }
    }
    if off_main {
        return refused(
            "checkout",
            format!("{} is on '{}': releases run from a main checkout, or from a checkout at or on top of {tag}, the release of this goatbuilder (rc.sh deploys from the invoking checkout; F-586); a goatbuilder built from source runs from a main checkout, not from the commit it was built at", repo.display(), if branch.is_empty() { "a detached HEAD" } else { &branch }),
            "git checkout main && git pull --ff-only origin main",
        );
    }
    // A fetch is a read; it changes no file in the working tree, but it moves
    // origin/<branch>, which an --offline run's fresh-source check then judges the
    // checkout against (GB-064). So an --offline doctor fetches nothing.
    if offline {
        if git(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/remotes/origin/{branch}"),
            ],
        )
        .is_err()
        {
            return ok("checkout", format!("on {branch}; offline: not fetched, and there is no cached origin/{branch} to judge it against"));
        }
    } else {
        let _ = git(repo, &["fetch", "--quiet", "origin", &branch]);
    }
    let behind = git(
        repo,
        &["rev-list", "--count", &format!("HEAD..origin/{branch}")],
    )
    .ok()
    .and_then(|s| s.trim().parse::<u64>().ok())
    .unwrap_or(0);
    if behind > 0 {
        let fix = format!("git pull --ff-only origin {branch}");
        let detail = format!(
            "local {branch} is {behind} commit(s) behind origin/{branch}{}",
            if frozen {
                " (--frozen: refusing rather than fast-forwarding)"
            } else {
                ""
            }
        );
        return refused("checkout", detail, &fix);
    }
    ok(
        "checkout",
        if offline {
            format!("on {branch}, current with the cached origin/{branch} (offline: not fetched)")
        } else {
            format!("on {branch}, current with origin/{branch}")
        },
    )
}

/// The checkout row for an assembled tree: what the marker says it was built
/// from. The marker is trusted as rc.sh and `release` trust it. Its currency
/// against the overlay is judged by the deploy's own fresh-source check
/// (ops/scripts/lib/source_of_record.py), not here; the refusals below are the
/// ones that check, `release` or rc.sh would make from the marker alone.
fn assembled_check(repo: &Path, m: &crate::fresh::Marker) -> Check {
    const REASSEMBLE: &str =
        "re-assemble the tree from the overlay (its assemble step writes the marker)";
    if m.goatcore_ref == "local" {
        return refused(
            "checkout",
            format!("{} was assembled from local directories (goatcore_ref=local), which no deploy accepts", repo.display()),
            "re-assemble the tree from the pinned refs",
        );
    }
    // source_of_record.py refuses it at deploy time (GB-064): no commit records
    // what the tree deploys.
    if m.overlay_commit.ends_with("-dirty") {
        return refused(
            "checkout",
            format!(
                "{} was assembled from uncommitted overlay changes (overlay_commit={}), so no commit records what this tree deploys",
                repo.display(),
                m.overlay_commit
            ),
            &format!("commit the overlay change, then {REASSEMBLE}"),
        );
    }
    let head = git(repo, &["rev-parse", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if head != m.goatcore_ref {
        return refused(
            "checkout",
            format!(
                "{} carries {} naming goatcore {}, but its HEAD is {}: the tree is not what the marker says it was built from",
                repo.display(),
                crate::fresh::MARKER,
                m.goatcore_ref,
                if head.is_empty() { "unreadable" } else { &head }
            ),
            REASSEMBLE,
        );
    }
    let built = format!(
        "assembled tree ({}): built from {} (overlay commit {}); its detached HEAD is by construction, and the deploy's fresh-source check judges it against the overlay (C3)",
        crate::fresh::MARKER,
        m.describe(),
        m.overlay_commit
    );
    // release and rc.sh refuse (GB-009) a marker that names no overlay checkout
    // with an assemble.sh. A deploy does not: its preflight finds the overlay
    // through GOAT_OVERLAY_DIR. So this is a note, not a failure.
    let ovp = m.overlay_path.clone().unwrap_or_default();
    if ovp.is_empty() || !Path::new(&ovp).join("assemble.sh").is_file() {
        return Check {
            name: "checkout".to_string(),
            ok: true,
            detail: format!(
                "{built}; but the marker names no overlay checkout with an assemble.sh (overlay_path={}), so `release` and rc.sh refuse this tree (GB-009); a deploy finds the overlay through GOAT_OVERLAY_DIR",
                if ovp.is_empty() { "<none>" } else { &ovp }
            ),
            fix: Some(format!("{REASSEMBLE} so it records overlay_path=, or set GOAT_OVERLAY_DIR=<overlay checkout> for a deploy")),
        };
    }
    ok("checkout", built)
}

/// Who can deploy to a push environment, read from the files that decide it:
/// everyone on its mesh (a row for the environment in the mesh inventory), or
/// everyone holding the provider credentials (an `ssm` door in the door
/// registry). An environment with neither — or whose only door is an address
/// on one operator's own network — is deployable from one machine only.
/// Tailscale is the bad-day path (ADR 1114) and never a transport.
pub(super) fn reach_check(repo: &Path, env: &config::Environment) -> Check {
    let inventory = repo.join(
        env.inventory
            .as_deref()
            .unwrap_or("ops/ansible/inventory/mgmt-hosts-mesh.ini"),
    );
    let doors = repo.join("ops/ansible/inventory/doors.yaml");
    let name = format!("env:{}:reach", env.name);
    let group = format!("[{}_hosts]", env.name);
    let (inv, reg) = (rel(repo, &inventory), rel(repo, &doors));
    match reach(&inventory, &doors, &env.name) {
        Ok(r) => match (r.mesh_row, r.door.as_deref()) {
            (true, Some("ssm")) => ok(
                &name,
                format!("{group} in {inv} and an ssm door in {reg}: deployable over the mesh or through the door"),
            ),
            (true, None) => ok(
                &name,
                format!("{group} in {inv}; no door in {reg}: deployable only from a machine on the environment's profile"),
            ),
            (false, Some("ssm")) => ok(
                &name,
                format!("no {group} in {inv}; an ssm door in {reg}: deployable through the door only"),
            ),
            // A LAN goatnet's declared transport (ADR 1213): the box is reached at
            // its inventory address by every deployer on the LAN; there is no door.
            (true, Some("direct")) => ok(
                &name,
                format!("{group} in {inv} and transport direct in {reg}: reached at its inventory address, no door"),
            ),
            (false, Some("direct")) => ok(
                &name,
                format!("transport direct in {reg}: reached at its inventory address, no door (no {group} in {inv} — the inventory this environment declares is what reaches it)"),
            ),
            (_, Some(other)) => refused(
                &name,
                format!("door type '{other}' in {reg} is not a deployer path: an address on one operator's own network reaches it from one machine (Tailscale is the bad-day path, ADR 1114)"),
                "declare an ssm door through the environment's cloud mesh peer in ops/ansible/inventory/doors.yaml, then ops/scripts/generate-door-inventory.py --all",
            ),
            (false, None) if env.transport.as_deref() == Some("direct") => refused(
                &name,
                format!("transport direct declared, but no {group} in {inv} and no entry in {reg}: nothing names the box's address yet"),
                "add the box to the inventory group (ansible_host=<lan address>) and a `type: direct` entry in ops/ansible/inventory/doors.yaml — a goatlite standup renders both from goatlite.yaml in phase 1",
            ),
            (false, None) => refused(
                &name,
                format!("no {group} in {inv} and no door in {reg}: no deployer's machine can reach it"),
                "add the environment's row to the mesh inventory (ansible_host=<mesh ip>) and declare its door in ops/ansible/inventory/doors.yaml",
            ),
        },
        Err(e) => refused(
            &name,
            format!("{e:#}"),
            "fix the file named, then re-run doctor",
        ),
    }
}

/// The row that refuses an environment declaring `converger: pull-agent`
/// anywhere (crate::converger::PULL_NOT_BUILT): the pull converger is not
/// built, and every real-host verb would push to it. None when nothing does.
pub(super) fn pull_agent_check(env: &config::Environment) -> Option<Check> {
    let places = crate::converger::pull_agent_places(env);
    if places.is_empty() {
        return None;
    }
    Some(refused(
        &format!("env:{}:converger", env.name),
        format!("{} {}", crate::converger::PULL_NOT_BUILT, crate::converger::pull_agent_refusal(&env.name, &places)),
        "declare converger: push-ansible for these machines in ops/goatbuilder/goatbuilder.yaml until the pull converger is built (docs/design/goatbuilder-pull-converger-options.md)",
    ))
}

/// What the mesh inventory and the door registry say about an environment.
#[derive(Debug, PartialEq, Eq)]
pub struct Reach {
    /// The inventory has a `[<env>_hosts]` group with at least one `ansible_host=` row.
    pub mesh_row: bool,
    /// The door registry's `type` for the environment (an underscored name is
    /// looked up hyphenated first, then as written), or none.
    pub door: Option<String>,
}

pub fn reach(inventory: &Path, doors: &Path, env: &str) -> Result<Reach> {
    use std::io::ErrorKind::NotFound;
    let group = format!("[{env}_hosts]");
    let mesh_row = match std::fs::read_to_string(inventory) {
        Ok(text) => {
            let mut lines = text.lines().map(str::trim).skip_while(|l| *l != group);
            lines.next().is_some()
                && lines
                    .take_while(|l| !l.starts_with('['))
                    .any(|l| !l.starts_with('#') && l.contains("ansible_host="))
        }
        Err(e) if e.kind() == NotFound => false,
        Err(e) => {
            return Err(anyhow::Error::from(goat_errors::coded(
                "GB-254",
                format!("{}: {e}", inventory.display()),
            )))
        }
    };
    let door = match std::fs::read_to_string(doors) {
        Ok(text) => {
            let v: serde_yaml::Value = serde_yaml::from_str(&text).map_err(|e| {
                anyhow::Error::from(goat_errors::coded(
                    "GB-254",
                    format!("{}: {e}", doors.display()),
                ))
            })?;
            let key = env.replace('_', "-");
            v.get("doors")
                .and_then(|d| d.get(key.as_str()).or_else(|| d.get(env)))
                .and_then(|d| d.get("type"))
                .and_then(|t| t.as_str())
                .map(str::to_string)
        }
        Err(e) if e.kind() == NotFound => None,
        Err(e) => {
            return Err(anyhow::Error::from(goat_errors::coded(
                "GB-254",
                format!("{}: {e}", doors.display()),
            )))
        }
    };
    Ok(Reach { mesh_row, door })
}

/// Follow `import_playbook` aliases to the play that declares `hosts:` and name
/// the target mode the driver must pass — `-e <var>=<group>` for a mandatory
/// variable, `-l <group>` for literal hosts. A component whose playbook is not
/// derivable from its name is declared in fleet-pins and reported, not refused.
pub(super) fn playbook_check(repo: &Path, name: &str, comp: &Component) -> Check {
    let ledger = comp.ledger.as_deref().unwrap_or(name);
    let declared = format!(
        "declared in {}{}{}",
        comp.declared_in,
        comp.var
            .as_deref()
            .map(|v| format!(", var {v}"))
            .unwrap_or_default(),
        comp.image_workflow
            .as_deref()
            .map(|w| format!(", image from {w}"))
            .unwrap_or_default()
    );
    let ansible = repo.join("ops/ansible");
    let candidates = [
        ansible.join(format!("{ledger}-deploy.yml")),
        ansible.join(format!("{name}-deploy.yml")),
    ];
    let Some(start) = candidates.iter().find(|p| p.is_file()).cloned() else {
        return ok(
            &format!("playbook:{name}"),
            format!("no <component>-deploy.yml by name: declared via fleet-pins deploy_playbook, or not deployed by the driver; {declared}"),
        );
    };
    match resolve_target_mode(&ansible, &start) {
        Ok(r) => {
            let via = if r.play != start {
                format!(" via {}", rel(repo, &r.play))
            } else {
                String::new()
            };
            // A play that takes no extra argument reads as that, not as an
            // empty value after a colon.
            let how = if r.mode.trim().is_empty() {
                " takes no extra arguments".to_string()
            } else {
                format!(": {}", r.mode)
            };
            ok(
                &format!("playbook:{name}"),
                format!("{}{via}{how}; {declared}", rel(repo, &start)),
            )
        }
        Err(e) => refused(
            &format!("playbook:{name}"),
            format!("{}: {e}", rel(repo, &start)),
            "point the alias at a play with a hosts: line, or give the play one",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;
    use std::process::Command;

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.org")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.org")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    /// A checkout on a detached HEAD at its one commit; returns (dir, commit).
    fn detached_checkout(tag: &str) -> (crate::testdir::Held<PathBuf>, String) {
        let t = crate::testdir::path(&format!("gb-doctor-{tag}-"));
        std::fs::create_dir_all(&t).unwrap();
        git_in(&t, &["init", "-q", "-b", "main"]);
        std::fs::write(t.join("x"), "1").unwrap();
        git_in(&t, &["add", "x"]);
        git_in(&t, &["commit", "-q", "-m", "base"]);
        let head = git_in(&t, &["rev-parse", "HEAD"]);
        git_in(&t, &["checkout", "-q", "--detach"]);
        (t, head)
    }

    #[test]
    fn an_assembled_tree_on_its_detached_head_passes_and_names_its_source() {
        let (t, head) = detached_checkout("assembled");
        let overlay = "0123456789abcdef0123456789abcdef01234567";
        let ov = t.join("overlay");
        std::fs::create_dir_all(&ov).unwrap();
        std::fs::write(ov.join("assemble.sh"), "#!/bin/sh\n").unwrap();
        std::fs::write(
            t.join(crate::fresh::MARKER),
            format!(
                "goatcore_ref={head}\noverlay_commit={overlay}\noverlay_path={}\n",
                ov.display()
            ),
        )
        .unwrap();
        let c = checkout_check(&t, false, false);
        assert!(c.ok && c.fix.is_none(), "{c:?}");
        assert!(c.detail.contains("assembled tree"), "{}", c.detail);
        assert!(
            c.detail.contains(&format!("goatcore {}", &head[..9]))
                && c.detail.contains(&format!("overlay commit {overlay}")),
            "{}",
            c.detail
        );
        assert_eq!(
            crate::Report::new("doctor", vec![c], crate::EXIT_REFUSED).exit,
            0
        );
        // No overlay checkout with an assemble.sh: release and rc.sh would refuse
        // (GB-009) but a deploy would not, so the row passes with a note.
        std::fs::remove_file(ov.join("assemble.sh")).unwrap();
        for marker in [
            format!(
                "goatcore_ref={head}\noverlay_commit={overlay}\noverlay_path={}\n",
                ov.display()
            ),
            format!("goatcore_ref={head}\noverlay_commit={overlay}\n"),
        ] {
            std::fs::write(t.join(crate::fresh::MARKER), marker).unwrap();
            let c = checkout_check(&t, false, false);
            assert!(c.ok, "{c:?}");
            assert!(
                c.detail.contains("GB-009") && c.detail.contains("GOAT_OVERLAY_DIR"),
                "{}",
                c.detail
            );
            assert!(
                c.fix.as_deref().unwrap_or("").contains("overlay_path="),
                "{c:?}"
            );
            assert_eq!(
                crate::Report::new("doctor", vec![c], crate::EXIT_REFUSED).exit,
                0
            );
        }
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn an_assembled_tree_whose_head_is_not_the_marked_commit_or_is_local_refuses() {
        let (t, head) = detached_checkout("assembled-moved");
        let dirty = "0123456789abcdef0123456789abcdef01234567-dirty";
        std::fs::write(
            t.join(crate::fresh::MARKER),
            format!("goatcore_ref={head}\noverlay_commit={dirty}\n"),
        )
        .unwrap();
        let c = checkout_check(&t, false, false);
        assert!(
            !c.ok && c.detail.contains(&format!("overlay_commit={dirty}")),
            "{c:?}"
        );
        assert!(
            c.fix.as_deref().unwrap_or("").contains("re-assemble"),
            "{c:?}"
        );
        let other = "fedcba9876543210fedcba9876543210fedcba98";
        std::fs::write(
            t.join(crate::fresh::MARKER),
            format!("goatcore_ref={other}\noverlay_commit=abc\n"),
        )
        .unwrap();
        let c = checkout_check(&t, false, false);
        assert!(
            !c.ok && c.detail.contains("not what the marker says"),
            "{c:?}"
        );
        std::fs::write(
            t.join(crate::fresh::MARKER),
            "goatcore_ref=local\noverlay_commit=abc\n",
        )
        .unwrap();
        let c = checkout_check(&t, false, false);
        assert!(!c.ok && c.detail.contains("goatcore_ref=local"), "{c:?}");
        std::fs::write(t.join(crate::fresh::MARKER), "overlay_commit=abc\n").unwrap();
        let c = checkout_check(&t, false, false);
        assert!(!c.ok && c.detail.contains("no goatcore_ref= line"), "{c:?}");
        let _ = std::fs::remove_dir_all(&t);
    }

    /// A detached HEAD exactly at this build's release tag passes: that tree is
    /// the release this goatbuilder is. Any other detached HEAD still refuses,
    /// and the refusal names both checkouts a run may go from.
    #[test]
    fn a_detached_head_at_this_builds_release_tag_passes() {
        let (t, _) = detached_checkout("reltag");
        let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../ops/scripts/fresh-source.sh");
        crate::test_support::copied_executable(&script, &t.join("ops/scripts/fresh-source.sh"));
        let tag = crate::fresh::release_tag();
        git_in(&t, &["tag", &tag]);
        let c = checkout_check(&t, false, false);
        assert!(c.ok && c.fix.is_none(), "{c:?}");
        assert!(
            c.detail.contains(&tag) && c.detail.contains("a run is judged against the tag"),
            "{}",
            c.detail
        );

        let (t2, _) = detached_checkout("othertag");
        git_in(&t2, &["tag", "goatbuilder/v0.0.1"]);
        let c = checkout_check(&t2, false, false);
        assert!(!c.ok, "{c:?}");
        assert!(
            c.detail.contains("F-586") && c.detail.contains(&tag),
            "{}",
            c.detail
        );
        let _ = std::fs::remove_dir_all(&t);
        let _ = std::fs::remove_dir_all(&t2);
    }

    /// A detached HEAD on top of this build's release tag with a commit of its
    /// own passes and names the commits; one whose commits on top are on
    /// origin/main does not.
    #[test]
    fn a_checkout_on_top_of_this_builds_release_tag_passes_doctor() {
        let (t, _) = detached_checkout("reltag-ontop");
        let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../ops/scripts/fresh-source.sh");
        crate::test_support::copied_executable(&script, &t.join("ops/scripts/fresh-source.sh"));
        let tag = crate::fresh::release_tag();
        git_in(&t, &["tag", &tag]);
        std::fs::write(t.join("spire.yml"), "spire_federation_enabled: true\n").unwrap();
        git_in(&t, &["add", "-A"]);
        git_in(&t, &["commit", "-q", "-m", "own"]);
        let c = checkout_check(&t, false, false);
        assert!(c.ok && c.fix.is_none(), "{c:?}");
        assert!(
            c.detail
                .contains(&format!("on top of the release tag {tag}"))
                && c.detail.contains("1 commit(s) of its own"),
            "{}",
            c.detail
        );
        // The same commits on a branch of the operator's own: the same row.
        git_in(&t, &["switch", "-q", "-c", "site"]);
        let c = checkout_check(&t, false, false);
        assert!(
            c.ok && c
                .detail
                .contains(&format!("on top of the release tag {tag}")),
            "on a branch: {c:?}"
        );
        git_in(&t, &["checkout", "-q", "--detach"]);

        let head = git_in(&t, &["rev-parse", "HEAD"]);
        git_in(&t, &["update-ref", "refs/remotes/origin/main", head.trim()]);
        let c = checkout_check(&t, false, false);
        assert!(!c.ok && c.detail.contains("F-586"), "{c:?}");
        let _ = std::fs::remove_dir_all(&t);
    }

    /// At this build's release tag, but with a fresh-source.sh from before the
    /// release-tag option (goatbuilder/v0.10.0 is one): the row passes, and
    /// says a run is judged against main, and why, not against the tag.
    #[test]
    fn at_the_tag_with_a_script_from_before_the_option_doctor_says_a_run_is_judged_against_main() {
        let (t, _) = detached_checkout("reltag-oldscript");
        std::fs::create_dir_all(t.join("ops/scripts")).unwrap();
        std::fs::write(t.join("ops/scripts/fresh-source.sh"), "#!/usr/bin/env bash\n# usage: fresh-source.sh [--repo DIR] [--remote NAME] [--offline] [--quiet]\n").unwrap();
        let tag = crate::fresh::release_tag();
        git_in(&t, &["tag", &tag]);
        let c = checkout_check(&t, false, false);
        assert!(c.ok && c.fix.is_none(), "{c:?}");
        assert!(
            c.detail.contains(&tag) && c.detail.contains("predates the release-tag option"),
            "{}",
            c.detail
        );
        assert!(!c.detail.contains("judged against the tag"), "{}", c.detail);
        let _ = std::fs::remove_dir_all(&t);
    }

    /// F-586 keeps its teeth: a plain checkout on a detached HEAD, with no
    /// marker, is refused with the same wording as before.
    #[test]
    fn a_plain_checkout_on_a_detached_head_still_refuses() {
        let (t, _) = detached_checkout("plain-detached");
        let c = checkout_check(&t, false, false);
        assert!(!c.ok, "{c:?}");
        assert!(
            c.detail
                .contains("is on 'a detached HEAD': releases run from a main checkout")
                && c.detail.contains("F-586"),
            "{}",
            c.detail
        );
        // A goatbuilder built from source, at no release tag, is told which checkout it runs from.
        assert!(c.detail.contains("a goatbuilder built from source runs from a main checkout, not from the commit it was built at"), "{}", c.detail);
        assert_eq!(
            c.fix.as_deref(),
            Some("git checkout main && git pull --ff-only origin main")
        );
        let _ = std::fs::remove_dir_all(&t);
    }

    /// `--offline` fetches nothing: origin/main stays where it was, so the next
    /// `--offline` run's fresh-source check is not refused (GB-064) against a ref
    /// the doctor moved. Without --offline the same checkout is fetched and refused.
    #[test]
    fn an_offline_doctor_fetches_nothing_and_judges_the_cached_origin() {
        let t = crate::testdir::path("gb-doctor-offline-");
        let (up, co) = (t.join("upstream"), t.join("checkout"));
        std::fs::create_dir_all(&up).unwrap();
        git_in(&up, &["init", "-q", "-b", "main"]);
        std::fs::write(up.join("x"), "1").unwrap();
        git_in(&up, &["add", "x"]);
        git_in(&up, &["commit", "-q", "-m", "one"]);
        git_in(
            &t,
            &["clone", "-q", up.to_str().unwrap(), co.to_str().unwrap()],
        );
        let cached = git_in(&co, &["rev-parse", "origin/main"]);
        std::fs::write(up.join("x"), "2").unwrap();
        git_in(&up, &["commit", "-q", "-am", "two"]);

        let c = checkout_check(&co, false, true);
        assert!(c.ok, "{c:?}");
        assert!(
            c.detail
                .contains("cached origin/main (offline: not fetched)"),
            "{}",
            c.detail
        );
        assert_eq!(
            git_in(&co, &["rev-parse", "origin/main"]),
            cached,
            "an offline doctor moved origin/main"
        );

        let c = checkout_check(&co, false, false);
        assert!(
            !c.ok && c.detail.contains("1 commit(s) behind origin/main"),
            "{c:?}"
        );

        // Behind the cached origin is still refused offline.
        let c = checkout_check(&co, false, true);
        assert!(!c.ok && c.detail.contains("behind origin/main"), "{c:?}");

        // No cached origin at all: nothing to judge against, and the row says so.
        git_in(&co, &["update-ref", "-d", "refs/remotes/origin/main"]);
        let c = checkout_check(&co, false, true);
        assert!(c.ok && c.detail.contains("no cached origin/main"), "{c:?}");
        let _ = std::fs::remove_dir_all(&t);
    }

    /// A throwaway repository holding only the two files `reach` reads.
    fn reach_repo(
        tag: &str,
        ini: Option<&str>,
        doors: Option<&str>,
    ) -> crate::testdir::Held<PathBuf> {
        let repo = crate::testdir::path(&format!("goatbuilder-reach-{tag}-"));
        let inv = repo.join("ops/ansible/inventory");
        std::fs::create_dir_all(&inv).unwrap();
        for f in ["mgmt-hosts-mesh.ini", "doors.yaml"] {
            let _ = std::fs::remove_file(inv.join(f));
        }
        if let Some(t) = ini {
            std::fs::write(inv.join("mgmt-hosts-mesh.ini"), t).unwrap();
        }
        if let Some(t) = doors {
            std::fs::write(inv.join("doors.yaml"), t).unwrap();
        }
        repo
    }

    /// doctor refuses a pull-agent environment, naming the code, where it is
    /// declared, and that pull is not built; a push environment gets no row.
    #[test]
    fn doctor_refuses_an_environment_that_declares_the_pull_converger() {
        assert!(pull_agent_check(&env("dev")).is_none());
        let c = pull_agent_check(&config::Environment {
            converger: "pull-agent".into(),
            ..env("dev")
        })
        .expect("a row");
        assert!(!c.ok, "{c:?}");
        assert!(
            c.detail.contains(crate::converger::PULL_NOT_BUILT)
                && c.detail.contains("not built")
                && c.detail.contains("environment dev"),
            "{}",
            c.detail
        );
        assert!(
            c.fix.as_deref().unwrap_or("").contains("push-ansible"),
            "{c:?}"
        );
        let mut by_class = env("dev");
        by_class.sites.push(config::Site {
            name: "bravo".into(),
            role: None,
            joins: None,
            converger: None,
            transport: None,
            classes: [
                ("core".to_string(), config::Class::default()),
                (
                    "pod".to_string(),
                    config::Class {
                        converger: Some("pull-agent".into()),
                    },
                ),
            ]
            .into_iter()
            .collect(),
        });
        let c = pull_agent_check(&by_class).expect("a row for a class");
        assert!(c.detail.contains("site bravo class pod"), "{}", c.detail);
    }

    const MESH_ROW: &str = "[zagros_hosts]\nmgmt-zagros-01 ansible_host=100.127.0.45\n\n[zagros_dev_hosts]\n# the Thor\nmgmt-zagros-dev-01-thor ansible_host=100.127.0.155\n";

    #[test]
    fn mesh_row_and_ssm_door_is_reachable_two_ways() {
        let repo = reach_repo(
            "both",
            Some(MESH_ROW),
            Some("doors:\n  zagros-dev:\n    type: ssm\n    port: 12203\n"),
        );
        let r = reach(
            &repo.join("ops/ansible/inventory/mgmt-hosts-mesh.ini"),
            &repo.join("ops/ansible/inventory/doors.yaml"),
            "zagros_dev",
        )
        .unwrap();
        assert_eq!(
            r,
            Reach {
                mesh_row: true,
                door: Some("ssm".into())
            }
        );
        let c = reach_check(&repo, &env("zagros_dev"));
        assert!(c.ok, "{}", c.detail);
        assert!(c.detail.contains("over the mesh or through the door"));
    }

    /// No mesh row, and the only door an address on one operator's own network.
    #[test]
    fn a_one_machine_door_is_refused() {
        let repo = reach_repo(
            "tailscale",
            Some("[zagros_hosts]\nx ansible_host=100.127.0.45\n"),
            Some("doors:\n  zagros-dev:\n    type: tailscale\n    ip: 100.127.1.7\n"),
        );
        let c = reach_check(&repo, &env("zagros_dev"));
        assert!(!c.ok);
        assert!(c.detail.contains("door type 'tailscale'"), "{}", c.detail);
        assert!(c.fix.as_deref().unwrap().contains("doors.yaml"));
    }

    #[test]
    fn nothing_declared_is_refused_and_a_group_without_a_row_does_not_count() {
        let repo = reach_repo(
            "none",
            Some("[zagros_dev_hosts]\n# TBD\n\n[zagros_hosts]\nx ansible_host=100.127.0.45\n"),
            None,
        );
        let r = reach(
            &repo.join("ops/ansible/inventory/mgmt-hosts-mesh.ini"),
            &repo.join("ops/ansible/inventory/doors.yaml"),
            "zagros_dev",
        )
        .unwrap();
        assert_eq!(
            r,
            Reach {
                mesh_row: false,
                door: None
            }
        );
        let c = reach_check(&repo, &env("zagros_dev"));
        assert!(!c.ok);
        assert!(c.detail.contains("no deployer's machine"), "{}", c.detail);
    }

    #[test]
    fn mesh_row_alone_is_reachable_from_the_profile_only() {
        let repo = reach_repo("mesh-only", Some(MESH_ROW), Some("doors: {}\n"));
        let c = reach_check(&repo, &env("zagros_dev"));
        assert!(c.ok, "{}", c.detail);
        assert!(c.detail.contains("profile"));
    }

    /// A LAN goatnet (ADR 1213): transport `direct` in the door registry is
    /// accepted — reached at its inventory address, no door — with or without a
    /// mesh row; `tailscale` stays refused.
    #[test]
    fn a_direct_transport_is_accepted_as_no_door() {
        let repo = reach_repo(
            "direct",
            Some("[pasture_hosts]\npasture-box ansible_host=192.0.2.50\n"),
            Some("doors:\n  pasture:\n    type: direct\n"),
        );
        let c = reach_check(&repo, &env("pasture"));
        assert!(c.ok, "{}", c.detail);
        assert!(
            c.detail.contains("transport direct") && c.detail.contains("no door"),
            "{}",
            c.detail
        );
        let repo = reach_repo(
            "direct-norow",
            Some("[zagros_hosts]\nx ansible_host=100.127.0.45\n"),
            Some("doors:\n  pasture:\n    type: direct\n"),
        );
        let c = reach_check(&repo, &env("pasture"));
        assert!(c.ok, "{}", c.detail);
        assert!(c.detail.contains("no door"), "{}", c.detail);
    }
}
