//! What a command shows while it runs (docs/design/goatbuilder-output-levels.md):
//! the output level every verb shares, and the run's log.
//!
//! - [`Level`]: quiet (`-q`), normal (the default), verbose (`-v`) and debug
//!   (`-vv`). The runner asks [`shows`] before it prints a line on stderr.
//! - The run's log, `<state>/runs/<id>/output.log` (a `--mock` run's under the
//!   system's temporary directory): every line at debug, whatever the level on
//!   screen, each tool's output line prefixed with its step. [`start`] opens it;
//!   [`log`] appends to it.
//! - [`failure_block`]: what every level prints when a step fails.
//!
//! The level never touches stdout in `-o json|yaml`, and never an exit code.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The four output levels, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Failures only; the verdict is on stdout.
    Quiet,
    /// One line when a step starts and one when it ends.
    Normal,
    /// Normal, plus the full output of the tools underneath.
    Verbose,
    /// Verbose, plus every command run and every setting read.
    Debug,
}

impl Level {
    /// The level the flags ask for: `-q`, else the number of `-v`.
    pub fn from_flags(quiet: bool, verbose: u8) -> Level {
        match (quiet, verbose) {
            (true, _) => Level::Quiet,
            (false, 0) => Level::Normal,
            (false, 1) => Level::Verbose,
            (false, _) => Level::Debug,
        }
    }

    /// The level for a run: the flags when they ask for one, else
    /// `GOATBUILDER_LEVEL` (quiet, normal, verbose or debug), so a harness that
    /// keeps a run's output sets it once; else normal. A value that names no
    /// level is an error, naming the four.
    pub fn resolve(quiet: bool, verbose: u8, env: Option<&str>) -> Result<Level, String> {
        if quiet || verbose > 0 {
            return Ok(Level::from_flags(quiet, verbose));
        }
        match env.map(str::trim) {
            None | Some("") => Ok(Level::Normal),
            Some("quiet") => Ok(Level::Quiet),
            Some("normal") => Ok(Level::Normal),
            Some("verbose") => Ok(Level::Verbose),
            Some("debug") => Ok(Level::Debug),
            Some(other) => Err(format!("GOATBUILDER_LEVEL={other} names no output level: set quiet, normal, verbose or debug, or unset it")),
        }
    }
}

static LEVEL: Mutex<Level> = Mutex::new(Level::Normal);

/// Set the level for this process, once, from the flags.
pub fn set_level(l: Level) {
    *LEVEL.lock().unwrap_or_else(|e| e.into_inner()) = l;
}

pub fn level() -> Level {
    #[cfg(test)]
    if let Some(l) = LEVEL_IN_TEST.with(|c| c.get()) {
        return l;
    }
    *LEVEL.lock().unwrap_or_else(|e| e.into_inner())
}

// Unit tests share one process: a test sets its level on its own thread.
#[cfg(test)]
thread_local! {
    static LEVEL_IN_TEST: std::cell::Cell<Option<Level>> = const { std::cell::Cell::new(None) };
}

/// A unit test's own level, on its thread; `None` returns to the process's.
#[cfg(test)]
pub fn set_level_in_test(l: Option<Level>) {
    LEVEL_IN_TEST.with(|c| c.set(l));
}

/// Whether a line of level `at` prints on stderr at the level in force.
pub fn shows(at: Level) -> bool {
    level() >= at
}

/// How many log-only run directories (no `run.json`) each verb keeps.
pub const KEEP_LOG_ONLY: usize = 20;

struct RunLog {
    dir: PathBuf,
    file: Option<std::fs::File>,
}

static RUN_LOG: Mutex<Option<RunLog>> = Mutex::new(None);

/// The run's id: `<UTC time>-<verb>-<pid>`, as the run record's.
pub fn run_id(verb: &str) -> String {
    format!(
        "{}-{verb}-{}",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
        std::process::id()
    )
}

/// Where a `--mock` run keeps its log: under the system's temporary directory,
/// so fixture runs and tests never write to the real state directory.
pub fn mock_runs_root() -> PathBuf {
    std::env::temp_dir().join("goatbuilder-runs")
}

