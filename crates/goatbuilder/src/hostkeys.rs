//! The SSH options that check a goatnet machine's host key against the
//! goatnet's own known_hosts, as every play does (ops/ansible/ansible.cfg) and
//! the operator scripts do (ops/scripts/lib/goat_known_hosts.py, which holds the
//! same rule). Each goatnet has one known_hosts, tracked in its overlay at
//! `<overlay>/inventory/<goatnet>/known_hosts`; GOAT_KNOWN_HOSTS names it by its
//! absolute path. A run refuses (GB-457) when it is unset, relative, not a
//! goatnet's known_hosts, or another goatnet's. A lab of throwaway machines
//! (GOAT_LAB_SSH=1) may name any absolute file, or leave it unset and use
//! ops/ansible/inventory/known_hosts in the checkout. ops/scripts/goatnet-known-hosts.py records keys in it.

use std::path::Path;

/// The goatnet's known_hosts for a run on `goatnet` (when the run names one),
/// from GOAT_KNOWN_HOSTS; a refusal naming what to supply otherwise.
pub(crate) fn file(repo: &Path, goatnet: Option<&str>) -> anyhow::Result<String> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    // The file as it resolves: a link to another goatnet's file is that file.
    let value = var("GOAT_KNOWN_HOSTS").map(|v| if v.starts_with('/') { resolved(&v) } else { v });
    check(value.as_deref(), goatnet.map(String::from).or_else(|| var("GOAT_GOATNET")).as_deref(), var("GOAT_LAB_SSH").as_deref() == Some("1"), repo)
}

/// `path` with every link on the way resolved, the file itself too when it is
/// there; a link in its directory counts even before the file exists.
pub(crate) fn resolved(path: &str) -> String {
    let p = Path::new(path);
    if let Ok(r) = std::fs::canonicalize(p) {
        return r.display().to_string();
    }
    match (p.parent().and_then(|d| std::fs::canonicalize(d).ok()), p.file_name()) {
        (Some(d), Some(n)) => d.join(n).display().to_string(),
        _ => path.to_string(),
    }
}

fn check(value: Option<&str>, goatnet: Option<&str>, lab: bool, repo: &Path) -> anyhow::Result<String> {
    let refuse = |m: String| -> anyhow::Result<String> { Err(goat_errors::coded("GB-457", m).into()) };
    let Some(v) = value else {
        if lab {
            return Ok(repo.join("ops/ansible/inventory/known_hosts").display().to_string());
        }
        return refuse("GOAT_KNOWN_HOSTS is not set. Export the absolute path of this goatnet's known_hosts, <overlay>/inventory/<goatnet>/known_hosts (the overlay's .envrc does this).".into());
    };
    // A lab's throwaway machines: any absolute file but a goatnet's own, which is
    // checked as on any run.
    let shaped = matches!(v.rsplitn(4, '/').collect::<Vec<_>>().as_slice(), ["known_hosts", _, "inventory", _]);
    if lab && v.starts_with('/') && !shaped {
        return Ok(v.to_string());
    }
    if !v.starts_with('/') {
        return refuse(format!("GOAT_KNOWN_HOSTS is '{v}', a relative path. Export it as an absolute path, <overlay>/inventory/<goatnet>/known_hosts."));
    }
    if v.chars().any(char::is_whitespace) {
        return refuse(format!("GOAT_KNOWN_HOSTS is '{v}', which holds a space; name a path without one, <overlay>/inventory/<goatnet>/known_hosts."));
    }
    let parts: Vec<&str> = v.rsplitn(4, '/').collect();
    let name = match parts.as_slice() {
        ["known_hosts", name, "inventory", root] if !root.is_empty() && !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) && !name.starts_with(['.', '_', '-']) => *name,
        _ => return refuse(format!("GOAT_KNOWN_HOSTS is {v}, which is not a goatnet's known_hosts (<overlay>/inventory/<goatnet>/known_hosts).")),
    };
    let Some(want) = goatnet else {
        return refuse(format!("this run's goatnet is not known, so GOAT_KNOWN_HOSTS ({v}) cannot be checked against it. Name the goatnet: GOAT_GOATNET=<goatnet> (the overlay's .envrc does this; a goatbuilder verb sets it from its environment)."));
    };
    if want != name {
        return refuse(format!("GOAT_KNOWN_HOSTS is goatnet {name}'s known_hosts, and this run is for {want}. Export {want}'s: <overlay>/inventory/{want}/known_hosts."));
    }
    Ok(v.to_string())
}

