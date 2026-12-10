//! `warrant membership pause` and `resume`.

use super::*;

// ---------------------------------------------------------------------------
// Pause — the audited, expiring stop (mesh-change-control.md §2, §4.4)
// ---------------------------------------------------------------------------
//
// An emergency membership edit in the admin dashboard would be reverted by
// the next converger run. `goat warrant pause` writes
// `<state-dir>/pause-<scope>.json`; while it is in force every
// `apply --membership` run on that scope is a report run. It expires on its
// own (24 hours at most) and is recorded as an operator action, which
// `systemctl stop warrant-membership.timer` was not.
//
// A pause file the converger cannot read is IGNORED with a warning: a broken
// pause must not disable the converger forever. The same holds for an `until`
// further out than the 24-hour maximum (a hand-edited file).

/// Where the systemd unit keeps its state (`StateDirectory=goat-warrant`).
pub const DEFAULT_STATE_DIR: &str = "/var/lib/goat-warrant";
/// The longest pause `goat warrant pause` accepts.
pub const MAX_PAUSE_SECS: i64 = 24 * 3600;

#[derive(Args, Debug)]
pub struct PauseArgs {
    /// Taxonomy scope whose converger to pause, e.g. `zagros-dev`.
    #[arg(long)]
    pub scope: String,
    /// How long: `30m`, `1h`, `90s`, `2h30m`. At most 24h.
    #[arg(long = "for", value_name = "DURATION")]
    pub duration: String,
    /// Why — recorded in the pause file and the operator-action event.
    #[arg(long)]
    pub reason: String,
    /// The converger's state directory.
    #[arg(long, default_value = DEFAULT_STATE_DIR)]
    pub state_dir: PathBuf,
}

#[derive(Args, Debug)]
pub struct ResumeArgs {
    /// Taxonomy scope whose pause to end, e.g. `zagros-dev`.
    #[arg(long)]
    pub scope: String,
    /// The converger's state directory.
    #[arg(long, default_value = DEFAULT_STATE_DIR)]
    pub state_dir: PathBuf,
}

/// The pause file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PauseRecord {
    pub scope: String,
    /// RFC 3339, UTC.
    pub until: String,
    pub reason: String,
    pub actor: String,
    /// RFC 3339, UTC.
    pub created: String,
}

/// What the converger found in the pause file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PauseState {
    None,
    Active(PauseRecord),
    Expired(PauseRecord),
    /// Unreadable or out of bounds; ignored. The string says why.
    Malformed(String),
}

/// The subset of a pause the report carries.
#[derive(Debug, Clone, Serialize)]
pub(super) struct PauseView {
    pub(super) until: String,
    pub(super) actor: String,
    pub(super) reason: String,
}

impl From<&PauseRecord> for PauseView {
    fn from(p: &PauseRecord) -> Self {
        PauseView {
            until: p.until.clone(),
            actor: p.actor.clone(),
            reason: p.reason.clone(),
        }
    }
}

fn rfc3339(t: chrono::DateTime<chrono::Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub(super) fn parse_utc(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s.trim())
        .ok()
        .map(|t| t.with_timezone(&chrono::Utc))
}

/// A scope is used in a file name, so it must be a plain taxonomy id.
fn check_scope_name(scope: &str) -> anyhow::Result<()> {
    let ok = !scope.is_empty()
        && scope
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !scope.starts_with('-');
    if !ok {
        anyhow::bail!(
            "scope `{scope}` is not a taxonomy scope id (lowercase letters, digits, `-`)"
        );
    }
    Ok(())
}

pub fn pause_path(state_dir: &Path, scope: &str) -> PathBuf {
    state_dir.join(format!("pause-{scope}.json"))
}

/// `90s`, `30m`, `1h`, `2h30m` → seconds. Refuses zero and anything over 24h.
pub fn parse_pause_duration(s: &str) -> anyhow::Result<i64> {
    let t = s.trim();
    let bad = || anyhow::anyhow!("--for `{s}` is not a duration — use e.g. 30m, 1h, 2h30m");
    if t.is_empty() {
        return Err(bad());
    }
    let mut total: i64 = 0;
    let mut num = String::new();
    for c in t.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let unit = match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            _ => return Err(bad()),
        };
        let n: i64 = num.parse().map_err(|_| bad())?;
        total = total.saturating_add(n.saturating_mul(unit));
        num.clear();
    }
    if !num.is_empty() {
        return Err(bad());
    }
    if total <= 0 {
        anyhow::bail!("--for must be longer than zero");
    }
    if total > MAX_PAUSE_SECS {
        anyhow::bail!(
            "refused: --for {s} is over the 24h maximum. A pause is for an emergency edit; \
             anything longer belongs in the membership file as a reviewed change."
        );
    }
    Ok(total)
}

