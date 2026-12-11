//! `federate backout <partner>`: remove ONE peering, and leave every other
//! peering and the core as they were.
//!
//! The runbook's Step 9 ("Ending it") in order, done by the roles' own
//! `tasks/absent.yml` through `ops/ansible/peering-backout.yml`:
//!
//!   1  survey   read-only, every host of this peering: which of its resources
//!               exist, each found by the peering id and this peering's own
//!               group values; the core's candidate configuration and digest
//!   2  confirm  a person types the partner id (or --yes)
//!   3  remove   tunnel, SPIRE trust domain and forwards, edge router,
//!               republisher, forwarder mapping
//!   4  recheck  the slot list against the registry, immediately before the
//!               core router restarts (the admission path's recheck)
//!   5  core     install the reviewed candidate (the org fragment without this
//!               partner's blocks, assembled by the core's own assembler) and
//!               restart the core router; refused when the digest changed
//!   6  directory  withdraw our package for this counterparty
//!               (`/v1/parties/<us>/packages/<them>`); our single entry and every
//!               other party's entry are never touched
//!   7  record   delete the generated partner record from the checkout, for
//!               review; then survey again and write `<work>/backout/result.json`
//!
//! `--dry-run` runs the survey and prints every resource it would remove, per
//! host, and the core's candidate digest; nothing changes. `--mock` runs nothing.
//! Running it twice is fine: the second survey finds everything absent, the core
//! plan is empty, so nothing restarts.

use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::Deserialize;

use crate::config;
use crate::federate::env_or;
use crate::shared::check as row;
use crate::{Report, EXIT_NOT_CONVERGED, EXIT_OK, EXIT_REFUSED};

mod core_leaf;
mod driver;
mod records;
mod slots;
mod target;

pub use core_leaf::*;
pub use driver::*;
pub use records::*;
pub use slots::*;
pub use target::*;

/// The subcommand word. `goatbuilder federate backout <partner>`; a partner can
/// never be named this (config.rs RESERVED_PEERING_NAMES).
pub const VERB: &str = "backout";

/// `goatbuilder federate backout <partner>`.
#[derive(clap::Args, Debug)]
pub struct BackoutArgs {
    /// The partner whose one peering is removed (its sovereign id, as declared).
    pub partner: String,
    /// The environment the peering is declared on (checked against goatbuilder.yaml peerings:).
    #[arg(long)]
    pub env: Option<String>,
    /// Which party we are (default: read from the agreement in the working directory).
    #[arg(long = "as", value_name = "SOVEREIGN")]
    pub as_party: Option<String>,
    /// The ansible group the edge runs in (default <partner>_edge).
    #[arg(long)]
    pub edge_group: Option<String>,
    /// The working directory (default $FED_WORK, else /var/lib/goat-federation/<partner>).
    #[arg(long)]
    pub work: Option<String>,
    /// Survey the peering's hosts read-only and print every resource the back-out
    /// would remove, per host; change nothing.
    #[arg(long)]
    pub dry_run: bool,
}

impl BackoutArgs {
    pub fn options<'a>(&'a self, mock: Option<&'a Path>, yes: bool, table: bool) -> Options<'a> {
        Options {
            partner: &self.partner,
            env: self.env.as_deref(),
            r#as: self.as_party.as_deref(),
            edge_group: self.edge_group.as_deref(),
            work: self.work.as_deref(),
            mock,
            dry_run: self.dry_run,
            yes,
            table,
        }
    }
}

pub struct Options<'a> {
    pub partner: &'a str,
    pub env: Option<&'a str>,
    pub r#as: Option<&'a str>,
    pub edge_group: Option<&'a str>,
    pub work: Option<&'a str>,
    pub mock: Option<&'a Path>,
    pub dry_run: bool,
    /// --yes: no prompt. Without a terminal main.rs refuses unless --yes (C10).
    pub yes: bool,
    pub table: bool,
}

/// One resource on one host, as the play recorded it.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Row {
    pub component: String,
    pub resource: String,
    pub state: String,
    pub action: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HostRecord {
    pub host: String,
    pub peering: String,
    #[serde(default)]
    pub rows: Vec<Row>,
}

fn run_bash(repo: &Path, cmd: &str) -> Result<bool> {
    let mut c = crate::federate::runenv::command("bash");
    // A goatnet with no cloud account sends no play through aws-vault, as the
    // forward run does not (preflight.rs, GOAT_AWS_MODE).
    if crate::settings::sets_aws_mode_none_with(repo, &|k| crate::federate::runenv::var(k).ok()) {
        c.env("GOAT_AWS_MODE", "none");
    }
    Ok(c.args(["-euo", "pipefail", "-c", cmd])
        .current_dir(repo)
        .status()
        .map_err(|e| goat_errors::coded("GB-320", format!("could not start bash: {e}")))?
        .success())
}

fn clear(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.path().extension().map(|x| x == "json").unwrap_or(false) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Our sovereign id: --as, else the agreement's other party, else our package.
fn our_id(o: &Options, work: &str) -> Option<String> {
    if let Some(a) = o.r#as {
        return Some(a.to_string());
    }
    let read = |p: String| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    };
    if let Some(ag) = read(format!("{work}/agreement.json")) {
        if let Some(ps) = ag.get("parties").and_then(|p| p.as_array()) {
            if let Some(id) = ps
                .iter()
                .filter_map(|p| p.get("sovereign_id").and_then(|s| s.as_str()))
                .find(|s| *s != o.partner)
            {
                return Some(id.to_string());
            }
        }
    }
    read(format!("{work}/ours.canonical.json")).and_then(|v| {
        v.get("sovereign_id")
            .and_then(|s| s.as_str())
            .map(String::from)
    })
}

/// The directory step: `ops/federation/standup/directory_withdraw.py`, or why not.
fn directory(repo: &Path, o: &Options, t: &Target, dry: bool) -> Option<(String, Vec<String>)> {
    let url = env_or("FED_DIRECTORY_URL", String::new());
    if url.is_empty() || env_or("FED_NO_DIRECTORY", String::new()) == "1" {
        return None;
    }
    let us = our_id(o, &t.work).unwrap_or_default();
    let mut a = vec![
        repo.join("ops/federation/standup/directory_withdraw.py")
            .display()
            .to_string(),
        "--url".into(),
        url.clone(),
        "--us".into(),
        us,
        "--them".into(),
        t.partner.clone(),
    ];
    let key = env_or("FED_SIGNING_KEY", String::new());
    if !key.is_empty() {
        a.extend(["--key".into(), key]);
    }
    if dry {
        a.push("--dry-run".into());
    }
    Some((url, a))
}

pub fn backout(repo: &Path, o: &Options) -> Result<Report> {
    backout_with(repo, o, &mut |r: &Path, c: &str| run_bash(r, c))
}

