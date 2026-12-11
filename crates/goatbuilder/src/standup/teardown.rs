//! Teardown: the declared down-steps of a site, drawn and run.

use super::*;

// ---------------------------------------------------------------------------
// teardown — standup's mirror: a site from verified to nothing, records kept.
// ---------------------------------------------------------------------------

/// `teardown --mock <fixture>`: every component the site's standup declared,
/// in REVERSE phase order, gets an `action: teardown` row on each machine of
/// its class. Nothing earlier in any record is removed (history is evidence),
/// and `status` afterwards reads the site as torn down, not as pending.
pub fn teardown_mock(fixture: &mut Fixture, env: &str, site: &str, run: MockRun) -> Result<Report> {
    let text = std::fs::read_to_string(fixture.root.join("converger.yaml")).map_err(|e| {
        goat_errors::coded(
            "GB-254",
            format!(
                "{}: {e}",
                std::path::Path::new(&(fixture.root.join("converger.yaml"))).display()
            ),
        )
    })?;
    let script: MockScript = serde_yaml::from_str(&text).map_err(|e| {
        goat_errors::coded(
            "GB-024",
            format!("converger.yaml has no standup: section: {e}"),
        )
    })?;
    let m = script.standup;
    if m.env != env || m.site != site {
        return Err(goat_errors::coded(
            "GB-249",
            format!(
                "the fixture rehearses {}/{}, not {env}/{site}",
                m.env, m.site
            ),
        )
        .into());
    }
    let started = std::time::Instant::now();
    let mut checks = Vec::new();
    let mut rows = 0usize;
    for ph in m
        .phases
        .iter()
        .rev()
        .filter(|ph| ph.phase >= run.from && ph.phase <= run.to)
    {
        // Another site's class (a joiner's founder-side mirror) is not this
        // site's to remove: the founder keeps running.
        if ph.class.contains('/') {
            checks.push(row(
                "skip",
                format!(
                    "phase {} [{}]: another site's class — left running",
                    ph.phase, ph.class
                ),
            ));
            continue;
        }
        let machines = m.classes.get(&ph.class).cloned().unwrap_or_default();
        checks.push(row(
            "phase",
            format!(
                "=== Teardown of phase {} [{}] {} ===",
                ph.phase,
                ph.class,
                ph.components.join(", ")
            ),
        ));
        for component in ph.components.iter().rev() {
            for machine in &machines {
                let name = format!("{env}/{site}/{}/{machine}/{component}", ph.class);
                match fixture.converger.read_record(env, machine, component) {
                    Ok(Some(r)) if r.action == "teardown" => {
                        checks.push(row(&name, "already torn down — nothing to do (C5)".into()))
                    }
                    Ok(Some(_)) if run.dry_run => {
                        rows += 1;
                        checks.push(row(&name, "DRY: would tear down; nothing changed".into()));
                    }
                    Ok(Some(_)) => {
                        fixture.converger.record_teardown(env, machine, component)?;
                        rows += 1;
                        checks.push(row(&name, "torn down; earlier rows kept".into()));
                    }
                    Ok(None) => {
                        checks.push(row(&name, "never deployed here — nothing to do".into()))
                    }
                    Err(e) => checks.push(Check {
                        name,
                        ok: false,
                        detail: format!("unknown: {e}"),
                        fix: None,
                    }),
                }
            }
        }
    }
    if run.dry_run {
        checks.push(row(
            "plan",
            format!(
                "DRY: {rows} record{} would be appended; nothing changed",
                if rows == 1 { "" } else { "s" }
            ),
        ));
    } else {
        checks.push(row(
            "measured",
            format!(
                "verified → torn down: {rows} record{} appended in {} ms; no record removed",
                if rows == 1 { "" } else { "s" },
                started.elapsed().as_millis()
            ),
        ));
    }
    let exit = if checks.iter().any(|c| !c.ok) {
        EXIT_NOT_CONVERGED
    } else {
        EXIT_OK
    };
    let mut r = Report::new("teardown", checks, exit);
    r.exit = exit;
    r.ok = exit == EXIT_OK;
    Ok(r)
}

/// How one standup step comes down (ops/goatbuilder/teardown.yaml, the file
/// ops/scripts/goat-teardown.sh reads too).
#[derive(Debug, Clone, Deserialize)]
pub(super) struct TeardownDecl {
    label: String,
    action: String,
    #[serde(default)]
    component: String,
    #[serde(default)]
    dirs: Vec<TeardownDir>,
    #[serde(default)]
    why: String,
    /// `obs`: the step runs against the site's observability host group.
    #[serde(default)]
    target: String,
    /// service-stop: the shared compose project's working directory, and the
    /// compose service names to stop in it.
    #[serde(default)]
    project: String,
    #[serde(default)]
    pub(super) services: Vec<String>,
    /// systemd-stop: the unit names (globs allowed).
    #[serde(default)]
    units: Vec<String>,
    /// command: the line run on the operator machine ({repo} and {site} filled in).
    #[serde(default)]
    run: String,
}

/// The actions `--services` runs: each stops something and keeps its data, or
/// (`forget-stale`) clears a copy on the operator machine that the standing
/// control plane proves stale.
const SERVICE_ACTIONS: [&str; 4] = [
    "compose-down",
    "service-stop",
    "systemd-stop",
    "forget-stale",
];

/// The command that takes a runnable step down (the same string
/// ops/goatbuilder/teardown-plan.py prints), or None for keep/refused/designed.
fn teardown_cmd(s: &Site, d: &TeardownDecl) -> Result<Option<String>> {
    let group = if d.target == "obs" {
        s.obs_group.clone()
    } else {
        s.group.clone()
    };
    let pre = format!("cd '{}/ops/ansible' && {} {}", s.repo, s.ansible_pre, s.inv);
    Ok(match d.action.as_str() {
        "compose-down" => {
            let dirs: Vec<TeardownDir> = d.dirs.iter().map(|x| TeardownDir { var: x.var.clone(), default: x.default.replace("<site>", &s.site) }).collect();
            let dirs = serde_json::to_string(&dirs).map_err(|e| goat_errors::coded("GB-322", format!("could not serialize: {e}")))?;
            Some(format!("{pre} teardown-compose.yml -e target={group} -e teardown_component={} -e 'teardown_dirs={dirs}'", d.component))
        }
        "service-stop" => Some(format!("{pre} teardown-service-stop.yml -e target={group} -e teardown_component={} -e teardown_project={} -e 'teardown_services={}'", d.component, d.project, serde_json::to_string(&d.services).map_err(|e| goat_errors::coded("GB-322", format!("could not serialize: {e}")))?)),
        "systemd-stop" => Some(format!("{pre} teardown-systemd.yml -e target={group} -e teardown_component={} -e 'teardown_units={}'", d.component, serde_json::to_string(&d.units).map_err(|e| goat_errors::coded("GB-322", format!("could not serialize: {e}")))?)),
        "command" | "forget-stale" => Some(d.run.replace("{repo}", &s.repo).replace("{site}", &s.site)),
        _ => None,
    })
}

fn teardown_what(action: &str, component: &str) -> String {
    match action {
        "compose-down" => format!("stop {component}, volumes kept"),
        "service-stop" => {
            format!("stop {component} in its shared compose project, containers and volumes kept")
        }
        "systemd-stop" => format!("stop and disable {component}, unit files kept"),
        "forget-stale" => format!(
            "clear {component} the standing control plane proves stale, on the operator machine"
        ),
        _ => format!("{component} on the operator machine"),
    }
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
struct TeardownDir {
    var: String,
    default: String,
}

#[derive(Debug, Deserialize)]
struct TeardownFile {
    #[serde(default)]
    steps: Vec<TeardownDecl>,
}

pub(super) fn load_teardown(repo: &Path) -> Result<Vec<TeardownDecl>> {
    let p = repo.join("ops/goatbuilder/teardown.yaml");
    let t = std::fs::read_to_string(&p)
        .map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", p.display())))?;
    Ok(serde_yaml::from_str::<TeardownFile>(&t)
        .map_err(|e| {
            goat_errors::coded(
                "GB-326",
                format!("{} is not the teardown declaration: {e}", p.display()),
            )
        })?
        .steps)
}

pub(super) fn teardown_decl<'d>(
    decls: &'d [TeardownDecl],
    label: &str,
) -> Option<&'d TeardownDecl> {
    let mut l = label;
    for tag in ["[internet] ", "[lan] ", "[joiner] "] {
        l = l.strip_prefix(tag).unwrap_or(l);
    }
    decls.iter().find(|d| l.starts_with(d.label.as_str()))
}