/// Build the record `goat warrant pause` writes. Pure.
pub fn build_pause(
    scope: &str,
    duration: &str,
    reason: &str,
    actor: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> anyhow::Result<PauseRecord> {
    check_scope_name(scope)?;
    if reason.trim().is_empty() {
        anyhow::bail!("refused: --reason is required and must not be empty");
    }
    let secs = parse_pause_duration(duration)?;
    Ok(PauseRecord {
        scope: scope.to_string(),
        until: rfc3339(now + chrono::Duration::seconds(secs)),
        reason: reason.trim().to_string(),
        actor: actor.to_string(),
        created: rfc3339(now),
    })
}

/// Classify a pause file's contents (None = no file). Pure.
pub fn pause_state(
    text: Option<&str>,
    scope: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> PauseState {
    let Some(text) = text else {
        return PauseState::None;
    };
    let rec: PauseRecord = match serde_json::from_str(text) {
        Ok(r) => r,
        Err(e) => return PauseState::Malformed(format!("does not parse: {e}")),
    };
    if rec.scope != scope {
        return PauseState::Malformed(format!("is for scope `{}`, not `{scope}`", rec.scope));
    }
    let Some(until) = parse_utc(&rec.until) else {
        return PauseState::Malformed(format!("`until` `{}` is not an RFC 3339 time", rec.until));
    };
    if until > now + chrono::Duration::seconds(MAX_PAUSE_SECS + 60) {
        return PauseState::Malformed(format!(
            "`until` {} is more than 24h away — no pause may run that long",
            rec.until
        ));
    }
    if now < until {
        PauseState::Active(rec)
    } else {
        PauseState::Expired(rec)
    }
}

pub(super) fn read_pause(
    state_dir: &Path,
    scope: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> PauseState {
    let path = pause_path(state_dir, scope);
    match std::fs::read_to_string(&path) {
        Ok(t) => pause_state(Some(&t), scope, now),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PauseState::None,
        Err(e) => PauseState::Malformed(format!("cannot be read: {e}")),
    }
}

/// Who is pausing: $GOAT_OPERATOR_HANDLE, else $SUDO_USER, else $USER.
fn pause_actor() -> String {
    ["GOAT_OPERATOR_HANDLE", "SUDO_USER", "USER"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .map(|v| v.trim().to_string())
        .find(|v| !v.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

/// The audit actor: the pause actor when it is a valid handle, else the
/// profile's handle.
fn audit_actor(ctx: &crate::cmd::Ctx, actor: &str) -> String {
    if crate::cmd::audit::is_kebab_handle(actor) {
        actor.to_string()
    } else {
        crate::cmd::audit::actor_handle(&ctx.profile)
    }
}

fn require_state_dir(dir: &Path) -> anyhow::Result<()> {
    if !dir.is_dir() {
        anyhow::bail!(
            "state directory {} does not exist — is warrant-membership installed on this host? \
             A pause written anywhere else is not read by the converger.",
            dir.display()
        );
    }
    Ok(())
}

pub async fn run_pause(ctx: &crate::cmd::Ctx, a: PauseArgs) -> anyhow::Result<()> {
    let actor = pause_actor();
    let rec = build_pause(&a.scope, &a.duration, &a.reason, &actor, chrono::Utc::now())?;
    require_state_dir(&a.state_dir)?;
    let path = pause_path(&a.state_dir, &a.scope);
    if let PauseState::Active(old) = read_pause(&a.state_dir, &a.scope, chrono::Utc::now()) {
        println!(
            "replacing the pause until {} by {}: {}",
            old.until, old.actor, old.reason
        );
    }
    let body = serde_json::to_string_pretty(&rec)? + "\n";
    write_atomic(&path, body.as_bytes())?;
    println!(
        "paused warrant membership on `{}` until {} ({}) by {}: {}\n  wrote {}\n  \
         every converger run until then is report-only. End it early with \
         `goat warrant resume --scope {}`.",
        rec.scope,
        rec.until,
        a.duration,
        rec.actor,
        rec.reason,
        path.display(),
        rec.scope
    );
    let act = crate::cmd::audit::OperatorActionV1::new(
        audit_actor(ctx, &rec.actor),
        "goat-cli",
        "warrant.membership.pause",
        rec.scope.clone(),
        rec.scope.clone(),
        "ok",
    )
    .with_args_digest(&format!(
        "warrant membership pause scope={} until={} actor={} reason={}",
        rec.scope, rec.until, rec.actor, rec.reason
    ));
    crate::cmd::audit::emit(&ctx.profile, act).await;
    Ok(())
}

pub async fn run_resume(ctx: &crate::cmd::Ctx, a: ResumeArgs) -> anyhow::Result<()> {
    check_scope_name(&a.scope)?;
    let path = pause_path(&a.state_dir, &a.scope);
    let state = read_pause(&a.state_dir, &a.scope, chrono::Utc::now());
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!(
                "no pause on `{}` ({} does not exist) — nothing to resume.",
                a.scope,
                path.display()
            );
            return Ok(());
        }
        Err(e) => anyhow::bail!("remove {}: {e}", path.display()),
    }
    let what = match &state {
        PauseState::Active(p) => format!(
            "active pause until {} by {}: {}",
            p.until, p.actor, p.reason
        ),
        PauseState::Expired(p) => format!(
            "expired pause (until {}) by {}: {}",
            p.until, p.actor, p.reason
        ),
        PauseState::Malformed(why) => format!("unreadable pause file ({why})"),
        PauseState::None => "pause file".into(),
    };
    println!(
        "resumed warrant membership on `{}`: removed the {what}\n  removed {}\n  \
         the next converger run applies the declaration in its configured mode.",
        a.scope,
        path.display()
    );
    let actor = pause_actor();
    let act = crate::cmd::audit::OperatorActionV1::new(
        audit_actor(ctx, &actor),
        "goat-cli",
        "warrant.membership.resume",
        a.scope.clone(),
        a.scope.clone(),
        "ok",
    )
    .with_args_digest(&format!(
        "warrant membership resume scope={} actor={actor} removed={what}",
        a.scope
    ));
    crate::cmd::audit::emit(&ctx.profile, act).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn expired_pause_is_ignored_and_reported() {
        let now = t("2026-09-23T11:00:01Z");
        let st = pause_state(
            Some(&pause_json("zagros-dev", "2026-09-23T11:00:00Z")),
            "zagros-dev",
            now,
        );
        assert!(matches!(st, PauseState::Expired(_)));
        assert_eq!(mode_under_pause(Mode::Enforce, &st), Mode::Enforce);
        // No file is not a pause either.
        assert_eq!(pause_state(None, "zagros-dev", now), PauseState::None);
        assert_eq!(
            mode_under_pause(Mode::Enforce, &PauseState::None),
            Mode::Enforce
        );
    }

    #[test]
    fn malformed_pause_converges_with_a_warning() {
        let now = t("2026-09-23T10:30:00Z");
        for (text, scope) in [
            ("{not json".to_string(), "zagros-dev"),
            ("{\"scope\":\"zagros-dev\"}".to_string(), "zagros-dev"),
            (pause_json("zagros-dev", "tomorrow"), "zagros-dev"),
            // another scope's file
            (pause_json("zagros", "2026-09-23T11:00:00Z"), "zagros-dev"),
            // further out than any pause may run (hand-edited)
            (
                pause_json("zagros-dev", "2030-01-01T00:00:00Z"),
                "zagros-dev",
            ),
        ] {
            let st = pause_state(Some(&text), scope, now);
            assert!(matches!(st, PauseState::Malformed(_)), "{text}: {st:?}");
            assert_eq!(mode_under_pause(Mode::Enforce, &st), Mode::Enforce);
        }
    }

    #[test]
    fn malformed_pause_file_on_disk_is_a_warning_in_the_report() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(pause_path(dir.path(), "zagros-dev"), "garbage").unwrap();
        let st = read_pause(dir.path(), "zagros-dev", t("2026-09-23T10:30:00Z"));
        assert!(matches!(st, PauseState::Malformed(_)));
        // A missing file is no pause.
        let st = read_pause(dir.path(), "zagros", t("2026-09-23T10:30:00Z"));
        assert_eq!(st, PauseState::None);
    }

    #[test]
    fn pause_over_24h_is_refused() {
        let now = t("2026-09-23T10:00:00Z");
        for d in ["25h", "24h1s", "1441m", "999999999999h"] {
            let e = build_pause("zagros-dev", d, "why", "maintainer", now).unwrap_err();
            assert!(format!("{e}").contains("24h"), "{d}: {e}");
        }
        let p = build_pause("zagros-dev", "24h", "why", "maintainer", now).unwrap();
        assert_eq!(p.until, "2026-09-24T10:00:00Z");
        let p = build_pause("zagros-dev", "1h30m", "why", "maintainer", now).unwrap();
        assert_eq!(p.until, "2026-09-23T11:30:00Z");
        assert_eq!(p.created, "2026-09-23T10:00:00Z");
        for d in ["", "0m", "1d", "h", "30", "-1h"] {
            assert!(
                build_pause("zagros-dev", d, "why", "maintainer", now).is_err(),
                "{d}"
            );
        }
    }

    #[test]
    fn pause_with_empty_reason_is_refused() {
        let now = t("2026-09-23T10:00:00Z");
        for r in ["", "   "] {
            let e = build_pause("zagros-dev", "1h", r, "maintainer", now).unwrap_err();
            assert!(format!("{e}").contains("--reason"), "{e}");
        }
    }

    #[test]
    fn pause_refuses_a_scope_that_is_not_a_plain_id() {
        let now = t("2026-09-23T10:00:00Z");
        for s in ["../etc", "ZAGROS", "a/b", ""] {
            assert!(
                build_pause(s, "1h", "why", "maintainer", now).is_err(),
                "{s}"
            );
        }
    }

    #[test]
    fn a_written_pause_reads_back_active() {
        let now = t("2026-09-23T10:00:00Z");
        let p = build_pause("zagros-dev", "30m", "edit", "maintainer", now).unwrap();
        let text = serde_json::to_string_pretty(&p).unwrap();
        assert_eq!(
            pause_state(Some(&text), "zagros-dev", t("2026-09-23T10:29:59Z")),
            PauseState::Active(p.clone())
        );
        assert_eq!(
            pause_state(Some(&text), "zagros-dev", t("2026-09-23T10:30:00Z")),
            PauseState::Expired(p)
        );
    }
}
