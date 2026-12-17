//! `mitigate`: the switch that takes one component off the network while its fix is built
//! (ADR 1340 decision 2, docs/design/rapid-vulnerability-response.md §3).
//!
//! Built: `mitigate --list`, every component's `mitigation:` stanza from
//! ops/pins/fleet-pins.yaml: its exposure, its switch and what the switch breaks. Reads only.
//!
//! Built: `mitigate <component> --reason --ack` throws the stanza's switch on every goatnet
//! the component runs on, through its play (ops/ansible/mitigate.yml), runs the stanza's
//! `verify` on every host, and writes a record under ops/release/mitigations/ naming the
//! goatnets verified; `--lift` runs the lift tags the same way and closes the record. Each
//! host keeps one row per throw and lift in /var/lib/goat/<ledger>/mitigation.jsonl, never
//! in its deploy-history.jsonl. A goatnet not confirmed is named, and the command exits 3
//! until a re-run confirms it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pins::read_yaml;
use crate::push;
use crate::{Check, Report, EXIT_NOT_CONVERGED, EXIT_OK, EXIT_REFUSED};

const PINS: &str = "ops/pins/fleet-pins.yaml";

/// One component's `mitigation:` stanza, as `--list` shows it.
#[derive(Debug, PartialEq, Eq)]
pub struct Stanza {
    pub exposure: String,
    pub switch: Option<String>,
    /// What the switch acts on: ports, a systemd unit, a route, a setting or a credential.
    pub target: Option<String>,
    pub degrades: Option<String>,
}

/// A stanza value as text. The schema check accepts any non-empty value, so a
/// number (a port written `7447`) or a bool prints as written; a list or map
/// where text belongs prints as its JSON, so the page shows what the stanza
/// holds instead of leaving it out.
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(_) | Value::Bool(_) => v.to_string(),
        Value::Null => "(empty)".to_string(),
        other => format!("{other} (not text)"),
    }
}

/// The stanza of one fleet-pins component, or None when it declares none.
pub fn stanza(component: &Value) -> Option<Stanza> {
    let m = component.get("mitigation")?.as_object()?;
    let s = |k: &str| m.get(k).map(text);
    let target = match m.get("ports") {
        Some(Value::Array(ports)) => {
            (!ports.is_empty()).then(|| ports.iter().map(text).collect::<Vec<_>>().join(" "))
        }
        Some(other) => Some(text(other)),
        None => ["service", "route", "setting", "credential"]
            .iter()
            .find_map(|k| s(k)),
    };
    Some(Stanza {
        exposure: s("exposure").unwrap_or_else(|| "(missing)".to_string()),
        switch: s("switch"),
        target,
        degrades: s("degrades"),
    })
}

/// The `--list` row of one component.
pub fn row(name: &str, st: Option<&Stanza>) -> Check {
    let detail = match st {
        None => "no mitigation stanza (ADR 1340 decision 1)".to_string(),
        Some(st) if st.exposure == "none" => "exposure none: no listener to close".to_string(),
        Some(st) => {
            let mut d = format!(
                "exposure {} · switch {}",
                st.exposure,
                st.switch.as_deref().unwrap_or("(none)")
            );
            if let Some(t) = &st.target {
                d.push_str(&format!(" ({t})"));
            }
            if let Some(g) = &st.degrades {
                d.push_str(&format!(" · degrades: {g}"));
            }
            d
        }
    };
    Check {
        name: name.to_string(),
        ok: true,
        detail,
        fix: None,
    }
}

/// `goatbuilder mitigate --list`.
pub fn list(repo: &Path) -> Result<Report> {
    let pins = read_yaml(&repo.join(PINS))?;
    let comps = pins
        .get("components")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            anyhow::Error::from(goat_errors::coded(
                "GB-329",
                format!("{}: no `components:` map", repo.join(PINS).display()),
            ))
        })?;
    let mut checks = Vec::with_capacity(comps.len() + 1);
    let mut declared = 0;
    for (name, comp) in comps {
        let st = stanza(comp);
        declared += usize::from(st.is_some());
        checks.push(row(name, st.as_ref()));
    }
    checks.push(Check {
        name: "summary".into(),
        ok: true,
        // Short enough for an 80-column page: the help text says throw and
        // lift are designed, not built.
        detail: format!(
            "{declared} of {} components declare a mitigation",
            comps.len()
        ),
        fix: None,
    });
    Ok(Report::new("mitigate", checks, EXIT_REFUSED))
}

// ---- throw and lift -------------------------------------------------------------------

/// The records of thrown switches, one file per throw, closed by the lift.
pub const RECORDS: &str = "ops/release/mitigations";
const CODE: &str = "GB-688";

pub struct Options<'a> {
    pub component: &'a str,
    pub reason: &'a str,
    pub ack: &'a str,
    pub lift: bool,
    pub dry_run: bool,
    /// The open record to act on, by its file stem: required when the component has
    /// more than one.
    pub record: Option<&'a str>,
}

/// What a component's stanza runs for one action: its play and tags, and the check that
/// holds while the switch is thrown.
#[derive(Debug, PartialEq, Eq)]
pub struct Switch {
    pub kind: String,
    pub target: String,
    pub playbook: String,
    pub tags: Vec<String>,
    pub verify: String,
}

fn refuse(why: impl Into<String>) -> anyhow::Error {
    goat_errors::coded(CODE, why.into()).into()
}

/// `<number>/tcp` or `<number>/udp`, as goat-mitigate-nft takes a port.
fn port_form(p: &str) -> bool {
    match p.split_once('/') {
        Some((n, proto)) => {
            !n.is_empty()
                && n.len() <= 5
                && n.bytes().all(|b| b.is_ascii_digit())
                && (proto == "tcp" || proto == "udp")
        }
        None => false,
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// The switch a component's stanza declares, for a throw or a lift, or why this command
/// cannot throw it. `firewall-close`, `stop` and `route-off` are built.
pub fn switch(name: &str, comp: &Value, lift: bool) -> std::result::Result<Switch, String> {
    let Some(m) = comp.get("mitigation").and_then(Value::as_object) else {
        return Err(format!("{name} declares no mitigation: stanza in {PINS} (ADR 1340 decision 1), so there is no switch to throw"));
    };
    let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    if s("exposure") == "none" {
        return Err(format!(
            "{name} declares exposure: none: it has no listener, so there is no switch to throw"
        ));
    }
    let kind = s("switch");
    let target = match kind.as_str() {
        "firewall-close" => {
            let ports: Vec<String> = match m.get("ports") {
                Some(Value::Array(a)) => a.iter().map(text).collect(),
                _ => vec![],
            };
            if ports.is_empty() {
                return Err(format!("{name}: switch firewall-close names no ports"));
            }
            let bad: Vec<&String> = ports.iter().filter(|p| !port_form(p)).collect();
            if !bad.is_empty() {
                return Err(format!(
                    "{name} declares ports {}: write each as <number>/tcp or <number>/udp",
                    bad.iter().map(|p| p.as_str()).collect::<Vec<_>>().join(", ")
                ));
            }
            ports.join(" ")
        }
        "stop" => {
            let unit = s("service");
            if unit.is_empty() {
                return Err(format!("{name}: switch stop names no service"));
            }
            unit
        }
        "route-off" => {
            let route = s("route");
            let plain = route
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-');
            if route.is_empty() || !plain || route.starts_with('.') {
                return Err(format!(
                    "{name} declares route {route:?}: name a file of Traefik's dynamic directory, without a directory part"
                ));
            }
            route
        }
        "" => return Err(format!("{name}'s stanza declares no switch")),
        other => {
            return Err(format!(
                "{name} declares switch: {other}, which is designed, not built; this command throws firewall-close, stop and route-off (docs/design/rapid-vulnerability-response.md section 2)"
            ))
        }
    };
    let play = m.get("play");
    let playbook = play
        .and_then(|p| p.get("playbook"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let tags = strings(play.and_then(|p| p.get(if lift { "lift" } else { "throw" })));
    if playbook.is_empty() || tags.is_empty() {
        return Err(format!(
            "{name}'s stanza names no play.playbook or no play.{} tags",
            if lift { "lift" } else { "throw" }
        ));
    }
    let verify = s("verify");
    if verify.is_empty() {
        return Err(format!(
            "{name}'s stanza has no verify command, so a thrown switch could not be confirmed on a host"
        ));
    }
    Ok(Switch {
        kind,
        target,
        playbook,
        tags,
        verify,
    })
}

/// What one host answered to the stanza's `verify`, from an ad-hoc `-o` line.
#[derive(Debug, PartialEq, Eq)]
pub enum Seen {
    /// The command exited 0: the switch is thrown on that host.
    Holds,
    /// The command exited 1: the switch is not thrown there.
    Fails,
    /// No answer from the command: the host was unreachable, the module failed, or the
    /// command exited with anything but 0 or 1 (127 not found, a shell or curl error).
    NoAnswer(String),
}

/// One `-o` line of `ansible <group> -m shell -a <verify> -o`.
pub fn verify_line(line: &str) -> Option<(String, Seen)> {
    let mut parts = line.split(" | ");
    let host = parts.next()?.trim();
    // `UNREACHABLE! => {..}` and `FAILED! => {..}` carry no ` | ` after the status.
    let status = parts.next()?;
    let status = status.split(" =>").next().unwrap_or(status).trim();
    if host.is_empty() {
        return None;
    }
    let rc = parts
        .next()
        .and_then(|r| r.trim().strip_prefix("rc="))
        .and_then(|n| n.parse::<i32>().ok());
    let seen = match (status, rc) {
        ("CHANGED" | "SUCCESS", Some(0)) => Seen::Holds,
        ("FAILED", Some(1)) => Seen::Fails,
        ("FAILED", Some(n)) => Seen::NoAnswer(format!("verify exited {n}")),
        _ => Seen::NoAnswer(status.to_string()),
    };
    Some((host.to_string(), seen))
}

/// One goatnet's line in a record.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Net {
    /// When every host of the goatnet answered that the switch holds.
    #[serde(default)]
    pub verified_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// Why the goatnet is not mitigated yet: the hosts that did not confirm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_mitigated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifted_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_lifted: Option<String>,
}

/// Who lifted the switch, and why.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lift {
    pub reason: String,
    pub ack: String,
    pub started_at: String,
}

/// A thrown switch, under ops/release/mitigations/: open until every goatnet is lifted.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub schema: String,
    pub component: String,
    pub switch: String,
    pub target: String,
    pub reason: String,
    pub ack: String,
    pub thrown_at: String,
    /// partial (some goatnet not verified), thrown, or lifted.
    pub state: String,
    pub goatnets: BTreeMap<String, Net>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lift: Option<Lift>,
    /// The process group of the play running now: written before the run waits for the
    /// play, cleared once it ends. A run killed mid-play leaves it, and no run acts on the
    /// record while that group is alive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_pgid: Option<u32>,
}

/// The record of `component` that is not lifted, with its path; more than one is refused.
#[cfg(test)]
fn open_record(repo: &Path, component: &str) -> Result<Option<(PathBuf, Record)>> {
    select(component, open_records(repo, component)?, None)
}

/// The open record a run acts on: the one `id` (a file stem) names, else the only one.
/// Two open records (throws from checkouts that did not see each other's record) are the
/// operator's to choose between, never the newest file's.
fn select(
    component: &str,
    mut open: Vec<(PathBuf, Record)>,
    id: Option<&str>,
) -> Result<Option<(PathBuf, Record)>> {
    let stem = |p: &Path| {
        p.file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    let ids = |open: &[(PathBuf, Record)]| {
        open.iter()
            .map(|(p, _)| stem(p))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if let Some(id) = id {
        return match open.iter().position(|(p, _)| stem(p) == id) {
            Some(i) => Ok(Some(open.swap_remove(i))),
            None => Err(refuse(format!(
                "--record {id} is not an open record of {component} under {RECORDS}; open: [{}]",
                ids(&open)
            ))),
        };
    }
    if open.len() > 1 {
        return Err(refuse(format!(
            "{component} has {} open records under {RECORDS}: {}. Name the one this run acts on with --record <id>",
            open.len(),
            ids(&open)
        )));
    }
    Ok(open.pop())
}

/// Every record of `component` that is not lifted, oldest first.
pub fn open_records(repo: &Path, component: &str) -> Result<Vec<(PathBuf, Record)>> {
    let dir = repo.join(RECORDS);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    paths.sort();
    let mut open = Vec::new();
    for p in paths {
        let text =
            std::fs::read_to_string(&p).map_err(|e| refuse(format!("{}: {e}", p.display())))?;
        let r: Record = serde_yaml::from_str(&text)
            .map_err(|e| refuse(format!("{}: not a mitigation record: {e}", p.display())))?;
        if r.component == component && r.state != "lifted" {
            open.push((p, r));
        }
    }
    Ok(open)
}

/// The lock one run holds over the records, from reading the open record to its last write.
pub const LOCK: &str = ".mitigate.lock";

/// Take the records lock, or refuse while another run holds it.
fn lock(repo: &Path) -> Result<std::fs::File> {
    let dir = repo.join(RECORDS);
    std::fs::create_dir_all(&dir).map_err(|e| refuse(format!("{}: {e}", dir.display())))?;
    let p = dir.join(LOCK);
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&p)
        .map_err(|e| refuse(format!("{}: {e}", p.display())))?;
    // A process another thread forks holds a copy of the descriptor until it execs, so a
    // lock just released can read as held for a moment; a run holds it for minutes.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match f.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            r => break lock_result(repo, &p, f, r),
        }
    }
}