/// A failed stop's timings cause and its `interpreted` row: the catalogued
/// error its log names ([`crate::explain_phase::catalogued`]), else
/// `uncatalogued` and no row.
fn teardown_failure(log: Option<&str>) -> (String, Option<Check>) {
    match crate::explain_phase::catalogued(log) {
        Some(m) => {
            let at = log
                .map(|l| format!(". Its output: {l}"))
                .unwrap_or_default();
            let row = Check {
                name: "interpreted".into(),
                ok: false,
                detail: format!("{}: {}. Likely: {}{at}", m.code, m.title, m.cause),
                fix: Some(m.fix),
            };
            (m.code, Some(row))
        }
        None => ("uncatalogued".to_string(), None),
    }
}

/// One step a teardown takes down: a step the stand-up applied, with the steps
/// it needed in the stand-up (indices into the list, always earlier ones).
#[derive(Debug, Clone)]
struct DownStep<'e> {
    n: u32,
    head: String,
    label: &'e str,
    /// The leg's name for an observability leg, as the drawing names it.
    leg: Option<String>,
    needs: Vec<usize>,
}

/// The applied steps of the plan, in plan order, each with what it needed
/// (docs/design/goatbuilder-run-graph.md: teardown walks the stand-up's graph
/// with every edge reversed). The phases are a chain; phase 12's wave steps
/// need what the graph file says they need, and the step after the waves needs
/// them all; a leg needs the step before it starts, and the first step at or
/// after the phase it joins before needs the leg.
fn down_steps<'e>(
    events: &'e [Event],
    decls: &[TeardownDecl],
    waves: &[DagStep],
    o: &Options,
) -> Vec<DownStep<'e>> {
    let join_at = |want: &str| {
        events.iter().find_map(|e| match e {
            Event::LegJoin { leg, at } if *leg == want => Some(*at),
            _ => None,
        })
    };
    let mut steps: Vec<DownStep> = Vec::new();
    let mut wave_ids: Vec<(usize, String)> = Vec::new();
    let mut last: Option<usize> = None;
    let mut joining: Vec<(usize, u32)> = Vec::new();
    for e in events {
        let (n, head, label, leg) = match e {
            Event::Phase(p) if p.kind == "A" => {
                (p.n, format!("phase {} [A]", p.n), p.label.as_str(), None)
            }
            Event::Phase(p)
                if p.kind == "T"
                    && teardown_decl(decls, &p.label)
                        .is_some_and(|d| d.action == "forget-stale") =>
            {
                (p.n, format!("phase {} [T]", p.n), p.label.as_str(), None)
            }
            Event::LegStart { leg, label, .. } => (
                if *leg == "stack" { 9 } else { 2 },
                format!("observability leg \"{leg}\" [A ∥]"),
                label.as_str(),
                Some(*leg),
            ),
            _ => continue,
        };
        if n < o.from || n > o.to {
            continue;
        }
        let i = steps.len();
        let mut needs: Vec<usize> = Vec::new();
        match (leg, dag_lookup(waves, label).filter(|_| n == 12)) {
            (Some(name), _) => {
                needs.extend(last);
                if let Some(at) = join_at(name) {
                    joining.push((i, at));
                }
                steps.push(DownStep {
                    n,
                    head,
                    label,
                    leg: Some(format!("obs-{name}")),
                    needs,
                });
                continue;
            }
            (None, Some(d)) => {
                needs.extend(
                    d.needs
                        .iter()
                        .filter_map(|id| wave_ids.iter().find(|(_, w)| w == id).map(|(j, _)| *j)),
                );
                if needs.is_empty() {
                    needs.extend(last);
                }
                // A leg joined before phase 12 is needed by every wave step.
                needs.extend(joining.iter().filter(|(_, at)| *at <= n).map(|(j, _)| *j));
                wave_ids.push((i, d.id.clone()));
            }
            (None, None) => {
                if wave_ids.is_empty() {
                    needs.extend(last);
                } else {
                    // The waves' last steps; an earlier wave step comes down after them.
                    let needed: Vec<usize> =
                        steps.iter().flat_map(|x| x.needs.iter().copied()).collect();
                    needs.extend(
                        wave_ids
                            .drain(..)
                            .map(|(j, _)| j)
                            .filter(|j| !needed.contains(j)),
                    );
                }
                joining.retain(|(j, at)| {
                    let joins = *at <= n;
                    if joins {
                        needs.push(*j);
                    }
                    !joins
                });
                last = Some(i);
            }
        }
        steps.push(DownStep {
            n,
            head,
            label,
            leg: None,
            needs,
        });
    }
    steps
}

/// Each step's layer in the reversed graph: a step comes down only after every
/// step that needed it, so its layer is one more than the latest layer among
/// the steps that needed it, and 0 when none did.
fn down_layers(steps: &[DownStep]) -> Vec<usize> {
    let mut layer = vec![0usize; steps.len()];
    for i in (0..steps.len()).rev() {
        for &j in &steps[i].needs {
            layer[j] = layer[j].max(layer[i] + 1);
        }
    }
    layer
}

/// The teardown's graph, drawn before its first stop (goatbuilder-run-graph.md,
/// "The drawing at the start of a run"), on the stand-up's spine: sequential
/// draws the stops in their order, one node each; maximum speed draws the
/// reversed graph's layers, the stops of a layer a row of nodes side by side.
/// The main stages name each phase and leg once; the detailed view every stop.
fn draw_teardown(
    steps: &[DownStep],
    layer: &[usize],
    names: &BTreeMap<u32, String>,
    o: &Options,
    site: &str,
    cs: crate::rungraph::Charset,
) -> Vec<String> {
    use crate::rungraph::{render, Row};
    let mode = if o.parallel {
        "max-speed"
    } else {
        "sequential"
    };
    let view = match o.graph {
        GraphView::Main => "main stages",
        GraphView::Detailed => "detailed",
    };
    let node = |d: &DownStep| match &d.leg {
        Some(l) => l.clone(),
        // A phase is named once, by the graph file or its first step.
        None => format!(
            "{} {}",
            d.n,
            phase_name(
                names,
                d.n,
                steps
                    .iter()
                    .find(|x| x.leg.is_none() && x.n == d.n)
                    .map_or(d.label, |x| x.label)
            )
        ),
    };
    let name = |d: &DownStep| match &d.leg {
        Some(l) => format!("{l}: {}", untagged(d.label)),
        None => format!("{} {}", d.n, untagged(d.label)),
    };
    let dedup = |v: Vec<String>| {
        v.into_iter().fold(Vec::<String>::new(), |mut a, p| {
            if !a.contains(&p) {
                a.push(p);
            }
            a
        })
    };
    let pad = |s: String| match s.split_once(' ') {
        Some((n, rest)) if n.parse::<u32>().is_ok() => format!("{n:>2}  {rest}"),
        _ => format!("    {s}"),
    };
    let mut rows: Vec<Row> = Vec::new();
    match (o.graph, o.parallel) {
        (GraphView::Main, false) => rows.extend(
            dedup(steps.iter().rev().map(node).collect())
                .into_iter()
                .map(|s| Row::Node(pad(s))),
        ),
        (GraphView::Detailed, false) => {
            rows.extend(steps.iter().rev().map(|d| Row::Node(pad(name(d)))))
        }
        (view, true) => {
            let top = layer.iter().copied().max().unwrap_or(0);
            for k in 0..=top {
                let at: Vec<&DownStep> = steps
                    .iter()
                    .zip(layer)
                    .filter(|(_, l)| **l == k)
                    .map(|(d, _)| d)
                    .rev()
                    .collect();
                if at.is_empty() {
                    continue;
                }
                // Each stop of a layer on its own lane: the main stages name
                // each phase and leg once, the detailed view every stop.
                let parts: Vec<String> = match view {
                    GraphView::Main => dedup(at.iter().map(|d| node(d)).collect()),
                    GraphView::Detailed => at.iter().map(|d| name(d)).collect(),
                };
                rows.push(Row::Wave {
                    head: format!("    layer {} of {}:", k + 1, top + 1),
                    steps: parts.into_iter().map(|p| format!("      {p}")).collect(),
                });
            }
        }
    }
    render(
        &format!("graph: teardown {site}, mode {mode}, {view}, the stand-up's graph reversed"),
        &rows,
        cs,
    )
}

