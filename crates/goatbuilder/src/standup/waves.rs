//! Running independent steps in waves, and the background step runner.

use super::*;

/// The phase-12 steps pinned to run alone, each with its reason, from the graph.
pub(super) fn alone_steps(repo: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(repo.join("ops/goatbuilder/standup-dag.yaml"))
        .ok()
        .and_then(|t| serde_yaml::from_str::<DagFile>(&t).ok())
        .map(|d| {
            d.steps
                .into_iter()
                .filter_map(|x| x.serial.map(|why| (x.label, why)))
                .collect()
        })
        .unwrap_or_default()
}

/// Each queued step's wave: one more than the latest wave among the queued steps
/// it needs; a need the site never queued is met.
/// The events in the order a `--parallel` run executes them. The run queues
/// each phase-12 step the graph places in a wave and runs the queue, as waves,
/// when the next event is not a phase-12 step; a phase-12 step it does not
/// queue (a `serial:` gate such as inputs-after) runs where it stands. So in
/// each block of consecutive phase-12 steps the unqueued ones come first, in
/// plan order, and the queued ones after them. Sequential runs keep the plan's
/// order.
pub(super) fn run_order(events: &[Event], dag: &[DagStep], o: &Options) -> Vec<Event> {
    if !o.parallel {
        return events.to_vec();
    }
    let mut out: Vec<Event> = Vec::with_capacity(events.len());
    let mut queued: Vec<Event> = Vec::new();
    for e in events {
        match e {
            Event::Phase(ph) if ph.n == 12 => {
                if in_range(ph.n, o) && dag_lookup(dag, &ph.label).is_some() {
                    queued.push(e.clone());
                } else {
                    out.push(e.clone());
                }
            }
            _ => {
                out.append(&mut queued);
                out.push(e.clone());
            }
        }
    }
    out.append(&mut queued);
    out
}