/// Check the file once for a run on `goatnet`: the variables every step the
/// run starts is given, so the plays (ansible.cfg's ssh_args read the file),
/// the scripts (which refuse another goatnet's file by GOAT_GOATNET) and the
/// plan lines ([`shell`]) all check against it.
pub(crate) fn run_env(repo: &Path, goatnet: &str) -> anyhow::Result<Vec<(String, String)>> {
    let f = file(repo, Some(goatnet))?;
    Ok(vec![("GOAT_KNOWN_HOSTS".into(), f), ("GOAT_GOATNET".into(), goatnet.to_string())])
}

/// ssh's words, one per element, checking against `file`.
pub(crate) fn opts(file: &str) -> Vec<String> {
    vec!["-o".into(), "StrictHostKeyChecking=yes".into(), "-o".into(), format!("UserKnownHostsFile={file}"), "-o".into(), "GlobalKnownHostsFile=/dev/null".into(), "-o".into(), "KnownHostsCommand=none".into(), "-o".into(), "VerifyHostKeyDNS=no".into(), "-o".into(), "UpdateHostKeys=no".into()]
}

/// The same, as words for a plan line: the file is the run's GOAT_KNOWN_HOSTS
/// ([`run_env`]), read when the line runs, and ssh refuses when it is unset.
pub(crate) fn shell() -> &'static str {
    "-o StrictHostKeyChecking=yes -o UserKnownHostsFile=${GOAT_KNOWN_HOSTS} -o GlobalKnownHostsFile=/dev/null -o KnownHostsCommand=none -o VerifyHostKeyDNS=no -o UpdateHostKeys=no"
}

#[cfg(test)]
mod tests {
    use super::check;
    use std::path::Path;

    fn code(r: anyhow::Result<String>) -> String {
        let e = r.unwrap_err();
        let code = e.downcast_ref::<goat_errors::Coded>().map(|c| c.code.clone()).unwrap_or_default();
        format!("{code} {e}")
    }

    #[test]
    fn a_goatnets_absolute_file_is_used_and_nothing_else() {
        let r = Path::new("/t");
        let good = "/o/inventory/zagros/known_hosts";
        assert_eq!(check(Some(good), Some("zagros"), false, r).unwrap(), good);
        let m = code(check(Some(good), None, false, r));
        assert!(m.starts_with("GB-457") && m.contains("this run's goatnet is not known"), "{m}");
        for (v, why) in [
            (None, "is not set"),
            (Some("inventory/zagros/known_hosts"), "a relative path"),
            (Some("/o/zagros/known_hosts"), "not a goatnet's known_hosts"),
            (Some("/o/inventory/.x/known_hosts"), "not a goatnet's known_hosts"),
            (Some("/o/inventory/../known_hosts"), "not a goatnet's known_hosts"),
            (Some("/inventory/zagros/known_hosts"), "not a goatnet's known_hosts"),
            (Some("/o d/inventory/zagros/known_hosts"), "holds a space"),
        ] {
            let m = code(check(v, Some("zagros"), false, r));
            assert!(m.starts_with("GB-457") && m.contains(why), "{v:?}: {m}");
        }
        let m = code(check(Some(good), Some("beta"), false, r));
        assert!(m.contains("goatnet zagros's known_hosts, and this run is for beta"), "{m}");
        // A lab of throwaway machines may leave it unset, or name any absolute file.
        assert_eq!(check(None, None, true, r).unwrap(), "/t/ops/ansible/inventory/known_hosts");
        assert_eq!(check(Some("/lab/kh"), Some("beta"), true, r).unwrap(), "/lab/kh");
        // ...but a goatnet's own file is checked as on any run.
        let m = code(check(Some(good), Some("beta"), true, r));
        assert!(m.contains("goatnet zagros's known_hosts, and this run is for beta"), "{m}");
        assert!(check(Some("kh"), None, true, r).is_err(), "a lab's file is still absolute");
    }

    #[test]
    fn the_options_check_against_the_file_and_never_take_a_key_on_first_use() {
        let joined = super::opts("/o/inventory/zagros/known_hosts").join(" ") + " " + super::shell();
        assert!(joined.contains("StrictHostKeyChecking=yes") && joined.contains("GlobalKnownHostsFile=/dev/null"), "{joined}");
        assert!(!joined.contains("StrictHostKeyChecking=no") && !joined.contains("accept-new"), "{joined}");
    }
}
