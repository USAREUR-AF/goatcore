//! The summary the doctor prints, and the layout of its fix lines.

use super::*;

/// The page a person reads: what passed as one count, then one entry per
/// problem with its fix (docs/design/goatbuilder-output.md rule 8). Every
/// `secrets:<env>:<component>` row has the same cause, so they are one entry.
/// A row for a check that did not run. Its detail says so in its first words,
/// which is the whole claim it makes: not a pass, not a failure. `--credentials`
/// is what runs them, so the page says so once rather than on every row.
pub(crate) fn not_checked(c: &Check) -> bool {
    c.skipped()
}

pub fn summary(
    report: &crate::Report,
    repo: &Path,
    env: Option<&str>,
    site: Option<&str>,
    color: bool,
) -> String {
    let fill = |words: &str, first: &str, rest: &str| {
        crate::tutor::fill(words, first, rest)
            .trim_end()
            .to_string()
    };
    let failed: Vec<&Check> = report.checks.iter().filter(|c| !c.ok).collect();
    let is_secret_row =
        |c: &Check| c.name.starts_with("secrets:") && c.name.matches(':').count() == 2;
    let is_session = |c: &Check| c.name == "tool:op-session" || c.name == "secrets:op-session";
    // One row per component per goatnet, so the same component appears once for
    // each: count the components, which is what the line calls them.
    let components = {
        let mut names: Vec<&str> = failed
            .iter()
            .filter(|c| is_secret_row(c))
            .filter_map(|c| c.name.rsplit(':').next())
            .collect();
        names.sort_unstable();
        names.dedup();
        names.len()
    };
    let signed_out = failed.iter().any(|c| is_session(c));
    let has_refs = std::fs::read_dir(repo.join(".envrc.local.d"))
        .map(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".refs"))
        })
        .unwrap_or(false);

    let mut again = String::from("goatbuilder doctor");
    if let Some(e) = env {
        again.push_str(&format!(" --env {e}"));
    }
    if let Some(s) = site {
        again.push_str(&format!(" --site {s}"));
    }
    let bold = |t: &str| bold_text(t, color);
    let mut entries: Vec<String> = Vec::new();
    let mark = if color {
        "\x1b[31m\u{2717}\x1b[0m"
    } else {
        "\u{2717}"
    };
    if components > 0 || signed_out {
        let title = if components > 0 {
            format!(
                "{} {} component{} missing some",
                bold("Secrets:"),
                bold(&components.to_string()),
                if components == 1 { "" } else { "s" }
            )
        } else {
            // The store names itself, as the line under it does.
            format!(
                "{} the {} store is signed out",
                bold("Secrets:"),
                crate::secrets::store(repo)
            )
        };
        // In the declared store's own words: a team on sops or an env file is
        // never told to sign in to 1Password (ADR 1204). The names stand in for
        // themselves, since `--all` is where they are listed.
        let (why, steps) = secrets_advice(
            components,
            signed_out,
            &crate::secrets::store(repo),
            crate::secrets::keeps_references(repo),
            repo,
            &["the names --all lists".to_string()],
        );
        let mut e = format!("  {mark} {title}\n{}\n", fill(&why, "    ", "    "));
        for (i, step) in steps.iter().enumerate() {
            let first = if i == 0 { "    Fix: " } else { "         " };
            // A command too long for the page breaks with ` \` before an option,
            // never inside a quoted value, so it still runs as printed.
            let laid = match step.split_once(" -H ") {
                Some((head, tail)) if 9 + step.chars().count() > 80 => format!(
                    "{first}{head} \\\n           -H {}",
                    tail.replacen(" > ", " \\\n           > ", 1)
                ),
                _ => fill(step, first, "         "),
            };
            e.push_str(&yellow_fix(&laid, color));
            e.push('\n');
        }
        entries.push(e);
    }
    let repo_text = repo.display().to_string();
    let plain = |t: &str| {
        t.replace(&format!("{repo_text}/"), "")
            .replace(&repo_text, "This checkout")
            .replace(" \u{2014} ", ": ")
    };
    for c in failed
        .iter()
        .filter(|c| !is_secret_row(c) && !is_session(c))
    {
        let title = match c.name.as_str() {
            "checkout" => "Checkout",
            "tool:live-rows" => "Browser tests",
            "tool:aws-vault" => "AWS credentials",
            other => other,
        };
        // The row's own name goes with its friendly title, so a reader can find
        // it again in `--all`, where the rows are named and not titled.
        let head = if title.eq_ignore_ascii_case(&c.name) {
            title.to_string()
        } else {
            format!("{title} ({})", c.name)
        };
        let mut e = format!(
            "  {mark} {}\n{}\n",
            bold(&head),
            fill(&plain(&c.detail), "    ", "    ")
        );
        if let Some(fix) = &c.fix {
            e.push_str(&yellow_fix(&fix_lines(&plain(fix)), color));
            e.push('\n');
        }
        entries.push(e);
    }

    let total = report.checks.len();
    let skipped: Vec<&Check> = report.checks.iter().filter(|c| not_checked(c)).collect();
    let passed = total - failed.len() - skipped.len();
    let heading = match (env, site) {
        (Some(e), _) => format!("{} {e}", bold("Doctor:")),
        (None, Some(s)) => format!("{} {s}", bold("Doctor:")),
        (None, None) => bold("Doctor"),
    };
    // Three numbers, and none of them borrows from another: what passed, what
    // failed, and what never ran. "All N passed" is only true when N is every
    // check there was.
    let verdict = match (entries.len(), skipped.len()) {
        (0, 0) => format!("All {} checks passed.", bold(&total.to_string())),
        (0, k) => format!(
            "{} check{} passed, and {} did not run.",
            bold(&passed.to_string()),
            if passed == 1 { "" } else { "s" },
            bold(&k.to_string())
        ),
        (n, 0) => format!(
            "{} check{} passed. {} problem{} found.",
            bold(&passed.to_string()),
            if passed == 1 { "" } else { "s" },
            bold(&n.to_string()),
            if n == 1 { "" } else { "s" }
        ),
        (n, k) => format!(
            "{} check{} passed. {} problem{} found, and {} check{} did not run.",
            bold(&passed.to_string()),
            if passed == 1 { "" } else { "s" },
            bold(&n.to_string()),
            if n == 1 { "" } else { "s" },
            bold(&k.to_string()),
            if k == 1 { "" } else { "s" }
        ),
    };
    // Which checkout was judged, since the fixes run from the top of it.
    let home = std::env::var("HOME").unwrap_or_default();
    let shown = match repo_text.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => repo_text.clone(),
    };
    let label = if shown.chars().count() + 10 > 80 {
        format!("{}\n{shown}", bold("Checkout:"))
    } else {
        format!("{} {shown}", bold("Checkout:"))
    };
    let mut out = format!("{heading}\n{label}\n\n{verdict}\n");
    for e in &entries {
        out.push('\n');
        out.push_str(e);
    }
    // Not a problem with this machine, but a real deploy from this shell needs it.
    let refs_loaded = std::env::vars_os().any(|(_, v)| {
        ["op://", "bao://", "bw://"]
            .iter()
            .any(|r| v.to_string_lossy().starts_with(r))
    });
    let resolved = std::env::var_os("GOAT_SECRETS_RESOLVED").is_some();
    if has_refs && !refs_loaded && !resolved {
        let note = fill("Note: This shell has not loaded .envrc. A real deploy needs it: run the deploy with direnv exec . in front of it.", "", "      ");
        out.push_str(&format!(
            "\n{}\n",
            note.replacen("Note:", &bold("Note:"), 1)
        ));
    }
    for c in report.checks.iter().filter(|c| c.ok && c.fix.is_some()) {
        let note = fill(
            &format!(
                "Note: {}. Fix: {}",
                plain(&c.detail),
                plain(c.fix.as_deref().unwrap_or_default())
            ),
            "",
            "    ",
        );
        out.push_str(&format!(
            "\n{}\n",
            note.replacen("Note:", &bold("Note:"), 1)
        ));
    }
    // Rows skipped as declared (the run needs none of them) are named apart
    // from the rows --credentials would check.
    let (declared, unprobed): (Vec<&Check>, Vec<&Check>) = skipped
        .iter()
        .partition(|c| c.detail.starts_with(DECLARED_SKIP));
    if !declared.is_empty() {
        let names: Vec<&str> = declared.iter().map(|c| c.name.as_str()).collect();
        let line = fill(
            &format!(
                "Not checked, as declared: {}. This run does not need them; each row says why.",
                names.join(", ")
            ),
            "",
            "      ",
        );
        out.push_str(&format!(
            "\n{}\n",
            line.replacen(
                "Not checked, as declared:",
                &bold("Not checked, as declared:"),
                1
            )
        ));
    }
    if !unprobed.is_empty() {
        // Named, so nobody has to pass --all to find out what was left out, and
        // nobody reads a green page as a statement about their credentials.
        let names: Vec<&str> = unprobed.iter().map(|c| c.name.as_str()).collect();
        let line = fill(&format!("Not checked: {}. Nothing unlocked your credential store or asked for a password. To check these too, add --credentials.", names.join(", ")), "", "      ");
        out.push_str(&format!(
            "\n{}\n",
            line.replacen("Not checked:", &bold("Not checked:"), 1)
        ));
    }
    out.push_str(&format!("\n{} {again} --all", bold("To see every check:")));
    out
}

