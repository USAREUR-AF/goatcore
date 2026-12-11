//! The run graph: loading the DAG, its events and drawing it.

use super::*;

/// One step of the stand-up's graph (ops/goatbuilder/standup-dag.yaml), the
/// file goat-standup.sh reads too. A run reads phase 12's wave steps only.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct DagStep {
    pub(super) id: String,
    #[serde(default)]
    pub(super) phase: u32,
    pub(super) label: String,
    #[serde(default)]
    pub(super) needs: Vec<String>,
    #[serde(default)]
    pub(super) leg: Option<String>,
    #[serde(default)]
    pub(super) serial: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct DagFile {
    #[serde(default)]
    pub(super) steps: Vec<DagStep>,
    /// Each phase's name, as the drawing's main stages print it.
    #[serde(default)]
    phases: BTreeMap<u32, String>,
}

/// Phase 12's wave steps (not a leg, not pinned serial), as standup-dag.py
/// --shell gives goat-standup.sh.
pub(super) fn load_dag(repo: &Path) -> Vec<DagStep> {
    std::fs::read_to_string(repo.join("ops/goatbuilder/standup-dag.yaml"))
        .ok()
        .and_then(|t| serde_yaml::from_str::<DagFile>(&t).ok())
        .map(|d| {
            d.steps
                .into_iter()
                .filter(|x| x.phase == 12 && x.leg.is_none() && x.serial.is_none())
                .collect()
        })
        .unwrap_or_default()
}

/// Every step of the stand-up's graph file, the legs included.
pub(super) fn load_graph(repo: &Path) -> Vec<DagStep> {
    std::fs::read_to_string(repo.join("ops/goatbuilder/standup-dag.yaml"))
        .ok()
        .and_then(|t| serde_yaml::from_str::<DagFile>(&t).ok())
        .map(|d| d.steps)
        .unwrap_or_default()
}

/// A label without the tags a plan puts before it ("[internet] ", "[obs] ").
pub(super) fn untagged(label: &str) -> &str {
    let mut l = label;
    while l.starts_with('[') {
        match l.split_once("] ") {
            Some((_, rest)) => l = rest,
            None => break,
        }
    }
    l
}

/// The graph file's node for a step of phase `n`: the phase's node whose label
/// starts the step's, or is found anywhere in it when it starts with "*" (as
/// standup_graph_covers_every_step.rs matches them).
pub(super) fn graph_node<'d>(dag: &'d [DagStep], n: u32, label: &str) -> Option<&'d DagStep> {
    let l = untagged(label);
    dag.iter().find(|d| {
        d.leg.is_none()
            && d.phase == n
            && match d.label.strip_prefix('*') {
                Some(rest) => l.contains(rest),
                None => l.starts_with(d.label.as_str()),
            }
    })
}

/// The run's graph as the `--progress json` `graph` event's fields
/// (goatbuilder-run-graph.md, "The drawing at the start of a run"): every step
/// of the run as a node with the graph file's id, and the order the run keeps
/// as edges. Maximum speed runs phase 12's waves by their needs, and each leg
/// from the step before it to the step it joins before; sequential is one chain.
pub(super) fn graph_event(events: &[Event], dag: &[DagStep], o: &Options) -> serde_json::Value {
    let mode = if o.parallel {
        "max-speed"
    } else {
        "sequential"
    };
    let leg_name = |leg: &str| format!("obs-{leg}");
    let joins: Vec<(String, u32)> = events
        .iter()
        .filter_map(|e| match e {
            Event::LegJoin { leg, at } => Some((leg_name(leg), *at)),
            Event::PullJoin { at } => Some(("pull".to_string(), *at)),
            Event::RenewalJoin { at } => Some(("renewal".to_string(), *at)),
            _ => None,
        })
        .collect();
    let mut nodes: Vec<serde_json::Value> = Vec::new();
    let mut edges: Vec<(String, String)> = Vec::new();
    // What the next step waits for; the legs still running and where each joins;
    // the phase-12 steps running in waves, with their needs.
    let mut ready: Vec<String> = Vec::new();
    let mut open: Vec<(String, u32)> = Vec::new();
    let mut segment: Vec<(String, Vec<String>)> = Vec::new();
    let mut entry: Vec<String> = Vec::new();
    let mut last_phase = 0;
    let sinks = |segment: &[(String, Vec<String>)]| -> Vec<String> {
        segment
            .iter()
            .filter(|(id, _)| !segment.iter().any(|(_, needs)| needs.contains(id)))
            .map(|(id, _)| id.clone())
            .collect()
    };
    for e in events {
        let (leg, label) = match e {
            Event::LegStart { leg, label, .. } => (leg_name(leg), label),
            Event::PullStart { label, .. } => ("pull".to_string(), label),
            Event::RenewalStart { label, .. } => ("renewal".to_string(), label),
            Event::Phase(ph) if in_range(ph.n, o) => {
                let d = graph_node(dag, ph.n, &ph.label);
                let id = d
                    .map(|d| d.id.clone())
                    .unwrap_or_else(|| format!("{}:{}", ph.n, untagged(&ph.label)));
                nodes.push(serde_json::json!({"id": id, "phase": ph.n, "label": ph.label, "leg": null, "serial": d.and_then(|d| d.serial.clone())}));
                last_phase = ph.n;
                let joined: Vec<String> = open
                    .iter()
                    .filter(|(_, at)| *at <= ph.n)
                    .map(|(id, _)| id.clone())
                    .collect();
                open.retain(|(_, at)| *at > ph.n);
                let wave = o.parallel && d.is_some_and(|d| d.phase == 12 && d.serial.is_none());
                if wave {
                    if segment.is_empty() {
                        entry = ready.iter().chain(&joined).cloned().collect();
                    } else {
                        entry.extend(joined);
                    }
                    let needs: Vec<String> = d.map(|d| d.needs.clone()).unwrap_or_default();
                    let inside: Vec<&String> = needs
                        .iter()
                        .filter(|n| segment.iter().any(|(id, _)| id == *n))
                        .collect();
                    if inside.is_empty() {
                        edges.extend(entry.iter().map(|f| (f.clone(), id.clone())));
                    } else {
                        edges.extend(inside.into_iter().map(|f| (f.clone(), id.clone())));
                    }
                    segment.push((id, needs));
                } else {
                    if !segment.is_empty() {
                        ready = sinks(&segment);
                        segment.clear();
                    }
                    edges.extend(ready.iter().chain(&joined).map(|f| (f.clone(), id.clone())));
                    ready = vec![id];
                }
                continue;
            }
            _ => continue,
        };
        if !segment.is_empty() {
            ready = sinks(&segment);
            segment.clear();
        }
        let d = dag.iter().find(|d| d.leg.as_deref() == Some(leg.as_str()));
        let id = d.map(|d| d.id.clone()).unwrap_or_else(|| leg.clone());
        nodes.push(serde_json::json!({"id": id, "phase": d.map(|d| d.phase).unwrap_or(last_phase), "label": label, "leg": leg, "serial": d.and_then(|d| d.serial.clone())}));
        edges.extend(ready.iter().map(|f| (f.clone(), id.clone())));
        if o.parallel {
            if let Some((_, at)) = joins.iter().find(|(name, _)| *name == leg) {
                open.push((id, *at));
            }
        } else {
            ready = vec![id];
        }
    }
    serde_json::json!({"mode": mode, "nodes": nodes, "edges": edges.into_iter().map(|(a, b)| [a, b]).collect::<Vec<_>>()})
}