/// [`backout`], with the play runner passed in, so a test can stand in for the
/// hosts and see which commands would have run.
pub fn backout_with(
    repo: &Path,
    o: &Options,
    exec: &mut dyn FnMut(&Path, &str) -> Result<bool>,
) -> Result<Report> {
    let mut t = target(o)?;
    if let Err(e) = work_belongs_to(&t.work, &t.partner) {
        return Err(goat_errors::coded("GB-220", e).into());
    }
    let cfg_path = match o.mock {
        Some(m) => m.join("goatbuilder.yaml"),
        None => repo.join("ops/goatbuilder/goatbuilder.yaml"),
    };
    let cfg = config::load(&cfg_path)?;
    if let Some(env) = o.env {
        if !cfg.environments.iter().any(|e| e.name == env) {
            return Err(goat_errors::coded(
                "GB-241",
                format!(
                    "unknown environment \"{env}\"; declared: {:?}",
                    cfg.environments
                        .iter()
                        .map(|e| e.name.as_str())
                        .collect::<Vec<_>>()
                ),
            )
            .into());
        }
    }
    let declared = cfg
        .peerings
        .iter()
        .find(|p| p.with == t.partner && o.env.map(|e| p.environment == e).unwrap_or(true));
    let env = declared
        .map(|p| p.environment.clone())
        .or_else(|| Some(env_or("FED_SLOT_ENV", String::new())).filter(|v| !v.is_empty()));
    // Our core: the deployment's own route, on the driver, when it names one
    // (the way admission went); else a goat-zenoh role core, surveyed by the
    // play at the paths admission resolved.
    let driver = driver_core(
        repo,
        &t.partner,
        env.as_deref().unwrap_or_default(),
        Path::new(&t.work),
        |k| crate::federate::runenv::var(k).ok(),
    )?;
    if driver.is_some() {
        t.core_files
            .push(("peering_backout_core_by_driver", "true".into()));
    } else {
        core_files(repo, &mut t)?;
    }
    // A role core admitted with no route of its own: the router leaf
    // admission placed on this machine, where the role reads it.
    let role_leaf = match &driver {
        Some(_) => None,
        None => role_leaf(repo, &t.partner, Path::new(&t.work), |k| {
            crate::federate::runenv::var(k).ok()
        })?,
    };
    // A leaf that goes, placed where nothing was: the role's play cannot
    // deliver what is not there (it refuses, GB-071), so every back-out play
    // is told to delete the host's copy in the role's TLS folder, where it
    // still holds this peering's leaf.
    if let Some((leaf, role)) = role_leaf
        .as_ref()
        .and_then(|l| l.role.as_ref().map(|r| (l, r)))
    {
        if leaf.counts().1 > 0 {
            let tls = role.resolved(repo, "goat_zenoh_tls_dir").map_err(|e| {
                anyhow::Error::from(goat_errors::coded(
                    "GB-221",
                    format!("the back-out cannot find where the role keeps our core's leaf on its host: {e} (GB-221)"),
                ))
            })?;
            if !plain(&tls) {
                return Err(goat_errors::coded(
                    "GB-221",
                    format!("goat_zenoh_tls_dir '{tls}' holds characters a plan line cannot carry safely (GB-221)"),
                )
                .into());
            }
            t.core_files
                .push(("peering_backout_core_leaf_remove", "true".into()));
            t.core_files.push(("peering_backout_core_tls_dir", tls));
        }
    }
    // ADR 1234: on a goat-zenoh role core with no route of its own, the
    // partner leaves the role's list in the file admission wrote it into; the
    // role's play restarts the router without the partner's store, and then
    // ops/ansible/zenoh-drop-partner-store.yml deletes that store whole. An
    // entry the back-out cannot take out (GB-237), or a store path the role's
    // declarations do not resolve (GB-236), is reported and kept.
    let role_drop: Option<RoleDrop> = match &driver {
        Some(_) => None,
        None => crate::federate::admit::role_core(repo, &t.partner, |k| {
            crate::federate::runenv::var(k).ok()
        })
        .map_err(|e| anyhow::Error::from(goat_errors::coded("GB-221", format!("{e} (GB-221)"))))?
        .and_then(|role| {
            match crate::federate::admit_role::remove_peering(repo, &role.group, &t.partner) {
                Ok(None) => None,
                Ok(Some(text)) => {
                    let store = store_drop_cmd(repo, &role, &t.partner).map(|c| (text, c));
                    Some((role, store))
                }
                Err(e) => Some((role, Err(e))),
            }
        }),
    };
    // A slot-pool role core admits the partner through its
    // zenoh_sovereign_peerings entry alone: the driver surveys that entry.
    let slot_role = match &role_drop {
        Some((role, _)) => Some(role.clone()),
        None if driver.is_none() => crate::federate::admit::role_core(repo, &t.partner, |k| {
            crate::federate::runenv::var(k).ok()
        })
        .ok()
        .flatten(),
        None => None,
    }
    .filter(|r| r.slot_pool(repo));
    // What the driver surveys itself: the router leaf admission placed here,
    // and on a slot-pool role core the partner's entry in the role's list.
    let driver_record = || -> Option<HostRecord> {
        if role_leaf.is_none() && slot_role.is_none() {
            return None;
        }
        let mut rows = role_leaf.as_ref().map(|l| l.rows()).unwrap_or_default();
        if let Some(r) = &slot_role {
            rows.extend(slot_pool_rows(repo, r, &t.partner));
        }
        Some(HostRecord {
            host: "driver".into(),
            peering: t.partner.clone(),
            rows,
        })
    };
    let drop_cmd = |role: &crate::federate::admit_role::RoleCore, check: bool| {
        format!(
            "{} -e goat_zenoh_drop_partner_store='{}'",
            role.play_cmd(repo, check),
            t.partner
        )
    };
    let mut checks = vec![row(
        "banner",
        true,
        format!(
            "federate backout: peering={}  work={}  groups={},{},peering_forwarders  {}",
            t.partner,
            t.work,
            t.edge_group,
            t.core_group,
            if o.dry_run {
                "(DRY RUN — nothing changes)"
            } else if o.mock.is_some() {
                "(MOCK — nothing executes)"
            } else {
                ""
            }
        ),
        None,
    )];
    checks.push(row(
        "declaration",
        true,
        match declared {
            Some(p) => format!("{} is declared in peerings: on {}; remove that entry by review once the back-out is done", t.partner, p.environment),
            None => format!("{} is not declared in {} peerings:; backing out whatever of it is deployed", t.partner, cfg_path.display()),
        },
        None,
    ));

    let survey_cmd = play_cmd(repo, &t, &[]);
    let apply_cmd = play_cmd(repo, &t, &[("peering_backout_apply", "true".into())]);
    if o.mock.is_some() {
        for (n, (label, cmd)) in [
            (
                "survey every host of this peering (read-only)",
                survey_cmd.clone(),
            ),
            (
                "remove tunnel, SPIRE, edge router, republisher, forwarder mapping",
                apply_cmd.clone(),
            ),
            (
                "slot-list recheck before the core restart",
                slot_recheck(repo, env.as_deref(), false).2,
            ),
            (
                "install the reviewed core candidate and restart the core router",
                play_cmd(
                    repo,
                    &t,
                    &[
                        ("peering_backout_core_apply", "true".into()),
                        (
                            "peering_backout_core_expect",
                            "<candidate digest from the survey>".into(),
                        ),
                    ],
                ),
            ),
        ]
        .into_iter()
        .chain(
            role_drop
                .iter()
                .filter(|(_, plan)| plan.is_ok())
                .flat_map(|(role, plan)| {
                    [
                        (
                            "take the partner out of the role's list and restart the core router without its store",
                            drop_cmd(role, false),
                        ),
                        (
                            "drop the partner's store whole, once the router runs without it",
                            plan.as_ref().map(|(_, c)| c.clone()).unwrap_or_default(),
                        ),
                    ]
                }),
        )
        .enumerate()
        {
            checks.push(row("step", true, format!("{} {label}", n + 1), None));
            checks.push(row("cmd", true, cmd, None));
        }
        checks.push(row(
            "mock",
            true,
            "recorded against the fixture; nothing executed".into(),
            None,
        ));
        return Ok(Report::new("federate-backout", checks, EXIT_REFUSED));
    }

    // 1 survey
    let base = Path::new(&t.work).join("backout");
    let survey_dir = base.join("survey");
    let _ = std::fs::create_dir_all(&survey_dir);
    clear(&survey_dir);
    checks.push(row("cmd", true, survey_cmd.clone(), None));
    if !exec(repo, &survey_cmd)? {
        let recs = read_records(&survey_dir).unwrap_or_default();
        let s = summarize(&recs, &t.partner);
        let detail = if s.refused.is_empty() {
            "the survey play failed before every host answered".to_string()
        } else {
            format!("a resource under this peering's names is another peering's, or not provably this one's: {}", s.refused.join("; "))
        };
        let code = if s.refused.is_empty() {
            "GB-222"
        } else {
            "GB-221"
        };
        checks.push(row("survey", false, format!("{detail} ({code})"), Some("nothing was changed; read the play output above, fix the group values it names, then run the back-out again".into())));
        let mut r = Report::new("federate-backout", checks, EXIT_REFUSED);
        r.exit = EXIT_REFUSED;
        return Ok(r);
    }
    let mut recs = read_records(&survey_dir)?;
    if let Some(dc) = &driver {
        recs.push(driver_survey(
            dc,
            &t.partner,
            &base.join("core/driver/survey"),
        )?);
    }
    recs.extend(driver_record());
    // No host answered, yet this working folder holds the peering's agreement:
    // the play matched no host (an inventory that does not name them), which
    // is not the same as nothing being deployed.
    if recs.iter().all(|r| r.host == "driver")
        && Path::new(&t.work).join("agreement.json").is_file()
    {
        checks.push(row(
            "survey",
            false,
            format!(
                "no host of {}, {} or peering_forwarders answered the survey, but {}/agreement.json shows this peering was set up from here: the inventory names none of its hosts (GB-222)",
                t.edge_group, t.core_group, t.work
            ),
            Some(format!(
                "nothing was changed; check that ops/ansible/inventory/peering-edges.ini or peering-{}.ini names the hosts of [{}] and [{}], then goatbuilder federate backout {} --dry-run",
                t.edge_group, t.edge_group, t.core_group, t.partner
            )),
        ));
        return Ok(Report::new("federate-backout", checks, EXIT_REFUSED));
    }
    let s = summarize(&recs, &t.partner);
    // The plan as surveyed, kept: the survey after the back-out reuses survey/.
    let plan_dir = base.join("plan");
    let _ = std::fs::create_dir_all(&plan_dir);
    clear(&plan_dir);
    for rec in &recs {
        let _ = std::fs::copy(
            survey_dir.join(format!("{}.json", rec.host)),
            plan_dir.join(format!("{}.json", rec.host)),
        );
    }
    for rec in &recs {
        if rec.peering != t.partner {
            return Err(goat_errors::coded(
                "GB-253",
                format!(
                    "{} answered for peering '{}', not '{}'",
                    rec.host, rec.peering, t.partner
                ),
            )
            .into());
        }
        for r in &rec.rows {
            checks.push(row(
                "resource",
                true,
                format!(
                    "{}  {}  {}  {}  {}",
                    rec.host, r.component, r.resource, r.state, r.action
                ),
                None,
            ));
        }
    }
    // The slot check runs here, before anything is removed: when the core will
    // restart and the check is BLOCKED or FAIL, the run stops now, so the edge is
    // never taken down while the core still admits the partner. It runs again
    // immediately before the restart (step 4).
    let (slot_word, slot_ok_now, slot_said) =
        slot_recheck(repo, env.as_deref(), s.core_candidate.is_some());
    let slot_blocks = s.core_candidate.is_some() && !slot_ok_now;
    let (rec_path, rec_ours) = partner_record(repo, &t.partner);
    let dir_plan = directory(repo, o, &t, true);
    let mut extra: Vec<(String, String)> = Vec::new();
    extra.push((
        "Core router".into(),
        match (&s.core_candidate, &slot_role, &role_drop) {
            (Some(d), _, _) => format!(
                "restarts on candidate {d} after the slot recheck: {slot_word} — {slot_said}"
            ),
            (None, Some(r), Some((_, Ok(_)))) => format!(
                "restarts through the goat-zenoh role's play on [{}] once {} leaves zenoh_sovereign_peerings: in per-uuid-slot-pool mode the role renders the whole access control and keeps no org fragment",
                r.group, t.partner
            ),
            _ => "no restart: no block of this peering is spliced into the core".into(),
        },
    ));
    extra.push((
        "Directory".into(),
        match &dir_plan {
            Some((url, _)) => format!("withdraw our package for {} at {url}/v1/parties/<us>/packages/{}; our single entry and every other party's are left", t.partner, t.partner),
            None => "not applicable: FED_DIRECTORY_URL is unset or FED_NO_DIRECTORY=1".into(),
        },
    ));
    extra.push((
        "Partner record".into(),
        match rec_ours {
            None => format!("absent: {}", rec_path.display()),
            Some(true) => format!("delete {} from the checkout (generated for {}); commit the deletion through review", rec_path.display(), t.partner),
            Some(false) => format!("keep {}: it is not the file apply generates for {}", rec_path.display(), t.partner),
        },
    ));
    if let Some((role, plan)) = &role_drop {
        let file = crate::federate::admit_role::peerings_file(repo, &role.group);
        let shown = file
            .strip_prefix(repo)
            .unwrap_or(&file)
            .display()
            .to_string();
        extra.push((
            "Partner's store".into(),
            match plan {
                Ok(_) => format!("take {} out of zenoh_sovereign_peerings in {shown} (commit the change through review), then run the role's play on [{}], dry run then deploy: the core router restarts without sovereign_from_{} and that store is then deleted whole (ADR 1234)", t.partner, role.group, t.partner),
                Err(e) => format!("kept: {e}"),
            },
        ));
    }
    if !s.kept.is_empty() {
        extra.push((
            "Kept: another peering's, or the deployment's configuration to remove by review".into(),
            s.kept.join("\n  "),
        ));
    }
    let view = plan_view(&t, &recs, &extra);

    // In table mode the plan view stands for the rows so far; a stop's row
    // after it is printed after the view (main.rs, output::after_view).
    let view_rows = checks.len();
    if slot_blocks {
        if o.table {
            print!("{view}");
        }
        checks.push(row(
            "slot-recheck",
            false,
            format!("{slot_word}: {slot_said} (GB-223)"),
            Some("nothing was changed: the core restart this back-out needs could not be cleared, so no resource is removed. Name the slot registry (FED_SLOT_DB, or FED_SLOT_REGISTRY_STORE=postgres with FED_SLOT_PG_SSH) or regenerate and commit the slot list, then run it again".into()),
        ));
        let mut r = Report::new("federate-backout", checks, EXIT_REFUSED);
        r.printed = o.table;
        r.view_rows = Some(view_rows);
        return Ok(r);
    }

    if !s.refused.is_empty() || !s.undecided.is_empty() {
        if o.table {
            print!("{view}");
        }
        if !s.refused.is_empty() {
            checks.push(row(
                "survey",
                false,
                format!("refused (GB-221): {}", s.refused.join("; ")),
                Some(
                    "nothing was changed; fix what each line names, then run the back-out again"
                        .into(),
                ),
            ));
        }
        if !s.undecided.is_empty() {
            checks.push(row(
                "core leaf",
                false,
                format!(
                    "our core router's leaf holds this peering's, and nothing records what was there before it (GB-293): {}",
                    s.undecided.join("; ")
                ),
                Some(format!(
                    "nothing was changed; put back what each path held before this peering, or remove it when nothing did, then goatbuilder federate backout {} --dry-run",
                    t.partner
                )),
            ));
        }
        let mut r = Report::new("federate-backout", checks, EXIT_REFUSED);
        r.printed = o.table;
        r.view_rows = Some(view_rows);
        return Ok(r);
    }

    if o.dry_run {
        if o.table {
            print!(
                "{view}\nTo run it for real: goatbuilder federate backout {}\n",
                t.partner
            );
        }
        checks.push(row(
            "plan",
            true,
            format!(
                "{} to remove, {} absent, core restart: {}",
                s.to_remove,
                s.absent,
                s.core_candidate.as_deref().unwrap_or("none")
            ),
            None,
        ));
        checks.push(row(
            "footer",
            true,
            "PLAN ONLY — nothing above changed.".into(),
            None,
        ));
        let mut r = Report::new("federate-backout", checks, EXIT_REFUSED);
        r.printed = o.table;
        return Ok(r);
    }

    // 2 confirm (the plan on stderr when stdout carries -o json or yaml)
    if o.table {
        print!("{view}");
    } else {
        eprint!("{view}");
    }
    if !o.yes {
        if !std::io::stdin().is_terminal() {
            return Err(goat_errors::coded(
                "GB-008",
                "federate backout is a mutation: pass --yes without a terminal (C10)",
            )
            .into());
        }
        eprint!(
            "\nType the partner id ({}) to back this peering out, anything else to stop: ",
            t.partner
        );
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| goat_errors::coded("GB-316", format!("the confirmation could not be read from the terminal ({e}): pass --yes without a terminal")))?;
        if line.trim() != t.partner {
            checks.push(row(
                "confirm",
                false,
                "not confirmed; nothing was changed".into(),
                None,
            ));
            let mut r = Report::new("federate-backout", checks, EXIT_REFUSED);
            r.printed = true;
            r.view_rows = Some(view_rows);
            return Ok(r);
        }
    }

    // 3 remove
    let mut exit = EXIT_OK;
    checks.push(row("cmd", true, apply_cmd.clone(), None));
    let apply_dir = base.join("apply");
    let _ = std::fs::create_dir_all(&apply_dir);
    clear(&apply_dir);
    if !exec(repo, &apply_cmd)? {
        checks.push(row("remove", false, "the removal play failed partway (GB-225); run the back-out again: every step is idempotent".into(), Some(format!("goatbuilder federate backout {}", t.partner))));
        let mut r = Report::new("federate-backout", checks, EXIT_REFUSED);
        r.exit = EXIT_NOT_CONVERGED;
        r.printed = true;
        r.view_rows = Some(view_rows);
        return Ok(r);
    }

    // 4 + 5 the core. The digest is the survey's own, shaped as one before it
    // reaches a command line.
    let mut core_done = true;
    if let Some(digest) = s.core_candidate.as_ref().filter(|d| is_digest(d)) {
        let (slot_word, slot_ok, slot_said) = slot_recheck(repo, env.as_deref(), true);
        if !slot_ok {
            core_done = false;
            checks.push(row("slot-recheck", false, format!("{slot_word}: {slot_said} (GB-223)"), Some("regenerate and commit the slot list, then run the back-out again; the edge side is already removed".into())));
            exit = EXIT_NOT_CONVERGED;
        } else {
            checks.push(row(
                "slot-recheck",
                true,
                format!("{slot_word}: {slot_said}"),
                None,
            ));
            if let Some(dc) = &driver {
                // The way admission went: the driver's files, then its restart.
                match driver_apply(
                    repo,
                    dc,
                    &t.partner,
                    &base.join("core/driver/apply"),
                    digest,
                    exec,
                ) {
                    Ok(()) => checks.push(row(
                        "core",
                        true,
                        format!(
                            "core router restarted through {} on {digest}",
                            dc.core.route()
                        ),
                        None,
                    )),
                    Err(e) => {
                        core_done = false;
                        checks.push(row("core", false, format!("{e:#}"), Some(format!("goatbuilder federate backout {} --dry-run, review the new candidate, then run it again", t.partner))));
                        exit = EXIT_NOT_CONVERGED;
                    }
                }
            } else {
                let core_cmd = play_cmd(
                    repo,
                    &t,
                    &[
                        ("peering_backout_core_apply", "true".into()),
                        ("peering_backout_core_expect", digest.clone()),
                    ],
                );
                checks.push(row("cmd", true, core_cmd.clone(), None));
                let core_dir = base.join("core-apply");
                let _ = std::fs::create_dir_all(&core_dir);
                clear(&core_dir);
                if !exec(repo, &core_cmd)? {
                    core_done = false;
                    checks.push(row("core", false, "the core router was not restarted on the reviewed candidate (GB-224): its configuration changed since the survey, or the restart failed".into(), Some(format!("goatbuilder federate backout {} --dry-run, review the new candidate, then run it again", t.partner))));
                    exit = EXIT_NOT_CONVERGED;
                } else {
                    // Say what the core step did, from its own record, not from the plan.
                    let restarted = read_records(&core_dir)
                        .unwrap_or_default()
                        .iter()
                        .flat_map(|r| r.rows.iter())
                        .any(|r| {
                            r.resource.starts_with("router restart") && r.action == "restarted"
                        });
                    checks.push(row(
                    "core",
                    true,
                    if restarted { format!("core router restarted on {digest}") } else { "the core held no block of this peering any more at the restart step; nothing was restarted".to_string() },
                    None,
                ));
                }
            }
        }
    } else if s.core_candidate.is_some() {
        core_done = false;
        checks.push(row(
            "core",
            false,
            "the survey's core digest is not a sha256 digest; nothing was installed (GB-224)"
                .into(),
            None,
        ));
        exit = EXIT_NOT_CONVERGED;
    }
    // The router leaf admission placed on this machine: put back, or removed,
    // whether or not the core still held a block (a second run changes
    // nothing). On the deployment's own route driver_apply did it already.
    if core_done {
        if let Some(leaf) = driver.as_ref().map(|d| &d.leaf).or(role_leaf.as_ref()) {
            let (restored, removed) = leaf.counts();
            let todo: Vec<String> = leaf
                .rows()
                .into_iter()
                .filter(|r| r.action == "remove")
                .map(|r| r.resource)
                .collect();
            let bdir = base.join("core/driver/leaf/backup");
            let mut backups = Vec::new();
            let taken = leaf.take_back(&mut backups, &bdir);
            // The host's copy: the role's play delivers what was put back,
            // the route admission took (dry run, then deploy).
            let taken = match (&taken, &leaf.role) {
                (Ok(()), Some(role)) if restored > 0 && removed == 0 => {
                    let mut ok = true;
                    for check in [true, false] {
                        let cmd = role.play_cmd(repo, check);
                        checks.push(row("cmd", true, cmd.clone(), None));
                        if !exec(repo, &cmd)? {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        taken
                    } else {
                        Err(format!(
                            "the role's play on [{}] did not deliver the leaf put back",
                            role.group
                        ))
                    }
                }
                _ => taken,
            };
            match taken {
                Ok(()) if todo.is_empty() => {}
                Ok(()) => checks.push(row(
                    "core leaf",
                    true,
                    format!(
                        "taken back: {}; what each held before this back-out is in {}",
                        todo.join(", "),
                        bdir.display()
                    ),
                    None,
                )),
                Err(e) => {
                    let back = crate::federate::admit::put_back(&backups);
                    core_done = false;
                    checks.push(row(
                        "core leaf",
                        false,
                        format!("{e}; {back} (GB-224)"),
                        Some(format!(
                            "goatbuilder federate backout {} --dry-run, then run it again",
                            t.partner
                        )),
                    ));
                    exit = EXIT_NOT_CONVERGED;
                }
            }
        }
    }
    // ADR 1234: the partner leaves the role's list, and the role's play
    // restarts the router without its store, then deletes that store whole.
    // A play that fails puts the list back, so running the back-out again
    // repeats this step.
    if core_done {
        if let Some((role, Ok((text, store_cmd)))) = &role_drop {
            let file = crate::federate::admit_role::peerings_file(repo, &role.group);
            let shown = file
                .strip_prefix(repo)
                .unwrap_or(&file)
                .display()
                .to_string();
            let mut backups = Vec::new();
            let mut done = crate::federate::admit::publish(
                text.as_bytes(),
                &file,
                &mut backups,
                &base.join("core/role/backup"),
            )
            .map_err(|e| format!("cannot write {shown} ({e})"));
            if done.is_ok() {
                for check in [true, false] {
                    let cmd = drop_cmd(role, check);
                    checks.push(row("cmd", true, cmd.clone(), None));
                    if !exec(repo, &cmd)? {
                        done = Err(if check {
                            format!(
                                "the role's play on [{}] failed its dry run (GB-224)",
                                role.group
                            )
                        } else {
                            format!(
                                "the role's play on [{}] did not restart the router without sovereign_from_{} and drop it; the store was kept (GB-270)",
                                role.group, t.partner
                            )
                        });
                        break;
                    }
                }
            }
            if done.is_ok() {
                checks.push(row("cmd", true, store_cmd.clone(), None));
                if !exec(repo, store_cmd)? {
                    done = Err(format!(
                        "the core router does not yet run without sovereign_from_{}, or its store could not be deleted; the store was kept (GB-270)",
                        t.partner
                    ));
                }
            }
            match done {
                Ok(()) => checks.push(row(
                    "core store",
                    true,
                    format!(
                        "{} left zenoh_sovereign_peerings in {shown}: commit that change through review; the core router restarted without sovereign_from_{} and that store was deleted whole",
                        t.partner, t.partner
                    ),
                    None,
                )),
                Err(e) => {
                    let back = crate::federate::admit::put_back(&backups);
                    core_done = false;
                    checks.push(row(
                        "core store",
                        false,
                        format!("{e}; {back}"),
                        Some(format!(
                            "read the play output above, then goatbuilder federate backout {}",
                            t.partner
                        )),
                    ));
                    exit = EXIT_NOT_CONVERGED;
                }
            }
        }
    }
    if !core_done {
        // The partner is still admitted on the core: keep its directory slot and
        // record until the core step has run, so the record matches the core.
        checks.push(row(
            "directory",
            true,
            "not done: the core step did not complete".into(),
            None,
        ));
        checks.push(row(
            "partner-record",
            true,
            "not done: the core step did not complete".into(),
            None,
        ));
    }

    // 6 directory
    if let Some((_, args)) = directory(repo, o, &t, false).filter(|_| core_done) {
        let out = crate::federate::runenv::command("python3")
            .args(&args)
            .current_dir(repo)
            .output();
        let said = out
            .as_ref()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_else(|e| e.to_string());
        let failed = out.map(|o| !o.status.success()).unwrap_or(true);
        // Advisory, as the directory is: listed grants nothing, so a failure is a warning.
        checks.push(row(
            "directory",
            true,
            if failed {
                format!("WARN (GB-226) {said}")
            } else {
                said
            },
            None,
        ));
    }

    // 7 the partner record, then the survey again
    if core_done && rec_ours == Some(true) {
        std::fs::remove_file(&rec_path).map_err(|e| {
            goat_errors::coded(
                "GB-323",
                format!(
                    "cannot delete {} from the checkout: {e}",
                    rec_path.display()
                ),
            )
        })?;
        checks.push(row(
            "partner-record",
            true,
            format!(
                "deleted {}; commit the deletion through review",
                rec_path.display()
            ),
            None,
        ));
    }
    clear(&survey_dir);
    let after_ok = exec(repo, &survey_cmd)?;
    let mut after = read_records(&survey_dir).unwrap_or_default();
    if let Some(dc) = &driver {
        after.push(driver_survey(
            dc,
            &t.partner,
            &base.join("core/driver/after"),
        )?);
    }
    after.extend(driver_record());
    let left = summarize(&after, &t.partner);
    // A resource the survey after could not read may still be there.
    let unread: Vec<String> = after
        .iter()
        .flat_map(|r| {
            r.rows
                .iter()
                .filter(|w| w.state == "unknown")
                .map(move |w| format!("{}: {}", r.host, w.resource))
        })
        .collect();
    if !after_ok || left.to_remove > 0 {
        checks.push(row(
            "converged",
            false,
            format!(
                "{} resources of {} are still present after the back-out (GB-225)",
                left.to_remove, t.partner
            ),
            Some(format!("goatbuilder federate backout {}", t.partner)),
        ));
        exit = EXIT_NOT_CONVERGED;
    } else if !unread.is_empty() {
        checks.push(row(
            "converged",
            false,
            format!(
                "the survey after the back-out could not read {} (GB-225): {} may still be there",
                unread.join("; "),
                t.partner
            ),
            Some(format!(
                "read why on that host, then run goatbuilder federate backout {}",
                t.partner
            )),
        ));
        exit = EXIT_NOT_CONVERGED;
    } else if left.role_declared {
        checks.push(row(
            "converged",
            false,
            format!(
                "the core still admits {} through zenoh_sovereign_peerings (GB-227)",
                t.partner
            ),
            Some(match &role_drop {
                Some((_, Err(e))) => format!("the back-out could not take the entry out: {e}"),
                _ => "the entry is declared where admission did not write it: remove it there by review and run the core play".into(),
            }),
        ));
        exit = EXIT_NOT_CONVERGED;
    } else {
        checks.push(row(
            "converged",
            true,
            format!(
                "nothing of {} is left on its hosts; left to configuration: {}",
                t.partner,
                if left.kept.is_empty() {
                    "nothing".to_string()
                } else {
                    left.kept.join("; ")
                }
            ),
            None,
        ));
    }
    let result = serde_json::json!({
        "schema": "goat-federation-backout/v1",
        "peering": t.partner,
        "converged": exit == EXIT_OK,
        "removed_planned": s.to_remove,
        "core_candidate": s.core_candidate,
        "left_to_configuration": left.kept,
        "rows": checks.iter().map(|c| serde_json::json!({"name": c.name, "ok": c.ok, "detail": c.detail})).collect::<Vec<_>>(),
    });
    let _ = std::fs::write(
        base.join("result.json"),
        serde_json::to_string_pretty(&result)
            .map_err(|e| goat_errors::coded("GB-322", format!("could not serialize: {e}")))?
            + "\n",
    );
    let mut r = Report::new("federate-backout", checks, EXIT_NOT_CONVERGED);
    r.exit = exit;
    r.ok = exit == EXIT_OK;
    r.printed = true;
    r.view_rows = Some(view_rows);
    Ok(r)
}