fn lock_result(
    repo: &Path,
    p: &Path,
    f: std::fs::File,
    r: std::result::Result<(), std::fs::TryLockError>,
) -> Result<std::fs::File> {
    match r {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(refuse(format!(
            "{}: another goatbuilder mitigate run holds it; run this command again once that run has finished",
            p.strip_prefix(repo).unwrap_or(p).display()
        ))),
        Err(std::fs::TryLockError::Error(e)) => Err(refuse(format!("{}: {e}", p.display()))),
    }
}

/// Whether process group `pgid` has a process left. A group that cannot be signalled for
/// want of permission is alive.
fn group_alive(pgid: u32) -> bool {
    let out = crate::runner::Cmd::new("sh")
        .args(["-c", r#"kill -0 "-$1""#, "sh", &pgid.to_string()])
        .output();
    match out {
        Ok(o) => o.status.success() || String::from_utf8_lossy(&o.stderr).contains("ermitted"),
        // Not known to have ended.
        Err(_) => true,
    }
}

fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn write_record(path: &Path, r: &Record) -> Result<()> {
    write_record_with(path, r, std::io::Write::write_all)
}

/// Writes the record through `put`, which puts the bytes into an open file. The text goes
/// to a temporary file in the same directory, is synced, and is renamed over the record,
/// so a write that stops part way leaves the old record whole.
fn write_record_with(
    path: &Path,
    r: &Record,
    put: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
) -> Result<()> {
    let text = serde_yaml::to_string(r).map_err(|e| refuse(format!("record: {e}")))?;
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(dir).map_err(|e| refuse(format!("{}: {e}", dir.display())))?;
    let text =
        format!("# ADR 1340 decision 2: written by goatbuilder mitigate. Commit it.\n{text}");
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    // Not *.yaml, so open_record never reads a temporary file left by a killed process.
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        put(&mut f, text.as_bytes())?;
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(refuse(format!("{}: {e}", tmp.display())));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(refuse(format!(
            "{} -> {}: {e}",
            tmp.display(),
            path.display()
        )));
    }
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| refuse(format!("{}: {e}", dir.display())))
}

