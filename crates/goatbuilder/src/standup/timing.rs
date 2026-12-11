//! Phase timings, the operator-stop record and the run evidence.

use super::*;

/// One row per executed step in `<state_dir>/<file>`, with the columns
/// goat-standup.sh writes (ts, phase, label, seconds, rc, cause), so every run
/// reads back the same way: standup writes `standup-<site>-timings.tsv`,
/// join-node `join-node-<site>-<node>-timings.tsv`, teardown
/// `teardown-<site>-timings.tsv`. The cause is `ok` for a step that passed,
/// the catalog code a failed step's output matched, `uncatalogued` when no code
/// covers it ([`crate::explain_phase::cause`]), and `operator` for phase 11.
pub(crate) fn record_timing(
    state_dir: &str,
    file: &str,
    n: u32,
    label: &str,
    secs: u64,
    rc: i32,
    cause: &str,
) {
    append_row(
        state_dir,
        file,
        &format!(
            "{}\t{n}\t{label}\t{secs}\t{rc}\t{cause}",
            crate::push::stamp_pub()
        ),
    );
}

/// A stop with no duration yet: the run left at step `n` (`operator` at
/// phase 11, `stopped` after a phase that stops the run on purpose). The
/// resumed run closes an `operator` row ([`close_operator_stop`]).
pub(crate) fn record_stop(state_dir: &str, file: &str, n: u32, label: &str, cause: &str) {
    append_row(
        state_dir,
        file,
        &format!("{}\t{n}\t{label}\t-\t-\t{cause}", crate::push::stamp_pub()),
    );
}

/// The controller as a measured input (docs/design/goatbuilder-speed.md, "The
/// controller as a measured input"): its cores, load and free memory
/// ([`crate::controller`], read in process, so the plan is unchanged), written
/// as the run's first row of the timings file (phase = the run's first phase,
/// cause `controller`), as goat-standup.sh writes it, and shown; with a note
/// when the load or the memory would slow the run.
pub(super) fn record_controller(
    state_dir: &str,
    file: &str,
    from: u32,
    facts: &crate::controller::Facts,
) -> Vec<Check> {
    let text = crate::controller::line(facts);
    record_timing(
        state_dir,
        file,
        from,
        &format!("controller: {text}"),
        0,
        0,
        "controller",
    );
    let mut rows = vec![row("controller", text)];
    if let Some(why) = crate::controller::warning(facts) {
        rows.push(row(
            "note",
            format!("WARN — the controller would slow this run: {why}"),
        ));
    }
    rows
}

/// The variable that names a run's start-up trace directory to
/// ops/scripts/standup-phase-run. A helper command that is no step (reading the
/// stored service tokens) is run without it.
pub(super) const STARTUP_TRACE_DIR: &str = "GOAT_STARTUP_TRACE_DIR";

/// Where a run keeps each step's start-up trace: one file per step, mode 0600,
/// made by ops/scripts/standup-phase-run, holding layer names and times only.
pub(crate) fn startup_trace_dir(state_dir: &str, site: &str) -> String {
    format!("{state_dir}/standup-{site}-startup")
}

fn append_row(state_dir: &str, file: &str, line: &str) {
    use std::io::Write;
    let dir = Path::new(state_dir);
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(file))
    {
        let _ = writeln!(f, "{line}");
    }
}

fn row_time(ts: &str) -> Option<chrono::NaiveDateTime> {
    chrono::NaiveDateTime::parse_from_str(ts, "%Y%m%dT%H%M%SZ").ok()
}

/// A run resumed `--from <from>` after the operator step: when the file's last
/// row is an open `operator` row for an earlier phase, write its closing row,
/// with the wall time from the stop to `now`. The seconds written, or None
/// when there was no open row to close.
pub(crate) fn close_operator_stop(
    state_dir: &str,
    file: &str,
    from: u32,
    now: chrono::NaiveDateTime,
) -> Option<u64> {
    let text = std::fs::read_to_string(Path::new(state_dir).join(file)).ok()?;
    let last: Vec<&str> = text.lines().last()?.split('\t').collect();
    let [ts, n, label, "-", "-", "operator"] = last[..] else {
        return None;
    };
    if n.parse::<u32>().ok()? >= from {
        return None;
    }
    let secs = (now - row_time(ts)?).num_seconds().max(0) as u64;
    append_row(
        state_dir,
        file,
        &format!(
            "{}\t{n}\t{label}\t{secs}\t0\toperator",
            now.format("%Y%m%dT%H%M%SZ")
        ),
    );
    Some(secs)
}