/// `teardown <env> --site <s>`: the standup's applied steps on the stand-up's
/// graph with every edge reversed, each coming down as
/// ops/goatbuilder/teardown.yaml declares, its graph drawn before the first
/// stop. Without `--services` it refuses (exit 3) when any reached step would
/// destroy data, is not built, or is undeclared — a half-removed site is worse
/// than a standing one. With `--services` it stops every compose-down service,
/// volumes kept, proves each stop on the host, and lists what it left in place.
pub fn teardown(repo: &Path, o: &Options, services: bool) -> Result<Report> {
    let s = read_site(repo, o)?;
    let resume = format!("goatbuilder teardown {} --site {}", o.env, s.site);
    let decls = load_teardown(repo)?;
    let events = plan(
        repo,
        &s,
        &Options {
            from: 1,
            to: 14,
            ..*o
        },
        &resume,
    );
    let mut checks = vec![row(
        "banner",
        format!(
            "teardown: site={}  group={}  {}",
            s.site,
            s.group,
            if o.dry_run {
                "(DRY RUN — nothing executes)"
            } else {
                ""
            }
        ),
    )];
    // The applied phases ([A], and a [T] step declared forget-stale: a tool
    // step leaves nothing on a host) and the observability legs, in plan
    // order, each with what it needed in the stand-up; a leg counts as the
    // phase it starts with (host 2, stack 9).
    let down = down_steps(&events, &decls, &load_dag(repo), o);
    let layer = down_layers(&down);
    checks.extend(
        draw_teardown(
            &down,
            &layer,
            &phase_names(repo),
            o,
            &s.site,
            crate::rungraph::charset(),
        )
        .into_iter()
        .map(|l| row("graph", l)),
    );
    let mut cmds: Vec<(usize, (u32, String, String, String))> = Vec::new();
    let mut blocking: Vec<String> = Vec::new();
    for (i, DownStep { n, head, label, .. }) in down.iter().enumerate().rev() {
        checks.push(row("phase", format!("=== Teardown of {head} {label} ===")));
        let Some(d) = teardown_decl(&decls, label) else {
            checks.push(row("note", "undeclared: no line in ops/goatbuilder/teardown.yaml says how this step comes down".into()));
            blocking.push(format!("{n} {label} (undeclared)"));
            continue;
        };
        if let Some(cmd) = teardown_cmd(&s, d)? {
            let why = if d.why.is_empty() {
                String::new()
            } else {
                format!(" ({})", d.why)
            };
            checks.push(row(
                "note",
                format!(
                    "{}: {}{why}",
                    d.action,
                    teardown_what(&d.action, &d.component)
                ),
            ));
            checks.push(row("cmd", cmd.clone()));
            if SERVICE_ACTIONS.contains(&d.action.as_str()) || !services {
                cmds.push((i, (*n, label.to_string(), d.component.clone(), cmd)));
            } else {
                blocking.push(format!("{n} {label} ({})", d.action));
            }
        } else {
            checks.push(row("note", format!("{}: {}", d.action, d.why)));
            if d.action == "refused" || d.action == "designed" {
                blocking.push(format!("{n} {label} ({})", d.action));
            }
        }
    }
    if !blocking.is_empty() && !services {
        checks.push(row("phase", format!("=== Teardown verdict: refused: {} step(s) cannot come down by this teardown (data, not built, or undeclared): {}. --services stops the services only and leaves those in place. ===", blocking.len(), blocking.join("; "))));
        if !o.dry_run {
            checks.push(Check { name: "refused".into(), ok: false, detail: "a reached step would destroy data, is not built, or is undeclared; nothing was touched".into(), fix: Some(format!("{resume} --services   (stop the services, keep the account and data); read the order with --dry-run")) });
        }
        let mut r = Report::new("teardown", checks, EXIT_REFUSED);
        r.exit = if o.dry_run { EXIT_OK } else { EXIT_REFUSED };
        r.ok = o.dry_run;
        return Ok(r);
    }
    let left = if blocking.is_empty() {
        String::new()
    } else {
        format!("; {} step(s) left in place", blocking.len())
    };
    checks.push(row("phase", format!("=== Teardown verdict: {} step(s) come down, volumes kept{left}. Records go to teardown.jsonl; deploy-history.jsonl is untouched. ===", cmds.len())));
    if o.dry_run {
        return Ok(Report::new("teardown", checks, EXIT_OK));
    }
    // Sequential: one stop at a time, in the reverse of the stand-up's order.
    // Maximum speed: the reversed graph's layers, each one's stops side by side.
    let layers: Vec<Vec<(u32, String, String, String)>> = if o.parallel {
        let top = cmds.iter().map(|(i, _)| layer[*i]).max().unwrap_or(0);
        (0..=top)
            .map(|k| {
                cmds.iter()
                    .filter(|(i, _)| layer[*i] == k)
                    .map(|(_, c)| c.clone())
                    .collect::<Vec<_>>()
            })
            .filter(|l| !l.is_empty())
            .collect()
    } else {
        cmds.iter().map(|(_, c)| vec![c.clone()]).collect()
    };
    let (ran, ok) = run_teardown_steps(repo, &s.state_dir, &s.site, &resume, &layers)?;
    checks.extend(ran);
    if !ok {
        let mut r = Report::new("teardown", checks, EXIT_REFUSED);
        r.exit = EXIT_REFUSED;
        return Ok(r);
    }
    Ok(Report::new("teardown", checks, EXIT_OK))
}

/// What a stop's play found on the host, from the result file it writes
/// (ops/ansible/tasks/teardown-result.yml): Some(true) when the component was
/// there and came down, Some(false) for `nothing to stop`, None when the step
/// wrote no result (a `command` step, or an older play).
fn teardown_found(result: &Path) -> Option<bool> {
    match std::fs::read_to_string(result).ok()?.trim() {
        "stopped" => Some(true),
        "nothing to stop" => Some(false),
        _ => None,
    }
}

/// The run's last row: how many stops took a component down, and how many
/// found nothing of theirs on the host, from what each host said.
fn teardown_outcome(stopped: usize, absent: usize, unreported: usize) -> String {
    let mut s = format!("{stopped} stop(s) took a component down");
    if absent > 0 {
        s.push_str(&format!(
            "; {absent} found nothing of theirs on the host and wrote no row"
        ));
    }
    if unreported > 0 {
        s.push_str(&format!(
            "; {unreported} ran and reported nothing of the host"
        ));
    }
    s
}