#[cfg(test)]
mod catalog_tests {
    /// The phase catalog describes the back-out's steps (gate row F4): the
    /// numbered steps this module's documentation lists (survey, confirm,
    /// remove, recheck, core, directory, record) are exactly the catalog's
    /// federate-backout entries, by number and id, and each entry's `runs`
    /// names only tools the back-out starts.
    #[test]
    fn the_phase_catalog_describes_backouts_steps() {
        // The module's source: backout.rs and every file under backout/.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/federate");
        let mut files = vec![dir.join("backout.rs")];
        files.extend(
            std::fs::read_dir(dir.join("backout"))
                .unwrap()
                .map(|e| e.unwrap().path()),
        );
        let source: String = files
            .iter()
            .map(|f| std::fs::read_to_string(f).unwrap())
            .collect();
        let step = regex::Regex::new(r"(?m)^//!\s+(\d+)\s+([a-z]+)\s").unwrap();
        let documented: std::collections::BTreeSet<(String, String)> = step
            .captures_iter(&source)
            .map(|c| (c[1].to_string(), c[2].to_string()))
            .collect();
        assert_eq!(
            documented.len(),
            7,
            "the module documentation numbers seven steps: {documented:?}"
        );
        let entries = goat_errors::phases::phases().of("federate-backout");
        let keys: std::collections::BTreeSet<(String, String)> = entries
            .iter()
            .map(|e| (e.phase.to_string(), e.id.clone()))
            .collect();
        assert_eq!(
            keys, documented,
            "the catalog's federate-backout entries are the back-out's numbered steps"
        );
        for e in &entries {
            for w in e.runs.split([',', ';', ' ']).filter(|w| w.contains('/')) {
                let name = w.trim_matches(|c: char| {
                    !c.is_ascii_alphanumeric() && c != '.' && c != '-' && c != '_' && c != '/'
                });
                let name = name.rsplit('/').next().unwrap_or(name);
                assert!(
                    source.contains(name),
                    "back-out step {}: `runs` names {w}, which the back-out does not start",
                    e.phase
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn opts(partner: &str) -> Options<'_> {
        Options {
            partner,
            env: None,
            r#as: None,
            edge_group: None,
            work: Some("/var/lib/goat-federation/xac"),
            mock: None,
            dry_run: true,
            yes: false,
            table: false,
        }
    }

    pub(super) fn rec(
        host: &str,
        peering: &str,
        rows: &[(&str, &str, &str, &str, &str)],
    ) -> HostRecord {
        HostRecord {
            host: host.into(),
            peering: peering.into(),
            rows: rows
                .iter()
                .map(|(c, r, s, a, n)| Row {
                    component: c.to_string(),
                    resource: r.to_string(),
                    state: s.to_string(),
                    action: a.to_string(),
                    note: n.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn the_play_names_only_this_peerings_groups() {
        let t = target(&opts("xac")).unwrap();
        let cmd = play_cmd(
            Path::new("/r"),
            &t,
            &[("peering_backout_apply", "true".into())],
        );
        assert!(
            cmd.contains("--limit 'xac_edge:xac_core:peering_forwarders'"),
            "{cmd}"
        );
        assert!(cmd.contains("-e peering_backout_id='xac'"));
        assert!(cmd.contains("-e peering_backout_apply='true'"));
        assert!(cmd.ends_with("peering-backout.yml"));
        assert!(!cmd.contains("xab"));
    }

    /// A repository whose deployment declares lazy slot storage, a work
    /// directory, and a stand-in for the hosts: the survey finds the partner's
    /// edge router and a core admission that needs a restart.
    fn stand_in(dir: &Path) -> (PathBuf, String) {
        let repo = dir.join("repo");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../ops/goatbuilder/fixtures/goatnet-from-scratch/03-boundary-node/goatbuilder.yaml",
        );
        std::fs::create_dir_all(repo.join("ops/goatbuilder")).unwrap();
        std::fs::copy(fixture, repo.join("ops/goatbuilder/goatbuilder.yaml")).unwrap();
        let gv = repo.join("ops/ansible/group_vars/zagros_hosts");
        std::fs::create_dir_all(&gv).unwrap();
        std::fs::write(
            gv.join("zenoh-lazy-storage.yml"),
            "zenoh_active_slot_anchors: []\n",
        )
        .unwrap();
        (repo, dir.join("work").display().to_string())
    }

    fn fake_hosts(
        work: String,
        ran: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    ) -> impl FnMut(&Path, &str) -> Result<bool> {
        move |_: &Path, cmd: &str| {
            ran.borrow_mut().push(cmd.to_string());
            let survey = Path::new(&work).join("backout/survey");
            std::fs::create_dir_all(&survey).unwrap();
            std::fs::write(
                survey.join("core-x.json"),
                r#"{"host":"core-x","peering":"hello-ally","rows":[
                  {"component":"edge router","resource":"container goat-zenoh-edge-hello-ally","state":"present","action":"remove","note":""},
                  {"component":"core admission","resource":"router restart on /etc/x/config.json5","state":"present","action":"restart","note":"8 lines leave; candidate sha256:0000000000000000000000000000000000000000000000000000000000000000; stays admitted: no other peering"}]}"#,
            )
            .unwrap();
            Ok(true)
        }
    }

    #[test]
    fn a_blocked_slot_check_stops_the_run_before_anything_is_removed() {
        if crate::federate::runenv::var("FED_SLOT_DB").is_ok()
            || crate::federate::runenv::var("FED_SLOT_REGISTRY_STORE").is_ok()
        {
            return; // the check would not be BLOCKED in this environment
        }
        let d = tempfile::tempdir().unwrap();
        let (repo, work) = stand_in(d.path());
        let ran = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut exec = fake_hosts(work.clone(), ran.clone());
        let o = Options {
            partner: "hello-ally",
            env: None,
            r#as: None,
            edge_group: None,
            work: Some(&work),
            mock: None,
            dry_run: false,
            yes: true,
            table: false,
        };
        let r = backout_with(&repo, &o, &mut exec).unwrap();
        assert!(!r.ok);
        assert_eq!(r.exit, EXIT_REFUSED);
        let gate = r
            .checks
            .iter()
            .find(|c| c.name == "slot-recheck")
            .expect("a slot-recheck row");
        assert!(
            gate.detail.starts_with("BLOCKED") && gate.detail.contains("GB-223"),
            "{}",
            gate.detail
        );
        let ran = ran.borrow();
        assert_eq!(ran.len(), 1, "only the survey ran: {ran:?}");
        assert!(
            !ran[0].contains("peering_backout_apply")
                && !ran[0].contains("peering_backout_core_apply")
        );
        // The dry run says the same, and also removes nothing.
        let ran2 = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut exec2 = fake_hosts(work.clone(), ran2.clone());
        let o2 = Options { dry_run: true, ..o };
        let r2 = backout_with(&repo, &o2, &mut exec2).unwrap();
        assert_eq!(r2.exit, EXIT_REFUSED);
        assert_eq!(ran2.borrow().len(), 1);
    }

    /// The rows a table-mode run prints after its plan view, as main.rs prints
    /// them: a stop's verdict, code and reason, which the view does not show.
    fn after_the_view(r: &Report) -> String {
        assert!(r.printed, "the plan view was printed in table mode");
        crate::output::after_view(r, crate::output::ColorChoice::Never)
            .unwrap_or_else(|| panic!("nothing printed after the view: {:?}", r.checks))
    }

    /// A stop after the plan view reaches the terminal in table mode: the
    /// view is all a person saw, and it does not say why the run stopped.
    #[test]
    fn a_slot_recheck_stop_after_the_plan_view_prints_gb_223() {
        if crate::federate::runenv::var("FED_SLOT_DB").is_ok()
            || crate::federate::runenv::var("FED_SLOT_REGISTRY_STORE").is_ok()
        {
            return; // the check would not be BLOCKED in this environment
        }
        let d = tempfile::tempdir().unwrap();
        let (repo, work) = stand_in(d.path());
        let ran = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut exec = fake_hosts(work.clone(), ran.clone());
        let o = Options {
            partner: "hello-ally",
            env: None,
            r#as: None,
            edge_group: None,
            work: Some(&work),
            mock: None,
            dry_run: false,
            yes: true,
            table: true,
        };
        let r = backout_with(&repo, &o, &mut exec).unwrap();
        assert_eq!(r.exit, EXIT_REFUSED);
        let shown = after_the_view(&r);
        assert!(
            shown.contains("GB-223") && shown.contains("BLOCKED"),
            "{shown}"
        );
        assert!(shown.contains("nothing was changed"), "its fix: {shown}");
    }

    /// A survey that finds a resource another peering holds stops the back-out
    /// after its plan view; in table mode the refusal, its code and what it
    /// found are printed after the view.
    #[test]
    fn a_survey_refusal_after_the_plan_view_prints_gb_221_and_why() {
        let d = tempfile::tempdir().unwrap();
        let (repo, work) = stand_in(d.path());
        // No lazy slot storage: the slot recheck does not apply, so the survey's
        // refusal is what stops the run.
        std::fs::remove_file(
            repo.join("ops/ansible/group_vars/zagros_hosts/zenoh-lazy-storage.yml"),
        )
        .unwrap();
        let w = work.clone();
        let mut exec = move |_: &Path, _: &str| -> Result<bool> {
            let survey = Path::new(&w).join("backout/survey");
            std::fs::create_dir_all(&survey).unwrap();
            std::fs::write(
                survey.join("edge-x.json"),
                r#"{"host":"edge-x","peering":"hello-ally","rows":[
                  {"component":"tunnel","resource":"interface wg-fed0","state":"not-ours","action":"kept","note":"other:xab"}]}"#,
            )
            .unwrap();
            Ok(true)
        };
        let o = Options {
            partner: "hello-ally",
            env: None,
            r#as: None,
            edge_group: None,
            work: Some(&work),
            mock: None,
            dry_run: false,
            yes: true,
            table: true,
        };
        let r = backout_with(&repo, &o, &mut exec).unwrap();
        assert_eq!(r.exit, EXIT_REFUSED, "{:?}", r.checks);
        let shown = after_the_view(&r);
        assert!(shown.contains("GB-221"), "{shown}");
        assert!(
            shown.contains("other:xab"),
            "what the survey found: {shown}"
        );
    }

    /// Our core router's leaf, holding this peering's leaf with no admission
    /// record of what was there before (placed by hand, say), stops the
    /// back-out with its own code after the plan view: the plan shows the
    /// leaf as undecided, never as absent, and the row says what to decide.
    /// Nothing is removed.
    #[test]
    fn a_core_leaf_with_no_record_of_what_was_there_stops_with_gb_293() {
        let d = tempfile::tempdir().unwrap();
        let (repo, work) = stand_in(d.path());
        std::fs::remove_file(
            repo.join("ops/ansible/group_vars/zagros_hosts/zenoh-lazy-storage.yml"),
        )
        .unwrap();
        let w = work.clone();
        let ran = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = ran.clone();
        let mut exec = move |_: &Path, cmd: &str| -> Result<bool> {
            seen.borrow_mut().push(cmd.to_string());
            let survey = Path::new(&w).join("backout/survey");
            std::fs::create_dir_all(&survey).unwrap();
            std::fs::write(
                survey.join("core-x.json"),
                r#"{"host":"core-x","peering":"hello-ally","rows":[
                  {"component":"edge router","resource":"container goat-zenoh-edge-hello-ally","state":"present","action":"remove","note":""},
                  {"component":"core leaf","resource":"/state/zagros-leaves/router-cert.pem","state":"unknown","action":"kept","note":"holds this peering's leaf, and no admission run in /w/admission recorded what was there before; nothing is changed: decide by hand"}]}"#,
            )
            .unwrap();
            Ok(true)
        };
        let o = Options {
            partner: "hello-ally",
            env: None,
            r#as: None,
            edge_group: None,
            work: Some(&work),
            mock: None,
            dry_run: false,
            yes: true,
            table: true,
        };
        let r = backout_with(&repo, &o, &mut exec).unwrap();
        assert_eq!(r.exit, EXIT_REFUSED, "{:?}", r.checks);
        let shown = after_the_view(&r);
        assert!(shown.contains("GB-293"), "{shown}");
        assert!(!shown.contains("GB-221"), "not another peering's: {shown}");
        assert!(
            shown.contains("/state/zagros-leaves/router-cert.pem"),
            "the leaf it names: {shown}"
        );
        assert!(
            shown.contains("put back") && shown.contains("remove"),
            "what to decide: {shown}"
        );
        assert_eq!(
            ran.borrow().len(),
            1,
            "only the survey ran: {:?}",
            ran.borrow()
        );
    }

