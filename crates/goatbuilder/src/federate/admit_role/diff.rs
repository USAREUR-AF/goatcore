//! The bounded unified diff admit prints for a changed file.

/// The diff an `ansible-playbook --check --diff` run printed for the file
/// `path`: every block from its `--- before: <path>` line up to the task's
/// result line (`changed:`, `ok:`, `fatal:` ...), the next task or the next
/// diff, with trailing blank lines taken out and nothing else: every ansible
/// call admission makes runs with colour off ([`ANSIBLE_ENV`]), and a control
/// byte in a diff is refused ([`render_diff`]), never edited away. The lines a
/// hunk's `@@` header counts are the hunk's whatever they read like, and a
/// next diff starts only with Ansible's `--- before` / `+++ after` pair, so a
/// configuration line that reads like a header stays in. Ansible names
/// the rendered side by a temporary path that differs on every run, so its
/// `+++ after: <path>` line is kept as `+++ after` alone: the same inputs
/// give the same text. Empty when the run would not change the file.
pub fn file_diff(output: &str, path: &str) -> String {
    let start = format!("--- before: {path}");
    // Ansible's own lines start at the first column; a line of the diff
    // starts with ' ', '+', '-', '@' or '\\', so a configuration line that
    // reads like one ("ok: [", "TASK [") never ends the block.
    let ends = |l: &str| {
        [
            "changed: [",
            "ok: [",
            "fatal: [",
            "failed: [",
            "skipping: [",
        ]
        .iter()
        .any(|p| l.starts_with(p))
            || l.starts_with("TASK [")
            || l.starts_with("RUNNING HANDLER [")
            || l.starts_with("PLAY ")
            || l.starts_with("--- before")
    };
    let mut out = String::new();
    let mut block: Option<Vec<&str>> = None;
    let all: Vec<&str> = output.split('\n').collect();
    let kinds = line_kinds(&all);
    for (i, &line) in all.iter().enumerate() {
        if let Some(b) = block.as_mut() {
            if kinds[i] == LineKind::Hunk {
                b.push(line);
                continue;
            }
            // A new file's diff starts only with Ansible's header pair.
            if !(kinds[i] == LineKind::Header || (ends(line) && !line.starts_with("--- before"))) {
                b.push(if b.len() == 1 && line.starts_with("+++ after") {
                    "+++ after"
                } else {
                    line
                });
                continue;
            }
            while b.last().is_some_and(|l| l.trim().is_empty()) {
                b.pop();
            }
            for l in b.drain(..) {
                out.push_str(l);
                out.push('\n');
            }
            block = None;
        }
        if kinds[i] == LineKind::Header && line == start {
            block = Some(vec![line]);
        }
    }
    if let Some(mut b) = block {
        while b.last().is_some_and(|l| l.trim().is_empty()) {
            b.pop();
        }
        for l in b {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LineKind {
    /// A hunk's `@@` line, or one of the lines its header counts.
    Hunk,
    /// Ansible's `--- before: <path>` line, followed by `+++ after`.
    Header,
    Other,
}

/// What each line of a dry run's output is. The lines a hunk's `@@` header
/// counts are the hunk's whatever they read like (a removed configuration
/// line "-- before: x" next to an added "++ after: y" prints as a header
/// pair), so only a `--- before` / `+++ after` pair outside them starts a
/// file's diff.
pub(super) fn line_kinds(all: &[&str]) -> Vec<LineKind> {
    let at = regex::Regex::new(r"^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@").expect("regex");
    let mut owed = (0usize, 0usize);
    all.iter()
        .enumerate()
        .map(|(i, l)| {
            if owed != (0, 0) {
                match l.chars().next() {
                    Some('-') => owed.0 = owed.0.saturating_sub(1),
                    Some('+') => owed.1 = owed.1.saturating_sub(1),
                    Some('\\') => {}
                    _ => owed = (owed.0.saturating_sub(1), owed.1.saturating_sub(1)),
                }
                return LineKind::Hunk;
            }
            if let Some(c) = at.captures(l) {
                let n = |m: Option<regex::Match>| m.map_or(1, |m| m.as_str().parse().unwrap_or(0));
                owed = (n(c.get(1)), n(c.get(2)));
                return LineKind::Hunk;
            }
            if l.starts_with("--- before")
                && all.get(i + 1).is_some_and(|n| n.starts_with("+++ after"))
            {
                LineKind::Header
            } else {
                LineKind::Other
            }
        })
        .collect()
}

/// `ANSIBLE_MAX_DIFF_SIZE` for the core router's dry runs. Ansible prints no
/// diff for a file larger than 104448 bytes by default ("diff skipped"), and a
/// slot-pool core's configuration renders larger than that.
pub const MAX_DIFF_SIZE: &str = "16777216";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_diff_of_one_file_is_taken_from_a_check_run_and_nothing_else() {
        let out = "PLAY [all] ****\n\nTASK [goat-zenoh : Deliver the goatnet's router leaf cert to host] ****\n--- before: /etc/xaa-zenoh/tls/router-cert.pem\n+++ after: /w/core.pem\n@@ -1 +1 @@\n-old\n+new\n\nchanged: [xaa-core]\n\nTASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/xaa-zenoh/config.json5\n+++ after: /repo/ops/ansible/roles/goat-zenoh/templates/config.json5.j2\n@@ -10,3 +10,4 @@\n   rules: [\n+    { id: \"sovereign-xab\" },\n   ],\n\nchanged: [xaa-core]\n\nRUNNING HANDLER [goat-zenoh : Restart zenoh router] ****\n";
        assert_eq!(
            file_diff(out, "/etc/xaa-zenoh/config.json5"),
            "--- before: /etc/xaa-zenoh/config.json5\n+++ after\n@@ -10,3 +10,4 @@\n   rules: [\n+    { id: \"sovereign-xab\" },\n   ],\n"
        );
        assert_eq!(
            file_diff(
                "TASK [x] ****\nok: [xaa-core]\n",
                "/etc/xaa-zenoh/config.json5"
            ),
            ""
        );
        assert_eq!(
            file_diff(out, "/etc/xaa-zenoh/config.json"),
            "",
            "the whole path, not a prefix"
        );
    }

    #[test]
    fn a_diff_block_ends_only_on_an_unindented_ansible_line() {
        let out = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/xaa-zenoh/config.json5\n+++ after: /tmp/x/config.json5.j2\n@@ -3,3 +3,4 @@\n   // changed: [kept, a comment in the file]\n TASK [ not a task ]\n+    { id: \"sovereign-xab\" },\n   ],\n\nchanged: [xaa-core]\n";
        assert_eq!(
            file_diff(out, "/etc/xaa-zenoh/config.json5"),
            "--- before: /etc/xaa-zenoh/config.json5\n+++ after\n@@ -3,3 +3,4 @@\n   // changed: [kept, a comment in the file]\n TASK [ not a task ]\n+    { id: \"sovereign-xab\" },\n   ],\n"
        );
    }

    // ---- Mutation testing (ops/quality/rust, scope gb-federate-admit): the
    // ---- decisions below had no test that fails when they change.

    /// Ansible's next banner ends a file's diff block: a handler, a play
    /// line or a task. A line after the hunks that reads like the header's
    /// second line is kept as printed.
    #[test]
    fn a_diff_block_ends_at_a_handler_a_play_or_a_task_line() {
        let head = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/x/config.json5\n+++ after: /tmp/a/config.json5.j2\n@@ -1,1 +1,1 @@\n-a\n+b\n";
        let want = "--- before: /etc/x/config.json5\n+++ after\n@@ -1,1 +1,1 @@\n-a\n+b\n";
        for next in [
            "RUNNING HANDLER [goat-zenoh : Restart zenoh router] ****\n",
            "PLAY RECAP ****\n",
            "TASK [goat-zenoh : Other] ****\n",
        ] {
            assert_eq!(
                file_diff(&format!("{head}{next}trailing\n"), "/etc/x/config.json5"),
                want,
                "{next}"
            );
        }
        assert_eq!(
            file_diff(
                &format!("{head}+++ after: z\nchanged: [h]\n"),
                "/etc/x/config.json5"
            ),
            format!("{want}+++ after: z\n")
        );
    }

    /// A hunk's header counts removed lines for the old side, added lines
    /// for the new side, and a `\ No newline` marker for neither; only a
    /// `--- before` line followed by `+++ after` outside a hunk is a header.
    #[test]
    fn a_hunk_counts_its_removed_added_and_marker_lines_apart() {
        use super::LineKind::{Header as H, Hunk as K, Other as O};
        assert_eq!(
            line_kinds(&[
                "@@ -1,2 +1,1 @@",
                "-a",
                "\\ No newline at end of file",
                "--- before: /c",
                "+++ after"
            ]),
            [K, K, K, K, K]
        );
        assert_eq!(
            line_kinds(&["@@ -1,1 +1,1 @@", "-a", "--- before: /c", "+++ after"]),
            [K, K, K, K]
        );
        assert_eq!(
            line_kinds(&["@@ -1,1 +1,1 @@", "+a", "--- before: /c", "+++ after"]),
            [K, K, K, O]
        );
        assert_eq!(
            line_kinds(&["--- before: /c", "x", "y", "+++ after"]),
            [O, O, O, O]
        );
        assert_eq!(line_kinds(&["--- before: /c", "+++ after"]), [H, O]);
    }
}
