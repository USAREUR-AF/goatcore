//! Which machines a doctor run looks at: the target mode and how it is resolved.

use super::*;

/// What the driver must pass to reach a play's hosts, after following aliases.
#[derive(Debug, PartialEq, Eq)]
pub struct TargetMode {
    pub play: PathBuf,
    pub mode: String,
}

/// Follow `import_playbook` — written either bare or as
/// `ansible.builtin.import_playbook:` — up to three hops to the play that
/// declares `hosts:`. A mandatory-variable play gets `-e <var>=<group>`,
/// whichever variable it names; literal hosts get `-l <group>`.
pub fn resolve_target_mode(ansible: &Path, start: &Path) -> Result<TargetMode> {
    const KEY: &str = "import_playbook:";
    let mut play = start.to_path_buf();
    for _ in 0..3 {
        let text = std::fs::read_to_string(&play).map_err(|e| {
            anyhow::Error::from(goat_errors::coded(
                "GB-254",
                format!("{}: {e}", play.display()),
            ))
        })?;
        if let Some(hosts) = text
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("hosts:"))
        {
            let value = hosts.trim_start_matches("hosts:").trim().trim_matches('"');
            let mode = match value.strip_prefix("{{") {
                Some(rest) => {
                    let var: String = rest
                        .trim_start()
                        .chars()
                        .take_while(|c| c.is_ascii_lowercase() || *c == '_')
                        .collect();
                    format!("-e {var}=<group>")
                }
                None => "-l <group>".to_string(),
            };
            return Ok(TargetMode { play, mode });
        }
        let Some(imp) = text
            .lines()
            .find_map(|l| l.find(KEY).map(|i| l[i + KEY.len()..].trim().to_string()))
        else {
            return Err(anyhow::Error::from(goat_errors::coded(
                "GB-256",
                format!(
                    "no hosts: line and no import_playbook in {}",
                    play.display()
                ),
            )));
        };
        play = play.parent().unwrap_or(ansible).join(imp);
    }
    Err(anyhow::Error::from(goat_errors::coded(
        "GB-256",
        format!(
            "more than three import_playbook hops from {}",
            start.display()
        ),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ansible() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/ansible")
    }

    /// The F-587 shape: an alias written as `ansible.builtin.import_playbook:`.
    #[test]
    fn alias_to_mandatory_target_variable() {
        if !crate::config::checkout_declares_a_deployment() {
            return; // a public clone of goatcore ships no deployment
        }
        let a = ansible();
        let r = resolve_target_mode(&a, &a.join("microscope-deploy.yml")).unwrap();
        assert_eq!(r.mode, "-e target=<group>");
        assert!(r.play.ends_with("microscope.yml"));
    }

    #[test]
    fn alias_to_a_differently_named_variable() {
        if !crate::config::checkout_declares_a_deployment() {
            return; // a public clone of goatcore ships no deployment
        }
        let a = ansible();
        let r = resolve_target_mode(&a, &a.join("airdefenders-deploy.yml")).unwrap();
        assert_eq!(r.mode, "-e airdefenders_host_group=<group>");
    }

    #[test]
    fn literal_hosts_is_a_limit() {
        let a = ansible();
        let r = resolve_target_mode(&a, &a.join("crutch-tier-deploy.yml")).unwrap();
        assert_eq!(r.mode, "-l <group>");
        assert!(r.play.ends_with("crutch-tier-deploy.yml"));
    }

    #[test]
    fn missing_play_is_an_error() {
        let a = ansible();
        assert!(resolve_target_mode(&a, &a.join("no-such-deploy.yml")).is_err());
    }
}