    #[test]
    fn the_back_out_reads_the_same_inventories_as_the_forward_path() {
        // A nothing-hand-written site: allocate rendered peering-<edge group>.ini
        // and there is no peering-edges.ini. The forward path (admit.rs) passes
        // every per-peering file; the back-out must reach the same hosts.
        let d = tempfile::tempdir().unwrap();
        let inv = d.path().join("ops/ansible/inventory");
        std::fs::create_dir_all(&inv).unwrap();
        std::fs::write(
            inv.join("peering-xac_edge.ini"),
            "[xac_edge]\nedge-1\n[xac_core]\ncore-1\n",
        )
        .unwrap();
        std::fs::write(inv.join("peering-xab_edge.ini"), "[xab_edge]\nedge-2\n").unwrap();
        let t = target(&opts("xac")).unwrap();
        let cmd = play_cmd(d.path(), &t, &[]);
        assert!(
            cmd.contains(&format!(
                " {} ",
                crate::federate::plan::inventory_args(d.path())
            )),
            "{cmd}"
        );
        assert!(
            cmd.contains("-i 'inventory/peering-xab_edge.ini' -i 'inventory/peering-xac_edge.ini'"),
            "{cmd}"
        );
    }

    #[test]
    fn a_survey_no_host_answered_is_refused_while_the_peering_has_an_agreement() {
        let d = tempfile::tempdir().unwrap();
        let (repo, work) = stand_in(d.path());
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(
            Path::new(&work).join("agreement.json"),
            r#"{"parties":[{"sovereign_id":"xaa"},{"sovereign_id":"hello-ally"}]}"#,
        )
        .unwrap();
        let ran = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let r2 = ran.clone();
        // Ansible matched no host: the play "passes" and writes no record.
        let mut exec = move |_: &Path, cmd: &str| -> Result<bool> {
            r2.borrow_mut().push(cmd.to_string());
            Ok(true)
        };
        for dry_run in [true, false] {
            ran.borrow_mut().clear();
            let o = Options {
                partner: "hello-ally",
                env: None,
                r#as: None,
                edge_group: None,
                work: Some(&work),
                mock: None,
                dry_run,
                yes: true,
                table: false,
            };
            let r = backout_with(&repo, &o, &mut exec).unwrap();
            assert!(!r.ok, "dry_run={dry_run}");
            assert_eq!(r.exit, EXIT_REFUSED);
            let row = r
                .checks
                .iter()
                .find(|c| c.name == "survey")
                .expect("a survey row");
            assert!(
                row.detail.contains("GB-222") && row.detail.contains("no host"),
                "{}",
                row.detail
            );
            assert_eq!(
                ran.borrow().len(),
                1,
                "only the survey ran: {:?}",
                ran.borrow()
            );
        }
        // Without an agreement in the working folder, nothing of the peering
        // was ever deployed from here, and an empty survey is not a refusal.
        std::fs::remove_file(Path::new(&work).join("agreement.json")).unwrap();
        let o = Options {
            partner: "hello-ally",
            env: None,
            r#as: None,
            edge_group: None,
            work: Some(&work),
            mock: None,
            dry_run: true,
            yes: true,
            table: false,
        };
        let r = backout_with(&repo, &o, &mut exec).unwrap();
        assert!(r.checks.iter().all(|c| !c.detail.contains("GB-222")));
    }