/// Why secrets are missing and what to run, in the words of the store this
/// checkout declares (`secrets: store:`, ADR 1204). Whether this machine holds
/// them does not depend on the shell, so a step is never a rerun of the check.
pub(super) fn secrets_advice(
    components: usize,
    signed_out: bool,
    store: &str,
    references: bool,
    repo: &Path,
    names: &[String],
) -> (String, Vec<String>) {
    // A reference store keeps pointers here and fetches values per command; the
    // others keep the values. Either way, the store says how to supply them,
    // and which kind this one is comes from the posture, not from a list here.
    let why = match (components > 0, signed_out, references) {
        (true, true, _) => format!("Some have no reference on this machine, and the {store} store is signed out. --all names them."),
        (true, false, true) => format!("Some have no reference on this machine. --all names them. The {store} store resolves them per command."),
        (true, false, false) => format!("Some are not in the {store} store. --all names them."),
        _ => format!("The goatbuilder CLI cannot read the {store} store until you sign in."),
    };
    let mut steps = Vec::new();
    if store == "1password" {
        // This team's references are a file in a repository, so name the command
        // that fetches it rather than describing it.
        if components > 0 {
            let owner = crate::config::owner(repo).unwrap_or_else(|| "<owner>".to_string());
            // Fetched aside and moved into place: a fresh clone has no folder, a
            // refs file is 0600, and a failed `gh` must not empty the one you have.
            steps.push("mkdir -p .envrc.local.d &&".to_string());
            steps.push(format!("gh api repos/{owner}/goat-credentials/contents/refs/goat.refs -H 'Accept: application/vnd.github.raw' > .envrc.local.d/00-goat.refs.new &&"));
            steps.push("chmod 600 .envrc.local.d/00-goat.refs.new &&".to_string());
            steps
                .push("mv .envrc.local.d/00-goat.refs.new .envrc.local.d/00-goat.refs".to_string());
        }
        if signed_out {
            steps.push("eval $(op signin)".to_string());
        }
        return (why, steps);
    }
    steps.extend(crate::secrets::hint_lines(repo, names));
    if steps.is_empty() && signed_out {
        steps.push(format!("sign in to the {store} store"));
    }
    (why, steps)
}

