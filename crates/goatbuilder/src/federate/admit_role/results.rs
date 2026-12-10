//! Reading the play's module results: waits, restarts, links and container state.

use super::*;

/// The first YAML construct in `text` that serde_yaml and another YAML
/// reader (Compose, Ansible's loader) may read apart, as (what, line): an
/// anchor or alias, an explicit key (`?`), a merge key (`<<`), in block or
/// flow style, or a directive (`%`). Every YAML line break counts (LF, CR,
/// NEL, LS, PS); quoted scalars, comments and block scalars' text are
/// skipped.
pub fn yaml_indicator(text: &str) -> Option<(&'static str, String)> {
    let (mut sq, mut dq) = (false, false);
    let mut block: Option<usize> = None;
    for l in text.split(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) {
        let indent = l.len() - l.trim_start_matches(' ').len();
        if let Some(b) = block {
            if l.trim().is_empty() || indent > b {
                continue;
            }
            block = None;
        }
        let cs: Vec<char> = l.chars().collect();
        let mut start = !sq && !dq;
        let mut i = 0;
        while i < cs.len() {
            let c = cs[i];
            if dq {
                match c {
                    '\\' => i += 1,
                    '"' => dq = false,
                    _ => {}
                }
                i += 1;
                continue;
            }
            if sq {
                if c == '\'' {
                    if cs.get(i + 1) == Some(&'\'') {
                        i += 1;
                    } else {
                        sq = false;
                    }
                }
                i += 1;
                continue;
            }
            let ends = |n: Option<&char>| n.is_none_or(|n| *n == ' ' || *n == '\t');
            match c {
                '%' if i == 0 => return Some(("a YAML directive", l.trim().to_string())),
                ' ' | '\t' => {}
                '#' if start || i == 0 || matches!(cs[i - 1], ' ' | '\t') => break,
                '"' if start => {
                    dq = true;
                    start = false;
                }
                '\'' if start => {
                    sq = true;
                    start = false;
                }
                '&' | '*' if start => {
                    return Some(("a YAML anchor or alias", l.trim().to_string()))
                }
                '?' if start && ends(cs.get(i + 1)) => {
                    return Some(("a YAML explicit key", l.trim().to_string()))
                }
                '<' if start && cs.get(i + 1) == Some(&'<') => {
                    let rest: String = cs[i + 2..].iter().collect();
                    if rest.trim_start().starts_with(':') {
                        return Some(("a YAML merge key", l.trim().to_string()));
                    }
                    start = false;
                }
                '-' if start && ends(cs.get(i + 1)) => {}
                '{' | '[' | ',' => start = true,
                ':' if ends(cs.get(i + 1)) => start = true,
                '|' | '>' if start => {
                    block = Some(indent);
                    break;
                }
                _ => start = false,
            }
            i += 1;
        }
    }
    None
}

/// Whether an absolute path is already in the form Compose cleans it to:
/// no '.' or '..' segment, no '//', and no trailing '/'.
pub(super) fn clean_path(p: &str) -> bool {
    p.len() > 1
        && p.starts_with('/')
        && !p.ends_with('/')
        && p[1..]
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}

/// Whether the role's wait for the router passed in a run's output: after
/// the handler's banner, past any `FAILED - RETRYING:` lines its polling
/// prints and any `[WARNING]:` line, the result is `ok: [<host>]`.
pub fn wait_passed(out: &str, host: &str) -> Result<(), String> {
    let banner = format!("RUNNING HANDLER [goat-zenoh : {}]", RESTART_HANDLERS[1]);
    let lines: Vec<&str> = out.lines().collect();
    let i = lines
        .iter()
        .position(|l| l.starts_with(&banner))
        .ok_or_else(|| {
            format!(
                "the run did not reach the handler '{}'",
                RESTART_HANDLERS[1]
            )
        })?;
    let result = lines[i + 1..].iter().map(|l| l.trim()).find(|l| {
        !l.is_empty() && !l.starts_with("FAILED - RETRYING:") && !l.starts_with("[WARNING]:")
    });
    match result {
        Some(l) if *l == format!("ok: [{host}]") => Ok(()),
        Some(l) => Err(format!(
            "the handler '{}' ended '{l}', not 'ok: [{host}]'",
            RESTART_HANDLERS[1]
        )),
        None => Err(format!(
            "the handler '{}' printed no result",
            RESTART_HANDLERS[1]
        )),
    }
}