/// The graph step a phase-12 label belongs to: matched by the start of the label
/// after any "[internet] ", "[lan] " or "[joiner] " tag, as dag_index does.
pub(super) fn dag_lookup<'d>(dag: &'d [DagStep], label: &str) -> Option<&'d DagStep> {
    let mut l = label;
    for tag in ["[internet] ", "[lan] ", "[joiner] "] {
        l = l.strip_prefix(tag).unwrap_or(l);
    }
    dag.iter().find(|d| l.starts_with(d.label.as_str()))
}

/// The images standup-image-pull.sh says it fetched over the network ("pulled
/// <image>" lines, each once): with a site bundle, the ones the bundle lacked.
pub(crate) fn fetched_images(log: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in log.lines() {
        let l = l
            .trim()
            .trim_start_matches('"')
            .trim_end_matches(['"', ',']);
        if let Some(img) = l.strip_prefix("pulled ") {
            if !img.is_empty() && !out.iter().any(|x| x == img) {
                out.push(img.to_string());
            }
        }
    }
    out
}

/// Sequential mode: each leg and the image pull joined where it starts, so
/// nothing runs beside the step that follows (docs/design/goatbuilder-run-graph.md).
pub(super) fn sequential(events: Vec<Event>) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::new();
    let mut joins: Vec<Event> = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                Event::LegJoin { .. } | Event::PullJoin { .. } | Event::RenewalJoin { .. }
            )
        })
        .cloned()
        .collect();
    for e in events {
        match &e {
            Event::LegJoin { .. } | Event::PullJoin { .. } | Event::RenewalJoin { .. } => continue,
            Event::LegStart { leg, .. } => {
                let leg = *leg;
                out.push(e);
                if let Some(i) = joins
                    .iter()
                    .position(|j| matches!(j, Event::LegJoin { leg: l, .. } if *l == leg))
                {
                    out.push(joins.remove(i));
                }
            }
            Event::PullStart { .. } => {
                out.push(e);
                if let Some(i) = joins
                    .iter()
                    .position(|j| matches!(j, Event::PullJoin { .. }))
                {
                    out.push(joins.remove(i));
                }
            }
            Event::RenewalStart { .. } => {
                out.push(e);
                if let Some(i) = joins
                    .iter()
                    .position(|j| matches!(j, Event::RenewalJoin { .. }))
                {
                    out.push(joins.remove(i));
                }
            }
            _ => out.push(e),
        }
    }
    out
}

/// Each phase's name in the drawing, from the graph file's `phases:` map.
pub(super) fn phase_names(repo: &Path) -> BTreeMap<u32, String> {
    std::fs::read_to_string(repo.join("ops/goatbuilder/standup-dag.yaml"))
        .ok()
        .and_then(|t| serde_yaml::from_str::<DagFile>(&t).ok())
        .map(|d| d.phases)
        .unwrap_or_default()
}