fn bold_text(t: &str, color: bool) -> String {
    if color {
        format!("\x1b[1m{t}\x1b[0m")
    } else {
        t.to_string()
    }
}

/// The fix text in yellow so it stands out, with a bold `Fix:` label. Laid out
/// first: the color codes must not count toward the width.
pub(super) fn yellow_fix(block: &str, color: bool) -> String {
    let lines: Vec<String> = block
        .trim_end()
        .lines()
        .map(|l| {
            if !color || l.len() < 9 || !l.is_char_boundary(9) {
                return l.to_string();
            }
            let (label, text) = l.split_at(9);
            let label = label.replace("Fix:", &bold_text("Fix:", true));
            format!("{label}\x1b[33m{text}\x1b[0m")
        })
        .collect();
    lines.join("\n")
}

/// `Fix: <text>` inside the page. A command too long for a line breaks after
/// `&&`, where it still runs as printed in bash and zsh.
fn fix_lines(fix: &str) -> String {
    fix_lines_at(fix, "    Fix: ", "         ")
}

/// Whether a fix is something to run, rather than something to do. A command
/// must survive being copied, so it is never broken anywhere but at `&&` or
/// `--`; a sentence can wrap anywhere. The first word decides it: a path, a
/// subshell, or one of the commands this tool tells people to run. A wrong
/// guess costs a long line or a wrapped sentence, never a broken command.
pub(crate) fn is_command(fix: &str) -> bool {
    let head = fix.split_whitespace().next().unwrap_or("");
    // `OP_ACCOUNT=... op run ...`: an environment assignment is a command's
    // first word as much as the command's own name is.
    let assignment = head.split_once('=').is_some_and(|(k, _)| {
        !k.is_empty()
            && k.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    });
    if assignment {
        return true;
    }
    // Only the first word, so a sentence that quotes a command ("sign in: eval
    // $(op signin)") is still a sentence.
    head.starts_with("(cd")
        || head.contains('/')
        || matches!(
            head,
            "git"
                | "gh"
                | "goatbuilder"
                | "goat"
                | "eval"
                | "npm"
                | "npx"
                | "python3"
                | "direnv"
                | "echo"
                | "aws-vault"
                | "aws"
                | "env"
                | "op"
                | "bao"
                | "ssh"
                | "sudo"
                | "docker"
                | "cargo"
                | "make"
                | "bats"
                | "cd"
                | "export"
                | "unset"
                | "chmod"
                | "mkdir"
        )
}