    /// A core admitted through the goat-zenoh role keeps its files where the
    /// role's group resolves them; the back-out must read those, the files
    /// admission wrote, not paths from the peering core group's own vars.
    pub(super) fn role_core_checkout() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (rel, text) in [
            ("ops/ansible/roles/goat-zenoh/defaults/main.yml", "zenoh_router_image: \"x\"\nzenoh_stack: \"{{ site_id }}-zenoh\"\ngoat_zenoh_config_path: \"/etc/{{ zenoh_stack }}/config.json5\"\ngoat_zenoh_acl_seed_path: \"/etc/{{ zenoh_stack }}/config.seed.json5\"\ngoat_zenoh_acl_org_path: \"/etc/{{ zenoh_stack }}/acl-org-fragment.json5\"\ngoat_zenoh_tls_dir: \"/etc/{{ zenoh_stack }}/tls\"\ngoat_zenoh_storage_path: \"/var/lib/{{ zenoh_stack }}/rocksdb\"\nzenoh_sovereign_peerings: []\n"),
            ("ops/ansible/zenoh-deploy.yml", "- hosts: \"{{ target | mandatory }}\"\n"),
            ("ops/pins/fleet-pins.yaml", "components:\n  zenoh-router:\n    var: zenoh_router_image\n    ledger_component: xaa-zenoh\n    deploy_playbook: zenoh-deploy.yml\n"),
            ("ops/ansible/inventory/core-router.ini", "[core_router]\nxaa-core ansible_host=192.0.2.10\n"),
            ("ops/ansible/group_vars/core_router/zenoh.yml", "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: xaa\n"),
        ] {
            let f = d.path().join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        d
    }

    /// A goat-zenoh role core admitted with no route of its own, its leaf
    /// paths declared by the role's group; admission placed our core's router
    /// leaf there, on this machine, over `prior` (or where nothing was). The
    /// back-out runs with every play answering that nothing of the peering is
    /// left; returns the plays it ran, the two leaf paths and the report.
    fn role_leaf_back_out(
        prior: Option<&[u8]>,
    ) -> (Vec<String>, PathBuf, PathBuf, Report, tempfile::TempDir) {
        role_back_out(prior, None, false)
    }

    /// As `role_leaf_back_out`, with the role group's `peerings.yml` holding
    /// `peerings` when given (the file admission writes the partner into).
    fn role_back_out(
        prior: Option<&[u8]>,
        peerings: Option<&str>,
        drop_fails: bool,
    ) -> (Vec<String>, PathBuf, PathBuf, Report, tempfile::TempDir) {
        role_back_out_with(prior, peerings, drop_fails, &[])
    }

    thread_local! {
        /// The row the core host's survey reports for its live configuration
        /// (federation-absent.yml on a slot-pool core), every survey alike.
        /// (before the role's deploy, after it).
        static LIVE_ROW: std::cell::RefCell<Option<(&'static str, &'static str)>> = const { std::cell::RefCell::new(None) };
    }

    /// As `role_back_out`, with more files of the role group's group_vars
    /// (`(file name, text)` in group_vars/core_router/).
    fn role_back_out_with(
        prior: Option<&[u8]>,
        peerings: Option<&str>,
        drop_fails: bool,
        more: &[(&str, &str)],
    ) -> (Vec<String>, PathBuf, PathBuf, Report, tempfile::TempDir) {
        let d = tempfile::tempdir().unwrap();
        let (repo, work) = stand_in(d.path());
        let role = role_core_checkout();
        for rel in [
            "ops/ansible/roles/goat-zenoh/defaults/main.yml",
            "ops/ansible/zenoh-deploy.yml",
            "ops/pins/fleet-pins.yaml",
            "ops/ansible/inventory/core-router.ini",
            "ops/ansible/group_vars/core_router/zenoh.yml",
        ] {
            let to = repo.join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(role.path().join(rel), &to).unwrap();
        }
        if let Some(text) = peerings {
            std::fs::write(
                repo.join("ops/ansible/group_vars/core_router/peerings.yml"),
                text,
            )
            .unwrap();
        }
        for (name, text) in more {
            std::fs::write(
                repo.join("ops/ansible/group_vars/core_router").join(name),
                text,
            )
            .unwrap();
        }
        let leaves = d.path().join("xaa-leaves");
        std::fs::create_dir_all(&leaves).unwrap();
        let (cert, key) = (
            leaves.join("router-cert.pem"),
            leaves.join("router-key.pem"),
        );
        std::fs::write(
            repo.join("ops/ansible/group_vars/core_router/leaf.yml"),
            format!(
                "zenoh_router_leaf_cert_path: \"{}\"\nzenoh_router_leaf_key_path: \"{}\"\n",
                cert.display(),
                key.display()
            ),
        )
        .unwrap();
        let pki = Path::new(&work).join("pki");
        std::fs::create_dir_all(&pki).unwrap();
        std::fs::write(pki.join("core.pem"), b"CERT-OF-HELLO-ALLY").unwrap();
        std::fs::write(pki.join("core-key.pem"), b"KEY-OF-HELLO-ALLY").unwrap();
        if let Some(p) = prior {
            std::fs::write(&cert, p).unwrap();
            std::fs::write(&key, p).unwrap();
        }
        let mut backups = Vec::new();
        journal_run(Path::new(&work), "run-20261112T000000Z-1");
        let bdir = Path::new(&work).join("admission/run-20261112T000000Z-1/backup");
        crate::federate::admit::publish(b"CERT-OF-HELLO-ALLY", &cert, &mut backups, &bdir).unwrap();
        crate::federate::admit::publish(b"KEY-OF-HELLO-ALLY", &key, &mut backups, &bdir).unwrap();
        let w = work.clone();
        let ran = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let r2 = ran.clone();
        let deployed = std::cell::Cell::new(false);
        let mut exec = move |_: &Path, cmd: &str| -> Result<bool> {
            r2.borrow_mut().push(cmd.to_string());
            if cmd.contains("zenoh-deploy.yml") && !cmd.contains("--check") {
                deployed.set(true);
            }
            let survey = Path::new(&w).join("backout/survey");
            std::fs::create_dir_all(&survey).unwrap();
            let rows = LIVE_ROW
                .with(|l| *l.borrow())
                .map(|(b, a)| if deployed.get() { a } else { b })
                .unwrap_or("");
            std::fs::write(
                survey.join("core-x.json"),
                format!(r#"{{"host":"core-x","peering":"hello-ally","rows":[{rows}]}}"#),
            )
            .unwrap();
            Ok(!(drop_fails
                && cmd.contains("goat_zenoh_drop_partner_store")
                && !cmd.contains("--check")))
        };
        let o = Options {
            partner: "hello-ally",
            env: None,
            r#as: None,
            edge_group: None,
            work: Some(&work),
            mock: None,
            dry_run: false,
            yes: true,
            table: false,
        };
        let r = backout_with(&repo, &o, &mut exec).unwrap();
        let ran = ran.borrow().clone();
        (ran, cert, key, r, d)
    }

    #[test]
    fn the_router_leaf_on_a_role_core_without_fed_core_acl_org_is_taken_back() {
        // Something was there: both paths get it back, and the role's play,
        // dry run then deploy, delivers it to the core host as admission's
        // role play delivered the peering's leaf.
        let (ran, cert, key, r, _d) = role_leaf_back_out(Some(b"THE-LEAF-BEFORE"));
        assert_eq!(
            std::fs::read(&cert).unwrap(),
            b"THE-LEAF-BEFORE",
            "{:?}",
            r.checks
        );
        assert_eq!(
            std::fs::read(&key).unwrap(),
            b"THE-LEAF-BEFORE",
            "{:?}",
            r.checks
        );
        assert!(
            r.checks.iter().find(|c| c.name == "converged").unwrap().ok,
            "{:?}",
            r.checks
        );
        let plays: Vec<&String> = ran
            .iter()
            .filter(|c| c.contains("zenoh-deploy.yml"))
            .collect();
        assert_eq!(plays.len(), 2, "the role's dry run and deploy: {ran:?}");
        assert!(
            plays[0].contains("--check") && !plays[1].contains("--check"),
            "{plays:?}"
        );
        assert!(
            ran.iter()
                .all(|c| !c.contains("peering_backout_core_leaf_remove")),
            "{ran:?}"
        );
        // Nothing was there: both are removed here, the role's play is not run
        // (it refuses a controller with no leaf), and every back-out play is
        // told to delete the host's copy in the role's TLS folder.
        let (ran, cert, key, r, _d) = role_leaf_back_out(None);
        assert!(!cert.exists(), "{:?}", r.checks);
        assert!(
            !key.exists(),
            "no private key is left behind: {:?}",
            r.checks
        );
        assert!(
            r.checks.iter().find(|c| c.name == "converged").unwrap().ok,
            "{:?}",
            r.checks
        );
        assert!(
            ran.iter().all(|c| !c.contains("zenoh-deploy.yml")),
            "{ran:?}"
        );
        let backout: Vec<&String> = ran
            .iter()
            .filter(|c| c.contains("peering-backout.yml"))
            .collect();
        assert!(!backout.is_empty());
        for c in backout {
            assert!(
                c.contains("-e peering_backout_core_leaf_remove='true'")
                    && c.contains("-e peering_backout_core_tls_dir='/etc/xaa-zenoh/tls'"),
                "{c}"
            );
        }
    }

    #[test]
    fn on_a_role_core_the_partner_leaves_the_roles_list_and_its_store_is_dropped() {
        // ADR 1234: the back-out takes the partner's entry out of the file
        // admission wrote it into, keeping every other line, then runs the
        // role's play (dry run, then deploy), which restarts the router without
        // the partner's store and only then deletes that store's directory.
        let before = "# Each partner this core admits.\nzenoh_sovereign_peerings:\n- sovereign: hello-ally\n  cn: fed.hello-ally.zagros.01\n- sovereign: xab\n  cn: fed.xab.zagros.01\nzenoh_from_retention_days: 7 # kept as written\n";
        let (ran, _cert, _key, r, d) = role_back_out(Some(b"THE-LEAF-BEFORE"), Some(before), false);
        let file = d
            .path()
            .join("repo/ops/ansible/group_vars/core_router/peerings.yml");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "# Each partner this core admits.\nzenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.zagros.01\nzenoh_from_retention_days: 7 # kept as written\n",
            "{:?}",
            r.checks
        );
        let drops: Vec<&String> = ran
            .iter()
            .filter(|c| c.contains("goat_zenoh_drop_partner_store"))
            .collect();
        assert_eq!(
            drops.len(),
            3,
            "the role's dry run and deploy, then the store's own play: {ran:?}"
        );
        assert!(
            drops[0].contains("--check") && !drops[1].contains("--check"),
            "{drops:?}"
        );
        for c in &drops[..2] {
            assert!(
                c.contains("zenoh-deploy.yml")
                    && c.contains("-e goat_zenoh_drop_partner_store='hello-ally'"),
                "{c}"
            );
        }
        assert!(
            drops[2].contains("zenoh-drop-partner-store.yml")
                && !drops[2].contains("--check")
                && drops[2].contains("-e goat_zenoh_drop_partner_store='hello-ally'")
                && drops[2].contains("-e goat_zenoh_storage_path='/var/lib/xaa-zenoh/rocksdb'")
                && drops[2].contains("-e goat_zenoh_config_path='/etc/xaa-zenoh/config.json5'")
                && drops[2].contains("-e zenoh_stack='xaa-zenoh'")
                && drops[2].contains("-e target='core_router'"),
            "{}",
            drops[2]
        );
        let core = ran
            .iter()
            .position(|c| c.contains("peering_backout_apply"))
            .expect("the removal play");
        let first = ran
            .iter()
            .position(|c| c.contains("goat_zenoh_drop_partner_store"))
            .unwrap();
        assert!(core < first, "the edge goes first: {ran:?}");
        assert!(
            r.checks.iter().find(|c| c.name == "converged").unwrap().ok,
            "{:?}",
            r.checks
        );
        // The last partner: the list is left empty, not dropped.
        let only =
            "zenoh_sovereign_peerings:\n- sovereign: hello-ally\n  cn: fed.hello-ally.zagros.01\n";
        let (_ran, _c, _k, r, d) = role_back_out(Some(b"THE-LEAF-BEFORE"), Some(only), false);
        assert_eq!(
            std::fs::read_to_string(
                d.path()
                    .join("repo/ops/ansible/group_vars/core_router/peerings.yml")
            )
            .unwrap(),
            "zenoh_sovereign_peerings: []\n",
            "{:?}",
            r.checks
        );
    }