/// The founder run's numbers (docs/design/goatbuilder-hardware-measurement.md,
/// "What the binary prints and keeps"), read from a standup timings file: from
/// the latest phase-1 row to `now`, the wall time across every resume; phase
/// 11's closed row; the total without it; and the stops. A stop is an open row
/// (the operator step, or a deliberate stop) or a failed step; a failed step is
/// a defect stop, named by its cause. None when the file has no phase-1 row.
pub(crate) fn run_evidence(file: &str, now: chrono::NaiveDateTime) -> Option<String> {
    let rows: Vec<Vec<&str>> = file
        .lines()
        .map(|l| l.split('\t').collect())
        .filter(|r: &Vec<&str>| r.len() >= 5)
        .collect();
    let first = rows.iter().rposition(|r| r[1] == "1")?;
    let rows = &rows[first..];
    let start = row_time(rows[0][0])? - chrono::Duration::seconds(rows[0][3].parse().unwrap_or(0));
    let total = (now - start).num_seconds().max(0) as u64;
    let cause = |r: &Vec<&str>| r.get(5).copied().unwrap_or("").to_string();
    let p11: Option<u64> = rows
        .iter()
        .rev()
        .find(|r| r[1] == "11" && r[3] != "-")
        .and_then(|r| r[3].parse().ok());
    let (mut operator, mut deliberate, mut defects) = (0, 0, Vec::new());
    for r in rows {
        match (r[3], r[4]) {
            ("-", _) if cause(r) == "operator" => operator += 1,
            ("-", _) => deliberate += 1,
            (_, "0") => {}
            _ => defects.push(match cause(r).as_str() {
                "" => format!("exit {}", r[4]),
                c => c.to_string(),
            }),
        }
    }
    let p11_text = match p11 {
        Some(p) => format!(
            "phase 11 {p}s, without phase 11 {}s ({} min)",
            total.saturating_sub(p),
            total.saturating_sub(p) / 60
        ),
        None => "phase 11 not recorded".to_string(),
    };
    let mut parts = Vec::new();
    if operator > 0 {
        parts.push((operator, "the operator step".to_string()));
    }
    if deliberate > 0 {
        parts.push((
            deliberate,
            format!(
                "{} on purpose",
                if deliberate == 1 { "a stop" } else { "stops" }
            ),
        ));
    }
    if !defects.is_empty() {
        parts.push((
            defects.len(),
            format!(
                "{}: {}",
                if defects.len() == 1 {
                    "a defect"
                } else {
                    "defects"
                },
                defects.join(", ")
            ),
        ));
    }
    let n: usize = parts.iter().map(|p| p.0).sum();
    let stops = match n {
        0 => "no stops".to_string(),
        1 => format!("1 stop ({})", parts[0].1),
        _ => format!(
            "{n} stops ({})",
            parts
                .iter()
                .map(|(k, w)| format!("{k} {w}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let slowest: Vec<String> = slowest_phases(rows)
        .iter()
        .take(3)
        .map(|(n, secs)| format!("{n} {secs}s"))
        .collect();
    let slowest = if slowest.is_empty() {
        String::new()
    } else {
        format!("; slowest phases: {}", slowest.join(", "))
    };
    Some(format!(
        "since phase 1: {total}s ({} min), {p11_text}; {stops}{slowest}",
        total / 60
    ))
}

/// Each phase's time across resumes, slowest first, phase 11 left out (it is
/// reported on its own): the wall time of each stretch of consecutive rows of
/// one phase, from the earliest step's start (its row's time less its seconds)
/// to the latest row, summed over the phase's stretches. Steps run side by side
/// in phase 12's waves count once; a failed step ends its stretch, so the time
/// until the resume is not the phase's, nor is the wait after an open row.
fn slowest_phases(rows: &[Vec<&str>]) -> Vec<(u32, u64)> {
    let mut by: BTreeMap<u32, u64> = BTreeMap::new();
    let mut stretch: Option<(u32, chrono::NaiveDateTime, chrono::NaiveDateTime)> = None;
    let mut end = |s: &mut Option<(u32, chrono::NaiveDateTime, chrono::NaiveDateTime)>| {
        if let Some((n, a, b)) = s.take() {
            *by.entry(n).or_default() += (b - a).num_seconds().max(0) as u64;
        }
    };
    for r in rows {
        let (Ok(n), Ok(secs), Some(t)) = (r[1].parse::<u32>(), r[3].parse::<i64>(), row_time(r[0]))
        else {
            // An open row is a stop: the wait until the resume is no phase's.
            end(&mut stretch);
            continue;
        };
        if n == 11 {
            continue;
        }
        let start = t - chrono::Duration::seconds(secs);
        match &mut stretch {
            Some((m, a, b)) if *m == n => {
                *a = (*a).min(start);
                *b = (*b).max(t);
            }
            _ => {
                end(&mut stretch);
                stretch = Some((n, start, t));
            }
        }
        if r[4] != "0" {
            end(&mut stretch);
        }
    }
    end(&mut stretch);
    let mut v: Vec<(u32, u64)> = by.into_iter().collect();
    v.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
    v
}

/// The run's timing line: total wall-clock and the slowest phases first, so the
/// next run knows where its hour went.
pub(crate) fn timing_summary(t: &[(u32, String, u64)], total: u64) -> String {
    let mut by: Vec<&(u32, String, u64)> = t.iter().collect();
    by.sort_by_key(|x| std::cmp::Reverse(x.2));
    let top: Vec<String> = by
        .iter()
        .take(5)
        .map(|(n, l, s)| format!("{n} {l} {s}s"))
        .collect();
    format!(
        "total {total}s ({} min) over {} phases; slowest: {}",
        total / 60,
        t.len(),
        top.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The founder run's numbers come from the record: from the latest phase-1
    /// row, the wall time across resumes, phase 11's closed row, and every stop
    /// (an open row, or a failed step); a failed step is a defect stop.
    #[test]
    fn the_run_evidence_reads_the_founder_numbers_from_the_record() {
        let file = "20270101T095000Z\t1\told run\t5\t0\tok\n\
20270101T100010Z\t1\tgates\t10\t0\tok\n\
20270101T100500Z\t3\tcerts\t290\t0\tok\n\
20270101T101000Z\t7\ttls\t300\t4\tX-SSH-001\n\
20270101T102000Z\t7\ttls\t300\t0\tok\n\
20270101T102100Z\t11\tfirst login\t-\t-\toperator\n\
20270101T103100Z\t11\tfirst login\t600\t0\toperator\n\
20270101T104000Z\t14\tcross\t60\t0\tok\n";
        let now = chrono::NaiveDate::from_ymd_opt(2027, 1, 1)
            .unwrap()
            .and_hms_opt(10, 40, 0)
            .unwrap();
        let s = run_evidence(file, now).unwrap();
        assert_eq!(s, "since phase 1: 2400s (40 min), phase 11 600s, without phase 11 1800s (30 min); 2 stops (1 the operator step, 1 a defect: X-SSH-001); slowest phases: 7 600s, 3 290s, 14 60s");
        assert!(
            run_evidence("20270101T100010Z\t3\tcerts\t10\t0\tok\n", now).is_none(),
            "no phase-1 row, no founder numbers"
        );
    }

    /// A phase's time across resumes is the wall time of each stretch of its
    /// rows, summed: steps run side by side in waves count once, and the time
    /// between a failed step and its resume is not the phase's.
    #[test]
    fn the_slowest_phases_are_wall_time_across_resumes() {
        let file = "20270101T100010Z\t1\tgates\t10\t0\tok\n\
20270101T100030Z\t12\ta\t30\t0\tok\n\
20270101T100031Z\t12\tb\t31\t0\tok\n\
20270101T100100Z\t12\tc\t29\t0\tok\n\
20270101T100200Z\t13\td\t20\t5\tuncatalogued\n\
20270101T101000Z\t13\td\t50\t0\tok\n";
        let now = chrono::NaiveDate::from_ymd_opt(2027, 1, 1)
            .unwrap()
            .and_hms_opt(10, 10, 0)
            .unwrap();
        let s = run_evidence(file, now).unwrap();
        assert!(
            s.ends_with("; slowest phases: 13 70s, 12 60s, 1 10s"),
            "{s}"
        );
    }

    /// The controller is a measured input: a run's first timings row carries
    /// its cores, load and free memory, at the run's first phase, cause
    /// `controller`; it is shown, with a warning when the load would slow the
    /// run, and a phase-1 row after it is still the run's start (run_evidence).
    #[test]
    fn a_run_records_its_controller_first() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().to_str().unwrap();
        let facts = crate::controller::Facts {
            cores: Some(2),
            load: Some([1.75, 1.0, 0.5]),
            mem_available_mb: Some(4000),
        };
        let rows = record_controller(d, "f.tsv", 1, &facts);
        assert_eq!(
            rows.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["controller", "note"],
            "{rows:?}"
        );
        assert_eq!(
            rows[0].detail,
            "cores=2 load1=1.75 load5=1.00 load15=0.50 mem_available_mb=4000"
        );
        assert!(
            rows[1].detail.starts_with(
                "WARN — the controller would slow this run: the one-minute load is 1.75 on 2 cores"
            ),
            "{}",
            rows[1].detail
        );
        record_timing(d, "f.tsv", 1, "config preflight", 2, 0, "ok");
        let text = std::fs::read_to_string(t.path().join("f.tsv")).unwrap();
        let first: Vec<&str> = text.lines().next().unwrap().split('\t').collect();
        assert_eq!(
            &first[1..],
            &[
                "1",
                &format!("controller: {}", rows[0].detail),
                "0",
                "0",
                "controller"
            ]
        );
        let now = chrono::Utc::now().naive_utc() + chrono::Duration::seconds(5);
        assert!(
            run_evidence(&text, now).unwrap().contains("no stops"),
            "the controller row is no stop"
        );
    }

    /// Every step a run starts names where its start-up trace goes.
    #[test]
    fn a_step_names_its_startup_trace_directory() {
        assert_eq!(
            startup_trace_dir("/s", "zagros"),
            "/s/standup-zagros-startup"
        );
        let sh = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/scripts/goat-standup.sh"),
        )
        .unwrap();
        assert!(
            sh.contains("GOAT_STARTUP_TRACE_DIR=\"$STATE_DIR/standup-$SITE-startup\""),
            "both avenues name the same directory"
        );
    }

    #[test]
    fn a_row_carries_its_cause_and_an_open_stop_has_no_duration() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().to_str().unwrap();
        record_timing(d, "f.tsv", 3, "certs", 12, 0, "ok");
        record_stop(d, "f.tsv", 11, "first login", "operator");
        let text = std::fs::read_to_string(t.path().join("f.tsv")).unwrap();
        let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split('\t').collect()).collect();
        assert_eq!(&rows[0][1..], &["3", "certs", "12", "0", "ok"]);
        assert_eq!(&rows[1][1..], &["11", "first login", "-", "-", "operator"]);
        let later = chrono::NaiveDateTime::parse_from_str(rows[1][0], "%Y%m%dT%H%M%SZ").unwrap()
            + chrono::Duration::seconds(75);
        assert_eq!(close_operator_stop(d, "f.tsv", 12, later), Some(75));
        assert_eq!(
            close_operator_stop(d, "f.tsv", 12, later),
            None,
            "closed once"
        );
        let text = std::fs::read_to_string(t.path().join("f.tsv")).unwrap();
        assert!(
            text.lines()
                .last()
                .unwrap()
                .ends_with("\t11\tfirst login\t75\t0\toperator"),
            "{text}"
        );
    }

    #[test]
    fn timing_summary_names_the_slowest_phases_first() {
        let t = vec![
            (2, "baseline".to_string(), 600),
            (6, "ory".to_string(), 120),
            (12, "portal".to_string(), 900),
        ];
        let s = timing_summary(&t, 1620);
        assert!(
            s.starts_with(
                "total 1620s (27 min) over 3 phases; slowest: 12 portal 900s; 2 baseline 600s"
            ),
            "{s}"
        );
    }

    /// The founder numbers count a deliberate stop as one on purpose, not as
    /// the operator step or a defect, and one stop reads as one.
    #[test]
    fn the_run_evidence_counts_a_deliberate_stop_on_its_own() {
        let now = chrono::NaiveDate::from_ymd_opt(2027, 1, 1)
            .unwrap()
            .and_hms_opt(10, 10, 0)
            .unwrap();
        let one = "20270101T100010Z\t1\tgates\t10\t0\tok\n20270101T100500Z\t10\tbot token\t-\t-\tstopped\n";
        assert_eq!(run_evidence(one, now).unwrap(), "since phase 1: 600s (10 min), phase 11 not recorded; 1 stop (a stop on purpose); slowest phases: 1 10s");
        let two = format!("{one}20270101T100600Z\t10\tbot token\t-\t-\tstopped\n");
        assert!(
            run_evidence(&two, now)
                .unwrap()
                .contains("; 2 stops (2 stops on purpose);"),
            "{}",
            run_evidence(&two, now).unwrap()
        );
    }
}
