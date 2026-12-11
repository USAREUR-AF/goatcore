//! Small helpers several commands share: the `Check` rows a report prints, and
//! the group_vars reads that stand in for the shell scripts\x27 grep.

use std::path::Path;

use crate::Check;

/// A check that passed.
pub(crate) fn ok(name: &str, detail: String) -> Check {
    Check {
        name: name.into(),
        ok: true,
        detail,
        fix: None,
    }
}

/// A check that refused, with the command that fixes it.
pub(crate) fn refused(name: &str, detail: String, fix: &str) -> Check {
    Check {
        name: name.to_string(),
        ok: false,
        detail,
        fix: Some(fix.to_string()),
    }
}

/// A check row with every field given.
pub(crate) fn check(name: &str, ok: bool, detail: String, fix: Option<String>) -> Check {
    Check {
        name: name.into(),
        ok,
        detail,
        fix,
    }
}

/// `grep -qE '^[[:space:]]*<key>:[[:space:]]*<value>'` over a file.
pub(crate) fn gv_matches(file: &Path, key: &str, value: &str) -> bool {
    std::fs::read_to_string(file)
        .map(|t| {
            t.lines().any(|l| {
                gv_line_value(l, key)
                    .map(|v| v.starts_with(value))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

/// The first `<key>:` line's second word, quotes stripped — the script's
/// `grep | head -1 | awk '{print $2}' | tr -d '"\''`.
pub(crate) fn gv_first(file: &Path, key: &str) -> String {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                gv_line_value(l, key).map(|v| {
                    v.split_whitespace()
                        .next()
                        .unwrap_or("")
                        .replace(['"', '\''], "")
                })
            })
        })
        .unwrap_or_default()
}

fn gv_line_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let t = line.trim_start();
    let rest = t.strip_prefix(key)?;
    let rest = rest.strip_prefix(':')?;
    Some(rest.trim_start())
}