    /// Issue 1921: a goat-zenoh role core in per-uuid-slot-pool mode keeps no
    /// org fragment. The back-out reads none (the play is told the core is a
    /// slot-pool core and writes one row), surveys the partner's entry in the
    /// role's list, takes it out and runs the role's play, dry run then
    /// deploy, which restarts the router without the partner, and converges.
    #[test]
    fn on_a_slot_pool_role_core_the_back_out_needs_no_org_fragment() {
        let mode = [("mode.yml", "zenoh_identity_model: per-uuid-slot-pool\n")];
        let before = "zenoh_sovereign_peerings:\n- sovereign: hello-ally\n  cn: fed.hello-ally.zagros.01\n- sovereign: xab\n  cn: fed.xab.zagros.01\n";
        let (ran, _c, _k, r, d) =
            role_back_out_with(Some(b"THE-LEAF-BEFORE"), Some(before), false, &mode);
        let plays: Vec<&String> = ran
            .iter()
            .filter(|c| c.contains("peering-backout.yml"))
            .collect();
        assert!(!plays.is_empty(), "{ran:?}");
        for c in &plays {
            assert!(
                c.contains("-e peering_backout_core_slot_pool='true'")
                    && !c.contains("peering_backout_core_org")
                    && !c.contains("peering_backout_core_seed"),
                "no org fragment is read on a slot-pool core: {c}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(
                d.path()
                    .join("repo/ops/ansible/group_vars/core_router/peerings.yml")
            )
            .unwrap(),
            "zenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.zagros.01\n",
            "{:?}",
            r.checks
        );
        let role: Vec<&String> = ran
            .iter()
            .filter(|c| {
                c.contains("zenoh-deploy.yml") && c.contains("goat_zenoh_drop_partner_store")
            })
            .collect();
        assert_eq!(
            role.len(),
            2,
            "the role's dry run, then the deploy that restarts: {ran:?}"
        );
        assert!(
            role[0].contains("--check") && !role[1].contains("--check"),
            "{role:?}"
        );
        assert!(
            r.checks.iter().any(|c| c.name == "resource"
                && c.detail.contains("driver  core admission  zenoh_sovereign_peerings[sovereign=hello-ally] in ops/ansible/group_vars/core_router/peerings.yml  present  remove")),
            "the survey shows the entry to remove: {:?}",
            r.checks
        );
        assert!(
            r.checks.iter().find(|c| c.name == "converged").unwrap().ok,
            "{:?}",
            r.checks
        );
        assert_eq!(r.exit, EXIT_OK, "{:?}", r.checks);

        // The partner declared in another of the group's files, where
        // admission does not write: kept, and the back-out does not converge.
        let by_hand = [
            mode[0],
            (
                "by-hand.yml",
                "zenoh_sovereign_peerings:\n- sovereign: hello-ally\n  cn: fed.hello-ally.zagros.01\n",
            ),
        ];
        let (ran, _c, _k, r, _d) =
            role_back_out_with(Some(b"THE-LEAF-BEFORE"), None, false, &by_hand);
        assert!(
            ran.iter()
                .all(|c| !c.contains("goat_zenoh_drop_partner_store")),
            "{ran:?}"
        );
        let row = r.checks.iter().find(|c| c.name == "converged").unwrap();
        assert!(!row.ok && row.detail.contains("(GB-227)"), "{row:?}");
        assert!(
            r.checks.iter().any(|c| c.name == "resource"
                && c.detail.contains("zenoh_sovereign_peerings[sovereign=hello-ally] in ops/ansible/group_vars/core_router/by-hand.yml  present  kept")),
            "{:?}",
            r.checks
        );
    }

    /// Review finding: on a slot-pool core the play is told where the live
    /// configuration is and the partner's CN, and the back-out converges only
    /// when the core host reports no rule of the partner in it.
    #[test]
    fn a_slot_pool_back_out_converges_only_when_the_live_configuration_drops_the_partner() {
        let mode = [("mode.yml", "zenoh_identity_model: per-uuid-slot-pool\n")];
        let before =
            "zenoh_sovereign_peerings:\n- sovereign: hello-ally\n  cn: fed.hello-ally.zagros.01\n";
        let (ran, _c, _k, r, _d) =
            role_back_out_with(Some(b"THE-LEAF-BEFORE"), Some(before), false, &mode);
        let plays: Vec<&String> = ran
            .iter()
            .filter(|c| c.contains("peering-backout.yml"))
            .collect();
        assert!(!plays.is_empty(), "{ran:?}");
        for c in &plays {
            assert!(
                c.contains("-e peering_backout_core_config='/etc/xaa-zenoh/config.json5'")
                    && c.contains("-e peering_backout_core_partner_cn='fed.hello-ally.zagros.01'"),
                "{c}"
            );
        }
        assert!(
            r.checks.iter().find(|c| c.name == "converged").unwrap().ok,
            "{:?}",
            r.checks
        );
        // The router still loads the partner's rules after the role's run.
        const PRESENT: &str = r#"{"component":"core admission","resource":"live configuration /etc/xaa-zenoh/config.json5","state":"present","action":"remove","note":"per-uuid-slot-pool: the router loads rules of hello-ally"}"#;
        const UNKNOWN: &str = r#"{"component":"core admission","resource":"live configuration /etc/xaa-zenoh/config.json5","state":"unknown","action":"kept","note":"not readable"}"#;
        // The router still loads the partner's rules after the role's run;
        // or the survey after it cannot read the live configuration.
        for after in [PRESENT, UNKNOWN] {
            LIVE_ROW.with(|l| *l.borrow_mut() = Some((PRESENT, after)));
            let (_ran, _c, _k, r, _d) =
                role_back_out_with(Some(b"THE-LEAF-BEFORE"), Some(before), false, &mode);
            LIVE_ROW.with(|l| *l.borrow_mut() = None);
            let row = r.checks.iter().find(|c| c.name == "converged").unwrap();
            assert!(
                !row.ok && row.detail.contains("GB-225"),
                "{after}: {:?}",
                r.checks
            );
            assert_ne!(r.exit, EXIT_OK, "{:?}", r.checks);
        }
    }