/// A fix laid out under `first` and `rest`, broken only where a shell reads the
/// break as one command still (`--`, `&&`), never inside a path or a quoted
/// value. A fix with no such place stays on one long line: a line a person can
/// copy is worth more than a line that fits and does not run.
pub(crate) fn fix_lines_at(fix: &str, first: &str, rest: &str) -> String {
    // A fix is sometimes several steps, written as one sentence with semicolons
    // ("put a reference line ...; sign in: ...; then run: ..."). Each step is a
    // line: it reads as the list of things to do that it is, and no step ends up
    // in the middle of another one's sentence.
    let steps: Vec<&str> = fix.split("; ").collect();
    if steps.len() > 1 && !is_command(fix) {
        let mut out = String::new();
        for (i, step) in steps.iter().enumerate() {
            out.push_str(&one_step(step, if i == 0 { first } else { rest }, rest));
        }
        return out;
    }
    one_step(fix, first, rest)
}

/// One step of a fix, laid out under `first` and `rest`.
fn one_step(fix: &str, first: &str, rest: &str) -> String {
    let one = crate::tutor::fill(fix, first, rest).trim_end().to_string();
    if !one.contains('\n') {
        return format!("{one}\n");
    }
    // `--` starts the command a wrapper runs: a safe place for ` \\`. The tail
    // may carry prose after the command, so it wraps like everything else.
    if let Some((head, tail)) = fix.split_once(" -- ") {
        let (in1, in2) = (format!("{rest}  "), format!("{rest}    "));
        let tail = crate::tutor::fill(&format!("-- {tail}"), &in1, &in2);
        return format!("{first}{head} \\\n{}\n", tail.trim_end());
    }
    if !fix.contains(" && ") {
        // Nowhere safe to break. A command then stays on one long line, because
        // a line a person can copy is worth more than a line that fits and does
        // not run; a sentence wraps, because a sentence always reads.
        return if is_command(fix) {
            format!("{first}{fix}\n")
        } else {
            format!("{one}\n")
        };
    }
    // One command per line, whole. A command wrapped inside itself does not run,
    // so a part too long for the page is left too long for the page.
    let parts: Vec<&str> = fix.split(" && ").collect();
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        let tail = if i + 1 < parts.len() { " &&" } else { "" };
        out.push_str(&format!(
            "{}{part}{tail}\n",
            if i == 0 { first } else { rest }
        ));
    }
    out
}

