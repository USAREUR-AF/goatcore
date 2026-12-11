//! The goat CLI contexts the doctor checks, and the browser it needs.

use super::*;

/// Every runner that runs goat locally (`goat_via: ""`) names, through its
/// values file, the context the live rows mint invites from
/// (`goat_sponsor_context`, the non-person sponsor identity, ADR 1207); it has
/// to exist under ~/.goat/contexts with an onboard_endpoint, or the onboarding
/// calls go to the portal (HTTP 405).
pub(super) fn goat_contexts_check(repo: &Path) -> Vec<Check> {
    goat_contexts_check_in(
        repo,
        std::env::var_os("GOAT_PROFILE_DIR").map(PathBuf::from),
    )
}

/// `goat_contexts_check` with the goat profile directory given (`GOAT_PROFILE_DIR`,
/// else `~/.goat` when `None`), so a test passes its own instead of setting it.
fn goat_contexts_check_in(repo: &Path, profile_dir: Option<PathBuf>) -> Vec<Check> {
    let path = repo.join("ops/validation/goatnet-runners.yaml");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            return vec![refused(
                "tool:goat-contexts",
                format!("{}: {e}", rel(repo, &path)),
                "restore ops/validation/goatnet-runners.yaml from main",
            )]
        }
    };
    let doc: serde_yaml::Value = match serde_yaml::from_str(&text) {
        Ok(d) => d,
        Err(e) => {
            return vec![refused(
                "tool:goat-contexts",
                format!("{}: {e}", rel(repo, &path)),
                "fix the yaml",
            )]
        }
    };
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let contexts = profile_dir
        .unwrap_or_else(|| home.join(".goat"))
        .join("contexts");
    let mut out = Vec::new();
    let Some(goatnets) = doc.get("goatnets").and_then(|g| g.as_mapping()) else {
        return vec![refused(
            "tool:goat-contexts",
            format!("{} has no goatnets:", rel(repo, &path)),
            "fix the yaml",
        )];
    };
    for (key, runner) in goatnets {
        let key = key.as_str().unwrap_or("?");
        let via = runner
            .get("goat_via")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !via.is_empty() {
            out.push(ok(
                &format!("tool:goat-contexts:{key}"),
                format!("goat runs on {via} for this goatnet's rows; no local context needed"),
            ));
            continue;
        }
        let mut missing = Vec::new();
        let mut no_endpoint = Vec::new();
        let mut present = Vec::new();
        let values = runner.get("values").and_then(|v| v.as_str()).unwrap_or("");
        let values: serde_yaml::Value = std::fs::read_to_string(repo.join(values))
            .ok()
            .and_then(|t| serde_yaml::from_str(&t).ok())
            .unwrap_or_default();
        if let Some(name) = values
            .get("goat_sponsor_context")
            .and_then(|v| v.as_str())
            .filter(|n| !n.is_empty())
        {
            let profile = contexts.join(name).join("profile.toml");
            match std::fs::read_to_string(&profile) {
                Ok(t) if t.contains("onboard_endpoint") => present.push(name.to_string()),
                Ok(_) => no_endpoint.push(name.to_string()),
                Err(_) => missing.push(name.to_string()),
            }
        }
        if missing.is_empty() && no_endpoint.is_empty() {
            out.push(ok(
                &format!("tool:goat-contexts:{key}"),
                format!(
                    "contexts {} present with onboard_endpoint",
                    present.join(", ")
                ),
            ));
            continue;
        }
        let mut detail = Vec::new();
        if !missing.is_empty() {
            detail.push(format!(
                "no profile for context {} under {}",
                missing.join(", "),
                contexts.display()
            ));
        }
        if !no_endpoint.is_empty() {
            detail.push(format!("context {} has no onboard_endpoint, so onboarding calls would go to the portal (HTTP 405)", no_endpoint.join(", ")));
        }
        out.push(refused(
            &format!("tool:goat-contexts:{key}"),
            detail.join("; "),
            "goat --context <name> profile init <bundle.cbor> from a current bundle for each named context (or GOAT_ONBOARD_ENDPOINT=<onboard url> for one run when only the endpoint is missing)",
        ));
    }
    out
}

/// Playwright keeps browsers under $PLAYWRIGHT_BROWSERS_PATH, else
/// ~/Library/Caches/ms-playwright (macOS) or ~/.cache/ms-playwright (Linux).
pub(super) fn chromium_installed() -> bool {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH") {
        dirs.push(PathBuf::from(p));
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join("Library/Caches/ms-playwright"));
        dirs.push(home.join(".cache/ms-playwright"));
    }
    dirs.iter().any(|d| {
        std::fs::read_dir(d)
            .map(|rd| {
                rd.flatten()
                    .any(|e| e.file_name().to_string_lossy().starts_with("chromium"))
            })
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goat_contexts_check_names_missing_and_endpointless_contexts() {
        let t = crate::testdir::path("gb-contexts-");
        std::fs::create_dir_all(t.join("ops/validation")).unwrap();
        std::fs::write(t.join("ops/validation/goatnet-runners.yaml"), "schema: goatnet-runners/v0\ngoatnets:\n  a:\n    goat_via: \"\"\n    values: va.yaml\n  c:\n    goat_via: \"\"\n    values: vc.yaml\n  b:\n    goat_via: user@host\n    values: vb.yaml\n").unwrap();
        std::fs::write(
            t.join("va.yaml"),
            "goat_context: a\ngoat_sponsor_context: acceptance\n",
        )
        .unwrap();
        std::fs::write(t.join("vc.yaml"), "goat_sponsor_context: absent\n").unwrap();
        let profiles = t.join("goat");
        std::fs::create_dir_all(profiles.join("contexts/acceptance")).unwrap();
        std::fs::write(
            profiles.join("contexts/acceptance/profile.toml"),
            "portal = \"x\"\n",
        )
        .unwrap();
        let rows = goat_contexts_check_in(&t, Some(profiles.clone()));
        let a = rows
            .iter()
            .find(|r| r.name == "tool:goat-contexts:a")
            .unwrap();
        assert!(!a.ok);
        assert!(
            a.detail
                .contains("context acceptance has no onboard_endpoint"),
            "{}",
            a.detail
        );
        assert!(
            !a.detail.contains("context a "),
            "the fabric context is not an invite context: {}",
            a.detail
        );
        assert!(a.fix.as_deref().unwrap_or("").contains("profile init"));
        let c = rows
            .iter()
            .find(|r| r.name == "tool:goat-contexts:c")
            .unwrap();
        assert!(
            !c.ok && c.detail.contains("no profile for context absent"),
            "{}",
            c.detail
        );
        let b = rows
            .iter()
            .find(|r| r.name == "tool:goat-contexts:b")
            .unwrap();
        assert!(b.ok && b.detail.contains("user@host"));
        let _ = std::fs::remove_dir_all(&t);
    }
}