    /// The back-out resolves the role's paths as admission does: the core
    /// machine's variables from the inventory, else the role's defaults.
    #[test]
    fn the_back_out_takes_the_roles_paths_as_the_core_machine_resolves_them() {
        let mode = [("mode.yml", "zenoh_identity_model: per-uuid-slot-pool\n")];
        let before =
            "zenoh_sovereign_peerings:\n- sovereign: hello-ally\n  cn: fed.hello-ally.zagros.01\n";
        let vars: serde_json::Map<String, serde_json::Value> = [
            ("zenoh_identity_model", "per-uuid-slot-pool"),
            ("zenoh_stack", "zfab"),
            ("goat_zenoh_storage_path", "/srv/zfab/rocksdb"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.to_string())))
        .collect();
        crate::federate::admit_role::set_test_host_vars(Some(Ok(vars)));
        crate::federate::admit_role::set_test_inventory_list(Some(
            serde_json::json!({"core_router": {"hosts": ["xaa-core"]}}),
        ));
        let (ran, _c, _k, r, _d) =
            role_back_out_with(Some(b"THE-LEAF-BEFORE"), Some(before), false, &mode);
        crate::federate::admit_role::set_test_host_vars(None);
        crate::federate::admit_role::set_test_inventory_list(None);
        let drop: Vec<&String> = ran
            .iter()
            .filter(|c| c.contains("zenoh-drop-partner-store.yml"))
            .collect();
        assert_eq!(drop.len(), 1, "{ran:?} {:?}", r.checks);
        for want in [
            "-e goat_zenoh_storage_path='/srv/zfab/rocksdb'",
            "-e goat_zenoh_config_path='/etc/zfab/config.json5'",
            "-e zenoh_stack='zfab'",
        ] {
            assert!(drop[0].contains(want), "{want}: {}", drop[0]);
        }
        assert!(
            ran.iter().any(|c| c.contains("peering-backout.yml")
                && c.contains("-e peering_backout_core_config='/etc/zfab/config.json5'")),
            "{ran:?}"
        );
    }

    /// A sovereign id or CN outside the grammar in the core's peerings stops
    /// the slot-pool back-out before the play.
    #[test]
    fn a_bad_sovereign_id_in_the_peerings_stops_the_slot_pool_back_out() {
        let mode = [("mode.yml", "zenoh_identity_model: per-uuid-slot-pool\n")];
        let before = "zenoh_sovereign_peerings:\n- sovereign: hello-ally\n  cn: fed.hello-ally.zagros.01\n- sovereign: Xac\n  cn: fed.xac.zagros.01\n";
        let r = std::panic::catch_unwind(|| {
            role_back_out_with(Some(b"THE-LEAF-BEFORE"), Some(before), false, &mode)
        });
        let msg = match r {
            Err(p) => p.downcast_ref::<String>().cloned().unwrap_or_default(),
            Ok((ran, _, _, r, _)) => format!("{ran:?} {:?}", r.checks),
        };
        assert!(msg.contains("'Xac'") && msg.contains("GB-221"), "{msg}");
    }

    /// A bad key expression in another partner's entry still stops the
    /// back-out (the role renders it raw), and the refusal names the file,
    /// the entry and the field to correct.
    #[test]
    fn a_bad_key_expression_in_another_entry_is_named_by_entry_and_field() {
        let mode = [("mode.yml", "zenoh_identity_model: per-uuid-slot-pool\n")];
        let before = "zenoh_sovereign_peerings:\n- sovereign: hello-ally\n  cn: fed.hello-ally.zagros.01\n- sovereign: xac\n  cn: fed.xac.zagros.01\n  release_key_exprs: ['a b']\n";
        let r = std::panic::catch_unwind(|| {
            role_back_out_with(Some(b"THE-LEAF-BEFORE"), Some(before), false, &mode)
        });
        let msg = match r {
            Err(p) => p.downcast_ref::<String>().cloned().unwrap_or_default(),
            Ok((ran, _, _, r, _)) => format!("{ran:?} {:?}", r.checks),
        };
        assert!(
            msg.contains("GB-221")
                && msg.contains("sovereign xac")
                && msg.contains("release_key_exprs")
                && msg.contains("group_vars/core_router/peerings.yml"),
            "{msg}"
        );
    }

    #[test]
    fn a_store_drop_that_fails_puts_the_partner_back_in_the_list() {
        // The role kept the store (it refuses while the router still serves
        // it): the list is as it was, so running the back-out again repeats
        // the step, and the run is not converged, naming GB-270.
        let before =
            "zenoh_sovereign_peerings:\n- sovereign: hello-ally\n  cn: fed.hello-ally.zagros.01\n";
        let (_ran, _c, _k, r, d) = role_back_out(Some(b"THE-LEAF-BEFORE"), Some(before), true);
        assert_eq!(
            std::fs::read_to_string(
                d.path()
                    .join("repo/ops/ansible/group_vars/core_router/peerings.yml")
            )
            .unwrap(),
            before,
            "{:?}",
            r.checks
        );
        let row = r.checks.iter().find(|c| c.name == "core store").unwrap();
        assert!(!row.ok && row.detail.contains("(GB-270)"), "{row:?}");
        assert_eq!(r.exit, EXIT_NOT_CONVERGED, "{:?}", r.checks);
    }

    #[test]
    fn a_role_core_that_does_not_list_the_partner_runs_no_store_drop() {
        let (ran, _c, _k, r, _d) = role_back_out(
            Some(b"THE-LEAF-BEFORE"),
            Some("zenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.zagros.01\n"),
            false,
        );
        assert!(
            ran.iter()
                .all(|c| !c.contains("goat_zenoh_drop_partner_store")),
            "{ran:?}"
        );
        assert!(
            r.checks.iter().find(|c| c.name == "converged").unwrap().ok,
            "{:?}",
            r.checks
        );
    }

    /// Admission through the deployment's own route (FED_CORE_ACL_ORG, with
    /// FED_CORE_ACL_SEED/OUT, restarted by FED_CORE_RESTART or FED_CORE_PLAY on
    /// FED_CORE_GROUP) keeps our core's files on the driver. The back-out
    /// follows the same route: it surveys those files, places the candidate,
    /// dry-runs and restarts the way admission did, and the files are what they
    /// were before the peering, byte for byte.
    pub(super) struct RouteCase {
        pub(super) dir: tempfile::TempDir,
        pub(super) vars: BTreeMap<String, String>,
        before_org: String,
        before_live: Option<String>,
        pub(super) repo: PathBuf,
    }

    impl RouteCase {
        pub(super) fn work(&self) -> PathBuf {
            self.dir.path().join("peerings/xab")
        }
    }

    /// Admission placing our core router's leaf (FED_CORE_CERT/KEY) from
    /// phase 8's pki/core.pem and core-key.pem, with a backup of what was at
    /// each path before, as admit.rs `publish` keeps it.
    pub(super) fn place_leaf(c: &mut RouteCase, prior: Option<&[u8]>) {
        let leaves = c.dir.path().join("leaves");
        std::fs::create_dir_all(&leaves).unwrap();
        if let Some(p) = prior {
            std::fs::write(leaves.join("router-cert.pem"), p).unwrap();
            std::fs::write(leaves.join("router-key.pem"), p).unwrap();
        }
        place_leaf_over(c);
    }

    /// [`place_leaf`] over whatever the leaf paths already hold.
    fn place_leaf_over(c: &mut RouteCase) {
        let pki = c.work().join("pki");
        std::fs::create_dir_all(&pki).unwrap();
        std::fs::write(pki.join("core.pem"), b"CERT-OF-XAB").unwrap();
        std::fs::write(pki.join("core-key.pem"), b"KEY-OF-XAB").unwrap();
        let leaves = c.dir.path().join("leaves");
        std::fs::create_dir_all(&leaves).unwrap();
        let (cert, key) = (
            leaves.join("router-cert.pem"),
            leaves.join("router-key.pem"),
        );
        let mut backups = Vec::new();
        journal_run(&c.work(), "run-20261112T000000Z-1");
        let bdir = c.work().join("admission/run-20261112T000000Z-1/backup");
        crate::federate::admit::publish(b"CERT-OF-XAB", &cert, &mut backups, &bdir).unwrap();
        crate::federate::admit::publish(b"KEY-OF-XAB", &key, &mut backups, &bdir).unwrap();
        c.vars
            .insert("FED_CORE_CERT".into(), cert.display().to_string());
        c.vars
            .insert("FED_CORE_KEY".into(), key.display().to_string());
    }

    const SEED: &str = "{\n  // BEGIN: per-vendor storages\n  // END: per-vendor storages\n  // BEGIN: per-vendor write rules\n  // END: per-vendor write rules\n  // BEGIN: per-vendor subjects\n  // END: per-vendor subjects\n  // BEGIN: per-vendor policies\n  // END: per-vendor policies\n}\n";
    const BEFORE_ORG: &str = "##ACL-ORG-REGION storages\n##ACL-ORG-REGION write-rules\n      { id: \"vendor-a\", messages: [\"put\"], flows: [\"ingress\"], permission: \"allow\", key_exprs: [\"vendor/a/**\"] },\n##ACL-ORG-REGION subjects\n##ACL-ORG-REGION policies\n";
    const FRAGMENT: &str = "##ACL-ORG-REGION storages\n##ACL-ORG-REGION write-rules\n      {\n        id: \"fed-w-xab\",\n        messages: [\"put\", \"delete\"],\n        flows: [\"ingress\"],\n        permission: \"allow\",\n        key_exprs: [\n          \"from/xab/**\",\n        ],\n      },\n##ACL-ORG-REGION subjects\n      {\n        id: \"fed-xab\",\n        cert_common_names: [\"fed.xab.xaa.01\"],\n      },\n##ACL-ORG-REGION policies\n      { rules: [\"fed-w-xab\"], subjects: [\"fed-xab\"] },\n";

    pub(super) fn real() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn assemble(seed: &Path, org: &Path, out: &Path) {
        let st = std::process::Command::new("python3")
            .arg(real().join("ops/ansible/roles/goat-zenoh/files/acl-assemble.py"))
            .args(["assemble", "--seed"])
            .arg(seed)
            .arg("--org")
            .arg(org)
            .arg("--out")
            .arg(out)
            .status()
            .unwrap();
        assert!(st.success());
    }

    /// A core admitted xab on the driver's files, as admission writes them.
    pub(super) fn admitted(with_seed: bool, route: &[(&str, &str)]) -> RouteCase {
        let dir = tempfile::tempdir().unwrap();
        let org = dir.path().join("org.json5");
        std::fs::write(&org, BEFORE_ORG).unwrap();
        let mut vars: BTreeMap<String, String> = BTreeMap::new();
        vars.insert("FED_CORE_ACL_ORG".into(), org.display().to_string());
        let mut before_live = None;
        if with_seed {
            let seed = dir.path().join("seed.json5");
            let out = dir.path().join("config.json5");
            std::fs::write(&seed, SEED).unwrap();
            assemble(&seed, &org, &out);
            before_live = Some(std::fs::read_to_string(&out).unwrap());
            vars.insert("FED_CORE_ACL_SEED".into(), seed.display().to_string());
            vars.insert("FED_CORE_ACL_OUT".into(), out.display().to_string());
        }
        // Admission: admit.rs merge_org, then the assembler.
        let merged = crate::federate::admit::merge_org(BEFORE_ORG, FRAGMENT, "xab").unwrap();
        std::fs::write(&org, &merged).unwrap();
        if with_seed {
            assemble(
                Path::new(&vars["FED_CORE_ACL_SEED"]),
                &org,
                Path::new(&vars["FED_CORE_ACL_OUT"]),
            );
        }
        for (k, v) in route {
            vars.insert(
                k.to_string(),
                v.replace("{log}", &dir.path().join("log").display().to_string()),
            );
        }
        vars.insert("FED_SLOT_CHECK".into(), "skip".into());
        RouteCase {
            dir,
            vars,
            before_org: BEFORE_ORG.into(),
            before_live,
            repo: real(),
        }
    }

    pub(super) fn back_out(c: &RouteCase) -> Vec<String> {
        let var = |k: &str| c.vars.get(k).cloned();
        let core = driver_core(&c.repo, "xab", "zagros", &c.work(), var)
            .unwrap()
            .expect("the deployment's own route");
        let work = c.dir.path().join("backout");
        let rec = driver_survey(&core, "xab", &work.join("survey")).unwrap();
        let s = summarize(&[rec], "xab");
        assert!(s.refused.is_empty(), "{s:?}");
        let digest = s.core_candidate.clone().expect("a candidate to restart on");
        let ran = std::cell::RefCell::new(Vec::new());
        let mut exec = |_: &Path, cmd: &str| -> Result<bool> {
            ran.borrow_mut().push(cmd.to_string());
            // A play is recorded, not run: this checkout's plays reach no host here.
            if cmd.contains("ansible-preflight.sh") {
                return Ok(true);
            }
            Ok(std::process::Command::new("bash")
                .args(["-c", cmd])
                .status()?
                .success())
        };
        driver_apply(
            &c.repo,
            &core,
            "xab",
            &work.join("core-apply"),
            &digest,
            &mut exec,
        )
        .unwrap();
        // Run again: nothing of xab is left, nothing restarts.
        let again = driver_survey(&core, "xab", &work.join("survey-after")).unwrap();
        let left = summarize(&[again], "xab");
        assert!(
            left.core_candidate.is_none() && left.to_remove == 0,
            "{left:?}"
        );
        ran.into_inner()
    }

    #[test]
    fn the_back_out_follows_fed_core_acl_org_with_its_seed_and_restart() {
        let c = admitted(
            true,
            &[
                ("FED_CORE_RESTART", "echo restart >> {log}"),
                ("FED_CORE_DRY_RUN", "echo dry >> {log}"),
            ],
        );
        back_out(&c);
        assert_eq!(
            std::fs::read_to_string(&c.vars["FED_CORE_ACL_ORG"]).unwrap(),
            c.before_org
        );
        assert_eq!(
            std::fs::read_to_string(&c.vars["FED_CORE_ACL_OUT"]).unwrap(),
            c.before_live.clone().unwrap()
        );
        assert_eq!(
            std::fs::read_to_string(c.dir.path().join("log")).unwrap(),
            "dry\nrestart\n"
        );
    }

    #[test]
    fn the_back_out_follows_fed_core_acl_org_alone_when_the_host_assembles() {
        // The role-core shape: a driver copy of the org fragment, carried to the
        // core and assembled there by FED_CORE_RESTART.
        let c = admitted(
            false,
            &[
                ("FED_CORE_RESTART", "echo restart >> {log}"),
                ("FED_CORE_DRY_RUN", "skip"),
            ],
        );
        back_out(&c);
        assert_eq!(
            std::fs::read_to_string(&c.vars["FED_CORE_ACL_ORG"]).unwrap(),
            c.before_org
        );
        assert_eq!(
            std::fs::read_to_string(c.dir.path().join("log")).unwrap(),
            "restart\n"
        );
    }

    #[test]
    fn the_back_out_follows_fed_core_play_on_fed_core_group() {
        let c = admitted(
            true,
            &[
                ("FED_CORE_PLAY", "core-deploy.yml"),
                ("FED_CORE_GROUP", "core_x"),
            ],
        );
        let ran = back_out(&c);
        assert_eq!(
            std::fs::read_to_string(&c.vars["FED_CORE_ACL_ORG"]).unwrap(),
            c.before_org
        );
        let plays: Vec<&String> = ran
            .iter()
            .filter(|r| r.contains("core-deploy.yml"))
            .collect();
        assert_eq!(plays.len(), 2, "a dry run and the deploy: {ran:?}");
        assert!(
            plays[0].contains("--check") && plays.iter().all(|p| p.contains("--limit 'core_x'")),
            "{plays:?}"
        );
    }

    #[test]
    fn the_router_leaf_admission_placed_goes_back_to_what_was_there() {
        // Nothing there before: the leaf and its key are removed.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, None);
        back_out(&c);
        assert!(!Path::new(&c.vars["FED_CORE_CERT"]).exists());
        assert!(
            !Path::new(&c.vars["FED_CORE_KEY"]).exists(),
            "no private key is left behind"
        );
        // Another leaf there before: its bytes come back.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, Some(b"THE-LEAF-BEFORE"));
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
    fn the_leafs_backup_is_found_in_whichever_admission_run_kept_it() {
        // An earlier admission run stopped after the org fragment, before the
        // leaf: its backup folder holds no leaf. The leaf's own backup, the
        // core's previous leaf, is in the later run, and is what comes back.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        journal_run(&c.work(), "run-20261111T000000Z-1");
        let early = c.work().join("admission/run-20261111T000000Z-1/backup");
        std::fs::create_dir_all(&early).unwrap();
        std::fs::write(early.join("0-org.json5"), BEFORE_ORG).unwrap();
        place_leaf(&mut c, Some(b"THE-LEAF-BEFORE"));
        back_out(&c);
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"THE-LEAF-BEFORE"
        );
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_KEY"]).unwrap(),
            b"THE-LEAF-BEFORE"
        );
        // A later admission's backup of this peering's own leaf is not what was
        // there before: the first run placed it where nothing was, so it goes.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, None);
        let mut backups = Vec::new();
        journal_run(&c.work(), "run-20261113T000000Z-1");
        let again = c.work().join("admission/run-20261113T000000Z-1/backup");
        crate::federate::admit::publish(
            b"CERT-OF-XAB",
            Path::new(&c.vars["FED_CORE_CERT"]),
            &mut backups,
            &again,
        )
        .unwrap();
        back_out(&c);
        assert!(!Path::new(&c.vars["FED_CORE_CERT"]).exists());
    }

    #[test]
    fn a_leaf_renewed_after_it_was_placed_where_nothing_was_is_removed() {
        // The first admission placed the leaf where nothing was. Phase 8 then
        // renewed it, and a later admission placed the new leaf, keeping the
        // first one as its backup. That backup is this peering's own old leaf,
        // not what was there before: the earliest admission that touched the
        // path decides, and it found nothing, so the leaf and its key go.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, None);
        let pki = c.work().join("pki");
        std::fs::write(pki.join("core.pem"), b"CERT-OF-XAB-2").unwrap();
        std::fs::write(pki.join("core-key.pem"), b"KEY-OF-XAB-2").unwrap();
        let mut backups = Vec::new();
        journal_run(&c.work(), "run-20261113T000000Z-1");
        let again = c.work().join("admission/run-20261113T000000Z-1/backup");
        for (bytes, var) in [
            (&b"CERT-OF-XAB-2"[..], "FED_CORE_CERT"),
            (&b"KEY-OF-XAB-2"[..], "FED_CORE_KEY"),
        ] {
            crate::federate::admit::publish(bytes, Path::new(&c.vars[var]), &mut backups, &again)
                .unwrap();
        }
        back_out(&c);
        assert!(!Path::new(&c.vars["FED_CORE_CERT"]).exists());
        assert!(
            !Path::new(&c.vars["FED_CORE_KEY"]).exists(),
            "no private key is left behind"
        );
    }

    /// The `core leaf` rows a survey of `c` gives, by path.
    pub(super) fn leaf_rows(c: &RouteCase) -> BTreeMap<String, Row> {
        let var = |k: &str| c.vars.get(k).cloned();
        let core = driver_core(&c.repo, "xab", "zagros", &c.work(), var)
            .unwrap()
            .expect("the deployment's own route");
        let rec = driver_survey(&core, "xab", &c.dir.path().join("probe")).unwrap();
        rec.rows
            .into_iter()
            .filter(|r| r.component == "core leaf")
            .map(|r| (r.resource.clone(), r))
            .collect()
    }

    #[test]
    fn a_rolled_back_admission_leaves_no_record_that_decides_the_back_out() {
        // A first admission placed the leaf where nothing was, then failed and
        // put everything back. Someone else's leaf was placed there; a second
        // admission kept it as its backup and placed ours. The rolled-back run
        // never took effect, so the other leaf is what comes back.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        let pki = c.work().join("pki");
        std::fs::create_dir_all(&pki).unwrap();
        std::fs::write(pki.join("core.pem"), b"CERT-OF-XAB").unwrap();
        std::fs::write(pki.join("core-key.pem"), b"KEY-OF-XAB").unwrap();
        let leaves = c.dir.path().join("leaves");
        std::fs::create_dir_all(&leaves).unwrap();
        let (cert, key) = (
            leaves.join("router-cert.pem"),
            leaves.join("router-key.pem"),
        );
        let admit_run = |run: &str| {
            journal_run(&c.work(), run);
            let mut backups = Vec::new();
            let bdir = c.work().join(format!("admission/{run}/backup"));
            crate::federate::admit::publish(b"CERT-OF-XAB", &cert, &mut backups, &bdir).unwrap();
            crate::federate::admit::publish(b"KEY-OF-XAB", &key, &mut backups, &bdir).unwrap();
            backups
        };
        let first = admit_run("run-20261112T000000Z-1");
        let said = crate::federate::admit::put_back(&first);
        assert!(said.starts_with("every file placed is put back"), "{said}");
        assert!(!cert.exists() && !key.exists());
        std::fs::write(&cert, b"ANOTHER-CERT").unwrap();
        std::fs::write(&key, b"ANOTHER-KEY").unwrap();
        admit_run("run-20261112T000001Z-1");
        c.vars
            .insert("FED_CORE_CERT".into(), cert.display().to_string());
        c.vars
            .insert("FED_CORE_KEY".into(), key.display().to_string());
        back_out(&c);
        assert_eq!(std::fs::read(&cert).unwrap(), b"ANOTHER-CERT");
        assert_eq!(std::fs::read(&key).unwrap(), b"ANOTHER-KEY");
    }

    /// Record admission run `id` in the peering's run journal, after the
    /// runs already there, as `State::open_run` does.
    fn journal_run(work: &Path, id: &str) {
        let mut st = crate::federate::state::State::load(work, "xab").unwrap();
        if st.runs.iter().all(|r| r.id != id) {
            st.runs.push(crate::federate::state::RunEntry {
                id: id.into(),
                stage: "federate".into(),
                started: crate::federate::state::now(),
                ended: String::new(),
                from: 1,
                to: 14,
                resume: false,
                plan: String::new(),
                outcome: String::new(),
                extra: Default::default(),
            });
        }
        st.save(work).unwrap();
    }

    #[test]
    fn admission_runs_are_ordered_by_the_run_journal() {
        // Two runs in one second: the one with the higher pid ran first and
        // placed the leaf where nothing was; the second renewed it and kept
        // the first leaf as its backup. By folder name the second sorts first.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        let pki = c.work().join("pki");
        std::fs::create_dir_all(&pki).unwrap();
        let leaves = c.dir.path().join("leaves");
        std::fs::create_dir_all(&leaves).unwrap();
        let (cert, key) = (
            leaves.join("router-cert.pem"),
            leaves.join("router-key.pem"),
        );
        for (run, n) in [
            ("run-20261112T000000Z-9", ""),
            ("run-20261112T000000Z-10", "-2"),
        ] {
            journal_run(&c.work(), run);
            std::fs::write(pki.join("core.pem"), format!("CERT-OF-XAB{n}")).unwrap();
            std::fs::write(pki.join("core-key.pem"), format!("KEY-OF-XAB{n}")).unwrap();
            let mut backups = Vec::new();
            let bdir = c.work().join(format!("admission/{run}/backup"));
            crate::federate::admit::publish(
                format!("CERT-OF-XAB{n}").as_bytes(),
                &cert,
                &mut backups,
                &bdir,
            )
            .unwrap();
            crate::federate::admit::publish(
                format!("KEY-OF-XAB{n}").as_bytes(),
                &key,
                &mut backups,
                &bdir,
            )
            .unwrap();
        }
        c.vars
            .insert("FED_CORE_CERT".into(), cert.display().to_string());
        c.vars
            .insert("FED_CORE_KEY".into(), key.display().to_string());
        // An admission folder the journal does not list cannot be ordered.
        let stray = c.work().join("admission/run-20261111T000000Z-1/backup");
        std::fs::create_dir_all(&stray).unwrap();
        std::fs::write(stray.join("0-router-cert.pem"), b"A-STRAY-CERT").unwrap();
        let rows = leaf_rows(&c);
        assert_eq!(rows[&c.vars["FED_CORE_CERT"]].state, "unknown", "{rows:?}");
        assert!(
            rows[&c.vars["FED_CORE_CERT"]]
                .note
                .contains("run-20261111T000000Z-1"),
            "{rows:?}"
        );
        std::fs::remove_dir_all(c.work().join("admission/run-20261111T000000Z-1")).unwrap();
        back_out(&c);
        assert!(!cert.exists(), "the first run found nothing there");
        assert!(!key.exists(), "no private key is left behind");
    }

    #[test]
    fn a_certificate_and_key_whose_records_disagree_are_left_as_they_are() {
        // Admission found a certificate there but no key: one would be put
        // back and the other removed, which leaves a leaf that cannot serve.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        let leaves = c.dir.path().join("leaves");
        std::fs::create_dir_all(&leaves).unwrap();
        std::fs::write(leaves.join("router-cert.pem"), b"THE-CERT-BEFORE").unwrap();
        place_leaf_over(&mut c);
        let rows = leaf_rows(&c);
        for var in ["FED_CORE_CERT", "FED_CORE_KEY"] {
            let r = &rows[&c.vars[var]];
            assert_eq!(r.state, "unknown", "{rows:?}");
            assert!(
                r.note.contains("0-router-cert.pem") && r.note.contains("1-router-key.pem.target"),
                "the note names both records: {}",
                r.note
            );
        }
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"CERT-OF-XAB"
        );
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_KEY"]).unwrap(),
            b"KEY-OF-XAB"
        );
    }

    #[test]
    fn a_leaf_another_peering_uses_is_left_in_place() {
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, None);
        // Peering xac minted the same leaf: it is theirs too.
        let other = c.dir.path().join("peerings/xac/pki");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("core.pem"), b"CERT-OF-XAB").unwrap();
        std::fs::write(other.join("core-key.pem"), b"KEY-OF-XAB").unwrap();
        back_out(&c);
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"CERT-OF-XAB"
        );
        // And a leaf that is no longer ours (another admission since) is left.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, None);
        std::fs::write(&c.vars["FED_CORE_CERT"], b"A-LATER-LEAF").unwrap();
        std::fs::write(&c.vars["FED_CORE_KEY"], b"A-LATER-KEY").unwrap();
        back_out(&c);
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"A-LATER-LEAF"
        );
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_KEY"]).unwrap(),
            b"A-LATER-KEY"
        );
    }

    #[test]
    fn a_leaf_half_of_which_now_holds_another_s_bytes_is_left_as_it_is() {
        // The certificate is still ours, with a backup to put back; the key
        // now holds someone else's. Putting the certificate back beside a
        // foreign key, or removing ours beside it, leaves a leaf that cannot
        // serve: both read unknown and nothing changes. A half that is
        // missing stays neutral.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, Some(b"THE-LEAF-BEFORE"));
        std::fs::write(&c.vars["FED_CORE_KEY"], b"SOMEONE-ELSES-KEY").unwrap();
        let rows = leaf_rows(&c);
        for var in ["FED_CORE_CERT", "FED_CORE_KEY"] {
            assert_eq!(rows[&c.vars[var]].state, "unknown", "{rows:?}");
        }
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"CERT-OF-XAB"
        );
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_KEY"]).unwrap(),
            b"SOMEONE-ELSES-KEY"
        );
    }

    #[test]
    fn a_missing_half_whose_record_cannot_be_read_blocks_its_partner() {
        // The key was deleted by hand, and its admission record is corrupt:
        // what was there before is not known, so the certificate is not put
        // back alone. Both read unknown and nothing changes.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, Some(b"THE-LEAF-BEFORE"));
        std::fs::remove_file(&c.vars["FED_CORE_KEY"]).unwrap();
        let bdir = c.work().join("admission/run-20261112T000000Z-1/backup");
        std::fs::write(
            bdir.join("1-router-key.pem.target"),
            format!("{}\nabsen\n", c.vars["FED_CORE_KEY"]),
        )
        .unwrap();
        let rows = leaf_rows(&c);
        for var in ["FED_CORE_CERT", "FED_CORE_KEY"] {
            assert_eq!(rows[&c.vars[var]].state, "unknown", "{rows:?}");
        }
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"CERT-OF-XAB"
        );
        assert!(!Path::new(&c.vars["FED_CORE_KEY"]).exists());
    }

    #[test]
    fn a_missing_half_comes_back_from_its_backup_and_is_neutral_without_one() {
        // The key was deleted by hand after admission. Admission kept what was
        // there before for both halves, so both come back to their backups.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, Some(b"THE-LEAF-BEFORE"));
        std::fs::remove_file(&c.vars["FED_CORE_KEY"]).unwrap();
        back_out(&c);
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_CERT"]).unwrap(),
            b"THE-LEAF-BEFORE"
        );
        assert_eq!(
            std::fs::read(&c.vars["FED_CORE_KEY"]).unwrap(),
            b"THE-LEAF-BEFORE",
            "the missing key comes back from its backup"
        );
        // Nothing was there before: the missing key has no backup and stays
        // missing, and the certificate is removed.
        let mut c = admitted(
            true,
            &[("FED_CORE_RESTART", "true"), ("FED_CORE_DRY_RUN", "skip")],
        );
        place_leaf(&mut c, None);
        std::fs::remove_file(&c.vars["FED_CORE_KEY"]).unwrap();
        back_out(&c);
        assert!(!Path::new(&c.vars["FED_CORE_CERT"]).exists());
        assert!(!Path::new(&c.vars["FED_CORE_KEY"]).exists());
    }

    #[test]
    fn fed_core_acl_org_alone_on_a_role_core_is_restarted_by_the_roles_play() {
        // Admission takes the role's own play whenever FED_CORE_PLAY and
        // FED_CORE_RESTART are unset; the back-out decides the same way.
        let mut c = admitted(false, &[]);
        let role = role_core_checkout();
        let tool = role.path().join("ops/federation/standup/backout_core.py");
        std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
        std::fs::copy(real().join("ops/federation/standup/backout_core.py"), &tool).unwrap();
        c.repo = role.path().to_path_buf();
        let ran = back_out(&c);
        assert_eq!(
            std::fs::read_to_string(&c.vars["FED_CORE_ACL_ORG"]).unwrap(),
            c.before_org
        );
        let plays: Vec<&String> = ran
            .iter()
            .filter(|r| r.contains("zenoh-deploy.yml"))
            .collect();
        assert_eq!(plays.len(), 2, "the role's dry run and deploy: {ran:?}");
        assert!(plays[0].contains("--check"), "{plays:?}");
    }

    #[test]
    fn fed_core_play_is_run_with_the_peerings_working_folder() {
        let c = admitted(
            true,
            &[
                ("FED_CORE_PLAY", "core-deploy.yml"),
                ("FED_CORE_GROUP", "core_x"),
            ],
        );
        let ran = back_out(&c);
        let want = format!("-e fed_work='{}'", c.work().display());
        assert!(
            ran.iter()
                .filter(|r| r.contains("core-deploy.yml"))
                .all(|r| r.contains(&want)),
            "{ran:?}"
        );
    }

    /// The back-out reads the core route the run holds (runenv), not only the
    /// process environment: a route recorded for this run on this thread, with
    /// none in the process environment, is refused (GB-221) by the entry itself,
    /// before any host is read.
    #[test]
    fn a_core_route_held_for_this_run_is_refused_by_the_back_out() {
        if std::env::var_os("FED_CORE_PLAY").is_some() {
            return; // the process environment already names one
        }
        let d = tempfile::tempdir().unwrap();
        let (repo, work) = stand_in(d.path());
        let ran = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut exec = fake_hosts(work.clone(), ran.clone());
        let o = Options {
            partner: "hello-ally",
            env: None,
            r#as: None,
            edge_group: None,
            work: Some(&work),
            mock: None,
            dry_run: true,
            yes: true,
            table: false,
        };
        crate::federate::runenv::set("FED_CORE_PLAY", "goat-zenoh-core-by-hand.yml");
        let got = backout_with(&repo, &o, &mut exec);
        crate::federate::runenv::unset("FED_CORE_PLAY");
        let e = got.expect_err("a back-out with a hand-set core route is refused");
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-221"),
            "{e}"
        );
        assert!(e.to_string().contains("FED_CORE_PLAY"), "{e}");
        assert!(
            ran.borrow().is_empty(),
            "no host was read: {:?}",
            ran.borrow()
        );
    }

    /// The federation test environment's org fragment before the peering and
    /// as admission left it on a role core (run 586a2a706d1b-20261112T190954):
    /// admission's merge_org makes the second from the first, and the back-out's
    /// candidate (backout_core.py, the code the core tasks run) must give the
    /// first back, byte for byte.
    #[test]
    fn backing_out_a_role_admitted_core_gives_back_the_fragment_before_the_peering() {
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/backout-role-core");
        let before = std::fs::read_to_string(fixtures.join("org-before.json5")).unwrap();
        let admitted = std::fs::read_to_string(fixtures.join("org-admitted.json5")).unwrap();
        // The partner's fragment, as apply rendered it: each region's lines
        // between the markers.
        let mut fragment = String::new();
        let mut inside = false;
        for line in admitted.lines() {
            if let Some(r) = line.strip_prefix("##ACL-ORG-REGION ") {
                fragment.push_str(&format!("##ACL-ORG-REGION {r}\n"));
            } else if line.trim() == "// BEGIN peering xab (goatbuilder federate)" {
                inside = true;
            } else if line.trim() == "// END peering xab" {
                inside = false;
            } else if inside {
                fragment.push_str(line);
                fragment.push('\n');
            }
        }
        assert_eq!(
            crate::federate::admit::merge_org(&before, &fragment, "xab").unwrap(),
            admitted,
            "the fixture is what admission writes"
        );
        let tool = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ops/federation/standup/backout_core.py");
        let out = std::process::Command::new("python3")
            .args([
                "-c",
                "import importlib.util,sys\nspec=importlib.util.spec_from_file_location('bc', sys.argv[1])\nbc=importlib.util.module_from_spec(spec); spec.loader.exec_module(bc)\ncand, rep = bc.plan(open(sys.argv[2]).read(), 'xab')\nsys.stdout.write(cand)",
            ])
            .arg(&tool)
            .arg(fixtures.join("org-admitted.json5"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let candidate = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            candidate, before,
            "the back-out gives back the fragment before the peering"
        );
    }
}