/// Open the run's log under `<root>/<id>/output.log`, after removing the oldest
/// log-only directories of this verb beyond [`KEEP_LOG_ONLY`]. Returns the run's
/// directory. The directory is made `0700` and the file `0600`.
pub fn start(root: &Path, verb: &str) -> PathBuf {
    prune(root, verb, KEEP_LOG_ONLY.saturating_sub(1));
    let dir = root.join(run_id(verb));
    let file = open_private(&dir);
    *RUN_LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(RunLog {
        dir: dir.clone(),
        file,
    });
    dir
}

fn open_private(dir: &Path) -> Option<std::fs::File> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir).ok()?;
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(dir.join("output.log")).ok()
}

/// The run's directory, once [`start`] opened it.
pub fn run_dir() -> Option<PathBuf> {
    RUN_LOG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|r| r.dir.clone())
}

/// The run's log file, once [`start`] opened it.
pub fn log_path() -> Option<PathBuf> {
    run_dir().map(|d| d.join("output.log"))
}

/// Append one line to the run's log. A no-op before [`start`].
pub fn log(line: &str) {
    if let Some(r) = RUN_LOG.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        if let Some(f) = r.file.as_mut() {
            let _ = writeln!(f, "{line}");
        }
    }
}

static SETTINGS_SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A setting goatbuilder read: at debug, its name and where it came from, once
/// per name, on stderr and in the run's log. Never its value.
pub fn setting(name: &str, source: &str) {
    {
        let mut seen = SETTINGS_SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.iter().any(|n| n == name) {
            return;
        }
        seen.push(name.to_string());
    }
    let line = format!("  setting {name} (from {source})");
    log(&line);
    if shows(Level::Debug) {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

/// Remove this verb's log-only directories (those with no `run.json`) beyond the
/// newest `keep`. A directory holding a run record is never touched, nor any
/// directory of another verb or not named as a run.
pub fn prune(root: &Path, verb: &str, keep: usize) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    let tag = format!("-{verb}-");
    let mut ours: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.contains(&tag) && n.as_bytes().first().is_some_and(u8::is_ascii_digit)
        })
        .map(|e| e.path())
        .filter(|p| !p.join("run.json").exists())
        .collect();
    ours.sort();
    let extra = ours.len().saturating_sub(keep);
    for d in ours.into_iter().take(extra) {
        remove_log_only(&d);
    }
}

/// Remove a log-only run directory: its `output.log`, its per-command logs, then
/// the directory itself. Anything else in it keeps it.
fn remove_log_only(d: &Path) {
    let _ = std::fs::remove_file(d.join("output.log"));
    if let Ok(rd) = std::fs::read_dir(d.join("logs")) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
        let _ = std::fs::remove_dir(d.join("logs"));
    }
    let _ = std::fs::remove_dir(d);
}