/// A phase as the drawing names it: the graph file's name for it, else its
/// first step's label up to its detail (rungraph::short_name).
pub(super) fn phase_name(names: &BTreeMap<u32, String>, n: u32, first_label: &str) -> String {
    names
        .get(&n)
        .cloned()
        .unwrap_or_else(|| crate::rungraph::short_name(first_label))
}

/// The run's graph, drawn before its first step (docs/design/goatbuilder-run-graph.md,
/// "The drawing at the start of a run"): the phases down a spine, each leg in
/// its own lane from the step it starts after to the phase it joins before,
/// and in the detailed view every step under its phase, phase 12's waves each
/// a row of nodes side by side. Sequential draws the same spine with each leg
/// a node on it where it runs.
pub(super) fn draw(
    events: &[Event],
    dag: &[DagStep],
    alone: &[(String, String)],
    names: &BTreeMap<u32, String>,
    o: &Options,
    site: &str,
    cs: crate::rungraph::Charset,
) -> Vec<String> {
    use crate::rungraph::{count, render, Row};
    let mode = if o.parallel {
        "max-speed"
    } else {
        "sequential"
    };
    let view = match o.graph {
        GraphView::Main => "main stages",
        GraphView::Detailed => "detailed",
    };
    let leg_name = |leg: &str| format!("obs-{leg}");
    // The steps in the run's range, in order, and where each leg starts and joins.
    enum Item<'e> {
        Step(&'e Phase),
        Leg(String, &'e str),
        Join(String, u32),
    }
    let mut items: Vec<Item> = Vec::new();
    for e in events {
        match e {
            Event::Phase(ph) if in_range(ph.n, o) => items.push(Item::Step(ph)),
            Event::LegStart { leg, label, .. } => items.push(Item::Leg(leg_name(leg), label)),
            Event::PullStart { label, .. } => items.push(Item::Leg("pull".into(), label)),
            Event::LegJoin { leg, at } => items.push(Item::Join(leg_name(leg), *at)),
            Event::PullJoin { at } => items.push(Item::Join("pull".into(), *at)),
            Event::RenewalStart { label, .. } => items.push(Item::Leg("renewal".into(), label)),
            Event::RenewalJoin { at } => items.push(Item::Join("renewal".into(), *at)),
            _ => {}
        }
    }
    let waved = |ph: &Phase| o.parallel && ph.n == 12 && dag_lookup(dag, &ph.label).is_some();
    // Each phase's line: its number, its name, how many steps it has and how
    // many of them run in waves.
    let head = |n: u32, first: &Phase| -> String {
        let steps: Vec<&Phase> = items
            .iter()
            .filter_map(|it| {
                if let Item::Step(p) = it {
                    Some(*p)
                } else {
                    None
                }
            })
            .filter(|p| p.n == n)
            .collect();
        let w = if o.parallel {
            steps.iter().filter(|p| waved(p)).count()
        } else {
            0
        };
        format!(
            "{n:>2}  {}{}",
            phase_name(names, n, &first.label),
            count(steps.len(), w)
        )
    };
    // A leg is named by its own label: up to its detail in the main stages,
    // whole in the detailed view. Where it joins is its own row.
    let leg_text = |name: &str, label: &str| -> String {
        match o.graph {
            GraphView::Main => format!("    {name}: {}", crate::rungraph::short_name(label)),
            GraphView::Detailed => format!("    {name}: {label}"),
        }
    };
    let mut rows: Vec<Row> = Vec::new();
    let leg = |rows: &mut Vec<Row>, name: &str, label: &str| {
        let text = leg_text(name, label);
        rows.push(if o.parallel {
            Row::Fork {
                leg: name.to_string(),
                text,
            }
        } else {
            Row::Node(text)
        });
    };
    let join = |rows: &mut Vec<Row>, name: &str, at: u32| {
        if !o.parallel {
            return;
        }
        // Legs that join before the same phase merge on one row.
        if let Some(Row::Join { legs, text }) = rows.last_mut() {
            if text.ends_with(&format!(" before {at}")) {
                legs.push(name.to_string());
                *text = format!("    {} join before {at}", legs.join(", "));
                return;
            }
        }
        rows.push(Row::Join {
            legs: vec![name.to_string()],
            text: format!("    {name} joins before {at}"),
        });
    };
    let mut last_phase: Option<u32> = None;
    match o.graph {
        GraphView::Main => {
            for it in &items {
                match it {
                    Item::Step(ph) if last_phase != Some(ph.n) => {
                        last_phase = Some(ph.n);
                        rows.push(Row::Node(head(ph.n, ph)));
                    }
                    Item::Step(_) => {}
                    Item::Leg(name, label) => leg(&mut rows, name, label),
                    Item::Join(name, at) => join(&mut rows, name, *at),
                }
            }
        }
        GraphView::Detailed => {
            let say_alone = |label: &str, rows: &mut Vec<Row>| {
                let mut l = label;
                for tag in ["[internet] ", "[lan] ", "[joiner] "] {
                    l = l.strip_prefix(tag).unwrap_or(l);
                }
                if let Some((_, why)) = alone.iter().find(|(a, _)| l.starts_with(a.as_str())) {
                    rows.push(Row::Note(format!("      alone: {why}")));
                }
            };
            // Phase 12's steps that run in waves, until a step that does not.
            let mut segment: Vec<&Phase> = Vec::new();
            let flush = |segment: &mut Vec<&Phase>, rows: &mut Vec<Row>| {
                if segment.is_empty() {
                    return;
                }
                let q: Vec<(String, Vec<String>)> = segment
                    .iter()
                    .map(|p| {
                        let d = dag_lookup(dag, &p.label).expect("a queued step is in the graph");
                        (d.id.clone(), d.needs.clone())
                    })
                    .collect();
                let w = waves(&q);
                let max = w.iter().copied().max().unwrap_or(0);
                for wave in 1..=max {
                    let ids: Vec<String> = q
                        .iter()
                        .zip(&w)
                        .filter(|(_, x)| **x == wave)
                        .map(|(s, _)| s.0.clone())
                        .collect();
                    rows.push(Row::Wave {
                        head: format!("    wave {wave} of {max}:"),
                        steps: ids.iter().map(|id| format!("      {id}")).collect(),
                    });
                }
                segment.clear();
            };
            for it in &items {
                if let Item::Step(ph) = it {
                    if last_phase != Some(ph.n) {
                        flush(&mut segment, &mut rows);
                        last_phase = Some(ph.n);
                        rows.push(Row::Head(head(ph.n, ph)));
                    }
                }
                match it {
                    Item::Step(ph) if waved(ph) => segment.push(*ph),
                    Item::Step(ph) => {
                        flush(&mut segment, &mut rows);
                        rows.push(Row::Node(format!("    {}", ph.label)));
                        say_alone(&ph.label, &mut rows);
                    }
                    Item::Leg(name, label) => {
                        flush(&mut segment, &mut rows);
                        leg(&mut rows, name, label);
                    }
                    Item::Join(name, at) => {
                        flush(&mut segment, &mut rows);
                        join(&mut rows, name, *at);
                    }
                }
            }
            flush(&mut segment, &mut rows);
        }
    }
    render(
        &format!("graph: standup {site}, mode {mode}, {view}"),
        &rows,
        cs,
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// With a bundle, the images the pre-pull still fetched are named, each once.
    #[test]
    fn the_images_a_bundle_lacked_are_read_from_the_pull_log() {
        let log = "standup-image-pull: 3 of 3\n  \"pulled ghcr.io/x/a@sha256:1\",\npulled ghcr.io/x/b@sha256:2\npulled ghcr.io/x/a@sha256:1\nok\n";
        assert_eq!(
            fetched_images(log),
            ["ghcr.io/x/a@sha256:1", "ghcr.io/x/b@sha256:2"]
        );
        assert!(fetched_images("nothing pulled here\n").is_empty());
    }

    fn graph_events() -> Vec<Event> {
        let ph = |n: u32, label: &str| {
            Event::Phase(Phase {
                n,
                kind: "A",
                label: label.into(),
                cmd: "true".into(),
                stop_after: false,
            })
        };
        vec![
            ph(1, "config preflight (fail-closed)"),
            ph(2, "host baseline + LUKS (this site's nodes only)"),
            Event::LegStart { leg: "host", label: "observability host: baseline + LUKS, then utility (Forgejo)".into(), cmd: "true".into(), log: "/s/h.log".into() },
            Event::PullStart { label: "every pinned image for z_hosts".into(), cmd: "true".into(), log: "/s/p.log".into() },
            ph(3, "generate per-instance secrets"),
            Event::PullJoin { at: 5 },
            ph(5, "mgmt-stack (site-bootstrap up to the account seed)"),
            ph(12, "declared NetBird ACL: groups, then policies, then enforce (one play run)"),
            ph(12, "the live NetBird account holds only the declared ACL for z, and no All-group rule"),
            ph(12, "mint the NetBird service identities this goatnet needs (creates only what is missing)"),
            Event::LegJoin { leg: "host", at: 12 },
            ph(13, "acceptance suite (values derived from config)"),
        ]
    }

    /// The drawing's order is the run's: a phase-12 step the run does not queue
    /// (the serial gate inputs-after) comes before the queued steps of its block,
    /// which run as waves when the block ends; sequential keeps the plan's order.
    #[test]
    fn the_drawing_takes_the_order_a_parallel_run_executes() {
        let dag = load_dag(&repo_root());
        let ph = |n: u32, label: &str| {
            Event::Phase(Phase {
                n,
                kind: "A",
                label: label.into(),
                cmd: "true".into(),
                stop_after: false,
            })
        };
        let gate = "every input the phases after the manual step will reach is set";
        let acl = "declared NetBird ACL: groups, then policies, then enforce (one play run)";
        let mint =
            "mint the NetBird service identities this goatnet needs (creates only what is missing)";
        assert!(
            dag_lookup(&dag, gate).is_none()
                && dag_lookup(&dag, acl).is_some()
                && dag_lookup(&dag, mint).is_some()
        );
        let events = vec![
            ph(11, "x"),
            ph(12, acl),
            ph(12, gate),
            ph(12, mint),
            Event::LegJoin {
                leg: "host",
                at: 13,
            },
            ph(13, "y"),
        ];
        let order = |parallel: bool| -> Vec<String> {
            let o = Options {
                ack: "",
                env: "e",
                site: "z",
                profile: None,
                from: 1,
                to: 14,
                skip_obs: false,
                obs_only: false,
                dry_run: true,
                parallel,
                graph: GraphView::Detailed,
                bundle: None,
                check: false,
            };
            run_order(&events, &dag, &o)
                .iter()
                .map(|e| match e {
                    Event::Phase(p) => p.label.split(' ').next().unwrap_or("").to_string(),
                    _ => "join".into(),
                })
                .collect()
        };
        assert_eq!(order(true), ["x", "every", "declared", "mint", "join", "y"]);
        assert_eq!(
            order(false),
            ["x", "declared", "every", "mint", "join", "y"]
        );
    }

    /// Sequential mode joins each leg and the image pull where it starts.
    #[test]
    fn sequential_joins_each_leg_and_the_pull_where_it_starts() {
        let kinds: Vec<String> = sequential(graph_events())
            .iter()
            .map(|e| match e {
                Event::Phase(p) => p.n.to_string(),
                Event::LegStart { leg, .. } => format!("start-{leg}"),
                Event::LegJoin { leg, .. } => format!("join-{leg}"),
                Event::PullStart { .. } => "start-pull".into(),
                Event::PullJoin { .. } => "join-pull".into(),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "1",
                "2",
                "start-host",
                "join-host",
                "start-pull",
                "join-pull",
                "3",
                "5",
                "12",
                "12",
                "12",
                "13"
            ]
        );
    }

    /// The drawing, byte for byte, in both modes and both views and in both
    /// charsets, against the golden files tests/test_standup_dag_draw.py holds
    /// the scripts avenue's port to (crates/goatbuilder/tests/fixtures/run-graph/small-*).
    /// Every line fits the page; the ASCII drawing is ASCII. Regenerate after an
    /// intended change: GOATBUILDER_GOLDEN=overwrite cargo test -p goatbuilder the_drawing.
    #[test]
    fn the_drawing_in_each_mode_and_view() {
        use crate::rungraph::{Charset, WIDTH};
        let dag = load_dag(&repo_root());
        let alone = alone_steps(&repo_root());
        let names = phase_names(&repo_root());
        let o = |parallel: bool, graph: GraphView| Options {
            ack: "",
            env: "e",
            site: "z",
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
        };
        // Inside the crate, not through repo_root(): a mutation run copies crates/ alone.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/run-graph");
        for (mode, parallel) in [("max-speed", true), ("sequential", false)] {
            let events = if parallel {
                graph_events()
            } else {
                sequential(graph_events())
            };
            for (view, graph) in [("main", GraphView::Main), ("detailed", GraphView::Detailed)] {
                for (suffix, cs) in [("", Charset::Unicode), ("-ascii", Charset::Ascii)] {
                    let drawn = draw(&events, &dag, &alone, &names, &o(parallel, graph), "z", cs)
                        .join("\n")
                        + "\n";
                    let file = dir.join(format!("small-{mode}-{view}{suffix}.txt"));
                    if std::env::var("GOATBUILDER_GOLDEN").as_deref() == Ok("overwrite") {
                        std::fs::write(&file, &drawn).unwrap();
                    }
                    let want = std::fs::read_to_string(&file)
                        .unwrap_or_else(|e| panic!("{}: {e}", file.display()));
                    assert_eq!(drawn, want, "{}", file.display());
                    for l in drawn.lines() {
                        assert!(l.chars().count() <= WIDTH, "{}: {l}", file.display());
                        assert!(
                            cs != Charset::Ascii || l.is_ascii(),
                            "{}: {l}",
                            file.display()
                        );
                    }
                }
            }
        }
        // Both modes' main stages draw the same phase nodes in the same order,
        // and the same legs: sequential on the spine, maximum speed in lanes.
        let nodes = |parallel: bool| -> (Vec<String>, Vec<String>) {
            let events = if parallel {
                graph_events()
            } else {
                sequential(graph_events())
            };
            let drawn = draw(
                &events,
                &dag,
                &alone,
                &names,
                &o(parallel, GraphView::Main),
                "z",
                Charset::Ascii,
            );
            let text: Vec<&str> = drawn
                .iter()
                .skip(1)
                .filter(|l| l.contains('*'))
                .map(|l| l.trim_start_matches(['*', '|', '-', ' ', '+']))
                .collect();
            let phases = text
                .iter()
                .filter_map(|t| {
                    t.split_whitespace()
                        .next()
                        .filter(|w| w.parse::<u32>().is_ok())
                })
                .map(String::from)
                .collect();
            let legs = text
                .iter()
                .filter_map(|t| t.split_once(':').map(|(l, _)| l.to_string()))
                .collect();
            (phases, legs)
        };
        assert_eq!(nodes(true), nodes(false));
        assert_eq!(nodes(true).1, ["obs-host", "pull"]);
    }

    /// Under `--progress json` the graph is one event (goatbuilder-run-graph.md,
    /// "The drawing at the start of a run"): the run's steps as nodes, with the
    /// graph file's ids, and the order the run keeps as edges. Maximum speed runs
    /// phase 12's waves by their needs and the legs from where they start to
    /// where they join; sequential is one chain.
    #[test]
    fn the_graph_event_holds_the_runs_nodes_and_edges() {
        let dag = load_graph(&repo_root());
        let o = |parallel: bool| Options {
            ack: "",
            env: "e",
            site: "z",
            profile: None,
            from: 1,
            to: 14,
            skip_obs: false,
            obs_only: false,
            dry_run: true,
            parallel,
            graph: GraphView::Main,
            bundle: None,
            check: false,
        };
        let ids = |g: &serde_json::Value| {
            g["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n["id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let edges = |g: &serde_json::Value| {
            g["edges"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| format!("{}>{}", e[0].as_str().unwrap(), e[1].as_str().unwrap()))
                .collect::<Vec<_>>()
        };

        let max = graph_event(&graph_events(), &dag, &o(true));
        assert_eq!(max["mode"], "max-speed");
        assert_eq!(
            ids(&max),
            [
                "config-preflight",
                "host-baseline",
                "obs-host-leg",
                "image-pull",
                "secrets",
                "mgmt-stack",
                "acl",
                "acl-gate",
                "si-mint",
                "acceptance"
            ]
        );
        let leg = &max["nodes"][2];
        assert_eq!(
            (
                leg["phase"].as_u64(),
                leg["leg"].as_str(),
                leg["serial"].is_null()
            ),
            (Some(2), Some("obs-host"), true),
            "{leg}"
        );
        assert_eq!(
            max["nodes"][6]["label"],
            "declared NetBird ACL: groups, then policies, then enforce (one play run)"
        );
        assert!(max["nodes"][6]["leg"].is_null(), "{}", max["nodes"][6]);
        assert_eq!(
            edges(&max),
            [
                "config-preflight>host-baseline",
                "host-baseline>obs-host-leg",
                "host-baseline>image-pull",
                "host-baseline>secrets",
                "secrets>mgmt-stack",
                "image-pull>mgmt-stack",
                "mgmt-stack>acl",
                "obs-host-leg>acl",
                "acl>acl-gate",
                "acl>si-mint",
                "acl-gate>acceptance",
                "si-mint>acceptance",
            ]
        );

        let seq = graph_event(&sequential(graph_events()), &dag, &o(false));
        assert_eq!(seq["mode"], "sequential");
        assert_eq!(ids(&seq), ids(&max), "the same steps in both modes");
        assert_eq!(
            edges(&seq),
            [
                "config-preflight>host-baseline",
                "host-baseline>obs-host-leg",
                "obs-host-leg>image-pull",
                "image-pull>secrets",
                "secrets>mgmt-stack",
                "mgmt-stack>acl",
                "acl>acl-gate",
                "acl-gate>si-mint",
                "si-mint>acceptance",
            ]
        );
    }

    #[test]
    fn dag_is_read_and_matches_labels_past_their_profile_tag() {
        let dag = load_dag(&repo_root());
        assert_eq!(dag.len(), 18);
        assert_eq!(
            dag_lookup(
                &dag,
                "declared NetBird ACL: groups, then policies, then enforce (one play run)"
            )
            .unwrap()
            .id,
            "acl"
        );
        assert_eq!(
            dag_lookup(&dag, "portal (registry, certificate minting, grant rows)")
                .unwrap()
                .id,
            "portal"
        );
        assert_eq!(
            dag_lookup(
                &dag,
                "[internet] mesh CoreDNS (only if this site has a mesh zone)"
            )
            .unwrap()
            .id,
            "mesh-dns"
        );
        assert!(dag_lookup(
            &dag,
            "mint the pubsub-state mirror bot on the obs host's Forgejo"
        )
        .is_none());
        assert_eq!(dag_lookup(&dag, "id-admin console (single-homed admin surface; opt-in via id_admin_console_enabled)").unwrap().id, "id-console");
        assert_eq!(
            dag_lookup(&dag, "isitup status page (opt-in via isitup_enabled)")
                .unwrap()
                .id,
            "isitup"
        );
    }

    /// In island mode (inter_site_spock_topology: explicit) a joiner's own
    /// wiring asserts the reverse subscription of every peer it names, so each
    /// of those peers gets the mirror before it, not the founder alone.
    #[test]
    fn in_island_mode_every_peer_the_joiner_names_gets_the_mirror() {
        let o = dry_run_options(1, 14);
        let mut j = test_site(true);
        j.spock_peers = vec!["gamma-c".into()];
        let lines = phase_lines(&j, &o);
        let founder = lines
            .iter()
            .position(|l| l.0 == 6 && l.1.starts_with("[joiner] founder-side mirror"))
            .expect("the founder's mirror");
        let peer = lines
            .iter()
            .position(|l| l.0 == 6 && l.1.starts_with("[joiner] peer-side mirror"))
            .expect("the other peer's mirror");
        let again = lines
            .iter()
            .position(|l| l.1.starts_with("[joiner] the joiner's Spock wiring again"))
            .unwrap();
        assert!(
            founder < peer && peer < again,
            "both mirrors come before the joiner's wiring asserts them"
        );
        assert!(lines[founder].2.contains("spock-mesh-wire.yml --limit alpha_hosts -e '{\"inter_site_spock_peers\":[\"zagros\"]"), "{}", lines[founder].2);
        assert!(lines[peer].1.contains("gamma_c_hosts"), "{}", lines[peer].1);
        // A peer besides the founder that does not answer ends its mirror as
        // owed; the founder's mirror must run.
        assert!(lines[peer].2.contains("spock-mesh-wire.yml --limit gamma_c_hosts -e '{\"inter_site_spock_peers\":[\"zagros\"],\"ory_spock_reconcile_history\":false,\"spock_peer_owed_if_down\":true}'"), "{}", lines[peer].2);
        assert!(
            !lines[founder].2.contains("spock_peer_owed_if_down"),
            "{}",
            lines[founder].2
        );
        // Then drift-watch at the founder, the peer and the joiner, each with no
        // peer override, so each reads every peer site its own group_vars wire;
        // only the peer's may end as owed.
        let drift: Vec<&(u32, String, String)> = lines
            .iter()
            .filter(|l| l.2.contains("spock-drift-watch.yml"))
            .collect();
        assert_eq!(
            drift
                .iter()
                .map(|l| l.2.split("spock-drift-watch.yml ").nth(1).unwrap())
                .collect::<Vec<_>>(),
            vec![
                "--limit alpha_hosts",
                "--limit gamma_c_hosts -e spock_peer_owed_if_down=true",
                "--limit zagros_hosts"
            ]
        );
        assert!(drift
            .iter()
            .all(|l| l.0 == 6 && !l.2.contains("inter_site_spock_peers")));
        assert!(
            lines
                .iter()
                .position(|l| l.2.contains("spock-drift-watch.yml"))
                .unwrap()
                > again
        );
        // Each mirror is its own node of the graph.
        let dag = load_graph(&repo_root());
        assert_eq!(
            graph_node(&dag, 6, &lines[peer].1).map(|d| d.id.as_str()),
            Some("peer-mirror")
        );
        assert_eq!(
            graph_node(&dag, 6, &lines[founder].1).map(|d| d.id.as_str()),
            Some("founder-mirror")
        );
    }

    /// After the declared ACL, phase 12 puts the site's own hosts' peers in its
    /// INFRA group (join-node phase 10 mints a node's key with the founder
    /// peer's groups), enrolling a LAN site's hosts first, since a LAN site has
    /// no phase 8. Both wait on mesh_enrollment_url. A joiner runs neither.
    #[test]
    fn phase_12_puts_the_founders_own_peers_in_infra_after_the_acl() {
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
        let tree = tempfile::tempdir().unwrap();
        let sh = std::fs::read_to_string(repo_root().join("ops/scripts/goat-standup.sh")).unwrap();
        let lines = |repo: &Path, s: &Site| -> Vec<(u32, String, String)> {
            plan(repo, s, &o, "RESUME")
                .into_iter()
                .filter_map(|e| match e {
                    Event::Phase(p) => Some((p.n, p.label, p.cmd)),
                    _ => None,
                })
                .collect()
        };
        let at = |l: &Vec<(u32, String, String)>, needle: &str| {
            l.iter().position(|x| x.2.contains(needle))
        };
        // Undeclared: neither step, as on a goatlite.
        let none = lines(tree.path(), &test_site(false));
        assert!(
            at(&none, "netbird-infra-peers.yml").is_none()
                && !none
                    .iter()
                    .any(|l| l.0 == 12 && l.2.contains("mesh-enroll-host.yml"))
        );
        let gv = tree.path().join("ops/ansible/group_vars/zagros_hosts");
        std::fs::create_dir_all(&gv).unwrap();
        std::fs::write(
            gv.join("enrol.yml"),
            "mesh_enrollment_url: \"https://netbird.zagros.example.org:443\"\n",
        )
        .unwrap();
        let lan = lines(tree.path(), &test_site(false));
        let (acl, enrol, infra) = (
            at(&lan, "netbird-acl-bootstrap.yml").unwrap(),
            at(&lan, "mesh-enroll-host.yml").unwrap(),
            at(&lan, "netbird-infra-peers.yml").unwrap(),
        );
        assert!(acl < enrol && enrol < infra, "ACL, then enrol, then INFRA");
        assert_eq!((lan[enrol].0, lan[infra].0), (12, 12));
        assert!(
            lan[enrol].1.starts_with("[lan] enrol the site's own hosts"),
            "{}",
            lan[enrol].1
        );
        assert!(lan[infra].2.contains("netbird-infra-peers.yml -e target_site=zagros -e site_group=zagros_hosts -e netbird_mgmt_url="), "{}", lan[infra].2);
        assert!(
            !lan[infra].2.contains("--connection local"),
            "each host is read over its own transport: {}",
            lan[infra].2
        );
        assert!(
            lan[infra]
                .2
                .contains("&& PRE -i localhost, INV netbird-infra-peers.yml"),
            "through the ansible prefix, as every host play: {}",
            lan[infra].2
        );
        let row = sh
            .lines()
            .find(|l| l.contains("netbird-infra-peers.yml -e"))
            .unwrap();
        assert!(
            !row.contains("--connection local") && row.contains("$ANSIBLE_PRE -i localhost,"),
            "{row}"
        );
        let mut inet = test_site(false);
        inet.profile = "internet".into();
        let net = lines(tree.path(), &inet);
        assert!(at(&net, "netbird-infra-peers.yml").is_some());
        assert!(
            !net.iter()
                .any(|l| l.0 == 12 && l.2.contains("mesh-enroll-host.yml")),
            "an internet site enrols in phase 8"
        );
        let joiner = lines(tree.path(), &test_site(true));
        assert!(
            at(&joiner, "netbird-infra-peers.yml").is_none()
                && !joiner
                    .iter()
                    .any(|l| l.0 == 12 && l.2.contains("mesh-enroll-host.yml"))
        );
        assert!(
            sh.contains("netbird-infra-peers.yml -e target_site=$SITE -e site_group=$GROUP"),
            "the script runs the same row"
        );
        let dag = load_dag(&repo_root());
        assert_eq!(dag_lookup(&dag, &lan[infra].1).unwrap().id, "infra-peers");
        assert_eq!(dag_lookup(&dag, &lan[enrol].1).unwrap().id, "founder-enrol");
    }

    const RENEWAL_ACL: &str =
        "declared NetBird ACL: groups, then policies, then enforce (one play run)";
    const RENEWAL_BOT: &str = "mint the pubsub-state mirror bot on the obs host's Forgejo";

    /// A plan with two observability legs and the relay's renewal proof, each
    /// joining before a different phase.
    fn renewal_events() -> Vec<Event> {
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
            log: format!("/s/{leg}.log"),
        };
        vec![
            ph(1, "config preflight (fail-closed)"),
            ph(2, "host baseline"),
            leg("host", "observability host"),
            ph(5, "mgmt-stack"),
            ph(5, "account seed"),
            ph(7, "relay tier"),
            Event::RenewalStart {
                label: "relay renewal proof".into(),
                cmd: "true".into(),
                log: "/s/r.log".into(),
            },
            leg("stack", "observability stack"),
            ph(12, RENEWAL_ACL),
            ph(12, RENEWAL_BOT),
            Event::LegJoin {
                leg: "host",
                at: 12,
            },
            Event::RenewalJoin { at: 13 },
            ph(13, "acceptance suite"),
            Event::LegJoin {
                leg: "stack",
                at: 14,
            },
            ph(14, "cross-goatnet surfaces"),
        ]
    }

    fn renewal_options(parallel: bool, graph: GraphView) -> Options<'static> {
        Options {
            ack: "",
            env: "e",
            site: "z",
            profile: None,
            from: 2,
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

    /// Sequential mode joins the renewal proof where it starts, as it does the legs.
    #[test]
    fn sequential_joins_the_renewal_proof_where_it_starts() {
        let kinds: Vec<String> = sequential(renewal_events())
            .iter()
            .map(|e| match e {
                Event::Phase(p) => p.n.to_string(),
                Event::LegStart { leg, .. } => format!("start-{leg}"),
                Event::LegJoin { leg, .. } => format!("join-{leg}"),
                Event::RenewalStart { .. } => "start-renewal".into(),
                Event::RenewalJoin { .. } => "join-renewal".into(),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "1",
                "2",
                "start-host",
                "join-host",
                "5",
                "5",
                "7",
                "start-renewal",
                "join-renewal",
                "start-stack",
                "join-stack",
                "12",
                "12",
                "13",
                "14"
            ]
        );
    }

    /// The graph event holds the renewal proof as a node beside the phases
    /// from the step before it to the phase it joins before, and only the
    /// run's range.
    #[test]
    fn the_graph_event_holds_the_renewal_proof_and_only_the_runs_range() {
        let g = graph_event(
            &renewal_events(),
            &[],
            &renewal_options(true, GraphView::Main),
        );
        let ids: Vec<String> = g["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap().to_string())
            .collect();
        let edges: Vec<String> = g["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| format!("{}>{}", e[0].as_str().unwrap(), e[1].as_str().unwrap()))
            .collect();
        let acl = format!("12:{RENEWAL_ACL}");
        let bot = format!("12:{RENEWAL_BOT}");
        assert_eq!(
            ids,
            [
                "2:host baseline",
                "obs-host",
                "5:mgmt-stack",
                "5:account seed",
                "7:relay tier",
                "renewal",
                "obs-stack",
                acl.as_str(),
                bot.as_str(),
                "13:acceptance suite",
                "14:cross-goatnet surfaces"
            ]
        );
        let renewal = &g["nodes"][5];
        assert_eq!(
            (renewal["phase"].as_u64(), renewal["leg"].as_str()),
            (Some(7), Some("renewal")),
            "{renewal}"
        );
        assert_eq!(
            edges,
            [
                "2:host baseline>obs-host".to_string(),
                "2:host baseline>5:mgmt-stack".to_string(),
                "5:mgmt-stack>5:account seed".to_string(),
                "5:account seed>7:relay tier".to_string(),
                "7:relay tier>renewal".to_string(),
                "7:relay tier>obs-stack".to_string(),
                format!("7:relay tier>{acl}"),
                format!("obs-host>{acl}"),
                format!("{acl}>{bot}"),
                format!("{bot}>13:acceptance suite"),
                "renewal>13:acceptance suite".to_string(),
                "13:acceptance suite>14:cross-goatnet surfaces".to_string(),
                "obs-stack>14:cross-goatnet surfaces".to_string(),
            ]
        );
    }
}