/// The goatnets the component runs on, each with its member groups and its ledger; a
/// goatnet that does not run it (opt-in, or absent everywhere) is left out.
fn goatnets(repo: &Path, component: &str) -> Result<Vec<(String, push::Declared)>> {
    let table = crate::pins::load_table(&repo.join(PINS))?;
    let mut names: Vec<&String> = table.goatnets.keys().collect();
    names.sort();
    let mut out = Vec::new();
    for g in names {
        match push::declared(repo, component, g, None) {
            Ok(d) if !d.members.is_empty() => out.push((g.clone(), d)),
            Ok(_) => {}
            Err(e)
                if e.downcast_ref::<goat_errors::Coded>()
                    .is_some_and(|c| c.code == "GB-003") => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

fn ok_row(name: &str, detail: String) -> Check {
    Check {
        name: name.to_string(),
        ok: true,
        detail,
        fix: None,
    }
}

fn bad_row(name: &str, detail: String) -> Check {
    Check {
        name: name.to_string(),
        ok: false,
        detail,
        fix: None,
    }
}

/// The play's words for one member group: the stanza's play with the action's tags, the
/// group and localhost (the stanza is read there first), and the ledger row.
pub fn play_args(
    inv: &[String],
    sw: &Switch,
    component: &str,
    ledger: &str,
    group: &str,
    row: &Value,
) -> Vec<String> {
    let mut args = inv.to_vec();
    args.push(sw.playbook.clone());
    args.extend(["--tags".into(), sw.tags.join(",")]);
    let vars = serde_json::json!({
        "goat_mitigate_component": component,
        "goat_mitigate_hosts": group,
        "goat_mitigate_ledger": ledger,
        "goat_mitigate_row": row,
    });
    args.extend(["-e".into(), vars.to_string()]);
    args.extend(["-l".into(), format!("{group},localhost")]);
    args
}

/// The ad-hoc words that run the stanza's verify on every host of a group, as root. Ansible
/// templates the command with each host's variables; `--playbook-dir .` loads the goatnet's
/// group_vars, as a play from ops/ansible would.
pub fn verify_args(inv: &[String], group: &str, verify: &str) -> Vec<String> {
    let mut args = inv.to_vec();
    args.push(group.to_string());
    args.extend([
        "--playbook-dir".into(),
        ".".into(),
        "-b".into(),
        "-m".into(),
        "shell".into(),
        "-a".into(),
        verify.to_string(),
        "-o".into(),
    ]);
    args
}

/// How a run reaches a goatnet: `push::transport`, or a stand-in in tests.
type Reach<'a> = dyn Fn(&Path, &str, &[String], bool) -> Result<push::Transport> + 'a;

/// `goatbuilder mitigate <component> --reason --ack [--lift] [--dry-run]`.
pub fn run(repo: &Path, o: &Options) -> Result<Report> {
    run_with(repo, o, &push::transport)
}

fn run_with(repo: &Path, o: &Options, reach: &Reach) -> Result<Report> {
    let verb = "mitigate";
    let mut checks = Vec::new();
    match switch_everywhere(repo, o, &mut checks, reach) {
        // A row that is not ok with every goatnet confirmed (the play failed after its
        // switch held, say) is still not converged: the person reads why.
        Ok(exit) => Ok(Report::new(
            verb,
            checks,
            if exit == EXIT_OK {
                EXIT_NOT_CONVERGED
            } else {
                exit
            },
        )),
        Err(e) => {
            checks.push(bad_row("refused", format!("{e:#}")));
            let mut r = Report::new(verb, checks, EXIT_REFUSED);
            r.ok = false;
            r.exit = EXIT_REFUSED;
            Ok(r)
        }
    }
}

fn switch_everywhere(
    repo: &Path,
    o: &Options,
    checks: &mut Vec<Check>,
    reach: &Reach,
) -> Result<i32> {
    let action = if o.lift { "lift" } else { "throw" };
    if o.reason.trim().is_empty() {
        return Err(refuse(format!(
            "--reason is required: the record says why the switch was {}",
            if o.lift { "lifted" } else { "thrown" }
        )));
    }
    if o.ack.trim().is_empty() {
        return Err(refuse(
            "--ack '<name>' is required: the switch reaches every goatnet and is attributed",
        ));
    }
    let pins = read_yaml(&repo.join(PINS))?;
    let comp = pins
        .get("components")
        .and_then(|c| c.get(o.component))
        .filter(|c| c.is_object())
        .ok_or_else(|| {
            refuse(format!(
                "unknown component {:?}: not in {PINS}",
                o.component
            ))
        })?;
    let sw = switch(o.component, comp, o.lift).map_err(refuse)?;
    if !repo.join("ops/ansible").join(&sw.playbook).is_file() {
        return Err(refuse(format!(
            "{}'s stanza names play {}, which is not in ops/ansible/",
            o.component, sw.playbook
        )));
    }
    // Held until this function returns, past the last write of the record. A dry run
    // writes nothing and takes no lock.
    let _lock = if o.dry_run { None } else { Some(lock(repo)?) };
    let open = select(o.component, open_records(repo, o.component)?, o.record)?;
    if o.lift && open.is_none() {
        return Err(refuse(format!(
            "{} has no open record under {RECORDS}: no switch of it is thrown. A record there that reads lifted is a lift that finished: commit it",
            o.component
        )));
    }
    if let Some((p, r)) = &open {
        if let Some(pg) = r.play_pgid.filter(|pg| group_alive(*pg)) {
            return Err(refuse(format!(
                "{}: the play a run started on it still runs as process group {pg}. Wait for it to end, or stop it (kill -TERM -- -{pg}), then run this command again; if that group is not the play (the record was written on another machine), delete the record's play_pgid line",
                p.strip_prefix(repo).unwrap_or(p).display()
            )));
        }
        if r.switch != sw.kind || r.target != sw.target {
            return Err(refuse(format!(
                "{}'s open record {} was thrown as {} {}; its stanza now declares {} {}. Its confirmations do not hold for the new switch. Lift it with the stanza it was thrown with, from a checkout the fresh-source check passes: on a checkout current with main, commit the stanza's switch and target back as the record names them, run goatbuilder mitigate {} --lift --reason '<why>' --ack '<name>', then change the stanza again and throw the new switch. When main is at the release tag of this goatbuilder ({}), a commit on top of it is judged against the tag and fails the fresh-source check (GB-064): merge that commit to main first, pull, then lift. Or lift from a checkout at {} when that tag's stanza is the one the record names. An older checkout fails the fresh-source check (GB-064)",
                o.component,
                p.strip_prefix(repo).unwrap_or(p).display(),
                r.switch,
                r.target,
                sw.kind,
                sw.target,
                o.component,
                crate::fresh::release_tag(),
                crate::fresh::release_tag()
            )));
        }
    }
    let nets = goatnets(repo, o.component)?;
    if nets.is_empty() {
        return Err(refuse(format!(
            "{} runs on no goatnet in {PINS}: there is nothing to {action}",
            o.component
        )));
    }
    for (g, _) in &nets {
        crate::converger::refuse_pull_agent(repo, g)?;
    }
    let (path, mut rec) = match open {
        Some(x) => x,
        None => {
            let stamp = push::stamp_pub();
            (
                repo.join(RECORDS)
                    .join(format!("{}-{stamp}.yaml", o.component)),
                Record {
                    schema: "goat-mitigation/v1".into(),
                    component: o.component.into(),
                    switch: sw.kind.clone(),
                    target: sw.target.clone(),
                    reason: o.reason.into(),
                    ack: o.ack.into(),
                    thrown_at: now(),
                    state: "partial".into(),
                    goatnets: BTreeMap::new(),
                    lift: None,
                    play_pgid: None,
                },
            )
        }
    };
    // A group the record names has ended (checked above).
    rec.play_pgid = None;
    let id = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    checks.push(ok_row(
        "switch",
        format!(
            "{action} {} {} ({}) on [{}] through {} --tags {}; record {}",
            sw.kind,
            o.component,
            sw.target,
            nets.iter()
                .map(|(g, _)| g.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            sw.playbook,
            sw.tags.join(","),
            path.strip_prefix(repo).unwrap_or(&path).display()
        ),
    ));

    // A lift plays only the goatnets pins list now: one the record holds that pins dropped
    // would keep the switch while the record is lifted around it. Refused before any host.
    if o.lift {
        let dropped: Vec<&str> = rec
            .goatnets
            .iter()
            .filter(|(g, n)| !nets.iter().any(|(x, _)| x == *g) && !net_done(n, true))
            .map(|(g, _)| g.as_str())
            .collect();
        if !dropped.is_empty() {
            return Err(refuse(format!(
                "{} holds {}, which {PINS} no longer lists for {}: a lift now would leave the switch thrown there. Put it back in {PINS}, then lift",
                path.strip_prefix(repo).unwrap_or(&path).display(),
                dropped.join(" "),
                o.component
            )));
        }
    }
    let mut trunk = String::new();
    if !o.dry_run {
        let f = crate::fresh::check(repo)?;
        let refused = f.refused();
        trunk = f.trunk.clone();
        checks.push(f.check);
        if refused {
            return Ok(EXIT_REFUSED);
        }
    }
    // A dry run starts the same in-memory record a real run does, so it lists the same
    // goatnets; it never writes it.
    begin(&mut rec, o.lift, o.reason, o.ack, &now());
    let names: Vec<String> = nets.iter().map(|(g, _)| g.clone()).collect();
    if !o.dry_run {
        // On disk before any host changes: a first throw has a record --lift can find,
        // and a lift is recorded as begun.
        save(&path, &mut rec, &names)?;
    }
    let row = serde_json::json!({"operator": o.ack, "record": id});
    let mut unfinished = Vec::new();
    for (g, d) in &nets {
        let name = g.replace('_', "-");
        // The hosts a throw verified here, when it did.
        let held = rec
            .goatnets
            .get(g)
            .filter(|n| net_done(n, o.lift))
            .map(|n| n.hosts.clone());
        if held.is_some() && (o.lift || o.dry_run) {
            checks.push(ok_row(
                g,
                format!("already {}", if o.lift { "lifted" } else { "verified" }),
            ));
            continue;
        }
        if held.is_none() && !o.dry_run {
            // Saved before this goatnet's play changes any host: a run that stops in it
            // leaves the goatnet unconfirmed, and the next run plays it again.
            started(rec.goatnets.entry(g.clone()).or_default(), o.lift);
            save(&path, &mut rec, &names)?;
        }
        let t = match reach(repo, &name, &d.members, o.dry_run) {
            Ok(t) => t,
            Err(e) => return Err(keep(o, &path, &mut rec, &names, e)),
        };
        if let Some(held) = held {
            // A throw holds only on the hosts it verified: a host the goatnet has now that
            // is not among them (it joined after the throw), or an inventory that cannot be
            // read, and the goatnet is played again.
            let mut new = Vec::new();
            for group in &d.members {
                match push::expected_hosts(repo, &t, group, "") {
                    Ok((hosts, _)) => new.extend(hosts.into_iter().filter(|h| !held.contains(h))),
                    Err(e) => new.push(format!("{group} (inventory not read: {e})")),
                }
            }
            if new.is_empty() {
                checks.push(ok_row(g, format!("already verified on {}", held.join(" "))));
                continue;
            }
            checks.push(ok_row(
                g,
                format!(
                    "verified on {}, not on {}: thrown again",
                    held.join(" "),
                    new.join(" ")
                ),
            ));
            let net = rec.goatnets.entry(g.clone()).or_default();
            net.verified_at = None;
            started(net, false);
            save(&path, &mut rec, &names)?;
        }
        let inv = push::inventory_args(&t);
        let mut hosts = Vec::new();
        let mut missing = Vec::new();
        for group in &d.members {
            let args = play_args(&inv, &sw, o.component, &d.ledger, group, &row);
            let mut cmd = push::ansible_cmd(repo, "preflight", &args);
            let check = verify_args(&inv, group, &sw.verify);
            if o.dry_run {
                checks.push(ok_row(g, format!("DRY: {}", cmd.line_from(repo))));
                checks.push(ok_row(
                    g,
                    format!(
                        "DRY: then {}",
                        push::ansible_cmd(repo, "ansible", &check).line_from(repo)
                    ),
                ));
                continue;
            }
            crate::runner::phase(
                &format!("mitigate:{g}:{group}"),
                &format!("{action} {} on {group}", o.component),
                "",
            );
            if !trunk.is_empty() {
                cmd.env(crate::fresh::TRUNK_ENV, &trunk);
            }
            // Its own session: everything the play starts is one process group, which the
            // record names while it runs, and nothing in it can wait on the terminal.
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .new_session();
            let child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let e = goat_errors::coded(
                        "GB-320",
                        format!("could not start ansible-preflight.sh: {e}"),
                    );
                    return Err(keep(o, &path, &mut rec, &names, e.into()));
                }
            };
            rec.play_pgid = Some(child.id());
            let saved = save(&path, &mut rec, &names);
            let waited = child.wait_with_output();
            rec.play_pgid = None;
            if let Err(e) = saved {
                return Err(keep(o, &path, &mut rec, &names, e));
            }
            let out = match waited {
                Ok(out) => out,
                Err(e) => {
                    let e = goat_errors::coded("GB-320", format!("ansible-preflight.sh: {e}"));
                    return Err(keep(o, &path, &mut rec, &names, e.into()));
                }
            };
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            // The runner logs no stream the caller takes: the run's log gets the play here.
            for l in crate::redact::text(&text).lines() {
                crate::progress::log(&format!("[mitigate:{g}:{group}] {l}"));
            }
            let play_missing = play_unconfirmed(out.status.success(), &text, group);
            if !out.status.success() {
                let fatal: Vec<String> = text
                    .lines()
                    .filter(|l| {
                        l.contains("fatal:") || l.contains("REFUSE") || l.contains("UNREACHABLE")
                    })
                    .take(3)
                    .map(|l| l.chars().take(240).collect())
                    .collect();
                checks.push(bad_row(
                    g,
                    format!("{group}: the play FAILED: {}", fatal.join(" | ")),
                ));
            }
            // The play's exit is not the answer: verify asks each host.
            // Without the hosts the group should have, a host that did not answer is not
            // seen as missing: the goatnet is not confirmed.
            let expected = match push::expected_hosts(repo, &t, group, "") {
                Ok((hosts, _)) => hosts,
                Err(e) => {
                    checks.push(bad_row(
                        g,
                        format!("{group}: the inventory could not be read ({e}): not confirmed"),
                    ));
                    missing.push(group.clone());
                    Vec::new()
                }
            };
            let vout = match push::ansible_cmd(repo, "ansible", &check).output() {
                Ok(out) => out,
                Err(e) => {
                    let e = goat_errors::coded("GB-320", format!("could not start ansible: {e}"));
                    return Err(keep(o, &path, &mut rec, &names, e.into()));
                }
            };
            let mut answered = BTreeSet::new();
            for l in String::from_utf8_lossy(&vout.stdout).lines() {
                let Some((host, seen)) = verify_line(l) else {
                    continue;
                };
                answered.insert(host.clone());
                let good = matches!((&seen, o.lift), (Seen::Holds, false) | (Seen::Fails, true));
                if good {
                    hosts.push(host);
                } else {
                    let why = match seen {
                        Seen::Holds => "the switch still holds".to_string(),
                        Seen::Fails => "verify failed: the switch is not thrown".to_string(),
                        Seen::NoAnswer(s) => format!("no answer ({s})"),
                    };
                    checks.push(bad_row(g, format!("{host}: {why}")));
                    missing.push(host);
                }
            }
            for h in expected.iter().filter(|h| !answered.contains(*h)) {
                checks.push(bad_row(g, format!("{h}: did not answer verify")));
                missing.push(h.clone());
            }
            if expected.is_empty() && answered.is_empty() && !missing.contains(group) {
                checks.push(bad_row(g, format!("{group}: no host answered verify")));
                missing.push(group.clone());
            }
            for h in play_missing {
                if !missing.contains(&h) {
                    checks.push(bad_row(g, format!("{h}: the play failed there")));
                    missing.push(h);
                }
            }
        }
        if o.dry_run {
            continue;
        }
        let net = rec.goatnets.entry(g.clone()).or_default();
        hosts.sort();
        hosts.dedup();
        if missing.is_empty() {
            let at = now();
            confirm(net, o.lift, &at, &hosts);
            checks.push(ok_row(
                g,
                format!(
                    "{} on {} ({at})",
                    if o.lift {
                        "lifted"
                    } else {
                        "thrown and verified"
                    },
                    hosts.join(" ")
                ),
            ));
        } else {
            unconfirmed(
                net,
                o.lift,
                format!("not confirmed on {}", missing.join(" ")),
            );
            unfinished.push(g.clone());
        }
        save(&path, &mut rec, &names)?;
    }
    // A goatnet the record holds that pins no longer list is not played by this run; the
    // record stays open until it is done there too.
    for (g, net) in &rec.goatnets {
        if !names.contains(g) && !net_done(net, o.lift) {
            checks.push(bad_row(
                g,
                format!(
                    "in the record, no longer in {PINS}: not {} by this run; put it back in {PINS} and run the same command again",
                    if o.lift { "lifted" } else { "thrown" }
                ),
            ));
            unfinished.push(g.clone());
        }
    }
    if o.dry_run {
        checks.push(ok_row(
            "dry run",
            "nothing was run and no record was written".into(),
        ));
        return Ok(EXIT_OK);
    }
    save(&path, &mut rec, &names)?;
    let rel = path
        .strip_prefix(repo)
        .unwrap_or(&path)
        .display()
        .to_string();
    if unfinished.is_empty() {
        checks.push(ok_row("record", format!("{rel}: {}; commit it", rec.state)));
        Ok(EXIT_OK)
    } else {
        checks.push(bad_row(
            "record",
            format!(
                "{rel}: NOT {} on {}; re-run the same command once they are reachable",
                if o.lift { "lifted" } else { "mitigated" },
                unfinished.join(" ")
            ),
        ));
        Ok(EXIT_NOT_CONVERGED)
    }
}

/// The hosts of `group` a play run leaves unconfirmed, whatever `verify` answers there:
/// each host its PLAY RECAP shows failed or unreachable, else, when the play failed and
/// names no such host, the whole group. A host the play did not finish on has no ledger
/// row, so its goatnet stays unconfirmed and the next run plays it again.
fn play_unconfirmed(ok: bool, text: &str, group: &str) -> Vec<String> {
    if ok {
        return Vec::new();
    }
    let mut hosts: Vec<String> = text
        .lines()
        .skip_while(|l| !l.starts_with("PLAY RECAP"))
        .filter_map(|l| {
            let (host, counts) = l.split_once(" : ")?;
            let host = host.trim();
            let bad = counts.split_whitespace().any(
                |kv| matches!(kv.split_once('='), Some(("failed" | "unreachable", n)) if n != "0"),
            );
            (bad && host != "localhost").then(|| host.to_string())
        })
        .collect();
    if hosts.is_empty() {
        hosts.push(group.to_string());
    }
    hosts
}

/// Start a run on the record: a lift records who lifts and why. A throw ends a
/// lift that did not finish: every goatnet the lift reached, or may have
/// reached without confirming, is no longer verified thrown, so the throw runs
/// there again and the record is not `thrown` until it holds there.
fn begin(rec: &mut Record, lift: bool, reason: &str, ack: &str, at: &str) {
    if lift {
        if rec.lift.is_none() {
            rec.lift = Some(Lift {
                reason: reason.into(),
                ack: ack.into(),
                started_at: at.into(),
            });
        }
    } else if rec.lift.take().is_some() {
        for net in rec.goatnets.values_mut() {
            if net.lifted_at.is_some() || net.not_lifted.is_some() {
                net.verified_at = None;
                net.lifted_at = None;
                net.not_lifted = None;
            }
        }
    }
}

/// Write the record with its state over `nets`.
fn save(path: &Path, rec: &mut Record, nets: &[String]) -> Result<()> {
    rec.state = record_state(rec, nets).into();
    write_record(path, rec)
}

/// A run stopped by `e` after it may have changed hosts: save what it confirmed so far,
/// then return `e`. A dry run writes nothing.
fn keep(
    o: &Options,
    path: &Path,
    rec: &mut Record,
    nets: &[String],
    e: anyhow::Error,
) -> anyhow::Error {
    if o.dry_run {
        return e;
    }
    match save(path, rec, nets) {
        Ok(()) => e,
        // Hosts may have changed and the record does not say so: that is the error to read.
        Err(w) => refuse(format!("{w:#}; the run had stopped on: {e:#}")),
    }
}

/// This run is about to play a goatnet: until every host confirms, the goatnet is
/// not confirmed. A lift that stops here leaves the record `partial`, and a later
/// throw plays the goatnet again.
fn started(net: &mut Net, lift: bool) {
    let why = Some(format!(
        "{} started, not confirmed",
        if lift { "lift" } else { "throw" }
    ));
    if lift {
        net.not_lifted = why;
    } else {
        net.not_mitigated = why;
    }
}

/// Whether this run has nothing left to do on a goatnet.
fn net_done(n: &Net, lift: bool) -> bool {
    if lift {
        n.lifted_at.is_some()
    } else {
        n.verified_at.is_some()
    }
}

/// Every host of a goatnet confirmed the run.
fn confirm(net: &mut Net, lift: bool, at: &str, hosts: &[String]) {
    if lift {
        net.lifted_at = Some(at.into());
        net.not_lifted = None;
    } else {
        net.verified_at = Some(at.into());
        net.not_mitigated = None;
        net.hosts = hosts.to_vec();
    }
}

/// Some host of a goatnet did not confirm the run.
fn unconfirmed(net: &mut Net, lift: bool, why: String) {
    if lift {
        net.not_lifted = Some(why);
    } else {
        net.not_mitigated = Some(why);
    }
}

/// The record's state over the goatnets the component runs on and every goatnet the record
/// holds (pins may have dropped one the switch reached): `thrown` only while the switch
/// holds on every one of them, none of them lifted; `lifted` only when all are lifted.
fn record_state(rec: &Record, nets: &[String]) -> &'static str {
    let all = |f: &dyn Fn(&Net) -> bool| {
        nets.iter().all(|g| rec.goatnets.get(g).is_some_and(f)) && rec.goatnets.values().all(f)
    };
    if all(&|n| n.lifted_at.is_some()) {
        "lifted"
    } else if all(&|n| n.verified_at.is_some() && n.lifted_at.is_none() && n.not_lifted.is_none()) {
        "thrown"
    } else {
        "partial"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_firewall_stanza_lists_its_ports_and_what_it_breaks() {
        let c = json!({"mitigation": {"exposure": "partner", "switch": "firewall-close",
            "ports": ["7447/tcp", "7448/tcp"], "degrades": "Peers stop receiving data."}});
        let st = stanza(&c).unwrap();
        assert_eq!(st.target.as_deref(), Some("7447/tcp 7448/tcp"));
        assert_eq!(
            row("zenoh-router", Some(&st)).detail,
            "exposure partner · switch firewall-close (7447/tcp 7448/tcp) · degrades: Peers stop receiving data."
        );
    }

    #[test]
    fn a_stop_stanza_names_its_unit() {
        let c = json!({"mitigation": {"exposure": "mesh", "switch": "stop",
            "service": "example.service", "degrades": "The example page is down."}});
        assert_eq!(
            stanza(&c).unwrap().target.as_deref(),
            Some("example.service")
        );
    }

    #[test]
    fn a_value_that_is_not_text_is_shown_not_dropped() {
        let c = json!({"mitigation": {"exposure": "partner", "switch": "firewall-close",
            "ports": [7447, "7448/tcp", {"port": 1}], "degrades": "Peers stop receiving data."}});
        assert_eq!(
            stanza(&c).unwrap().target.as_deref(),
            Some(r#"7447 7448/tcp {"port":1} (not text)"#)
        );
        let odd = json!({"mitigation": {"exposure": ["mesh"], "switch": "firewall-close",
            "ports": 7447}});
        let st = stanza(&odd).unwrap();
        assert_eq!(st.exposure, r#"["mesh"] (not text)"#);
        assert_eq!(st.target.as_deref(), Some("7447"));
        let bare = stanza(&json!({"mitigation": {"switch": "stop"}})).unwrap();
        assert_eq!(bare.exposure, "(missing)");
    }

    #[test]
    fn exposure_none_and_no_stanza_say_so() {
        let none = stanza(&json!({"mitigation": {"exposure": "none"}})).unwrap();
        assert_eq!(
            row("a", Some(&none)).detail,
            "exposure none: no listener to close"
        );
        assert!(stanza(&json!({"rollback": "pin-revert"})).is_none());
        let r = row("b", None);
        assert!(r.ok && r.detail.starts_with("no mitigation stanza"));
    }

    #[test]
    fn list_reads_the_pin_file_and_counts() {
        let dir = std::env::temp_dir().join(format!("gb-mitigate-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("ops/pins")).unwrap();
        std::fs::write(
            dir.join(PINS),
            "components:\n  a:\n    mitigation:\n      exposure: none\n  b:\n    rollback: pin-revert\n",
        )
        .unwrap();
        let r = list(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(r.ok);
        assert_eq!(r.exit, crate::EXIT_OK);
        let names: Vec<&str> = r.checks.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "summary"]);
        assert!(r.checks[2].detail.starts_with("1 of 2 components"));
    }

    fn zenoh() -> Value {
        json!({"mitigation": {"exposure": "partner", "switch": "firewall-close",
            "ports": ["7447/tcp", "7448/udp"],
            "play": {"playbook": "mitigate.yml", "throw": ["mitigate-throw"], "lift": ["mitigate-lift"]},
            "degrades": "Peers stop receiving data.",
            "verify": "nft list table inet goat_mitigate | grep -q zenoh-router"}})
    }

    #[test]
    fn a_firewall_stanza_throws_its_ports_through_its_play() {
        let sw = switch("zenoh-router", &zenoh(), false).unwrap();
        assert_eq!(sw.kind, "firewall-close");
        assert_eq!(sw.target, "7447/tcp 7448/udp");
        assert_eq!(sw.tags, ["mitigate-throw"]);
        assert_eq!(
            switch("zenoh-router", &zenoh(), true).unwrap().tags,
            ["mitigate-lift"]
        );
    }

    #[test]
    fn what_this_command_cannot_throw_is_refused_by_name() {
        let with = |k: &str, v: Value| {
            let mut c = zenoh();
            c["mitigation"][k] = v;
            switch("c", &c, false).unwrap_err()
        };
        assert!(with("switch", json!("feature-off")).contains("designed, not built"));
        assert!(with("exposure", json!("none")).contains("exposure: none"));
        assert!(with("ports", json!([7447])).contains("declares ports 7447: write each as"));
        assert!(with("ports", json!(["http/tcp", "7447/tcp"])).contains("declares ports http/tcp:"));
        assert!(with("ports", json!(["123456/tcp"])).contains("123456/tcp"));
        assert!(with("ports", json!([])).contains("names no ports"));
        assert!(with("verify", json!("")).contains("no verify command"));
        assert!(with("play", json!({"playbook": "mitigate.yml"})).contains("no play.throw tags"));
        let stop = json!({"mitigation": {"exposure": "mesh", "switch": "stop",
            "play": {"playbook": "mitigate.yml", "throw": ["t"], "lift": ["l"]}, "verify": "true"}});
        assert!(switch("w", &stop, false)
            .unwrap_err()
            .contains("names no service"));
        assert!(switch("x", &json!({"rollback": "pin-revert"}), false)
            .unwrap_err()
            .contains("declares no mitigation: stanza"));
    }

    #[test]
    fn route_off_takes_a_plain_file_name_only() {
        let docs = |route: Value| {
            json!({"mitigation": {"exposure": "mesh", "switch": "route-off", "route": route,
                "play": {"playbook": "mitigate.yml", "throw": ["t"], "lift": ["l"]},
                "verify": "test ! -e /etc/traefik/dynamic/goat-docs.yml"}})
        };
        assert_eq!(
            switch("goat-docs", &docs(json!("goat-docs.yml")), false)
                .unwrap()
                .target,
            "goat-docs.yml"
        );
        for bad in [
            json!("../goat-docs.yml"),
            json!("/etc/passwd"),
            json!(".hidden"),
            json!(""),
            json!("a b"),
        ] {
            assert!(
                switch("goat-docs", &docs(bad.clone()), false)
                    .unwrap_err()
                    .contains("without a directory part"),
                "{bad}"
            );
        }
    }

    #[test]
    fn verify_reads_each_host_answer() {
        assert_eq!(
            verify_line("core-a | CHANGED | rc=0 | (stdout) "),
            Some(("core-a".into(), Seen::Holds))
        );
        assert_eq!(
            verify_line("core-b | FAILED | rc=1 | (stdout) "),
            Some(("core-b".into(), Seen::Fails))
        );
        assert_eq!(
            verify_line("core-c | UNREACHABLE! => {\"changed\": false}"),
            Some(("core-c".into(), Seen::NoAnswer("UNREACHABLE!".into())))
        );
        // A module failure (no rc) is not an answer from the command, so a lift does not
        // read it as "the switch no longer holds".
        assert!(matches!(
            verify_line("core-d | FAILED! => {\"msg\": \"sudo: a password is required\"}"),
            Some((_, Seen::NoAnswer(_)))
        ));
        assert_eq!(verify_line(""), None);
    }

    #[test]
    fn only_exit_1_reads_as_not_thrown() {
        // 127: the command was not found; 2: a test or grep error; 7: curl could not connect.
        for rc in [2, 7, 126, 127] {
            assert!(
                matches!(
                    verify_line(&format!("core-e | FAILED | rc={rc} | (stdout) ")),
                    Some((_, Seen::NoAnswer(_)))
                ),
                "rc={rc} is not an answer"
            );
        }
    }

    #[test]
    fn a_host_the_play_failed_on_is_not_confirmed() {
        let recap = "PLAY RECAP *****\n\
            localhost                  : ok=3    changed=0    unreachable=0    failed=0    skipped=0\n\
            core-a                     : ok=5    changed=1    unreachable=0    failed=0    skipped=0\n\
            core-b                     : ok=2    changed=0    unreachable=0    failed=1    skipped=0\n\
            core-c                     : ok=0    changed=0    unreachable=1    failed=0    skipped=0\n";
        assert_eq!(
            play_unconfirmed(false, recap, "zagros_hosts"),
            vec!["core-b".to_string(), "core-c".to_string()]
        );
        // A failed play that names no host leaves the whole group unconfirmed.
        assert_eq!(
            play_unconfirmed(
                false,
                "ERROR! the playbook could not be read",
                "zagros_hosts"
            ),
            vec!["zagros_hosts".to_string()]
        );
        assert!(play_unconfirmed(true, recap, "zagros_hosts").is_empty());
    }

    #[test]
    fn the_play_runs_on_the_group_and_localhost_with_the_row_as_json() {
        let sw = switch("zenoh-router", &zenoh(), false).unwrap();
        let inv = vec!["-i".to_string(), "inventory/x.ini".to_string()];
        let row = json!({"operator": "ada", "record": "zenoh-router-20261216T100000Z"});
        let a = play_args(&inv, &sw, "zenoh-router", "zenoh", "zagros_core", &row);
        assert_eq!(&a[..4], ["-i", "inventory/x.ini", "mitigate.yml", "--tags"]);
        assert_eq!(a[4], "mitigate-throw");
        let vars: Value = serde_json::from_str(&a[6]).unwrap();
        assert_eq!(vars["goat_mitigate_hosts"], "zagros_core");
        assert_eq!(vars["goat_mitigate_ledger"], "zenoh");
        assert_eq!(vars["goat_mitigate_row"]["operator"], "ada");
        assert_eq!(&a[7..], ["-l", "zagros_core,localhost"]);
        let v = verify_args(&inv, "zagros_core", &sw.verify);
        assert_eq!(
            &v[2..8],
            ["zagros_core", "--playbook-dir", ".", "-b", "-m", "shell"]
        );
        assert_eq!(v.last().unwrap(), "-o");
    }

    fn repo(pins: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "gb-mitigate-run-{}-{}",
            std::process::id(),
            pins.len()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ops/pins")).unwrap();
        std::fs::create_dir_all(dir.join("ops/ansible")).unwrap();
        std::fs::write(dir.join("ops/ansible/mitigate.yml"), "---\n").unwrap();
        std::fs::write(dir.join(PINS), pins).unwrap();
        dir
    }

    fn refused(r: &Report) -> String {
        assert!(!r.ok);
        assert_eq!(r.exit, EXIT_REFUSED);
        r.checks.last().unwrap().detail.clone()
    }

    #[test]
    fn run_refuses_before_any_host() {
        // Opt-in, and the one goatnet does not opt in: it runs nowhere.
        let pins = format!(
            "goatnets:\n  zagros:\n    members: [zagros_hosts]\ncomponents:\n  zenoh-router:\n    var: zenoh_image\n    opt_in: true\n    fleet: \"z@sha256:1\"\n    mitigation: {}\n",
            zenoh()["mitigation"]
        );
        let dir = repo(&pins);
        let o = |c: &'static str, reason: &'static str, ack: &'static str, lift: bool| Options {
            component: c,
            reason,
            ack,
            lift,
            dry_run: true,
            record: None,
        };
        let r = |o: Options| run(&dir, &o).unwrap();
        assert!(refused(&r(o("zenoh-router", "", "ada", false))).contains("--reason is required"));
        assert!(refused(&r(o("zenoh-router", "CVE", "", false))).contains("--ack"));
        assert!(refused(&r(o("nope", "CVE", "ada", false))).contains("unknown component"));
        assert!(refused(&r(o("zenoh-router", "CVE", "ada", false))).contains("runs on no goatnet"));
        assert!(refused(&r(o("zenoh-router", "CVE", "ada", true))).contains("no open record"));
        assert!(!dir.join(RECORDS).exists(), "a refusal writes no record");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Thrown on zagros and zagros_b, then lifted on zagros only: zagros_b did not answer.
    fn partly_lifted(nets: &[String], hosts: &[String]) -> Record {
        let mut rec = Record::default();
        begin(&mut rec, false, "CVE-2026-0001", "ada", "t0");
        for g in nets {
            confirm(
                rec.goatnets.entry(g.clone()).or_default(),
                false,
                "t1",
                hosts,
            );
        }
        assert_eq!(record_state(&rec, nets), "thrown");
        begin(&mut rec, true, "early", "bea", "t2");
        confirm(rec.goatnets.get_mut("zagros").unwrap(), true, "t3", &[]);
        unconfirmed(
            rec.goatnets.get_mut("zagros_b").unwrap(),
            true,
            "not confirmed".into(),
        );
        rec
    }

    #[test]
    fn a_partly_lifted_record_is_not_thrown() {
        let nets = vec!["zagros".to_string(), "zagros_b".to_string()];
        let rec = partly_lifted(&nets, &["core-a".to_string()]);
        assert_eq!(record_state(&rec, &nets), "partial");
    }

    #[test]
    fn a_throw_after_a_partial_lift_throws_again_where_it_was_lifted() {
        let nets = vec!["zagros".to_string(), "zagros_b".to_string()];
        let hosts = vec!["core-a".to_string()];
        let mut rec = partly_lifted(&nets, &hosts);

        // Thrown again: both goatnets run the throw, zagros_b because its lift may have run.
        begin(&mut rec, false, "CVE-2026-0001", "ada", "t4");
        assert!(rec.lift.is_none(), "a throw ends the lift it follows");
        for g in &nets {
            assert!(
                !net_done(&rec.goatnets[g], false),
                "{g} must be thrown again"
            );
        }
        assert_eq!(record_state(&rec, &nets), "partial");

        // zagros confirms, zagros_b still does not answer: not thrown.
        confirm(rec.goatnets.get_mut("zagros").unwrap(), false, "t5", &hosts);
        unconfirmed(
            rec.goatnets.get_mut("zagros_b").unwrap(),
            false,
            "not confirmed".into(),
        );
        assert_eq!(record_state(&rec, &nets), "partial");
        assert!(rec.goatnets["zagros"].lifted_at.is_none());

        // zagros_b confirms: thrown, and a later lift starts over on both.
        confirm(
            rec.goatnets.get_mut("zagros_b").unwrap(),
            false,
            "t6",
            &hosts,
        );
        assert_eq!(record_state(&rec, &nets), "thrown");
        for g in &nets {
            assert!(!net_done(&rec.goatnets[g], true), "{g}: nothing is lifted");
        }
    }

    #[test]
    fn a_record_round_trips_and_only_an_unlifted_one_is_open() {
        let dir = repo("components: {}\n");
        let mut rec = Record {
            schema: "goat-mitigation/v1".into(),
            component: "zenoh-router".into(),
            switch: "firewall-close".into(),
            target: "7447/tcp".into(),
            reason: "CVE-2026-0001".into(),
            ack: "ada".into(),
            thrown_at: "2026-12-16T10:00:00Z".into(),
            state: "lifted".into(),
            ..Default::default()
        };
        rec.goatnets.insert(
            "zagros".into(),
            Net {
                verified_at: Some("2026-12-16T10:02:00Z".into()),
                hosts: vec!["core-a".into()],
                ..Default::default()
            },
        );
        let old = dir.join(RECORDS).join("zenoh-router-20261216T100000Z.yaml");
        write_record(&old, &rec).unwrap();
        assert!(open_record(&dir, "zenoh-router").unwrap().is_none());
        rec.state = "partial".into();
        let new = dir.join(RECORDS).join("zenoh-router-20261217T100000Z.yaml");
        write_record(&new, &rec).unwrap();
        let (p, back) = open_record(&dir, "zenoh-router").unwrap().unwrap();
        assert_eq!(p, new);
        assert_eq!(back, rec);
        assert!(open_record(&dir, "other").unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_that_fails_part_way_leaves_the_old_record_whole() {
        // A pins text of its own length: repo() names its directory by it.
        let dir = repo("components: {}\n# a write that fails part way\n");
        let path = dir.join(RECORDS).join("zenoh-router-20261216T100000Z.yaml");
        let old = Record {
            schema: "goat-mitigation/v1".into(),
            component: "zenoh-router".into(),
            switch: "firewall-close".into(),
            target: "7447/tcp".into(),
            reason: "CVE-2026-0001".into(),
            ack: "ada".into(),
            thrown_at: "2026-12-16T10:00:00Z".into(),
            state: "partial".into(),
            ..Default::default()
        };
        write_record(&path, &old).unwrap();
        let mut new = old.clone();
        new.state = "thrown".into();
        // The process stops half way through the new text: half of it is written, then
        // the write fails.
        let e = write_record_with(&path, &new, |f, bytes| {
            std::io::Write::write_all(f, &bytes[..bytes.len() / 2])?;
            Err(std::io::Error::other("stopped mid-write"))
        })
        .unwrap_err();
        assert!(e.to_string().contains("stopped mid-write"), "{e}");
        let (p, back) = open_record(&dir, "zenoh-router").unwrap().unwrap();
        assert_eq!(p, path);
        assert_eq!(back, old);
        let left: Vec<_> = std::fs::read_dir(dir.join(RECORDS))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            left,
            vec![std::ffi::OsString::from(
                "zenoh-router-20261216T100000Z.yaml"
            )]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_lift_no_goatnet_confirms_is_not_thrown() {
        let nets = vec!["zagros".to_string(), "zagros_b".to_string()];
        let mut rec = Record::default();
        begin(&mut rec, false, "CVE-2026-0001", "ada", "t0");
        for g in &nets {
            confirm(
                rec.goatnets.entry(g.clone()).or_default(),
                false,
                "t1",
                &["core-a".to_string()],
            );
        }
        begin(&mut rec, true, "early", "bea", "t2");
        for g in &nets {
            unconfirmed(
                rec.goatnets.get_mut(g).unwrap(),
                true,
                "not confirmed".into(),
            );
        }
        assert_eq!(record_state(&rec, &nets), "partial");
    }

    /// A checkout with goatnets alpha and bravo, both running zenoh-router, and stand-in
    /// scripts: the play passes, and every host answers `verify` with `rc`.
    fn two_goatnets(name: &str, rc: i32) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gb-mitigate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pins = format!(
            "goatnets:\n  alpha:\n    members: [alpha_hosts]\n  bravo:\n    members: [bravo_hosts]\ncomponents:\n  zenoh-router:\n    var: zenoh_image\n    fleet: \"z@sha256:1\"\n    mitigation: {}\n",
            zenoh()["mitigation"]
        );
        std::fs::create_dir_all(dir.join("ops/pins")).unwrap();
        std::fs::write(dir.join(PINS), pins).unwrap();
        std::fs::create_dir_all(dir.join("ops/ansible")).unwrap();
        std::fs::write(dir.join("ops/ansible/mitigate.yml"), "---\n").unwrap();
        crate::test_support::executable(
            &dir.join("ops/scripts/fresh-source.sh"),
            "#!/bin/sh\necho trunk\n",
        );
        let status = if rc == 0 { "CHANGED" } else { "FAILED" };
        crate::test_support::executable(
            &dir.join("ops/scripts/with-aws"),
            // The play logs its words to plays.log and copies the record as it stands
            // while the play runs to during-play.yaml (once a run has named the play's group there,
            // or after five seconds). While reads-terminal is there it then reads stdin and
            // the terminal, as a passphrase prompt does. verify answers for the hosts in
            // verify-hosts (core-a without it); ansible-inventory prints inventory.json,
            // or alpha_hosts and bravo_hosts of core-a, and fails while no-inventory is there.
            &format!(
                r#"#!/bin/sh
shift
[ "$1" = -- ] && shift
case "$1" in
  ../scripts/ansible-preflight.sh)
    echo "$*" >> ../../plays.log
    i=0
    while [ $i -lt 50 ] && ! grep -qs play_pgid ../../ops/release/mitigations/*.yaml; do
      sleep 0.1; i=$((i+1))
    done
    cp ../../ops/release/mitigations/*.yaml ../../during-play.yaml 2>/dev/null
    if [ -e ../../reads-terminal ]; then
      read -r x
      (read -r x </dev/tty) 2>/dev/null
      echo ended >> ../../terminal.log
    fi
    echo 'PLAY RECAP'; echo 'core-a : ok=2 changed=1 unreachable=0 failed=0' ;;
  ansible)
    for h in $(cat ../../verify-hosts 2>/dev/null || echo core-a); do
      echo "$h | {status} | rc={rc} | (stdout) "
    done ;;
  ansible-inventory)
    [ -e ../../no-inventory ] && exit 1
    if [ -e ../../inventory.json ]; then cat ../../inventory.json
    else echo '{{"alpha_hosts": {{"hosts": ["core-a"]}}, "bravo_hosts": {{"hosts": ["core-a"]}}}}'; fi ;;
  *) exit 1 ;;
esac
"#
            ),
        );
        dir
    }

    /// alpha is reached and played; bravo cannot be reached.
    fn bravo_unreachable(_: &Path, name: &str, _: &[String], _: bool) -> Result<push::Transport> {
        if name == "bravo" {
            return Err(goat_errors::coded("GB-006", "door to bravo did not open").into());
        }
        Ok(push::Transport {
            kind: "direct".into(),
            detail: "direct".into(),
            inventories: vec!["inventory/mgmt-hosts.ini".into()],
        })
    }

    #[test]
    fn a_throw_that_stops_between_goatnets_keeps_what_it_did() {
        let dir = two_goatnets("throw-stops", 0);
        let o = Options {
            component: "zenoh-router",
            reason: "CVE-2026-0001",
            ack: "ada",
            lift: false,
            dry_run: false,
            record: None,
        };
        let r = run_with(&dir, &o, &bravo_unreachable).unwrap();
        assert!(!r.ok);
        // alpha's hosts are thrown: the record is there, so --lift can find it.
        let (_, rec) = open_record(&dir, "zenoh-router")
            .unwrap()
            .expect("a record of the throw that reached alpha");
        assert!(rec.goatnets["alpha"].verified_at.is_some());
        assert!(rec
            .goatnets
            .get("bravo")
            .is_none_or(|n| n.verified_at.is_none()));
        assert_eq!(rec.state, "partial");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_lift_that_stops_between_goatnets_keeps_what_it_did() {
        let dir = two_goatnets("lift-stops", 1);
        let mut rec = Record {
            schema: "goat-mitigation/v1".into(),
            component: "zenoh-router".into(),
            switch: "firewall-close".into(),
            target: "7447/tcp 7448/udp".into(),
            reason: "CVE-2026-0001".into(),
            ack: "ada".into(),
            thrown_at: "2026-12-16T10:00:00Z".into(),
            state: "thrown".into(),
            ..Default::default()
        };
        for g in ["alpha", "bravo"] {
            confirm(
                rec.goatnets.entry(g.into()).or_default(),
                false,
                "2026-12-16T10:01:00Z",
                &["core-a".to_string()],
            );
        }
        let path = dir.join(RECORDS).join("zenoh-router-20261216T100000Z.yaml");
        write_record(&path, &rec).unwrap();
        let o = Options {
            component: "zenoh-router",
            reason: "fixed in 1.2.3",
            ack: "bea",
            lift: true,
            dry_run: false,
            record: None,
        };
        let r = run_with(&dir, &o, &bravo_unreachable).unwrap();
        assert!(!r.ok);
        let (_, back) = open_record(&dir, "zenoh-router").unwrap().unwrap();
        // alpha is lifted: the record says so, and a later throw plays alpha again.
        assert!(back.lift.is_some(), "the lift is recorded");
        assert!(back.goatnets["alpha"].lifted_at.is_some());
        assert_eq!(back.state, "partial");
        let mut again = back.clone();
        begin(&mut again, false, "CVE-2026-0001", "ada", "t9");
        assert!(!net_done(&again.goatnets["alpha"], false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A record thrown and verified on alpha and bravo, each on core-a.
    fn thrown_on_alpha_and_bravo(dir: &Path, stem: &str) -> PathBuf {
        let mut rec = Record {
            schema: "goat-mitigation/v1".into(),
            component: "zenoh-router".into(),
            switch: "firewall-close".into(),
            target: "7447/tcp 7448/udp".into(),
            reason: "CVE-2026-0001".into(),
            ack: "ada".into(),
            thrown_at: "2026-12-16T10:00:00Z".into(),
            state: "thrown".into(),
            ..Default::default()
        };
        for g in ["alpha", "bravo"] {
            confirm(
                rec.goatnets.entry(g.into()).or_default(),
                false,
                "2026-12-16T10:01:00Z",
                &["core-a".to_string()],
            );
        }
        let path = dir.join(RECORDS).join(format!("{stem}.yaml"));
        write_record(&path, &rec).unwrap();
        path
    }

    fn all_reachable(_: &Path, _: &str, _: &[String], _: bool) -> Result<push::Transport> {
        Ok(push::Transport {
            kind: "direct".into(),
            detail: "direct".into(),
            inventories: vec!["inventory/mgmt-hosts.ini".into()],
        })
    }

    fn opts(lift: bool, record: Option<&str>) -> Options<'_> {
        Options {
            component: "zenoh-router",
            reason: if lift {
                "fixed in 1.2.3"
            } else {
                "CVE-2026-0001"
            },
            ack: if lift { "bea" } else { "ada" },
            lift,
            dry_run: false,
            record,
        }
    }

    const FIRST: &str = "zenoh-router-20261216T100000Z";
    const SECOND: &str = "zenoh-router-20261216T100500Z";

    #[test]
    fn a_host_the_record_does_not_hold_is_thrown_on_a_repeat_throw() {
        let dir = two_goatnets("new-host", 0);
        thrown_on_alpha_and_bravo(&dir, FIRST);
        // core-b joined alpha after the throw: the switch was never thrown there.
        std::fs::write(
            dir.join("inventory.json"),
            r#"{"alpha_hosts": {"hosts": ["core-a", "core-b"]}, "bravo_hosts": {"hosts": ["core-a"]}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("verify-hosts"), "core-a core-b\n").unwrap();
        let r = run_with(&dir, &opts(false, None), &all_reachable).unwrap();
        let plays = std::fs::read_to_string(dir.join("plays.log")).unwrap_or_default();
        assert!(
            plays.contains("alpha_hosts,localhost"),
            "alpha is played: {plays:?}"
        );
        assert!(
            !plays.contains("bravo_hosts,localhost"),
            "bravo is not: {plays:?}"
        );
        let (_, rec) = open_record(&dir, "zenoh-router").unwrap().unwrap();
        assert_eq!(rec.goatnets["alpha"].hosts, ["core-a", "core-b"]);
        assert!(rec.goatnets["alpha"].verified_at.is_some());
        assert_eq!(rec.goatnets["bravo"].hosts, ["core-a"]);
        assert_eq!(rec.state, "thrown");
        assert!(r.ok, "{:?}", r.checks);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_lift_that_would_leave_a_recorded_goatnet_unplayed_is_refused() {
        // verify exits 1 where the switch is open again: lifted.
        let dir = two_goatnets("lift-dropped", 1);
        let path = thrown_on_alpha_and_bravo(&dir, FIRST);
        let before = std::fs::read_to_string(&path).unwrap();
        // pins no longer list bravo; its hosts are still thrown.
        let pins = std::fs::read_to_string(dir.join(PINS)).unwrap();
        let fewer = pins.replace("  bravo:\n    members: [bravo_hosts]\n", "");
        assert_ne!(pins, fewer);
        std::fs::write(dir.join(PINS), fewer).unwrap();
        let why = refused(&run_with(&dir, &opts(true, None), &all_reachable).unwrap());
        assert!(why.contains("bravo") && why.contains(PINS), "{why}");
        assert!(!dir.join("plays.log").exists(), "no goatnet is lifted");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        // Read over every goatnet it holds, the record is not lifted while bravo is not.
        let mut rec: Record = serde_yaml::from_str(&before).unwrap();
        confirm(rec.goatnets.get_mut("alpha").unwrap(), true, "t9", &[]);
        assert_eq!(record_state(&rec, &["alpha".to_string()]), "partial");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_goatnet_whose_inventory_cannot_be_read_is_not_confirmed() {
        // A throw: every host that answers verify holds, but the hosts the goatnet should
        // have are not known.
        let dir = two_goatnets("no-inventory-throw", 0);
        std::fs::write(dir.join("no-inventory"), "").unwrap();
        let r = run_with(&dir, &opts(false, None), &all_reachable).unwrap();
        assert!(!r.ok);
        let (_, rec) = open_record(&dir, "zenoh-router").unwrap().unwrap();
        for g in ["alpha", "bravo"] {
            assert!(rec.goatnets[g].verified_at.is_none(), "{g} is not verified");
        }
        assert_eq!(rec.state, "partial");
        std::fs::remove_dir_all(&dir).unwrap();

        // A lift: the same, read as not lifted.
        let dir = two_goatnets("no-inventory-lift", 1);
        thrown_on_alpha_and_bravo(&dir, FIRST);
        std::fs::write(dir.join("no-inventory"), "").unwrap();
        let r = run_with(&dir, &opts(true, None), &all_reachable).unwrap();
        assert!(!r.ok);
        let (_, rec) = open_record(&dir, "zenoh-router").unwrap().unwrap();
        for g in ["alpha", "bravo"] {
            assert!(rec.goatnets[g].lifted_at.is_none(), "{g} is not lifted");
        }
        assert_eq!(rec.state, "partial");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_run_while_another_run_holds_the_lock_is_refused() {
        let dir = two_goatnets("locked", 0);
        std::fs::create_dir_all(dir.join(RECORDS)).unwrap();
        let held = std::fs::File::create(dir.join(RECORDS).join(".mitigate.lock")).unwrap();
        held.lock().unwrap();
        for lift in [false, true] {
            let why = refused(&run_with(&dir, &opts(lift, None), &all_reachable).unwrap());
            assert!(why.contains(".mitigate.lock"), "{why}");
        }
        assert!(!dir.join("plays.log").exists(), "no play runs");
        assert!(open_record(&dir, "zenoh-router").unwrap().is_none());
        drop(held);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn two_open_records_are_refused_until_the_run_names_one() {
        let dir = two_goatnets("two-open", 1);
        thrown_on_alpha_and_bravo(&dir, FIRST);
        thrown_on_alpha_and_bravo(&dir, SECOND);
        for lift in [false, true] {
            let why = refused(&run_with(&dir, &opts(lift, None), &all_reachable).unwrap());
            assert!(
                why.contains(FIRST) && why.contains(SECOND) && why.contains("--record"),
                "{why}"
            );
        }
        let unknown = "zenoh-router-20261216T999999Z";
        let why = refused(&run_with(&dir, &opts(true, Some(unknown)), &all_reachable).unwrap());
        assert!(why.contains(unknown), "{why}");
        assert!(!dir.join("plays.log").exists(), "no play runs");

        let r = run_with(&dir, &opts(true, Some(FIRST)), &all_reachable).unwrap();
        assert!(r.ok, "{:?}", r.checks);
        let read = |stem: &str| -> Record {
            let p = dir.join(RECORDS).join(format!("{stem}.yaml"));
            serde_yaml::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
        };
        assert_eq!(read(FIRST).state, "lifted");
        assert_eq!(
            read(SECOND).state,
            "thrown",
            "the record not named is left as it was"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_run_is_refused_while_the_play_its_record_names_still_runs() {
        let dir = two_goatnets("live-play", 0);
        let path = thrown_on_alpha_and_bravo(&dir, FIRST);
        // A run was killed while its play ran: the play's process group is still alive.
        let mut play = {
            use std::os::unix::process::CommandExt;
            std::process::Command::new("sleep")
                .arg("30")
                .process_group(0)
                .spawn()
                .unwrap()
        };
        let pgid = play.id();
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str(&format!("play_pgid: {pgid}\n"));
        std::fs::write(&path, text).unwrap();
        let runs: Vec<Report> = [false, true]
            .into_iter()
            .map(|lift| run_with(&dir, &opts(lift, None), &all_reachable).unwrap())
            .collect();
        play.kill().unwrap();
        play.wait().unwrap();
        for r in &runs {
            let why = refused(r);
            assert!(why.contains(&format!("process group {pgid}")), "{why}");
        }
        assert!(!dir.join("plays.log").exists(), "no play runs");

        // The group has ended: the run goes on, and the record no longer names it.
        let r = run_with(&dir, &opts(false, None), &all_reachable).unwrap();
        assert!(r.ok, "{:?}", r.checks);
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("play_pgid"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_record_names_the_play_process_group_while_the_play_runs() {
        let dir = two_goatnets("play-pgid", 0);
        let r = run_with(&dir, &opts(false, None), &all_reachable).unwrap();
        assert!(r.ok, "{:?}", r.checks);
        // The stand-in play copied the record as it stood while the play ran.
        let during: serde_yaml::Value =
            serde_yaml::from_str(&std::fs::read_to_string(dir.join("during-play.yaml")).unwrap())
                .unwrap();
        assert!(
            during["play_pgid"].as_u64().is_some_and(|p| p > 1),
            "{during:?}"
        );
        let (p, _) = open_record(&dir, "zenoh-router").unwrap().unwrap();
        assert!(
            !std::fs::read_to_string(p).unwrap().contains("play_pgid"),
            "cleared once the play has ended"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The run under a terminal, as an operator starts it: this test binary runs itself
    /// again as the foreground process of a pty, and that run throws.
    #[test]
    fn a_play_that_reads_the_terminal_does_not_stop_the_run() {
        const INNER: &str = "GB_TEST_MITIGATE_PTY_DIR";
        if let Some(dir) = std::env::var_os(INNER) {
            let dir = PathBuf::from(dir);
            let r = run_with(&dir, &opts(false, None), &all_reachable).unwrap();
            assert!(r.ok, "{:?}", r.checks);
            std::fs::write(dir.join("run-ended"), "").unwrap();
            return;
        }
        let dir = two_goatnets("terminal", 0);
        std::fs::write(dir.join("reads-terminal"), "").unwrap();
        let log = std::fs::File::create(dir.join("pty.log")).unwrap();
        let mut run = crate::runner::Cmd::new("python3")
            .args(["-c", "import pty, sys; pty.spawn(sys.argv[1:])"])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "mitigate::tests::a_play_that_reads_the_terminal_does_not_stop_the_run",
                "--nocapture",
            ])
            .env(INNER, &dir)
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while run.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let ended = run.try_wait().unwrap().is_some();
        if !ended {
            // The play is stopped on its read and the run waits for it: end both.
            let (_, rec) = open_record(&dir, "zenoh-router").unwrap().unwrap();
            if let Some(pg) = rec.play_pgid {
                let _ = crate::runner::Cmd::new("sh")
                    .args(["-c", r#"kill -KILL "-$1""#, "sh", &pg.to_string()])
                    .output();
            }
            let _ = run.kill();
            let _ = run.wait();
        }
        let said = std::fs::read_to_string(dir.join("pty.log")).unwrap_or_default();
        assert!(
            ended,
            "the run still waits for a play that reads the terminal: {said}"
        );
        assert!(dir.join("run-ended").exists(), "{said}");
        let reads = std::fs::read_to_string(dir.join("terminal.log")).unwrap();
        assert_eq!(
            reads.lines().count(),
            2,
            "both plays ran to their end: {reads}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_lift_that_stops_before_it_confirms_leaves_the_record_partial() {
        let nets = vec!["zagros".to_string()];
        let mut rec = Record::default();
        begin(&mut rec, false, "CVE-2026-0001", "ada", "t0");
        let net = rec.goatnets.entry("zagros".into()).or_default();
        started(net, false);
        assert_eq!(record_state(&rec, &nets), "partial");
        confirm(
            rec.goatnets.get_mut("zagros").unwrap(),
            false,
            "t1",
            &["core-a".to_string()],
        );
        assert_eq!(record_state(&rec, &nets), "thrown");
        assert!(rec.goatnets["zagros"].not_mitigated.is_none());

        // The lift's run stops after its play started: not thrown, and a throw plays it again.
        begin(&mut rec, true, "early", "bea", "t2");
        started(rec.goatnets.get_mut("zagros").unwrap(), true);
        assert_eq!(record_state(&rec, &nets), "partial");
        begin(&mut rec, false, "CVE-2026-0001", "ada", "t3");
        assert!(!net_done(&rec.goatnets["zagros"], false));
    }

    #[test]
    fn an_open_record_of_another_switch_or_target_is_refused() {
        // The stanza now closes 7447/tcp 7448/udp; the open record closed 9999/tcp.
        let pins = format!(
            "# the stanza changed after the throw\ngoatnets:\n  zagros:\n    members: [zagros_hosts]\ncomponents:\n  zenoh-router:\n    var: zenoh_image\n    opt_in: true\n    fleet: \"z@sha256:1\"\n    mitigation: {}\n",
            zenoh()["mitigation"]
        );
        let dir = repo(&pins);
        let rec = Record {
            schema: "goat-mitigation/v1".into(),
            component: "zenoh-router".into(),
            switch: "firewall-close".into(),
            target: "9999/tcp".into(),
            reason: "CVE-2026-0001".into(),
            ack: "ada".into(),
            thrown_at: "2026-12-16T10:00:00Z".into(),
            state: "thrown".into(),
            ..Default::default()
        };
        let path = dir.join(RECORDS).join("zenoh-router-20261216T100000Z.yaml");
        write_record(&path, &rec).unwrap();
        for lift in [false, true] {
            let o = Options {
                component: "zenoh-router",
                reason: "CVE-2026-0001",
                ack: "ada",
                lift,
                dry_run: true,
                record: None,
            };
            let why = refused(&run(&dir, &o).unwrap());
            assert!(
                why.contains("was thrown as firewall-close 9999/tcp"),
                "{why}"
            );
            assert!(why.contains("firewall-close 7447/tcp 7448/udp"), "{why}");
            // The recovery is a command that runs, and names the case the fresh-source
            // check judges against the release tag.
            assert!(
                why.contains(
                    "goatbuilder mitigate zenoh-router --lift --reason '<why>' --ack '<name>'"
                ),
                "{why}"
            );
            assert!(why.contains("merge that commit to main"), "{why}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