/// The tasks outside the render, the leaf and the restart that reported a
/// change in a run's output (the restart's own run re-renders for real).
pub fn restart_changes(out: &str) -> Result<(), String> {
    let mut task: Option<(&str, bool)> = None;
    let mut bad = Vec::new();
    for l in out.lines() {
        if let Some(rest) = l
            .strip_prefix("TASK [")
            .or_else(|| l.strip_prefix("RUNNING HANDLER ["))
        {
            let name = rest
                .split_once("] ")
                .map_or(rest, |(n, _)| n)
                .trim_end_matches(']');
            let handler = l.starts_with("RUNNING HANDLER");
            let allowed = name
                .split_once(" : ")
                .is_some_and(|(role, n)| change_allowed(role, n, handler));
            task = Some((name, allowed));
        } else if l.starts_with("changed: [") {
            if let Some((name, false)) = task {
                bad.push(name.to_string());
            }
        }
    }
    if bad.is_empty() {
        Ok(())
    } else {
        bad.dedup();
        Err(bad.join(", "))
    }
}

/// The result an Ansible module call on one machine printed
/// (`<host> | SUCCESS => {...}`), as JSON.
pub fn module_result(out: &str) -> Result<serde_json::Value, String> {
    let body = out
        .lines()
        .position(|l| l.contains(" | SUCCESS => {"))
        .map(|i| {
            let mut ls: Vec<&str> = out.lines().skip(i).collect();
            ls[0] = &ls[0][ls[0].find(" | SUCCESS => ").unwrap_or(0) + " | SUCCESS => ".len()..];
            ls.join("\n")
        })
        .ok_or_else(|| format!("the module call did not succeed: {}", out.trim()))?;
    let mut de = serde_json::Deserializer::from_str(&body).into_iter::<serde_json::Value>();
    match de.next() {
        Some(Ok(v)) => Ok(v),
        _ => Err(format!("the module call printed no result: {}", out.trim())),
    }
}

/// Refused: `stat` (an `ansible.builtin.stat` result) of a path that is not
/// there or is a symbolic link.
pub fn not_a_link(stat: &serde_json::Value, path: &str) -> Result<(), String> {
    let s = stat
        .get("stat")
        .ok_or_else(|| format!("{path} could not be read on the core host"))?;
    if s.get("exists").and_then(|v| v.as_bool()) != Some(true) {
        return Err(format!("{path} is not on the core host"));
    }
    match s.get("islnk").and_then(|v| v.as_bool()) {
        Some(false) => Ok(()),
        Some(true) => Err(format!(
            "{path} on the core host is a symbolic link{}",
            s.get("lnk_source")
                .and_then(|v| v.as_str())
                .map(|t| format!(" (to {t})"))
                .unwrap_or_default()
        )),
        None => Err(format!(
            "whether {path} on the core host is a symbolic link is not known"
        )),
    }
}

/// Refused: `found` (an `ansible.builtin.find` result for links) that
/// matched any, or that cannot be read.
pub fn no_links_found(found: &serde_json::Value, dir: &str) -> Result<(), String> {
    let n = found
        .get("matched")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| {
            format!("the symbolic links in {dir} on the core host could not be listed")
        })?;
    if n == 0 {
        return Ok(());
    }
    let paths: Vec<&str> = found
        .get("files")
        .and_then(|f| f.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|f| f.get("path").and_then(|p| p.as_str()))
                .collect()
        })
        .unwrap_or_default();
    Err(format!(
        "{dir} on the core host holds {n} symbolic link(s) ({})",
        paths.join(", ")
    ))
}