/// Run teardown's stops (phase, step label, component, command) layer by
/// layer: a layer of one stop runs it in the foreground; a layer of several
/// runs them side by side, each with its own log and result file, and waits
/// for all of them. Each stop is timed into `<state_dir>/teardown-<site>-timings.tsv`
/// as standup times its phases. A layer with a failed stop is the last: its
/// other stops finish, and no later layer starts. The rows, and whether every
/// stop passed.
fn run_teardown_steps(
    repo: &Path,
    state_dir: &str,
    site: &str,
    resume: &str,
    layers: &[Vec<(u32, String, String, String)>],
) -> Result<(Vec<Check>, bool)> {
    let file = format!("teardown-{site}-timings.tsv");
    let started = std::time::Instant::now();
    let mut checks = Vec::new();
    let mut timings: Vec<(u32, String, u64)> = Vec::new();
    let mut ok = true;
    // Each stop's play writes what it found on the host to this file
    // (ops/ansible/tasks/teardown-result.yml): `stopped`, or `nothing to stop`
    // for a component that was never deployed there.
    let result = Path::new(state_dir).join(format!(".teardown-{site}-result"));
    let (mut stopped, mut absent, mut unreported) = (0, 0, 0);
    let mut found = |checks: &mut Vec<Check>, component: &str, result: &Path| match teardown_found(
        result,
    ) {
        Some(true) => stopped += 1,
        Some(false) => {
            absent += 1;
            checks.push(row("note", format!("{component}: nothing of it is on the host (never deployed there); nothing stopped, no teardown.jsonl row")));
        }
        None => unreported += 1,
    };
    let fix = format!("fix the cause, then re-run — every stop is idempotent: {resume} --services");
    for layer in layers {
        if let [(n, label, component, cmd)] = layer.as_slice() {
            let t0 = std::time::Instant::now();
            let _ = std::fs::remove_file(&result);
            // Each stop is a phase of the run, so the runner keeps its output in
            // a log of its own and the failure below can read it.
            let key = format!("teardown-{n}");
            crate::runner::phase(&key, &format!("teardown of {component}"), "");
            let status = Cmd::new("bash")
                .args(["-euo", "pipefail", "-c", cmd])
                .current_dir(repo)
                .env("GOAT_TEARDOWN_RESULT", &result)
                .status()
                .map_err(|e| goat_errors::coded("GB-320", format!("could not start bash: {e}")))?;
            let rc = status.code().unwrap_or(1);
            let secs = t0.elapsed().as_secs();
            checks.push(row(
                "time",
                format!("teardown {component} took {secs}s (exit {rc})"),
            ));
            timings.push((*n, label.clone(), secs));
            let (cause, interpreted) = if status.success() {
                ("ok".to_string(), None)
            } else {
                teardown_failure(crate::explain_phase::runner_log(&key).as_deref())
            };
            record_timing(state_dir, &file, *n, label, secs, rc, &cause);
            if !status.success() {
                let named = if cause == "uncatalogued" {
                    String::new()
                } else {
                    format!("; its output names {cause}")
                };
                checks.push(Check { name: "failed".into(), ok: false, detail: format!("teardown of {component} FAILED — exit {rc} (GB-335{named}); the services before it are down, nothing after it ran"), fix: Some(fix.clone()) });
                checks.extend(interpreted);
                ok = false;
                break;
            }
            found(&mut checks, component, &result);
            continue;
        }
        // Side by side: each stop with its own log and result file.
        let names: Vec<&str> = layer.iter().map(|(_, _, c, _)| c.as_str()).collect();
        checks.push(row(
            "phase",
            format!("=== Teardown side by side: {} ===", names.join(" | ")),
        ));
        let mut running = Vec::new();
        for (n, label, component, cmd) in layer {
            let log = format!("{state_dir}/teardown-{site}-{n}-{component}.log");
            let res = Path::new(state_dir).join(format!(".teardown-{site}-{component}-result"));
            let _ = std::fs::remove_file(&res);
            if let Some(d) = Path::new(&log).parent() {
                std::fs::create_dir_all(d)
                    .map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", d.display())))?;
            }
            let f = std::fs::File::create(&log)
                .map_err(|e| goat_errors::coded("GB-254", format!("{log}: {e}")))?;
            crate::runner::phase_node(
                &format!("teardown-{n}"),
                &format!("teardown of {component}"),
                "",
                component,
            );
            let child = Cmd::new("bash")
                .args(["-euo", "pipefail", "-c", cmd])
                .current_dir(repo)
                .env("GOAT_TEARDOWN_RESULT", &res)
                .stdin(Stdio::null())
                .stdout(Stdio::from(f.try_clone().map_err(|e| {
                    goat_errors::coded("GB-254", format!("{log}: {e}"))
                })?))
                .stderr(Stdio::from(f))
                .logged_at(&log)
                .spawn()
                .map_err(|e| goat_errors::coded("GB-320", format!("could not start bash: {e}")))?;
            running.push((
                *n,
                label,
                component,
                log,
                res,
                std::time::Instant::now(),
                child,
                None::<(i32, u64)>,
            ));
        }
        // Every stop of the layer runs to its end, each timed when it ends.
        while running.iter().any(|r| r.7.is_none()) {
            for r in running.iter_mut().filter(|r| r.7.is_none()) {
                if let Some(st) = r.6.try_wait().map_err(|e| {
                    goat_errors::coded("GB-322", format!("could not wait for bash: {e}"))
                })? {
                    crate::runner::background_done(&r.3, st.code());
                    r.7 = Some((st.code().unwrap_or(1), r.5.elapsed().as_secs()));
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let mut failed = Vec::new();
        for (n, label, component, log, res, _, _, done) in &running {
            let (rc, secs) = done.unwrap_or((1, 0));
            checks.push(row(
                "time",
                format!("teardown {component} took {secs}s (exit {rc})"),
            ));
            timings.push((*n, label.to_string(), secs));
            let (cause, interpreted) = if rc == 0 {
                ("ok".to_string(), None)
            } else {
                teardown_failure(Some(log))
            };
            record_timing(state_dir, &file, *n, label, secs, rc, &cause);
            if rc != 0 {
                let named = if cause == "uncatalogued" {
                    String::new()
                } else {
                    format!("; its output names {cause}")
                };
                checks.push(Check { name: "failed".into(), ok: false, detail: format!("teardown of {component} FAILED — exit {rc} (GB-335{named}; log: {log}); the other stops beside it ran to their end, no later stop ran"), fix: Some(fix.clone()) });
                checks.extend(interpreted);
                failed.push(component);
            } else {
                found(&mut checks, component, res);
            }
            let _ = std::fs::remove_file(res);
        }
        if !failed.is_empty() {
            ok = false;
            break;
        }
    }
    let _ = std::fs::remove_file(&result);
    if stopped + absent + unreported > 0 {
        checks.push(row(
            "outcome",
            teardown_outcome(stopped, absent, unreported),
        ));
    }
    if !timings.is_empty() {
        checks.push(row(
            "timings",
            timing_summary(&timings, started.elapsed().as_secs()),
        ));
    }
    Ok((checks, ok))
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// Gate row C5: a teardown stop that fails prints its own code on its failed
    /// row, so a drill log of it holds no uncoded error.
    #[test]
    fn a_failed_teardown_stop_prints_its_code() {
        let t = crate::testdir::path("gb-teardown-fail-");
        std::fs::create_dir_all(&t).unwrap();
        let steps = [(
            7,
            "goat-zenoh".to_string(),
            "goat-zenoh".to_string(),
            "exit 3".to_string(),
        )];
        let (rows, ok) = run_teardown_steps(
            &t,
            &t.display().to_string(),
            "zagros",
            "goatbuilder teardown zagros --site zagros",
            &steps.iter().cloned().map(|s| vec![s]).collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(!ok);
        let failed: Vec<&Check> = rows.iter().filter(|c| c.name == "failed").collect();
        assert_eq!(failed.len(), 1, "{rows:?}");
        assert!(failed[0].detail.contains("GB-335"), "{}", failed[0].detail);
        assert!(
            failed[0].detail.contains("FAILED — exit 3"),
            "{}",
            failed[0].detail
        );
    }

    #[test]
    fn every_applied_step_of_a_joiners_plan_has_a_teardown_declaration() {
        let decls = load_teardown(&repo_root()).unwrap();
        let o = Options {
            ack: "",
            env: "e",
            site: "zagros",
            profile: None,
            from: 1,
            to: 14,
            skip_obs: false,
            obs_only: false,
            dry_run: true,
            parallel: false,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        };
        // Steps no declaration covered before signal federation joined the plan:
        // the joiner's phase 6 rows. Pinned here so a new undeclared step
        // fails; declaring one of these removes it from the list.
        let known = |l: &str| {
            [
                "[joiner] seed-from-peer",
                "[joiner] founder-side mirror",
                "[joiner] the joiner's Spock wiring again",
            ]
            .iter()
            .any(|k| l.starts_with(k))
        };
        for joiner in [true, false] {
            let undeclared: Vec<String> = plan(&repo_root(), &test_site(joiner), &o, "RESUME")
                .into_iter()
                .filter_map(|e| match e {
                    Event::Phase(p)
                        if p.kind == "A"
                            && teardown_decl(&decls, &p.label).is_none()
                            && !known(&p.label) =>
                    {
                        Some(format!("phase {}: {}", p.n, p.label))
                    }
                    _ => None,
                })
                .collect();
            assert!(
                undeclared.is_empty(),
                "joiner={joiner}: no teardown declaration for {undeclared:#?}"
            );
        }
        // A joiner's signal federation leaves founder-side state; teardown refuses it and says why.
        let d = teardown_decl(&decls, "[signal federation] the joiner's tunnel to every alpha relay (site-rathole-client.yml, service rathole_client_service_name)").unwrap();
        assert_eq!(d.action, "refused");
        assert!(d.why.contains("founder-side federation state"), "{}", d.why);
    }

    #[test]
    fn teardown_declarations_match_labels_and_name_their_dirs_as_the_script_does() {
        let decls = load_teardown(&repo_root()).unwrap();
        assert_eq!(
            teardown_decl(&decls, "portal (registry, certificate minting, grant rows)")
                .unwrap()
                .action,
            "compose-down"
        );
        assert_eq!(
            teardown_decl(
                &decls,
                "[internet] relay tier (goat-relay + coturn + rathole + TLS renewal)"
            )
            .unwrap()
            .action,
            "refused"
        );
        assert_eq!(
            teardown_decl(&decls, "break-glass node (ADR 1114)")
                .unwrap()
                .action,
            "keep"
        );
        let intake = teardown_decl(&decls, "onboarding intake front desk (public)").unwrap();
        assert_eq!(
            serde_json::to_string(&intake.dirs).unwrap(),
            r#"[{"var":"onboard_intake_dir","default":"/opt/onboard-intake"},{"var":"intake_mesh_advisory_compose_dir","default":"/opt/intake-mesh-advisory"}]"#
        );
        assert!(teardown_decl(&decls, "a step nobody declared").is_none());
    }

    /// Each stop teardown runs is a row in <state_dir>/teardown-<site>-timings.tsv,
    /// with standup's columns; a failed stop is the last row, with its exit code,
    /// and the run's summary carries the timing line.
    /// A synthetic plan: phase 2, the host leg after it (joining before 12),
    /// phase 5, phase 12's waves (w2 needs w1; w3 needs nothing), phase 14.
    fn down_fixture() -> (Vec<Event>, Vec<DagStep>) {
        let ph = |n: u32, label: &str| {
            Event::Phase(Phase {
                n,
                kind: "A",
                label: label.into(),
                cmd: "true".into(),
                stop_after: false,
            })
        };
        let ev = vec![
            ph(2, "host baseline"),
            Event::LegStart {
                leg: "host",
                label: "observability host".into(),
                cmd: "true".into(),
                log: "l".into(),
            },
            ph(5, "mgmt-stack"),
            ph(12, "first wave step"),
            ph(12, "second wave step"),
            ph(12, "third wave step"),
            Event::LegJoin {
                leg: "host",
                at: 12,
            },
            ph(14, "cross-goatnet surfaces"),
        ];
        let d = |id: &str, label: &str, needs: &[&str]| DagStep {
            id: id.into(),
            phase: 12,
            label: label.into(),
            needs: needs.iter().map(|x| x.to_string()).collect(),
            leg: None,
            serial: None,
        };
        (
            ev,
            vec![
                d("w1", "first wave", &[]),
                d("w2", "second wave", &["w1"]),
                d("w3", "third wave", &[]),
            ],
        )
    }

    fn down_options(parallel: bool, graph: GraphView) -> Options<'static> {
        Options {
            ack: "",
            env: "e",
            site: "zagros",
            profile: None,
            from: 1,
            to: 14,
            skip_obs: false,
            obs_only: false,
            dry_run: true,
            parallel,
            graph,
            bundle: None,
            check: false,
        }
    }

    /// Teardown walks the stand-up's graph with every edge reversed: a step
    /// comes down only after every step that needed it. Phase 14 first; then
    /// the wave steps nothing else in phase 12 needed, side by side; the wave
    /// step they needed; then the host leg, which every wave step needed, beside
    /// phase 5; then phase 2.
    #[test]
    fn teardown_walks_the_standups_graph_with_every_edge_reversed() {
        let (ev, dag) = down_fixture();
        let o = down_options(true, GraphView::Detailed);
        let down = down_steps(&ev, &[], &dag, &o);
        let names: Vec<String> = down
            .iter()
            .map(|d| d.leg.clone().unwrap_or_else(|| d.label.to_string()))
            .collect();
        assert_eq!(
            names,
            [
                "host baseline",
                "obs-host",
                "mgmt-stack",
                "first wave step",
                "second wave step",
                "third wave step",
                "cross-goatnet surfaces"
            ]
        );
        let layer = down_layers(&down);
        assert_eq!(layer, vec![4, 3, 3, 2, 1, 1, 0]);
        let names = BTreeMap::new();
        let td = |o: &Options| {
            draw_teardown(
                &down,
                &layer,
                &names,
                o,
                "zagros",
                crate::rungraph::Charset::Ascii,
            )
        };
        let drawn = td(&o);
        assert_eq!(
            drawn,
            [
                "graph: teardown zagros, mode max-speed, detailed, the stand-up's graph reversed",
                "*        layer 1 of 5: 14 cross-goatnet surfaces",
                "|-.      layer 2 of 5:",
                "* |        12 third wave step",
                "| *        12 second wave step",
                "|-'",
                "*        layer 3 of 5: 12 first wave step",
                "|-.      layer 4 of 5:",
                "* |        5 mgmt-stack",
                "| *        obs-host: observability host",
                "|-'",
                "*        layer 5 of 5: 2 host baseline",
            ]
        );
        let main = td(&down_options(true, GraphView::Main));
        assert_eq!(main[1], "*        layer 1 of 5: 14 cross-goatnet surfaces");
        assert_eq!(
            main[2], "*        layer 2 of 5: 12 first wave step",
            "one phase on two lanes is one node in the main stages"
        );
        assert_eq!(
            &main[4..7],
            [
                "|-.      layer 4 of 5:",
                "* |        5 mgmt-stack",
                "| *        obs-host"
            ]
        );
        // Sequential keeps the reverse of the stand-up's order, one node each.
        let seq = td(&down_options(false, GraphView::Main));
        assert_eq!(
            &seq[1..],
            [
                "*  14  cross-goatnet surfaces",
                "*  12  first wave step",
                "*   5  mgmt-stack",
                "*      obs-host",
                "*   2  host baseline"
            ]
        );
        let seq = td(&down_options(false, GraphView::Detailed));
        assert_eq!(seq.len(), 8);
        assert_eq!(seq[7], "*   2  host baseline");
        // A range cuts the graph: --from 5 leaves phase 2 and the leg it starts with.
        let cut = down_steps(&ev, &[], &dag, &Options { from: 5, ..o });
        assert_eq!(cut.len(), 5);
        assert!(cut.iter().all(|d| d.leg.is_none()));
    }

    /// Maximum speed runs a layer's stops side by side, each with its own log,
    /// and lets each run to its end; a failed stop ends the teardown after its
    /// layer, naming its log, and no later layer starts.
    #[test]
    fn a_layer_of_stops_runs_side_by_side_and_a_failure_ends_the_teardown_after_it() {
        let t = tempfile::tempdir().unwrap();
        let state = t.path().join("state");
        let stop =
            |n: u32, c: &str, cmd: &str| (n, format!("{c} step"), c.to_string(), cmd.to_string());
        // Each stop marks its start, then waits up to 10 s for the other's mark: run one after the other,
        // the first finds no mark and exits 9, so the side-by-side proof reads no clock.
        let meet = |me: &str, other: &str| {
            format!("touch {me}-started; for _ in $(seq 100); do [ -e {other}-started ] && break; sleep 0.1; done; [ -e {other}-started ] || exit 9")
        };
        let layers = vec![
            vec![
                stop(
                    12,
                    "portal",
                    &format!(
                        "{}; echo 'portal stopped'; exit 4",
                        meet("portal", "grant-keyd")
                    ),
                ),
                stop(
                    12,
                    "grant-keyd",
                    &format!(
                        "{}; printf stopped > \"$GOAT_TEARDOWN_RESULT\"",
                        meet("grant-keyd", "portal")
                    ),
                ),
            ],
            vec![stop(9, "zenoh", "touch later-ran")],
        ];
        let (checks, ok) = run_teardown_steps(
            t.path(),
            state.to_str().unwrap(),
            "zagros",
            "RESUME",
            &layers,
        )
        .unwrap();
        assert!(!ok);
        assert!(
            !t.path().join("later-ran").exists(),
            "no later layer starts after a failure"
        );
        let failed: Vec<&Check> = checks.iter().filter(|c| c.name == "failed").collect();
        assert_eq!(failed.len(), 1, "{checks:?}");
        let log = format!("{}/teardown-zagros-12-portal.log", state.display());
        assert!(
            failed[0]
                .detail
                .contains("teardown of portal FAILED — exit 4")
                && failed[0].detail.contains(&log),
            "{}",
            failed[0].detail
        );
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "portal stopped\n");
        assert!(
            checks
                .iter()
                .any(|c| c.name == "outcome"
                    && c.detail.starts_with("1 stop(s) took a component down")),
            "{checks:?}"
        );
        let rows = std::fs::read_to_string(state.join("teardown-zagros-timings.tsv")).unwrap();
        assert_eq!(rows.lines().count(), 2, "{rows}");
    }

    /// `teardown --mode max-speed` on a real plan draws the reversed graph before
    /// its first stop and keeps the verdict it had.
    #[test]
    fn teardown_draws_its_graph_before_the_first_stop() {
        let o = Options {
            ack: "",
            env: "zagros_dev",
            site: "zagros-dev",
            profile: None,
            from: 12,
            to: 14,
            skip_obs: false,
            obs_only: false,
            dry_run: true,
            parallel: true,
            graph: GraphView::Detailed,
            bundle: None,
            check: false,
        };
        let r = teardown(&repo_root(), &o, true).unwrap();
        let first_graph = r.checks.iter().position(|c| c.name == "graph").unwrap();
        let first_stop = r
            .checks
            .iter()
            .position(|c| c.detail.starts_with("=== Teardown of "))
            .unwrap();
        assert!(first_graph < first_stop, "{:?}", r.checks);
        assert!(r.checks[first_graph]
            .detail
            .starts_with("graph: teardown zagros-dev, mode max-speed, detailed"));
        assert!(
            r.checks.iter().any(|c| c.name == "graph"
                && (c.detail.contains("\u{252c}") || c.detail.contains("|-."))),
            "phase 12's independent stops share a layer, a lane each: {:?}",
            r.checks
        );
    }

    #[test]
    fn teardown_records_each_stop_it_ran_in_its_timings_file() {
        let t = tempfile::tempdir().unwrap();
        let state = t.path().join("state");
        let steps = vec![
            (
                14,
                "cross-goatnet surfaces".to_string(),
                "cross-env".to_string(),
                "true".to_string(),
            ),
            (
                12,
                "portal".to_string(),
                "goat-zenoh-portal".to_string(),
                "exit 3".to_string(),
            ),
            (
                12,
                "grant-keyd".to_string(),
                "grant-keyd".to_string(),
                "true".to_string(),
            ),
        ];
        let layers: Vec<Vec<_>> = steps.into_iter().map(|s| vec![s]).collect();
        let (checks, ok) = run_teardown_steps(
            t.path(),
            state.to_str().unwrap(),
            "zagros",
            "RESUME",
            &layers,
        )
        .unwrap();
        assert!(!ok);
        let text = std::fs::read_to_string(state.join("teardown-zagros-timings.tsv")).unwrap();
        let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(&rows[0][1..3], &["14", "cross-goatnet surfaces"]);
        assert_eq!(rows[0][4], "0");
        assert_eq!(&rows[1][1..3], &["12", "portal"]);
        assert_eq!(rows[1][4], "3");
        assert!(
            checks
                .iter()
                .any(|c| c.name == "timings" && c.detail.starts_with("total ")),
            "{checks:?}"
        );
        assert!(
            checks
                .iter()
                .any(|c| c.name == "failed" && c.detail.contains("goat-zenoh-portal")),
            "{checks:?}"
        );
    }

    /// A stop that fails names the catalogued error its output carries: the
    /// playbook preflight's refusal of a checkout behind origin/main is
    /// X-ANSIBLE-005, not "uncatalogued", and the row says what to run.
    #[test]
    fn a_failed_stop_names_the_catalogued_error_in_its_log() {
        let t = tempfile::tempdir().unwrap();
        let log = t.path().join("002-probe.log");
        std::fs::write(&log, "\nansible-preflight: REFUSE — local main is 2 commit(s) behind 0123456789abcdef0123456789abcdef01234567.\n\n  local  HEAD: 89abcdef0123456789abcdef0123456789abcdef\n\nFast-forward to 0123456789abcdef0123456789abcdef01234567 and re-run:\n\n  git -C /home/u/goatcore pull --ff-only origin main\n").unwrap();
        let (cause, row) = teardown_failure(Some(log.to_str().unwrap()));
        assert_eq!(cause, "X-ANSIBLE-005");
        let row = row.unwrap();
        assert_eq!(row.name, "interpreted");
        assert!(!row.ok);
        assert!(row.detail.starts_with("X-ANSIBLE-005: the preflight refused a stale or unsafe checkout. Likely: local main behind origin"), "{}", row.detail);
        assert!(
            row.fix
                .as_deref()
                .unwrap()
                .contains("git pull --ff-only origin main"),
            "{row:?}"
        );
        // fastlane's refusal keeps its own code; the preflight's no longer
        // reads as one (GB-021 matched any "REFUSE — ").
        std::fs::write(&log, "\nfastlane: REFUSE — tag not found\n").unwrap();
        assert_eq!(teardown_failure(Some(log.to_str().unwrap())).0, "GB-021");
        std::fs::write(&log, "REFUSE — --ref is required\n").unwrap();
        assert_eq!(teardown_failure(Some(log.to_str().unwrap())).0, "GB-021");
        std::fs::write(&log, "something no catalog entry names\n").unwrap();
        for log in [Some(log.to_str().unwrap()), None] {
            let (cause, row) = teardown_failure(log);
            assert_eq!(cause, "uncatalogued");
            assert!(row.is_none(), "{row:?}");
        }
    }

    /// Each stop's play says what it found on the host; a component that was
    /// never deployed there is counted as found absent, not as come down.
    #[test]
    fn a_stop_counts_what_the_host_said_it_found() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join(".teardown-w6-result");
        assert_eq!(
            teardown_found(&f),
            None,
            "no file: the step reported nothing"
        );
        std::fs::write(&f, "stopped").unwrap();
        assert_eq!(teardown_found(&f), Some(true));
        std::fs::write(&f, "nothing to stop\n").unwrap();
        assert_eq!(teardown_found(&f), Some(false));
        std::fs::write(&f, "something else").unwrap();
        assert_eq!(teardown_found(&f), None);
        assert_eq!(teardown_outcome(3, 0, 0), "3 stop(s) took a component down");
        assert_eq!(teardown_outcome(1, 5, 1), "1 stop(s) took a component down; 5 found nothing of theirs on the host and wrote no row; 1 ran and reported nothing of the host");
        // The play writes exactly the words the driver reads.
        let play =
            std::fs::read_to_string(repo_root().join("ops/ansible/tasks/teardown-result.yml"))
                .unwrap();
        assert!(
            play.contains("'stopped'") && play.contains("'nothing to stop'"),
            "{play}"
        );
        for p in [
            "teardown-compose.yml",
            "teardown-service-stop.yml",
            "teardown-systemd.yml",
        ] {
            let text = std::fs::read_to_string(repo_root().join("ops/ansible").join(p)).unwrap();
            assert!(
                text.contains("tasks/teardown-result.yml"),
                "{p} reports what it found"
            );
        }
    }

    /// The LAN surfaces a goatlite stands up at phase 10 and the SPIRE agent
    /// beside the server come down with --services; the rehearsal found all
    /// three left running.
    #[test]
    fn the_lan_surfaces_and_the_spire_agent_come_down() {
        let decls = load_teardown(&repo_root()).unwrap();
        let dns = teardown_decl(
            &decls,
            "[lan] LAN service surface (dashboard + DNS + TLS routes + STUN)",
        )
        .unwrap();
        assert_eq!(
            (dns.action.as_str(), dns.component.as_str()),
            ("compose-down", "lan-dns")
        );
        assert_eq!(
            serde_json::to_string(&dns.dirs).unwrap(),
            r#"[{"var":"lan_coredns_dir","default":"/opt/lan-dns"}]"#
        );
        let routes =
            teardown_decl(&decls, "[lan] TLS routes for the mgmt stack (file certs)").unwrap();
        assert_eq!(
            (routes.action.as_str(), routes.component.as_str()),
            ("service-stop", "traefik")
        );
        let spire = teardown_decl(
            &decls,
            "SPIRE server on this site, the founder (workload identity)",
        )
        .unwrap();
        assert_eq!(
            serde_json::to_string(&spire.services).unwrap(),
            r#"["spire-server","spire-agent"]"#
        );
    }

    #[test]
    fn a_full_teardown_of_a_live_site_is_refused_and_services_only_is_not() {
        let o = Options {
            ack: "",
            env: "zagros_dev",
            site: "zagros-dev",
            profile: None,
            from: 1,
            to: 14,
            skip_obs: false,
            obs_only: false,
            dry_run: true,
            parallel: false,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        };
        let full = teardown(&repo_root(), &o, false).unwrap();
        assert!(full
            .checks
            .iter()
            .any(|c| c.detail.starts_with("=== Teardown verdict: refused:")));
        let svc = teardown(&repo_root(), &Options { from: 12, ..o }, true).unwrap();
        assert!(svc
            .checks
            .iter()
            .any(|c| c.detail.contains("step(s) come down, volumes kept")));
        assert!(
            svc.checks
                .iter()
                .filter(|c| c.detail.contains("teardown-compose.yml"))
                .count()
                >= 4
        );
    }

    /// Phase 10 runs the dashboard's fences after the dashboard on both
    /// profiles (gate row J28) where the site's group_vars turn a fence on: on
    /// a LAN site straight after it, on an internet site after the OIDC
    /// clients. A site that turns neither on (a goatlite) gets no step.
    #[test]
    fn phase_10_runs_the_dashboard_fences_after_the_dashboard() {
        let o = Options {
            ack: "",
            env: "e",
            site: "zagros",
            profile: None,
            from: 1,
            to: 14,
            skip_obs: false,
            obs_only: false,
            dry_run: true,
            parallel: false,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        };
        for (profile, after) in [
            ("lan", "[lan] dashboard"),
            ("internet", "[internet] register OIDC clients"),
        ] {
            let mut s = test_site(false);
            s.profile = profile.into();
            let unfenced = plan(&repo_root(), &s, &o, "RESUME");
            assert!(
                !unfenced.iter().any(
                    |e| matches!(e, Event::Phase(p) if p.cmd.contains("dashboard-fence-deploy.yml"))
                ),
                "{profile}: a site with no fence switch on gets no fence step"
            );
            s.fenced = true;
            let ev = plan(&repo_root(), &s, &o, "RESUME");
            let p10: Vec<&Phase> = ev
                .iter()
                .filter_map(|e| {
                    if let Event::Phase(p) = e {
                        Some(p)
                    } else {
                        None
                    }
                })
                .filter(|p| p.n == 10)
                .collect();
            let at = p10
                .iter()
                .position(|p| {
                    p.label
                        .starts_with(&format!("[{profile}] fences in front of the dashboard"))
                })
                .unwrap_or_else(|| panic!("{profile}: phase 10 has no fence step"));
            assert!(
                p10[at - 1].label.starts_with(after),
                "{profile}: the fences follow {after}, not {}",
                p10[at - 1].label
            );
            assert!(
                p10[at]
                    .cmd
                    .contains("dashboard-fence-deploy.yml -e target=zagros_hosts"),
                "{}",
                p10[at].cmd
            );
            assert!(
                p10[at].cmd.contains("-l \"$FOUNDER_HOST\""),
                "the fences are limited to the founder: {}",
                p10[at].cmd
            );
            assert_eq!(p10[at].kind, "A");
        }
        let decls = load_teardown(&repo_root()).unwrap();
        let d = teardown_decl(
            &decls,
            "[lan] fences in front of the dashboard (each only where its switch is on)",
        )
        .unwrap();
        assert_eq!(
            d.label, "fences in front of the dashboard",
            "the fences come down as themselves, not as the dashboard"
        );
    }

    /// Every step the standup applies now has a built way down or a reason it
    /// stays: no `designed` declaration is left, the router's compose path is
    /// the site's, the shared-project services stop by name, the tunnel client
    /// stops by unit, and the cross-goatnet removal is a command `--services`
    /// leaves in place.
    #[test]
    fn the_rest_of_the_teardown_is_declared_and_built() {
        let decls = load_teardown(&repo_root()).unwrap();
        assert!(
            decls.iter().all(|d| d.action != "designed"),
            "a step is still only designed"
        );
        let o = Options {
            ack: "",
            env: "zagros_prod",
            site: "zagros-prod",
            profile: None,
            from: 1,
            to: 14,
            skip_obs: false,
            obs_only: false,
            dry_run: true,
            parallel: false,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        };
        let s = read_site(&repo_root(), &o).unwrap();
        let cmd = |label: &str| {
            teardown_cmd(&s, teardown_decl(&decls, label).unwrap())
                .unwrap()
                .unwrap()
        };
        assert!(cmd("zenoh router")
            .contains(r#"{"var":"goat_zenoh_compose_dir","default":"/opt/zagros-prod-zenoh"}"#));
        assert!(cmd("[internet] dashboard").contains(r#"teardown-service-stop.yml -e target=zagros_prod_hosts -e teardown_component=netbird-dashboard -e teardown_project=/opt/mgmt-host -e 'teardown_services=["dashboard","dashboard-admin"]'"#));
        assert!(cmd("[internet] relay-connect (rathole-client, site-rathole-client.yml)").contains(r#"teardown-systemd.yml -e target=zagros_prod_hosts -e teardown_component=rathole-client -e 'teardown_units=["rathole-client@*.service"]'"#));
        assert!(cmd("observability host: stack (Prometheus)")
            .contains("-e target=zagros_prod_obs_hosts"));
        assert!(cmd("join the cross-goatnet surfaces")
            .ends_with("/ops/goatnets/cross-env-apply.sh' --absent zagros-prod"));
        let svc = teardown(&repo_root(), &Options { from: 13, ..o }, true).unwrap();
        assert!(
            svc.checks.iter().any(|c| c
                .detail
                .contains("0 step(s) come down, volumes kept; 1 step(s) left in place")),
            "--services leaves the cross-env removal in place"
        );
        let full = teardown(&repo_root(), &Options { from: 13, ..o }, false).unwrap();
        assert!(
            full.checks
                .iter()
                .any(|c| c.detail.contains("1 step(s) come down")),
            "a full teardown of phase 14 runs the cross-env removal"
        );
    }

    /// The service-identity mint is a tool step ([T]): teardown walks it only
    /// because it is declared forget-stale, and runs its stale-token clear in a
    /// full teardown and under `--services` alike (issue #1525). No other tool
    /// step is walked.
    #[test]
    fn teardown_clears_stale_service_identity_tokens_under_services() {
        let decls = load_teardown(&repo_root()).unwrap();
        let d = teardown_decl(
            &decls,
            "mint the NetBird service identities this goatnet needs (creates only what is missing)",
        )
        .unwrap();
        assert_eq!(d.action, "forget-stale");
        let o = Options {
            ack: "",
            env: "zagros_dev",
            site: "zagros-dev",
            profile: None,
            from: 12,
            to: 12,
            skip_obs: false,
            obs_only: false,
            dry_run: true,
            parallel: false,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        };
        let clear = "/ops/scripts/netbird-service-identities.py' zagros-dev --clear-stale zagros-dev </dev/null";
        let svc = teardown(&repo_root(), &o, true).unwrap();
        assert!(
            svc.checks.iter().any(|c| c
                .detail
                .starts_with("=== Teardown of phase 12 [T] mint the NetBird service identities")),
            "{:#?}",
            svc.checks
        );
        assert!(
            svc.checks
                .iter()
                .any(|c| c.name == "cmd" && c.detail.ends_with(clear)),
            "{:#?}",
            svc.checks
        );
        assert!(!svc.checks.iter().any(|c| c.detail.contains("mint the NetBird service identities this goatnet needs (creates only what is missing) (forget-stale)")), "--services runs it, not leaves it");
        let walked_tools: Vec<&str> = svc
            .checks
            .iter()
            .filter(|c| c.detail.contains(" [T] "))
            .map(|c| c.detail.as_str())
            .collect();
        assert_eq!(walked_tools.len(), 1, "{walked_tools:#?}");
        let full = teardown(&repo_root(), &o, false).unwrap();
        assert!(full
            .checks
            .iter()
            .any(|c| c.name == "cmd" && c.detail.ends_with(clear)));
        assert!(!full.checks.iter().any(|c| c.detail.contains("mint the NetBird service identities this goatnet needs (creates only what is missing) (")), "not a blocking step");
    }

    /// What `--services` says each action does to the component it names.
    #[test]
    fn each_teardown_action_says_what_it_does_to_its_component() {
        assert_eq!(
            teardown_what("compose-down", "goat-zenoh"),
            "stop goat-zenoh, volumes kept"
        );
        assert_eq!(
            teardown_what("service-stop", "traefik"),
            "stop traefik in its shared compose project, containers and volumes kept"
        );
        assert_eq!(
            teardown_what("systemd-stop", "rathole-client"),
            "stop and disable rathole-client, unit files kept"
        );
        assert_eq!(
            teardown_what("forget-stale", "service tokens"),
            "clear service tokens the standing control plane proves stale, on the operator machine"
        );
        assert_eq!(
            teardown_what("command", "cross-env"),
            "cross-env on the operator machine"
        );
    }

    /// Each leg is needed by the first step at or after the phase it joins
    /// before: its own join, not another leg's.
    #[test]
    fn each_leg_comes_down_after_the_step_its_own_join_precedes() {
        let ph = |n: u32, label: &str| {
            Event::Phase(Phase {
                n,
                kind: "A",
                label: label.into(),
                cmd: "true".into(),
                stop_after: false,
            })
        };
        let leg = |leg: &'static str, label: &str| Event::LegStart {
            leg,
            label: label.into(),
            cmd: "true".into(),
            log: "l".into(),
        };
        let ev = vec![
            ph(2, "host baseline"),
            leg("host", "observability host"),
            ph(5, "mgmt-stack"),
            leg("stack", "observability stack"),
            ph(9, "relay tier"),
            Event::LegJoin { leg: "host", at: 9 },
            ph(12, "portal"),
            Event::LegJoin {
                leg: "stack",
                at: 12,
            },
            ph(14, "cross-goatnet surfaces"),
        ];
        let down = down_steps(&ev, &[], &[], &down_options(true, GraphView::Detailed));
        let needs: Vec<Vec<usize>> = down.iter().map(|d| d.needs.clone()).collect();
        assert_eq!(
            needs,
            vec![
                vec![],
                vec![0],
                vec![0],
                vec![2],
                vec![2, 1],
                vec![4, 3],
                vec![5]
            ]
        );
    }

    /// Each stop's result is counted as the host said it: come down, found
    /// absent, or not reported; side by side too; every stop that passed is
    /// timed with cause ok.
    #[test]
    fn teardown_counts_what_each_host_said_and_times_each_passed_stop_ok() {
        let t = tempfile::tempdir().unwrap();
        let state = t.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let stop =
            |n: u32, c: &str, cmd: &str| (n, format!("{c} step"), c.to_string(), cmd.to_string());
        let absent = "printf 'nothing to stop' > \"$GOAT_TEARDOWN_RESULT\"";
        let stopped = "printf stopped > \"$GOAT_TEARDOWN_RESULT\"";
        let layers = vec![
            vec![stop(14, "cross-env", absent)],
            vec![stop(12, "portal", stopped), stop(12, "grant-keyd", "true")],
            vec![stop(9, "goat-zenoh", "true")],
            vec![stop(7, "relay", stopped)],
        ];
        let (checks, ok) = run_teardown_steps(
            t.path(),
            state.to_str().unwrap(),
            "zagros",
            "RESUME",
            &layers,
        )
        .unwrap();
        assert!(ok, "{checks:?}");
        let outcome = checks.iter().find(|c| c.name == "outcome").unwrap();
        assert_eq!(outcome.detail, "2 stop(s) took a component down; 1 found nothing of theirs on the host and wrote no row; 2 ran and reported nothing of the host");
        assert!(
            checks.iter().any(|c| c.name == "note"
                && c.detail
                    .starts_with("cross-env: nothing of it is on the host")),
            "{checks:?}"
        );
        let rows = std::fs::read_to_string(state.join("teardown-zagros-timings.tsv")).unwrap();
        let causes: Vec<&str> = rows
            .lines()
            .map(|l| l.split('\t').nth(5).unwrap())
            .collect();
        assert_eq!(causes, ["ok"; 5], "{rows}");
    }

    /// The outcome row is there whenever any stop ran to its end, absent ones
    /// included, and not when none did; a failed stop's row names its code and,
    /// for an uncatalogued failure, nothing more.
    #[test]
    fn a_teardowns_outcome_and_failed_rows_say_exactly_what_happened() {
        let t = tempfile::tempdir().unwrap();
        let state = t.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let s = state.to_str().unwrap();
        let stop = |n: u32, c: &str, cmd: &str| {
            vec![(n, format!("{c} step"), c.to_string(), cmd.to_string())]
        };
        let detail = |checks: &[Check], name: &str| {
            checks
                .iter()
                .find(|c| c.name == name)
                .map(|c| c.detail.clone())
        };

        let (checks, ok) = run_teardown_steps(
            t.path(),
            s,
            "zagros",
            "RESUME",
            &[stop(
                7,
                "relay",
                "printf 'nothing to stop' > \"$GOAT_TEARDOWN_RESULT\"",
            )],
        )
        .unwrap();
        assert!(ok);
        assert_eq!(detail(&checks, "outcome").as_deref(), Some("0 stop(s) took a component down; 1 found nothing of theirs on the host and wrote no row"));

        let (checks, ok) = run_teardown_steps(
            t.path(),
            s,
            "zagros",
            "RESUME",
            &[stop(7, "relay", "echo boom; exit 3")],
        )
        .unwrap();
        assert!(!ok);
        assert_eq!(detail(&checks, "outcome"), None, "no stop ran to its end");
        assert_eq!(detail(&checks, "failed").as_deref(), Some("teardown of relay FAILED — exit 3 (GB-335); the services before it are down, nothing after it ran"));

        let mut side = stop(12, "comp-a", "exit 4");
        side.extend(stop(12, "comp-b", "true"));
        let (checks, ok) = run_teardown_steps(t.path(), s, "zagros", "RESUME", &[side]).unwrap();
        assert!(!ok);
        let log = format!("{s}/teardown-zagros-12-comp-a.log");
        assert_eq!(detail(&checks, "failed"), Some(format!("teardown of comp-a FAILED — exit 4 (GB-335; log: {log}); the other stops beside it ran to their end, no later stop ran")));
        assert_eq!(
            detail(&checks, "outcome").as_deref(),
            Some("0 stop(s) took a component down; 1 ran and reported nothing of the host")
        );
    }

    /// A dry full teardown lists the steps that block it, the refused ones
    /// among them and never a step it keeps on purpose, and refuses nothing.
    #[test]
    fn a_dry_full_teardown_lists_what_blocks_it_and_refuses_nothing() {
        let o = Options {
            ack: "",
            env: "zagros_dev",
            site: "zagros-dev",
            profile: None,
            from: 1,
            to: 14,
            skip_obs: false,
            obs_only: false,
            dry_run: true,
            parallel: false,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        };
        let r = teardown(&repo_root(), &o, false).unwrap();
        let verdict = r
            .checks
            .iter()
            .find(|c| c.detail.starts_with("=== Teardown verdict: refused:"))
            .expect("the verdict");
        assert!(verdict.detail.contains("(refused)"), "{}", verdict.detail);
        assert!(
            !verdict.detail.contains("(keep)"),
            "a step kept on purpose does not block: {}",
            verdict.detail
        );
        assert!(
            !r.checks.iter().any(|c| c.name == "refused"),
            "a dry run refuses nothing"
        );
        assert!(r.ok && r.exit == EXIT_OK);
    }
}
