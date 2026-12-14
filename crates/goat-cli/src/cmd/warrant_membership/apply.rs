//! `warrant membership apply`: applying the plan, the report and its metrics.

use super::*;

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

fn nb_client(
    scope: &str,
    mgmt_url: Option<&str>,
    roots_pem: &[u8],
) -> anyhow::Result<NetbirdClient> {
    let scoped = format!("{}_NB_API_TOKEN", scope.to_uppercase().replace('-', "_"));
    let token = std::env::var("GOAT_NB_API_TOKEN")
        .ok()
        .or_else(|| std::env::var(&scoped).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!("NetBird API token not set — export ${scoped} (or $GOAT_NB_API_TOKEN)")
        })?;
    let url = mgmt_url
        .map(str::to_string)
        .or_else(|| std::env::var("GOAT_NB_MGMT_URL").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "NetBird management URL not set — pass --mgmt-url or export $GOAT_NB_MGMT_URL"
            )
        })?;
    NetbirdClient::with_roots(url, token, roots_pem)
        .map_err(|e| anyhow::anyhow!("the goat context's ca-roots.pem: {e}"))
}

/// Taxonomy prefixes longer than ours that start with ours (see [`is_managed`]).
fn longer_prefixes(decl: &Declaration, prefix: &str) -> Vec<String> {
    let mine = format!("{prefix}-");
    decl.scopes()
        .iter()
        .filter_map(|s| decl.model(s).ok().map(|m| m.prefix))
        .filter(|p| p.starts_with(&mine))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

struct Applied {
    ops: usize,
    error: Option<anyhow::Error>,
}

pub(super) fn applicable_rows(plan: &Plan) -> impl Iterator<Item = &Row> {
    plan.rows.iter().filter(|row| row.status == Status::Drift)
}

/// Mirror-first: every add in every group lands and is re-read before any
/// removal is made. A failure stops the run where it is; peers are at worst
/// holding an extra group, never missing one.
async fn apply_plan(nb: &NetbirdClient, plan: &Plan) -> Applied {
    let mut adds: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut removes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for r in applicable_rows(plan) {
        for g in &r.add {
            adds.entry(g.clone()).or_default().insert(r.id.clone());
        }
        for g in &r.remove {
            removes.entry(g.clone()).or_default().insert(r.id.clone());
        }
    }
    let mut ops = 0;
    let res: anyhow::Result<()> = async {
        for (name, ids) in &adds {
            let groups = nb.list_groups().await.map_err(crate::cmd::members::map_nb_err)?;
            let g = groups
                .iter()
                .find(|g| &g.name == name)
                .ok_or_else(|| anyhow::anyhow!("group {name} vanished before the add"))?;
            let mut set: BTreeSet<String> = g.peers.iter().map(|p| p.id.clone()).collect();
            set.extend(ids.iter().cloned());
            nb.update_group_peers(&g.id, &g.name, &set.into_iter().collect::<Vec<_>>())
                .await
                .map_err(crate::cmd::members::map_nb_err)?;
            let verify = nb.list_groups().await.map_err(crate::cmd::members::map_nb_err)?;
            let have: BTreeSet<&str> = verify
                .iter()
                .find(|v| &v.name == name)
                .map(|v| v.peers.iter().map(|p| p.id.as_str()).collect())
                .unwrap_or_default();
            if let Some(missing) = ids.iter().find(|i| !have.contains(i.as_str())) {
                anyhow::bail!("added peer {missing} to {name} but it is not there on re-read — nothing removed");
            }
            ops += ids.len();
        }
        for (name, ids) in &removes {
            let groups = nb.list_groups().await.map_err(crate::cmd::members::map_nb_err)?;
            let Some(g) = groups.iter().find(|g| &g.name == name) else { continue };
            let keep: Vec<String> =
                g.peers.iter().map(|p| p.id.clone()).filter(|id| !ids.contains(id)).collect();
            nb.update_group_peers(&g.id, &g.name, &keep)
                .await
                .map_err(crate::cmd::members::map_nb_err)?;
            ops += ids.len();
        }
        let after = nb.list_groups().await.map_err(crate::cmd::members::map_nb_err)?;
        for (name, ids) in &removes {
            if let Some(g) = after.iter().find(|g| &g.name == name) {
                if let Some(left) = g.peers.iter().find(|p| ids.contains(&p.id)) {
                    anyhow::bail!("removed peer {} from {name} but it is still there on re-read", left.id);
                }
            }
        }
        Ok(())
    }
    .await;
    Applied {
        ops,
        error: res.err(),
    }
}

pub(crate) struct Live {
    peers: Vec<LivePeer>,
    joins: BTreeMap<String, KeyJoin>,
    groups: BTreeMap<String, GroupState>,
}

impl Live {
    fn baselines(&self, decl: &MembershipDecl) -> BTreeMap<String, Baseline> {
        resolve_baselines(&decl.scope, &decl.people, &self.peers, &self.joins)
    }
}

async fn read_live(nb: &NetbirdClient) -> anyhow::Result<Live> {
    use crate::cmd::members::{covered_group_ids, map_nb_err};
    let peers = nb.list_peers().await.map_err(map_nb_err)?;
    let groups = nb.list_groups().await.map_err(map_nb_err)?;
    let policies = nb.list_policies().await.map_err(map_nb_err)?;
    read_live_snapshot(nb, &peers, &groups, &covered_group_ids(&policies)).await
}

pub(crate) async fn read_live_snapshot(
    nb: &NetbirdClient,
    peers: &[panoscope_core::netbird::NbPeer],
    groups: &[panoscope_core::netbird::NbGroup],
    covered: &BTreeSet<String>,
) -> anyhow::Result<Live> {
    use crate::cmd::members::map_nb_err;
    let events = nb.list_events().await.map_err(map_nb_err)?;
    let keys = nb.list_setup_keys().await.map_err(map_nb_err)?;
    Ok(Live {
        peers: peers.iter().map(LivePeer::from).collect(),
        joins: key_joins(&events, &keys, groups),
        groups: groups
            .iter()
            .map(|g| {
                (
                    g.name.clone(),
                    GroupState {
                        covered: covered.contains(&g.id),
                    },
                )
            })
            .collect(),
    })
}

#[derive(Serialize)]
pub(crate) struct MoveMembershipReview {
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub expiry_before: Option<String>,
    pub expiry_after: Option<String>,
}

pub(crate) fn review_membership_move(
    mut decl: MembershipDecl,
    replacement: MembershipEntry,
    live: &Live,
    excluded: &[String],
    from: &str,
    to: &str,
) -> anyhow::Result<MoveMembershipReview> {
    use crate::cmd::members::{
        declaration_move_groups, is_p2p_group, is_privileged_move_group, is_probation_group,
        is_quarantine_group,
    };

    declaration_move_groups(from, to)?;
    let prefix = scope_prefix(&decl.scope);
    anyhow::ensure!(
        is_managed(from, &prefix, excluded) && is_managed(to, &prefix, excluded),
        "both move groups must be managed by the selected warrant scope"
    );
    let peer_id = replacement
        .peer_id
        .clone()
        .ok_or_else(|| anyhow::anyhow!("missing peer binding"))?;
    let expiry_after = replacement.expires.clone();
    if let Some(expiry) = &expiry_after {
        let date = chrono::NaiveDate::parse_from_str(expiry, "%Y-%m-%d")?;
        anyhow::ensure!(
            date >= chrono::Utc::now().date_naive(),
            "the proposed entry has expired"
        );
    }
    let entries = decl.entries.get_or_insert_with(Vec::new);
    let expiry_before = if let Some(current) =
        entries.iter_mut().find(|e| e.peer == replacement.peer)
    {
        anyhow::ensure!(
            !current.declares_quarantine(),
            "security quarantine already has an active declaration; use the hold and release procedure"
        );
        anyhow::ensure!(
            !current
                .exact
                .iter()
                .chain(current.grant.iter())
                .flatten()
                .any(|group| is_probation_group(group)),
            "dormancy already has an active declaration; use the hold and reactivation procedure"
        );
        std::mem::replace(current, replacement).expires
    } else {
        entries.push(replacement);
        None
    };
    let plan = plan_membership(
        &decl,
        &prefix,
        excluded,
        &live.peers,
        &live.baselines(&decl),
        &live.groups,
    )?;
    let row = plan
        .rows
        .into_iter()
        .find(|row| row.id == peer_id)
        .ok_or_else(|| anyhow::anyhow!("the selected peer was not found in the warrant plan"))?;
    anyhow::ensure!(
        matches!(row.status, Status::Match | Status::Drift),
        "warrant cannot apply the selected peer's entry: {}",
        row.note
    );
    let desired = row.desired.as_deref().unwrap_or_default();
    anyhow::ensure!(
        desired.iter().any(|group| group == to) && !desired.iter().any(|group| group == from),
        "the effective warrant plan does not produce the selected move"
    );
    anyhow::ensure!(
        !row.current
            .iter()
            .chain(row.unmanaged.iter())
            .chain(desired)
            .any(|group| is_quarantine_group(group)),
        "security quarantine is present in the live or effective membership; use the hold and release procedure"
    );
    anyhow::ensure!(
        !row.current.iter().chain(row.unmanaged.iter()).chain(desired).any(|group| is_probation_group(group)),
        "dormancy is present in the live or effective membership; use the hold and reactivation procedure"
    );
    anyhow::ensure!(
        !row.add
            .iter()
            .chain(&row.remove)
            .any(|group| is_p2p_group(group)),
        "P2P membership would change; use the graduation and revocation procedure"
    );
    anyhow::ensure!(
        !row.add
            .iter()
            .chain(&row.remove)
            .any(|group| is_privileged_move_group(group)),
        "privileged membership would change; use its dedicated workflow"
    );
    Ok(MoveMembershipReview {
        add: row.add,
        remove: row.remove,
        expiry_before,
        expiry_after,
    })
}

pub(crate) fn membership_excluded_prefixes(
    ctx: &crate::cmd::Ctx,
    scope: &str,
    path: Option<&Path>,
    verb: &str,
) -> anyhow::Result<Vec<String>> {
    let prefix = scope_prefix(scope);
    let tax = crate::cmd::acl::declaration(&ctx.profile, path, verb)?;
    if let Ok(model) = tax.model(scope) {
        anyhow::ensure!(
            model.prefix == prefix,
            "scope `{scope}` has site_prefix `{}` in the taxonomy, not `{prefix}` — this converger derives the managed prefix from the scope name and refuses to guess",
            model.prefix
        );
    }
    Ok(longer_prefixes(&tax, &prefix))
}

pub async fn run_apply(ctx: &crate::cmd::Ctx, a: ApplyArgs) -> anyhow::Result<()> {
    if !a.membership {
        anyhow::bail!("`goat warrant apply` converges membership only today — pass --membership");
    }
    let decl = load_decl(&a.file, &a.scope)?;
    let prefix = scope_prefix(&a.scope);
    let excluded =
        membership_excluded_prefixes(ctx, &a.scope, a.acl_declaration.as_deref(), "warrant apply")?;
    let requested = effective_mode(a.mode, decl.converge)?;
    let pause = read_pause(&a.state_dir, &a.scope, chrono::Utc::now());
    let mode = mode_under_pause(requested, &pause);
    announce_pause(&pause, &a);

    let roots = ctx
        .profile
        .netbird_tls_roots()
        .map_err(|e| anyhow::anyhow!("{}: {e}", ctx.profile.ca_roots_path().display()))?;
    let nb = nb_client(&a.scope, a.mgmt_url.as_deref(), &roots)?;
    let live = read_live(&nb).await?;
    let baselines = live.baselines(&decl);
    let mut plan = plan_membership(
        &decl,
        &prefix,
        &excluded,
        &live.peers,
        &baselines,
        &live.groups,
    )?;
    let quarantine = format!("{prefix}-QUARANTINED");
    let guarded_ids: BTreeSet<String> = plan
        .rows
        .iter()
        .filter(|r| {
            r.desired
                .as_ref()
                .map(|d| r.current.contains(&quarantine) != d.contains(&quarantine))
                .unwrap_or(false)
        })
        .map(|r| r.id.clone())
        .collect();
    let needs_ory = live
        .peers
        .iter()
        .any(|p| guarded_ids.contains(&p.id) && panoscope_core::peername::rest(&p.name).is_some());
    let ory = if needs_ory {
        Some(
            match crate::cmd::admin::native_ory_config_for(Some(&a.scope), &ctx.profile) {
                Some(cfg) => read_ory_privileges(&cfg).await,
                None => Err(anyhow::anyhow!(
                    "no Ory admin configuration for scope `{}`",
                    a.scope
                )),
            },
        )
    } else {
        None
    };
    let ory_view = match ory.as_ref() {
        Some(Ok(index)) => Ok(index),
        _ => Err("the live Ory owner lookup was unavailable or ambiguous"),
    };
    let privilege_blocked = guard_quarantine_plan(
        &mut plan,
        &live.peers,
        &a.scope,
        &prefix,
        &decl.people,
        &baselines,
        ory_view,
    );
    let planned = plan.changes_planned();

    let mut report = Report {
        scope: decl.scope.clone(),
        mode: if mode == Mode::Enforce {
            "enforce"
        } else {
            "report"
        },
        peers_total: plan.peers_total(),
        r#match: plan.matched(),
        drift: plan.drift(),
        blocked: plan.blocked(),
        privileged_quarantine_blocked: privilege_blocked,
        unknown: plan.unknown(),
        missing_peer: plan.missing_peer(),
        baseline_declared: plan.baseline_declared(),
        changes_planned: planned,
        changes_applied: 0,
        drift_after: None,
        paused: match &pause {
            PauseState::Active(p) => Some(p.into()),
            _ => None,
        },
        pause_expired: match &pause {
            PauseState::Expired(p) => Some(p.into()),
            _ => None,
        },
        pause_warning: match &pause {
            PauseState::Malformed(why) => Some(format!(
                "pause file {} {why}; ignored",
                pause_path(&a.state_dir, &a.scope).display()
            )),
            _ => None,
        },
        rows: plan.rows.clone(),
    };

    if mode == Mode::Enforce {
        if let Err(refusal) = check_max_changes(planned, a.max_changes) {
            emit_report(&report, &a, &prefix);
            write_metrics(&a, &report);
            return Err(refusal.into());
        }
    }

    let mut failure: Option<anyhow::Error> = None;
    if mode == Mode::Enforce && planned > 0 {
        let applied = apply_plan(&nb, &plan).await;
        report.changes_applied = applied.ops;
        // Read back: the counts after the run are what the goatnet holds now.
        match read_live(&nb).await.and_then(|l| {
            plan_membership(
                &decl,
                &prefix,
                &excluded,
                &l.peers,
                &l.baselines(&decl),
                &l.groups,
            )
        }) {
            Ok(after) => report.drift_after = Some(after.drift()),
            Err(e) => eprintln!("warning: read-back after enforce failed: {e:#}"),
        }
        if applied.ops > 0 || applied.error.is_some() {
            let actor = crate::cmd::audit::actor_handle(&ctx.profile);
            let summary = format!(
                "warrant membership apply scope={} planned={planned} applied={} blocked={} file={}",
                a.scope,
                applied.ops,
                report.blocked,
                a.file.display()
            );
            let mut act = crate::cmd::audit::OperatorActionV1::new(
                &actor,
                "goat-cli",
                "warrant.membership.apply",
                a.scope.clone(),
                a.scope.clone(),
                if applied.error.is_none() {
                    "ok"
                } else {
                    "failed"
                },
            )
            .with_args_digest(&summary);
            if let Some(e) = &applied.error {
                act = act.with_error(format!("{e:#}"));
            }
            crate::cmd::audit::emit(&ctx.profile, act).await;
        }
        failure = applied.error;
    }

    emit_report(&report, &a, &prefix);
    write_metrics(&a, &report);

    if let Some(e) = failure {
        return Err(e.context(format!(
            "warrant membership enforce on `{}` stopped after {} change(s)",
            a.scope, report.changes_applied
        )));
    }
    if let Some(refusal) = privilege_exit(mode, privilege_blocked) {
        return Err(refusal.into());
    }
    if mode == Mode::Enforce && report.blocked > 0 {
        anyhow::bail!(
            "{} peer(s) blocked by the coverage gate on `{}` — see the rows marked blocked",
            report.blocked,
            a.scope
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct Report {
    scope: String,
    mode: &'static str,
    peers_total: usize,
    r#match: usize,
    drift: usize,
    blocked: usize,
    privileged_quarantine_blocked: usize,
    unknown: usize,
    missing_peer: usize,
    /// Peers whose baseline came from `_baseline.generated.yaml`.
    baseline_declared: usize,
    changes_planned: usize,
    changes_applied: usize,
    /// Drift re-read after an enforce run; absent on a report run.
    #[serde(skip_serializing_if = "Option::is_none")]
    drift_after: Option<usize>,
    /// Present while a `goat warrant pause` is in force; the run is report.
    #[serde(skip_serializing_if = "Option::is_none")]
    paused: Option<PauseView>,
    /// A pause file whose `until` has passed; ignored, not deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pause_expired: Option<PauseView>,
    /// A pause file that could not be used; ignored, the run converges.
    #[serde(skip_serializing_if = "Option::is_none")]
    pause_warning: Option<String>,
    rows: Vec<Row>,
}

/// The mode a run uses once any pause is taken into account.
pub fn mode_under_pause(requested: Mode, pause: &PauseState) -> Mode {
    match pause {
        PauseState::Active(_) => Mode::Report,
        _ => requested,
    }
}

/// Expiry and malformed-file notices go to stderr so they reach the journal
/// on a `--json` run too. The active-pause line is part of the human report
/// (and on stderr under `--json`).
fn announce_pause(pause: &PauseState, a: &ApplyArgs) {
    let path = pause_path(&a.state_dir, &a.scope);
    match pause {
        PauseState::None => {}
        PauseState::Active(p) => {
            if a.json {
                eprintln!("paused until {} by {}: {}", p.until, p.actor, p.reason);
            }
        }
        PauseState::Expired(p) => eprintln!(
            "note: the pause in {} expired at {} (set by {}: {}); ignored — converging normally. \
             `goat warrant resume --scope {}` removes the file.",
            path.display(),
            p.until,
            p.actor,
            p.reason,
            a.scope
        ),
        PauseState::Malformed(why) => eprintln!(
            "warning: pause file {} {why}; ignored — converging normally. A pause that cannot \
             be read does not stop the converger. Fix it with `goat warrant pause` or remove it \
             with `goat warrant resume --scope {}`.",
            path.display(),
            a.scope
        ),
    }
}

fn emit_report(r: &Report, a: &ApplyArgs, prefix: &str) {
    if a.json {
        match serde_json::to_string_pretty(r) {
            Ok(s) => println!("{s}"),
            Err(e) => eprintln!("error: could not render JSON: {e}"),
        }
        return;
    }
    println!(
        "warrant membership — scope {} (managed prefix {prefix}-), mode {}",
        r.scope, r.mode
    );
    if let Some(p) = &r.paused {
        println!("paused until {} by {}: {}", p.until, p.actor, p.reason);
    }
    if let Some(p) = &r.pause_expired {
        println!(
            "pause expired at {} (set by {}: {}); ignored",
            p.until, p.actor, p.reason
        );
    }
    if let Some(w) = &r.pause_warning {
        println!("warning: {w}");
    }
    println!();
    let shown: Vec<&Row> = r
        .rows
        .iter()
        .filter(|x| x.status != Status::Match)
        .collect();
    if shown.is_empty() {
        println!("every peer holds what the declaration says.");
    } else {
        println!(
            "{:<44} {:<12} {:<9} {:<34} REMOVE",
            "PEER", "STATUS", "BASELINE", "ADD"
        );
        for x in shown {
            let word = |v: serde_json::Result<serde_json::Value>| {
                v.ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default()
            };
            let status = word(serde_json::to_value(x.status));
            let base = word(serde_json::to_value(x.baseline_source));
            println!(
                "{:<44} {:<12} {:<9} {:<34} {}",
                x.peer,
                status,
                base,
                if x.add.is_empty() {
                    "-".into()
                } else {
                    x.add.join(",")
                },
                if x.remove.is_empty() {
                    "-".into()
                } else {
                    x.remove.join(",")
                },
            );
            if !x.note.is_empty() {
                println!("{:<44} {}", "", x.note);
            }
        }
    }
    println!(
        "\npeers {}  match {}  drift {} (blocked {})  unknown {}  missing-peer {}  \
         baseline declared {}  changes planned {}  applied {}{}",
        r.peers_total,
        r.r#match,
        r.drift,
        r.blocked,
        r.unknown,
        r.missing_peer,
        r.baseline_declared,
        r.changes_planned,
        r.changes_applied,
        r.drift_after
            .map(|d| format!("  drift after {d}"))
            .unwrap_or_default()
    );
    if r.mode == "report" && r.changes_planned > 0 {
        println!("report mode — nothing changed.");
    }
}

/// The node_exporter textfile body.
fn metrics_body(r: &Report, now_secs: u64) -> String {
    let l = format!(
        "scope=\"{}\"",
        r.scope.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let drift = r.drift_after.unwrap_or(r.drift);
    let rows: [(&str, &str, String); 10] = [
        (
            "peers_total",
            "Peers read from the management API.",
            r.peers_total.to_string(),
        ),
        (
            "match_total",
            "Peers holding exactly their declared managed groups.",
            r.r#match.to_string(),
        ),
        (
            "drift_total",
            "Peers not holding their declared managed groups (after the run, on enforce).",
            drift.to_string(),
        ),
        (
            "unknown_baseline_total",
            "Peers with no baseline (declared or key) and no exact or hold entry; never changed.",
            r.unknown.to_string(),
        ),
        (
            "baseline_declared_total",
            "Peers whose baseline came from the declared per-person baseline, not the minting key.",
            r.baseline_declared.to_string(),
        ),
        (
            "privileged_quarantine_blocked",
            "Security-quarantine transitions blocked by the privileged-account gate.",
            r.privileged_quarantine_blocked.to_string(),
        ),
        (
            "changes_applied_total",
            "Peer-group changes this run made.",
            r.changes_applied.to_string(),
        ),
        (
            "last_run_timestamp_seconds",
            "Unix time the run finished.",
            now_secs.to_string(),
        ),
        (
            "enforce",
            "1 when the run was in enforce mode, 0 in report mode.",
            u8::from(r.mode == "enforce").to_string(),
        ),
        (
            "paused",
            "1 while a goat warrant pause is in force (the run is report-only), else 0.",
            u8::from(r.paused.is_some()).to_string(),
        ),
    ];
    let mut out = String::new();
    for (name, help, v) in rows {
        out.push_str(&format!(
            "# HELP goat_warrant_membership_{name} {help}\n# TYPE goat_warrant_membership_{name} gauge\n\
             goat_warrant_membership_{name}{{{l}}} {v}\n"
        ));
    }
    out
}

fn write_metrics(a: &ApplyArgs, r: &Report) {
    let Some(dir) = &a.textfile_dir else { return };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join("goat_warrant_membership.prom");
    if let Err(e) = write_atomic(&path, metrics_body(r, now).as_bytes()) {
        // Never let the sink fail the run — but say so, rather than leave a
        // stale file to be read as a fresh result.
        eprintln!("warning: could not write {}: {e:#}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{all_groups, decl, peer, set};
    use super::*;

    #[test]
    fn metrics_carry_the_scope_label() {
        let r = Report {
            scope: "zagros-dev".into(),
            mode: "enforce",
            peers_total: 3,
            r#match: 1,
            drift: 2,
            blocked: 0,
            privileged_quarantine_blocked: 1,
            unknown: 0,
            missing_peer: 0,
            baseline_declared: 2,
            changes_planned: 2,
            changes_applied: 2,
            drift_after: Some(0),
            paused: None,
            pause_expired: None,
            pause_warning: None,
            rows: vec![],
        };
        let body = metrics_body(&r, 42);
        assert!(body.contains("goat_warrant_membership_peers_total{scope=\"zagros-dev\"} 3\n"));
        assert!(body.contains("goat_warrant_membership_drift_total{scope=\"zagros-dev\"} 0\n"));
        assert!(body.contains("goat_warrant_membership_enforce{scope=\"zagros-dev\"} 1\n"));
        assert!(body.contains(
            "goat_warrant_membership_last_run_timestamp_seconds{scope=\"zagros-dev\"} 42\n"
        ));
        assert!(body.contains("goat_warrant_membership_unknown_baseline_total"));
        assert!(body.contains(
            "goat_warrant_membership_privileged_quarantine_blocked{scope=\"zagros-dev\"} 1\n"
        ));
        assert!(body
            .contains("goat_warrant_membership_baseline_declared_total{scope=\"zagros-dev\"} 2\n"));
        assert!(body
            .contains("goat_warrant_membership_changes_applied_total{scope=\"zagros-dev\"} 2\n"));
        assert!(body.contains("goat_warrant_membership_match_total"));
        assert!(body.contains("goat_warrant_membership_paused{scope=\"zagros-dev\"} 0\n"));
    }

    #[test]
    fn move_review_refuses_live_declared_and_effective_quarantine() {
        let mut replacement = MembershipEntry::with_form(
            "laptop",
            EntryForm::GrantAbsent {
                grant: set(&["ZAGROS-DEV-OBSERVER"]),
                absent: set(&["ZAGROS-DEV-DEVELOPER"]),
            },
            "operator",
            "move",
            None,
        );
        replacement.peer_id = Some("peer-a".into());
        let mut live = Live {
            peers: vec![peer("peer-a", "laptop", &["ZAGROS-DEV-DEVELOPER"])],
            joins: BTreeMap::from([(
                "peer-a".into(),
                KeyJoin {
                    groups: Some(set(&["ZAGROS-DEV-DEVELOPER"])),
                    ..Default::default()
                },
            )]),
            groups: all_groups(),
        };
        let review = |declaration, live: &Live| {
            review_membership_move(
                declaration,
                replacement.clone(),
                live,
                &[],
                "ZAGROS-DEV-DEVELOPER",
                "ZAGROS-DEV-OBSERVER",
            )
        };
        assert!(review(decl("enforce", " []"), &live).is_ok());
        let outside_scope = review_membership_move(
            decl("enforce", " []"),
            replacement.clone(),
            &live,
            &["ZAGROS-DEV-NEIGHBOR".into()],
            "ZAGROS-DEV-NEIGHBOR-DEVELOPER",
            "ZAGROS-DEV-OBSERVER",
        )
        .err()
        .expect("a source in an excluded scope must be refused");
        assert!(outside_scope
            .to_string()
            .contains("both move groups must be managed"));

        let pending = decl(
            "enforce",
            "\n  - peer: laptop\n    hold: quarantine\n    owner: operator\n    reason: test",
        );
        let err = review(pending, &live)
            .err()
            .expect("declared hold must block");
        assert!(err.to_string().contains("active declaration"));
        live.peers[0].groups.push("ZAGROS-DEV-QUARANTINED".into());
        let err = review(decl("enforce", " []"), &live)
            .err()
            .expect("live quarantine must block");
        assert!(err.to_string().contains("live or effective membership"));
        live.peers[0].groups.pop();
        live.joins.get_mut("peer-a").unwrap().groups =
            Some(set(&["ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-QUARANTINED"]));
        let err = review(decl("enforce", " []"), &live)
            .err()
            .expect("effective quarantine must block");
        assert!(err.to_string().contains("live or effective membership"));
        for (group, reason) in [
            ("ZAGROS-DEV-PROBATION-DEVELOPER", "dormancy is present"),
            ("ZAGROS-DEV-P2P", "P2P membership would change"),
            (
                "ZAGROS-DEV-PLATFORM-ADMIN",
                "privileged membership would change",
            ),
            (
                "ZAGROS-DEV-BREAKGLASS",
                "privileged membership would change",
            ),
            (
                "ZAGROS-DEV-EXTERNAL-INFRA",
                "privileged membership would change",
            ),
        ] {
            live.groups
                .insert(group.into(), GroupState { covered: true });
            live.joins.get_mut("peer-a").unwrap().groups =
                Some(set(&["ZAGROS-DEV-DEVELOPER", group]));
            let err = review(decl("enforce", " []"), &live)
                .err()
                .expect("managed lane must block");
            assert!(err.to_string().contains(reason), "{err}");
        }
    }

    #[test]
    fn move_review_uses_warrant_baseline_and_reports_preserved_expiry() {
        let declaration = decl(
            "enforce",
            "\n  - peer: laptop\n    grant: [ZAGROS-DEV-SHARED]\n    owner: operator\n    reason: test\n    expires: 2099-01-01",
        );
        let mut replacement = MembershipEntry::with_form(
            "laptop",
            EntryForm::GrantAbsent {
                grant: set(&["ZAGROS-DEV-OBSERVER"]),
                absent: set(&["ZAGROS-DEV-DEVELOPER"]),
            },
            "operator",
            "move",
            None,
        );
        replacement.peer_id = Some("peer-a".into());
        let replacement = merge_entry(Some(&declaration.entries()[0]), replacement).unwrap();
        let mut live = Live {
            peers: vec![peer("peer-a", "laptop", &["ZAGROS-DEV-DEVELOPER"])],
            joins: BTreeMap::from([(
                "peer-a".into(),
                KeyJoin {
                    groups: Some(set(&["ZAGROS-DEV-DEVELOPER", "ZAGROS-DEV-INFRA"])),
                    ..Default::default()
                },
            )]),
            groups: all_groups(),
        };
        live.groups
            .insert("ZAGROS-DEV-SHARED".into(), GroupState { covered: true });
        live.groups
            .insert("ZAGROS-DEV-INFRA".into(), GroupState { covered: true });
        let review = |live: &Live| {
            review_membership_move(
                declaration.clone(),
                replacement.clone(),
                live,
                &[],
                "ZAGROS-DEV-DEVELOPER",
                "ZAGROS-DEV-OBSERVER",
            )
        };
        let effective = review(&live).unwrap();
        assert_eq!(
            effective.add,
            [
                "ZAGROS-DEV-INFRA",
                "ZAGROS-DEV-OBSERVER",
                "ZAGROS-DEV-SHARED"
            ]
        );
        assert_eq!(effective.remove, ["ZAGROS-DEV-DEVELOPER"]);
        assert_eq!(effective.expiry_before.as_deref(), Some("2099-01-01"));
        assert_eq!(effective.expiry_after, effective.expiry_before);
        live.groups.get_mut("ZAGROS-DEV-INFRA").unwrap().covered = false;
        assert!(review(&live).is_err());
        live.joins.clear();
        assert!(review(&live).is_err());
    }
}