#[cfg(test)]
mod fix_layout_tests {
    use super::*;

    #[test]
    fn a_command_stays_whole_and_a_sentence_wraps() {
        // A command with a path longer than the page: broken only at `&&`, so
        // every line is a command a shell runs.
        let long = "(cd /very/long/path/that/goes/on/and/on/for/ever/and/ever/and/then/some/more && npm ci && npx playwright install chromium)";
        let laid = fix_lines_at(long, "        fix: ", "             ");
        for l in laid.lines() {
            assert!(
                l.trim_end().ends_with("&&") || l.contains("chromium)"),
                "a line that is not a command: {l}"
            );
        }
        assert_eq!(laid.lines().count(), 3, "{laid}");
        // A sentence with a long list wraps to the page, because it only reads.
        let prose = "put a reference line for each name (NAME=op://<vault>/<item>/<field>) in .envrc.local.d/*.refs: ALPHA_TOKEN, BETA_TOKEN, GAMMA_TOKEN, DELTA_TOKEN, EPSILON_TOKEN, ZETA_TOKEN";
        let laid = fix_lines_at(prose, "        fix: ", "             ");
        assert!(laid.lines().count() > 2, "{laid}");
        assert!(laid.lines().all(|l| l.chars().count() <= 80), "{laid}");
        // The posture's three steps read as three lines, and the one that
        // quotes a command is still a sentence, so it wraps with the rest.
        let three = "put a reference line for each name (NAME=op://<vault>/<item>/<field>) in .envrc.local.d/<file>.refs (goat's are in the goat-credentials repository, refs/goat.refs); sign in: eval $(op signin); then run: ops/scripts/with-secrets <this same command>";
        let laid = fix_lines_at(three, "        fix: ", "             ");
        assert!(laid.lines().all(|l| l.chars().count() <= 80), "{laid}");
        assert!(
            laid.contains("\n             sign in: eval $(op signin)\n"),
            "{laid}"
        );
        assert!(
            laid.lines().last().unwrap().contains("with-secrets"),
            "{laid}"
        );
        // A command with nowhere safe to break is left long, and runs.
        let one = "gh api repos/o/r/contents/refs/goat.refs > .envrc.local.d/00-goat.refs-but-much-much-longer-than-the-page-allows";
        let laid = fix_lines_at(one, "        fix: ", "             ");
        assert_eq!(laid.lines().count(), 1, "{laid}");
        assert!(laid.contains(one), "{laid}");
    }
}

#[cfg(test)]
mod summary_tests {
    use super::*;