/// A container's (Id, StartedAt, Running) from `docker inspect` as the
/// ansible command module prints it (`<host> | CHANGED | rc=0 >>`, then
/// docker's output).
pub fn docker_state(out: &str) -> Result<(String, String, bool), String> {
    let body = out
        .split_once(">>\n")
        .filter(|(h, _)| h.contains("rc=0"))
        .map(|(_, b)| b)
        .ok_or_else(|| format!("docker inspect did not succeed: {}", out.trim()))?;
    let v: serde_json::Value = serde_json::from_str(body.trim())
        .map_err(|e| format!("docker inspect printed no JSON ({e})"))?;
    let c = v.get(0).ok_or("docker inspect printed no container")?;
    let s = |p: &[&str]| -> Option<serde_json::Value> {
        let mut n = c;
        for k in p {
            n = n.get(k)?;
        }
        Some(n.clone())
    };
    Ok((
        s(&["Id"])
            .and_then(|v| v.as_str().map(String::from))
            .ok_or("docker inspect printed no Id")?,
        s(&["State", "StartedAt"])
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default(),
        s(&["State", "Running"])
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The handler's wait polls until the router answers: Ansible prints a
    /// `FAILED - RETRYING:` line per miss before the result, which must be
    /// `ok: [<the core machine>]`.
    #[test]
    fn the_routers_wait_passes_after_any_number_of_retries() {
        let banner = "RUNNING HANDLER [goat-zenoh : Wait for zenoh router after restart] ****";
        let retry = |n: usize| -> String {
            (0..n)
                .map(|i| format!("FAILED - RETRYING: [xaa-core]: Wait for zenoh router after restart ({} retries left).\n", 60 - i))
                .collect()
        };
        for n in [0, 1, 25] {
            let out = format!("{banner}\n{}ok: [xaa-core]\n\nPLAY RECAP ****\n", retry(n));
            assert_eq!(wait_passed(&out, "xaa-core"), Ok(()), "{n}");
        }
        let fatal = format!(
            "{banner}\n{}fatal: [xaa-core]: FAILED! => {{}}\n",
            retry(60)
        );
        assert!(wait_passed(&fatal, "xaa-core")
            .unwrap_err()
            .contains("fatal"));
        assert!(wait_passed(&format!("{banner}\n{}", retry(3)), "xaa-core").is_err());
        assert!(wait_passed("PLAY RECAP ****\n", "xaa-core").is_err());
        let other = format!("{banner}\nok: [other-core]\n");
        assert!(wait_passed(&other, "xaa-core").is_err());
    }

    /// The restart's own run re-renders: a change reported by any task but
    /// the render, the leaf and the restart (the compose file) is named.
    #[test]
    fn a_change_in_the_restarts_own_run_is_named() {
        let ok = "TASK [goat-zenoh : Render zenoh docker-compose.yml] ****\nok: [xaa-core]\n\nTASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\nchanged: [xaa-core]\n\nRUNNING HANDLER [goat-zenoh : Restart zenoh router] ****\nchanged: [xaa-core]\n";
        assert_eq!(restart_changes(ok), Ok(()));
        let bad = ok.replacen("ok: [xaa-core]", "changed: [xaa-core]", 1);
        assert!(restart_changes(&bad)
            .unwrap_err()
            .contains("goat-zenoh : Render zenoh docker-compose.yml"));
    }

    /// A warning Ansible prints between the wait's banner and its result is
    /// not the result.
    #[test]
    fn a_warning_before_the_waits_result_is_skipped() {
        let out = "RUNNING HANDLER [goat-zenoh : Wait for zenoh router after restart] ****\nFAILED - RETRYING: [xaa-core]: Wait for zenoh router after restart (60 retries left).\n[WARNING]: something\nok: [xaa-core]\n";
        assert_eq!(wait_passed(out, "xaa-core"), Ok(()));
    }

    /// `docker inspect` as the ansible command module prints it.
    #[test]
    fn a_containers_state_is_read_from_docker_inspect() {
        let out = "xaa-core | CHANGED | rc=0 >>\n[{\"Id\": \"c2\", \"State\": {\"Running\": true, \"StartedAt\": \"2026-12-04T00:00:02Z\"}}]\n";
        assert_eq!(
            docker_state(out).unwrap(),
            ("c2".to_string(), "2026-12-04T00:00:02Z".to_string(), true)
        );
        assert!(docker_state("xaa-core | FAILED | rc=1 >>\nError: No such object\n").is_err());
    }

    /// An Ansible module call's result is read from its `=> {...}`; a stat
    /// of a link, or of nothing, and a find that matched a link are refused.
    #[test]
    fn a_symbolic_link_where_the_router_reads_is_refused() {
        let stat = |islnk: bool| {
            module_result(&format!(
                "[WARNING]: x\nxaa-core | SUCCESS => {{\n    \"changed\": false,\n    \"stat\": {{\n        \"exists\": true,\n        \"islnk\": {islnk}\n    }}\n}}\n"
            ))
            .unwrap()
        };
        assert_eq!(not_a_link(&stat(false), "/etc/x/tls"), Ok(()));
        assert!(not_a_link(&stat(true), "/etc/x/tls")
            .unwrap_err()
            .contains("is a symbolic link"));
        let gone = module_result(
            "xaa-core | SUCCESS => {\"changed\": false, \"stat\": {\"exists\": false}}\n",
        )
        .unwrap();
        assert!(not_a_link(&gone, "/etc/x/tls")
            .unwrap_err()
            .contains("not on the core host"));
        let found = |n: u32, files: &str| {
            module_result(&format!("xaa-core | SUCCESS => {{\"changed\": false, \"matched\": {n}, \"files\": [{files}]}}\n")).unwrap()
        };
        assert_eq!(no_links_found(&found(0, ""), "/etc/x/tls"), Ok(()));
        let e = no_links_found(
            &found(1, "{\"path\": \"/etc/x/tls/ca-root-cert.pem\"}"),
            "/etc/x/tls",
        )
        .unwrap_err();
        assert!(
            e.contains("symbolic link") && e.contains("/etc/x/tls/ca-root-cert.pem"),
            "{e}"
        );
        assert!(module_result("xaa-core | FAILED! => {\"msg\": \"x\"}\n").is_err());
    }
}