pub(super) fn waves(q: &[(String, Vec<String>)]) -> Vec<usize> {
    let mut w = vec![1usize; q.len()];
    loop {
        let mut changed = false;
        for i in 0..q.len() {
            for need in &q[i].1 {
                for j in 0..q.len() {
                    if &q[j].0 == need && w[i] <= w[j] {
                        w[i] = w[j] + 1;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            return w;
        }
    }
}

pub(super) struct Queued {
    pub(super) id: String,
    pub(super) needs: Vec<String>,
    pub(super) label: String,
    pub(super) cmd: String,
}

/// Run the queued phase-12 steps wave by wave. Returns the ids that failed in the
/// first failing wave (empty when every wave passed).
pub(super) fn flush_waves(
    repo: &Path,
    s: &Site,
    rs: &mut RunState,
    q: &mut Vec<Queued>,
    checks: &mut Vec<Check>,
    timings: &mut Vec<(u32, String, u64)>,
) -> Result<Vec<String>> {
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let pairs: Vec<(String, Vec<String>)> =
        q.iter().map(|x| (x.id.clone(), x.needs.clone())).collect();
    let w = waves(&pairs);
    let max = w.iter().copied().max().unwrap_or(0);
    std::fs::create_dir_all(&s.state_dir).ok();
    for wave in 1..=max {
        let idx: Vec<usize> = (0..q.len()).filter(|i| w[*i] == wave).collect();
        let ids: String = idx.iter().map(|i| format!(" {}", q[*i].id)).collect();
        checks.push(row(
            "phase",
            format!("=== Phase 12 wave {wave} of {max}:{ids} ==="),
        ));
        let mut kids = Vec::new();
        for i in &idx {
            let log = format!("{}/standup-{}-12-{}.log", s.state_dir, s.site, q[*i].id);
            let f = std::fs::File::create(&log).map_err(|e| {
                goat_errors::coded(
                    "GB-254",
                    format!("{}: {e}", std::path::Path::new(&(&log)).display()),
                )
            })?;
            crate::runner::phase_node("12", &q[*i].label, "", &q[*i].id);
            let child = site_phase_command(repo, s, &q[*i].cmd, rs)
                .current_dir(repo)
                .stdin(Stdio::null())
                .stdout(Stdio::from(f.try_clone().map_err(|e| {
                    goat_errors::coded("GB-254", format!("{log}: {e}"))
                })?))
                .stderr(Stdio::from(f))
                .logged_at(&log)
                .spawn()
                .map_err(|e| goat_errors::coded("GB-320", format!("could not start bash: {e}")))?;
            kids.push((*i, child, std::time::Instant::now(), log));
        }
        let mut failed = Vec::new();
        for (i, mut child, t0, log) in kids {
            let status = child.wait().map_err(|e| {
                goat_errors::coded("GB-322", format!("could not wait for bash: {e}"))
            })?;
            crate::runner::background_done(&log, status.code());
            let secs = t0.elapsed().as_secs();
            let rc = status.code().unwrap_or(1);
            checks.push(row(
                "time",
                format!("phase 12 {} took {secs}s (exit {rc})", q[i].id),
            ));
            timings.push((12, q[i].label.clone(), secs));
            let cause = if status.success() {
                "ok".to_string()
            } else {
                crate::explain_phase::cause("standup", "12", Some(&log))
            };
            record_timing(
                &s.state_dir,
                &format!("standup-{}-timings.tsv", s.site),
                12,
                &q[i].label,
                secs,
                rc,
                &cause,
            );
            if !status.success() {
                let tail: Vec<String> = std::fs::read_to_string(&log)
                    .unwrap_or_default()
                    .lines()
                    .rev()
                    .take(15)
                    .map(String::from)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                for l in tail {
                    checks.push(row("log", format!("| {l}")));
                }
                // F5: a wave step is recorded under phase 12, with its own log.
                checks.extend(interpreted("12", Some(&log)));
                failed.push(q[i].id.clone());
            }
        }
        if !failed.is_empty() {
            return Ok(failed
                .into_iter()
                .map(|f| format!("{f} (wave {wave} of {max})"))
                .collect());
        }
        // A wave that held the mint: the waves after it get the tokens it made.
        if let Some(i) = idx.iter().find(|i| is_identity_mint(&q[**i].cmd)) {
            rs.minted = minted_tokens(repo, s, &q[*i].cmd, rs);
            rs.withhold();
        }
    }
    q.clear();
    Ok(Vec::new())
}

/// The value of `export NAME="…"` as ops/scripts/envrc-var.sh prints it from the
/// operator envrc, or None.
pub(super) fn envrc_export(repo: &Path, name: &str) -> Option<String> {
    let out = Cmd::new(repo.join("ops/scripts/envrc-var.sh"))
        .arg(name)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let v = line.strip_prefix(&format!("export {name}="))?;
    let v = v.trim_matches('"').trim_matches('\'').to_string();
    (!v.is_empty()).then_some(v)
}

/// F5 (docs/design/goatbuilder-legibility.md, step 7): the `interpreted` row
/// for a failed step, its output in `log` matched against the error catalog
/// (explain_phase::failed_phase), as federate does. `key` is the step's key in
/// standup's phase catalog, the one the runner recorded it under: a phase
/// number, `image-pull` or `observability-leg-<leg>`. None when the catalog has
/// no such step.
/// A background step (the relay's renewal proof) in its own process group,
/// with a watcher in that group. Dropped before its join (the run stopped in
/// phases 8 to 12, or at the person's step), it kills the whole group; and the
/// watcher kills the group once `owner` (goatbuilder) is gone, by a signal or a
/// closed terminal, which no destructor sees. Nothing the step started
/// outlives the run on this machine.
pub(super) struct Background {
    child: Option<std::process::Child>,
    watcher: Option<std::process::Child>,
}

impl Background {
    pub(super) fn spawn(mut c: crate::runner::Cmd, owner: u32) -> std::io::Result<Background> {
        c.process_group(0);
        let child = c.spawn()?;
        let pgid = child.id() as i32;
        let watcher = crate::runner::Cmd::new("bash")
            .args([
                "-c",
                "while kill -0 \"$1\" 2>/dev/null; do sleep 2; done; kill -s TERM 0",
                "background-watch",
                &owner.to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(pgid)
            .spawn()
            .ok();
        Ok(Background {
            child: Some(child),
            watcher,
        })
    }

    /// The step, for its join; the watcher is stopped, the group left alone.
    pub(super) fn take(&mut self) -> Option<std::process::Child> {
        if let Some(mut w) = self.watcher.take() {
            let _ = w.kill();
            let _ = w.wait();
        }
        self.child.take()
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let group = format!("-{}", c.id());
            let _ = crate::runner::Cmd::new("sh")
                .args(["-c", "kill -s TERM -- \"$1\" 2>/dev/null", "kill", &group])
                .stdin(Stdio::null())
                .status();
            let _ = c.wait();
        }
        if let Some(mut w) = self.watcher.take() {
            let _ = w.wait();
        }
    }
}

pub(super) fn interpreted(key: &str, log: Option<&str>) -> Option<Check> {
    crate::explain_phase::interpreted("standup", key, log)
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn waves_put_independent_steps_together_and_respect_needs() {
        let q = |id: &str, n: &[&str]| {
            (
                id.to_string(),
                n.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
            )
        };
        let w = waves(&[
            q("acl", &[]),
            q("acl-gate", &["acl"]),
            q("si-mint", &["acl"]),
            q("si-gate", &["si-mint"]),
            q("account-baseline", &["acl"]),
            q("mesh-dns", &["account-baseline"]),
            q("portal", &["acl-gate", "si-gate"]),
            q("pubsub-mirror", &["portal"]),
            q("intake", &["portal"]),
            q("runner", &["portal"]),
            q("grant-keyd", &["portal"]),
            q("synth", &["portal"]),
        ]);
        assert_eq!(w, vec![1, 2, 2, 3, 2, 3, 4, 5, 5, 5, 5, 5]);
    }

    #[test]
    fn a_need_the_site_never_queued_is_met() {
        // a joiner queues no ACL steps: the portal then needs only the identities
        let q = vec![
            ("si-mint".to_string(), vec!["acl".to_string()]),
            ("si-gate".to_string(), vec!["si-mint".to_string()]),
            (
                "portal".to_string(),
                vec!["acl-gate".to_string(), "si-gate".to_string()],
            ),
        ];
        assert_eq!(waves(&q), vec![1, 2, 3]);
    }

    #[test]
    fn a_wave_runs_its_steps_together_and_stops_on_a_failure() {
        if !crate::config::checkout_declares_a_deployment() {
            return; // a public clone of goatcore ships no deployment
        }
        // The phase runner reads the checkout's secrets posture; a learner's
        // goatlite.yaml at the root would turn it into a value store (ADR 1213 D4).
        crate::secrets::set_test_lite_config("/nonexistent/goatlite.yaml");
        let t = crate::testdir::path("gb-waves-");
        std::fs::create_dir_all(&t).unwrap();
        let site = Site {
            targets: no_files().0,
            obs_legs: no_files().1,
            repo: String::new(),
            site: "zagros".into(),
            group: "zagros_hosts".into(),
            upper: "ZAGROS".into(),
            obs_group: String::new(),
            state_dir: t.display().to_string(),
            ansible_pre: String::new(),
            inv: "",
            profile: "lan".into(),
            joiner: false,
            join_founder_site: String::new(),
            join_founder_group: String::new(),
            acl_site: "zagros".into(),
            mgmt_fqdn: String::new(),
            intra_pair: false,
            fenced: false,
            obs: false,
            obs_why: String::new(),
            group_vars_exists: true,
            lite: false,
            lite_mesh_ip: false,
            nb_token_available: false,
            phase11_mint: false,
            mesh_dns: None,
            mesh_dns_hub: None,
            site_dns_zone: String::new(),
            spock_peers: Vec::new(),
            acme_dns_provider: String::new(),
            owner_email: "$OWNER_EMAIL".to_string(),
        };
        let mk = |id: &str, needs: &[&str], cmd: &str| Queued {
            id: id.into(),
            needs: needs.iter().map(|x| x.to_string()).collect(),
            label: id.into(),
            cmd: cmd.into(),
        };
        // The repository root: a step runs through its ops/scripts/standup-phase-run.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut q = vec![
            mk("a", &[], "sleep 2"),
            mk("b", &[], "sleep 2"),
            mk("c", &["a", "b"], "true"),
        ];
        let (mut checks, mut timings) = (Vec::new(), Vec::new());
        let t0 = std::time::Instant::now();
        let failed = flush_waves(
            &root,
            &site,
            &mut RunState::default(),
            &mut q,
            &mut checks,
            &mut timings,
        )
        .unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        // Serial would take 4 s; each step also starts the shared runner, a few hundred ms on a loaded machine.
        assert!(
            t0.elapsed().as_millis() < 3600,
            "a and b ran together: {:?}",
            t0.elapsed()
        );
        assert_eq!(timings.len(), 3);
        let mut q = vec![
            mk("a", &[], "exit 3"),
            mk("b", &[], "true"),
            mk("c", &["a"], "true"),
        ];
        let failed = flush_waves(
            &root,
            &site,
            &mut RunState::default(),
            &mut q,
            &mut checks,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(failed, vec!["a (wave 1 of 2)".to_string()]);
        let _ = std::fs::remove_dir_all(&t);
    }

    /// The binary: a background step dropped before its join kills its group;
    /// and its watcher kills the group when goatbuilder itself is gone (a
    /// signal, a closed terminal), which no destructor sees.
    #[test]
    fn the_binary_kills_the_renewal_proof_when_the_run_stops_before_the_join() {
        let t = tempfile::tempdir().unwrap();
        let pidf = t.path().join("a.pid");
        let mut c = crate::runner::Cmd::new("bash");
        c.args([
            "-c",
            &format!("sleep 300 & echo $! > '{}'; wait", pidf.display()),
        ])
        .stdin(Stdio::null());
        let bg = Background::spawn(c, std::process::id()).unwrap();
        let pid = pid_in(&pidf);
        assert!(alive(&pid));
        drop(bg);
        assert!(
            gone_within(&pid, 5),
            "the step's sleep {pid} outlived its guard"
        );

        // The watcher: the "run" here is a short sleep; once it is gone, so is the group.
        let mut run = crate::runner::Cmd::new("sleep").arg("1").spawn().unwrap();
        let pidf = t.path().join("b.pid");
        let mut c = crate::runner::Cmd::new("bash");
        c.args([
            "-c",
            &format!("sleep 300 & echo $! > '{}'; wait", pidf.display()),
        ])
        .stdin(Stdio::null());
        let mut bg = Background::spawn(c, run.id()).unwrap();
        let pid = pid_in(&pidf);
        assert!(alive(&pid));
        run.wait().unwrap();
        assert!(
            gone_within(&pid, 8),
            "the step's sleep {pid} outlived the run"
        );
        let _ = bg.take().map(|mut ch| ch.wait());
    }

    /// The steps the graph pins to run alone, each with its reason; the others
    /// are not listed.
    #[test]
    fn the_steps_pinned_alone_are_read_with_their_reason() {
        let repo = crate::testdir::path("gb-alone-steps-");
        std::fs::create_dir_all(repo.join("ops/goatbuilder")).unwrap();
        std::fs::write(
            repo.join("ops/goatbuilder/standup-dag.yaml"),
            "steps:\n  - {id: a, phase: 12, label: \"first step\", serial: \"it restarts the router\"}\n  - {id: b, phase: 12, label: \"second step\"}\n",
        )
        .unwrap();
        assert_eq!(
            alone_steps(&repo),
            vec![(
                "first step".to_string(),
                "it restarts the router".to_string()
            )]
        );
        assert!(alone_steps(Path::new("/nonexistent")).is_empty());
    }

    /// A chain of needs takes as many waves as it is long, whatever order the
    /// steps were queued in.
    #[test]
    fn a_chain_queued_in_reverse_takes_one_wave_per_link() {
        let q = |id: &str, n: &[&str]| {
            (
                id.to_string(),
                n.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            waves(&[q("c", &["b"]), q("b", &["a"]), q("a", &[])]),
            vec![3, 2, 1]
        );
    }

    /// Phase 12's waves run in their order through the runner, each wave after
    /// the one before it; the first wave with a failure is the last, and its
    /// failed steps are named with their wave.
    #[test]
    fn the_waves_run_in_order_and_the_first_failing_wave_is_the_last() {
        let repo = crate::testdir::path("gb-flush-waves-");
        crate::test_support::executable(
            &repo.join("ops/scripts/standup-phase-run"),
            STAND_IN_RUNNER,
        );
        let mut site = lan_site(false, false);
        site.state_dir = repo.join("state").display().to_string();
        let mk = |id: &str, needs: &[&str], cmd: &str| Queued {
            id: id.into(),
            needs: needs.iter().map(|x| x.to_string()).collect(),
            label: format!("step {id}"),
            cmd: cmd.into(),
        };
        let mut q = vec![
            mk("a", &[], "touch a-ran"),
            mk("b", &[], "true"),
            mk("c", &["a", "b"], "test -e a-ran && touch c-ran"),
        ];
        let (mut checks, mut timings) = (Vec::new(), Vec::new());
        let failed = flush_waves(
            &repo,
            &site,
            &mut RunState::default(),
            &mut q,
            &mut checks,
            &mut timings,
        )
        .unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        assert!(q.is_empty(), "every queued step ran");
        assert!(
            repo.join("c-ran").exists(),
            "the second wave ran, after the first"
        );
        assert_eq!(
            timings.iter().map(|t| t.1.as_str()).collect::<Vec<_>>(),
            ["step a", "step b", "step c"]
        );
        let heads: Vec<&str> = checks
            .iter()
            .filter(|c| c.name == "phase")
            .map(|c| c.detail.as_str())
            .collect();
        assert_eq!(
            heads,
            [
                "=== Phase 12 wave 1 of 2: a b ===",
                "=== Phase 12 wave 2 of 2: c ==="
            ]
        );
        assert!(
            !checks.iter().any(|c| c.name == "log"),
            "a passing step prints no log tail: {checks:?}"
        );

        let mut q = vec![
            mk("a", &[], "echo boom; exit 3"),
            mk("b", &[], "true"),
            mk("c", &["a"], "touch c2-ran"),
        ];
        let mut checks = Vec::new();
        let failed = flush_waves(
            &repo,
            &site,
            &mut RunState::default(),
            &mut q,
            &mut checks,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(failed, vec!["a (wave 1 of 2)".to_string()]);
        assert!(
            !repo.join("c2-ran").exists(),
            "no wave starts after a failed one"
        );
        assert!(
            checks
                .iter()
                .any(|c| c.name == "log" && c.detail == "| boom"),
            "{checks:?}"
        );
        let rows = std::fs::read_to_string(repo.join("state/standup-pasture-timings.tsv")).unwrap();
        let a: Vec<&str> = rows
            .lines()
            .rfind(|l| l.contains("\tstep a\t"))
            .unwrap()
            .split('\t')
            .collect();
        assert_eq!((a[1], a[4]), ("12", "3"), "{rows}");
    }

    /// The value of `export NAME="…"` (or '…') that envrc-var.sh prints; None
    /// when it fails, prints another name, or an empty value.
    #[test]
    fn an_envrc_export_is_read_from_envrc_var_sh() {
        let repo = crate::testdir::path("gb-envrc-export-");
        crate::test_support::executable(
            &repo.join("ops/scripts/envrc-var.sh"),
            r#"#!/bin/sh
case "$1" in
  DOUBLE) echo 'export DOUBLE="a value"' ;;
  SINGLE) echo "export SINGLE='v2'" ;;
  EMPTY) echo 'export EMPTY=""' ;;
  OTHER) echo 'export SOMETHING_ELSE="x"' ;;
  FAILS) echo 'export FAILS="x"'; exit 1 ;;
esac
"#,
        );
        assert_eq!(envrc_export(&repo, "DOUBLE").as_deref(), Some("a value"));
        assert_eq!(envrc_export(&repo, "SINGLE").as_deref(), Some("v2"));
        for name in ["EMPTY", "OTHER", "FAILS", "UNSET"] {
            assert_eq!(envrc_export(&repo, name), None, "{name}");
        }
    }

    /// A background step handed over for its join: the step itself, once.
    #[test]
    fn a_background_step_is_handed_over_for_its_join_once() {
        let mut c = crate::runner::Cmd::new("sh");
        c.args(["-c", "sleep 0.2; exit 5"]).stdin(Stdio::null());
        let mut bg = Background::spawn(c, std::process::id()).unwrap();
        let mut child = bg.take().expect("the step, for its join");
        assert_eq!(child.wait().unwrap().code(), Some(5));
        assert!(bg.take().is_none(), "handed over once");
    }

    /// A failed step's interpreted row comes from standup's phase catalog; a
    /// key the catalog does not have has none.
    #[test]
    fn a_failed_standup_step_is_interpreted_from_the_phase_catalog() {
        let row = interpreted("12", None).expect("phase 12 is in standup's catalog");
        assert_eq!(row.name, "interpreted");
        assert!(!row.ok);
        assert!(
            row.detail.starts_with("No known error in its output."),
            "{}",
            row.detail
        );
        assert!(interpreted("no-such-step", None).is_none());
    }
}