/// What every level prints when a step fails: the step, why (the lines of its
/// output that matched the error catalog, at most 10, else its last 15 lines),
/// each matched catalog entry with its first fix, and the logs.
pub fn failure_block(
    outcome: &str,
    step_log: Option<&Path>,
    run_log: Option<&Path>,
    shown: impl Fn(&Path) -> String,
) -> Vec<String> {
    let mut out = vec![format!("  FAILED: {outcome}")];
    let text = step_log
        .and_then(|p| std::fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let why = why_lines(&text);
    if !why.is_empty() {
        out.push("  why:".to_string());
        out.extend(why.into_iter().map(|l| format!("    {l}")));
    }
    let i = goat_errors::interpret(&text);
    if !i.unrecognised {
        for h in &i.hits {
            out.push(format!("  {}: {}", h.code, h.entry.title));
            if let Some(f) = h.entry.fixes.first() {
                out.push(format!("    fix: {f}"));
            }
        }
    }
    match (run_log, step_log) {
        (Some(r), Some(s)) => out.push(format!("  log {} (this step: {})", shown(r), shown(s))),
        (Some(r), None) => out.push(format!("  log {}", shown(r))),
        (None, Some(s)) => out.push(format!("  log {}", shown(s))),
        (None, None) => {}
    }
    out
}

/// The lines that say why a step failed: each line a catalog pattern matched,
/// in the order they appear, at most 10; with no match, the last 15 lines.
pub fn why_lines(text: &str) -> Vec<String> {
    let i = goat_errors::interpret(text);
    let mut lines: Vec<String> = Vec::new();
    if !i.unrecognised {
        let mut hits: Vec<&goat_errors::Hit> = i
            .hits
            .iter()
            .filter(|h| h.layer == goat_errors::Layer::Pattern)
            .collect();
        hits.sort_by_key(|h| h.at);
        for h in hits {
            if !h.evidence.is_empty() && !lines.contains(&h.evidence) {
                lines.push(h.evidence.clone());
            }
        }
        lines.truncate(10);
    }
    if lines.is_empty() {
        let all: Vec<&str> = text
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .collect();
        let from = all.len().saturating_sub(15);
        lines = all[from..]
            .iter()
            .map(|l| l.chars().take(200).collect())
            .collect();
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flags_choose_the_level() {
        assert_eq!(Level::from_flags(false, 0), Level::Normal);
        assert_eq!(Level::from_flags(true, 0), Level::Quiet);
        assert_eq!(Level::from_flags(false, 1), Level::Verbose);
        assert_eq!(Level::from_flags(false, 2), Level::Debug);
        assert_eq!(Level::from_flags(false, 5), Level::Debug);
        assert!(Level::Quiet < Level::Normal && Level::Verbose < Level::Debug);
    }

    #[test]
    fn a_flag_wins_over_the_environment_and_a_wrong_value_is_refused() {
        assert_eq!(Level::resolve(false, 0, None), Ok(Level::Normal));
        assert_eq!(
            Level::resolve(false, 0, Some("verbose")),
            Ok(Level::Verbose)
        );
        assert_eq!(Level::resolve(false, 0, Some("quiet")), Ok(Level::Quiet));
        assert_eq!(Level::resolve(true, 0, Some("debug")), Ok(Level::Quiet));
        assert_eq!(Level::resolve(false, 2, Some("quiet")), Ok(Level::Debug));
        assert!(Level::resolve(false, 0, Some("loud"))
            .unwrap_err()
            .contains("quiet, normal, verbose or debug"));
    }

    #[test]
    fn why_is_the_catalogued_lines_else_the_last_fifteen() {
        let text = "PLAY [x]\nTASK [y]\nfatal: [h]: FAILED! => {\"msg\": \"Missing sudo password\"}\nPLAY RECAP\n";
        let w = why_lines(text);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("Missing sudo password"), "{w:?}");
        let plain: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let w = why_lines(&plain);
        assert_eq!(w.len(), 15);
        assert_eq!(w[0], "line 16");
        assert_eq!(w[14], "line 30");
    }

    #[test]
    fn a_failure_block_names_the_step_why_the_fix_and_the_logs() {
        let d = tempfile::tempdir().unwrap();
        let step = d.path().join("005-5.log");
        std::fs::write(
            &step,
            "fatal: [h]: FAILED! => {\"msg\": \"Missing sudo password\"}\n",
        )
        .unwrap();
        let run = d.path().join("output.log");
        let b = failure_block("exit 2 in 3m12s", Some(&step), Some(&run), |p| {
            p.display().to_string()
        });
        let text = b.join("\n");
        assert_eq!(b[0], "  FAILED: exit 2 in 3m12s");
        assert!(text.contains("  why:\n    fatal: [h]"), "{text}");
        assert!(
            text.contains("X-ANSIBLE-002: sudo on the host wants a password"),
            "{text}"
        );
        assert!(text.contains("    fix: "), "{text}");
        assert!(
            text.ends_with(&format!(
                "  log {} (this step: {})",
                run.display(),
                step.display()
            )),
            "{text}"
        );
    }

    #[test]
    fn prune_keeps_the_newest_log_only_runs_and_never_a_record() {
        let d = tempfile::tempdir().unwrap();
        for n in 0..5 {
            let r = d.path().join(format!("2026112{n}T000000Z-status-1"));
            std::fs::create_dir_all(&r).unwrap();
            std::fs::write(r.join("output.log"), "x").unwrap();
        }
        let rec = d.path().join("20261119T000000Z-status-2");
        std::fs::create_dir_all(&rec).unwrap();
        std::fs::write(rec.join("run.json"), "{}").unwrap();
        let other = d.path().join("20261119T000000Z-doctor-3");
        std::fs::create_dir_all(&other).unwrap();
        prune(d.path(), "status", 2);
        let mut left: Vec<String> = std::fs::read_dir(d.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec![
                "20261119T000000Z-doctor-3",
                "20261119T000000Z-status-2",
                "20261123T000000Z-status-1",
                "20261124T000000Z-status-1"
            ]
        );
    }

    #[test]
    fn the_log_is_private() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("r");
        let f = open_private(&dir);
        assert!(f.is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(dir.join("output.log"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
}