    fn fail(name: &str, detail: &str, fix: &str) -> Check {
        Check {
            name: name.into(),
            ok: false,
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }

    fn page(checks: Vec<Check>) -> String {
        let r = crate::Report::new("doctor", checks, crate::EXIT_REFUSED);
        summary(
            &r,
            Path::new("/no/such/repo"),
            Some("zagros_dev"),
            None,
            false,
        )
    }

    #[test]
    fn the_fix_is_yellow_and_labels_are_bold_only_when_color_is_on() {
        let checks = vec![fail("checkout", "on a branch", "git checkout main")];
        let r = crate::Report::new("doctor", checks, crate::EXIT_REFUSED);
        let on = summary(&r, Path::new("/no/such/repo"), None, None, true);
        assert!(
            on.contains("    \x1b[1mFix:\x1b[0m \x1b[33mgit checkout main\x1b[0m"),
            "{on:?}"
        );
        assert!(
            on.contains("\x1b[1m0\x1b[0m checks passed. \x1b[1m1\x1b[0m problem found."),
            "{on:?}"
        );
        let off = summary(&r, Path::new("/no/such/repo"), None, None, false);
        assert!(
            off.contains("    Fix: git checkout main") && !off.contains('\x1b'),
            "{off:?}"
        );
    }

    #[test]
    fn only_the_names_in_local_secret_files_are_read() {
        let d = crate::testdir::path("goatbuilder-doctor-names-");
        let local = d.join(".envrc.local.d");
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(local.join("a.refs"), "# comment\nONE=op://v/i/f\nexport TWO=\"op://v/i/g\"\nFIVE=\nexport SIX=\"${SIX:-$OTHER}\"\n").unwrap();
        std::fs::write(local.join("b.envrc"), "export THREE=plaintext-value\n").unwrap();
        std::fs::write(local.join("c.txt"), "FOUR=ignored\n").unwrap();
        let got = names_on_this_machine(&d);
        let _ = std::fs::remove_dir_all(&d);
        for n in ["ONE", "TWO", "THREE"] {
            assert!(got.contains(n), "{n}: {got:?}");
        }
        assert!(!got.contains("FOUR"), "{got:?}");
        assert!(
            !got.contains("FIVE"),
            "an empty value is not a secret on this machine: {got:?}"
        );
        assert!(
            !got.contains("SIX"),
            "a ${{VAR:-}} fallback is not a secret on this machine: {got:?}"
        );
        assert!(
            got.iter()
                .all(|n| !n.contains("plaintext") && !n.contains("op://")),
            "a value was kept: {got:?}"
        );
    }

    #[test]
    fn a_secrets_fix_never_repeats_the_command_that_just_ran() {
        for (components, signed_out) in [(8, false), (8, true), (0, true)] {
            let (_, steps) = secrets_advice(
                components,
                signed_out,
                "1password",
                true,
                Path::new("/no/such/repo"),
                &[],
            );
            assert!(!steps.is_empty());
            assert!(
                steps
                    .iter()
                    .all(|s| !s.contains("with-secrets") && !s.contains("doctor")),
                "{steps:?}"
            );
        }
    }

    #[test]
    fn no_aws_fix_deletes_the_stored_key() {
        for (keychain, out) in [
            (true, "credentials missing"),
            (false, "Please reauthenticate using 'aws login'"),
            (false, "anything else"),
        ] {
            let fix = aws_vault_fix("usareur-af", keychain, out);
            assert!(!fix.contains("remove"), "{fix}");
        }
        assert_eq!(
            aws_vault_fix("usareur-af", false, "run aws login"),
            "aws login"
        );
        // The way to re-enter a key stays named, for a key that really is bad.
        assert!(aws_vault_fix("usareur-af", false, "anything else")
            .contains("aws-vault add usareur-af"));
        let keychain = aws_vault_fix("usareur-af", true, "credentials missing");
        assert!(
            keychain.contains("90-local.envrc") && keychain.contains("direnv allow"),
            "the keychain fix names the way out, not only the diagnostic: {keychain}"
        );
    }

    #[test]
    fn passing_checks_are_one_count() {
        let p = page(vec![
            ok("tool:git", "the source of record".into()),
            ok("tool:gh", "tags".into()),
        ]);
        assert!(p.contains("All 2 checks passed."), "{p}");
        assert!(!p.contains("tool:git"), "{p}");
    }

    #[test]
    fn secrets_rows_with_one_cause_are_one_problem() {
        if !crate::config::checkout_declares_a_deployment() {
            return; // a public clone of goatcore ships no deployment
        }
        let p = page(vec![
            ok("tool:git", "x".into()),
            fail("secrets:op-session", "not signed in", "eval $(op signin)"),
            fail(
                "secrets:zagros_dev:netvis",
                "3 of 3 not set: A, B, C",
                "long fix",
            ),
            fail("secrets:zagros_dev:herd", "5 of 5 not set: D", "long fix"),
        ]);
        assert!(p.contains("1 check passed. 1 problem found."), "{p}");
        assert!(p.contains("Secrets: 2 components missing some"), "{p}");
        assert!(!p.contains("with-secrets"), "{p}");
        // The same component on three goatnets is one component (12, not 36).
        let three = crate::Report::new(
            "doctor",
            vec![
                Check {
                    name: "secrets:zagros:portal".into(),
                    ok: false,
                    detail: "1 of 1 not on this machine: A".into(),
                    fix: None,
                },
                Check {
                    name: "secrets:zagros_dev:portal".into(),
                    ok: false,
                    detail: "1 of 1 not on this machine: A".into(),
                    fix: None,
                },
                Check {
                    name: "secrets:zagros_prod:portal".into(),
                    ok: false,
                    detail: "1 of 1 not on this machine: A".into(),
                    fix: None,
                },
            ],
            crate::EXIT_REFUSED,
        );
        let page = summary(&three, Path::new("/no/such/repo"), None, None, false);
        assert!(page.contains("1 component missing some"), "{page}");
        // The store's own words, never 1Password's, when another store is declared.
        let (why, steps) = secrets_advice(
            2,
            false,
            "sops",
            false,
            Path::new("/no/such/repo"),
            &["A".to_string()],
        );
        assert!(
            why.contains("not in the sops store") && !why.contains("1Password"),
            "{why}"
        );
        assert!(
            steps.is_empty() || steps.iter().all(|s| !s.contains("op signin")),
            "{steps:?}"
        );
        let (why, _) = secrets_advice(0, true, "env-file", false, Path::new("/no/such/repo"), &[]);
        assert!(
            why.contains("env-file store") && !why.contains("1Password"),
            "{why}"
        );
        // Under the 1password store the fix is a command, not a description of
        // one. The page above reads the store from its checkout, so ask directly.
        // A checkout declares its owner (repo.source); this one is the repository the test is built in.
        let (why, steps) = secrets_advice(
            2,
            true,
            "1password",
            true,
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            &[],
        );
        assert!(why.contains("1password store is signed out"), "{why}");
        let script = steps[..4].join("\n");
        assert!(
            script.contains("/goat-credentials/contents/refs/goat.refs"),
            "{script}"
        );
        assert_eq!(steps[4], "eval $(op signin)");
        // Run it: a failed fetch leaves the refs file alone; a good one lands 0600.
        let t = crate::testdir::path("goatbuilder-refs-fix-");
        let bin = t.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let run = |gh: &str| {
            let stub = bin.join("gh");
            crate::test_support::executable(&stub, gh);
            std::process::Command::new("sh")
                .arg("-c")
                .arg(&script)
                .current_dir(&t)
                .env(
                    "PATH",
                    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
                )
                .status()
                .unwrap()
                .success()
        };
        assert!(
            run("#!/bin/sh\necho 'A=op://v/i/f'\n"),
            "a fresh clone has no .envrc.local.d"
        );
        let refs = t.join(".envrc.local.d/00-goat.refs");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&refs).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!run("#!/bin/sh\nexit 1\n"));
        assert_eq!(
            std::fs::read_to_string(&refs).unwrap(),
            "A=op://v/i/f\n",
            "a failed gh emptied the refs file"
        );
        let _ = std::fs::remove_dir_all(&t);
        assert!(
            p.lines().all(|l| l.chars().count() <= 80),
            "wider than the page: {p}"
        );
        assert!(p.contains("Checkout: /no/such/repo"), "{p}");
        assert!(!p.contains("netvis") && !p.contains("long fix"), "{p}");
    }

    #[test]
    fn the_page_stays_inside_the_width_and_hides_the_checkout_path() {
        let repo = "/no/such/repo";
        let p = page(vec![
            fail("checkout", &format!("{repo} is on 'x' \u{2014} releases run from a main checkout"), "git checkout main"),
            fail("tool:live-rows", "no node_modules", &format!("(cd {repo}/ops/goat-id-console/web/e2e && npm ci && npx playwright install chromium)")),
        ]);
        assert!(p.contains("This checkout is on 'x': releases"), "{p}");
        assert!(p.contains("Browser tests"), "{p}");
        assert!(
            !p.split_once("passed").unwrap().1.contains(repo) && !p.contains('\u{2014}'),
            "{p}"
        );
        for line in p.lines() {
            assert!(line.chars().count() <= 80, "wider than the page: {line}");
        }
        assert!(
            p.contains("npm ci &&\n"),
            "a long command breaks after &&: {p}"
        );
        assert!(!p.contains("\n\n\n"), "one blank line between entries: {p}");
    }
}
