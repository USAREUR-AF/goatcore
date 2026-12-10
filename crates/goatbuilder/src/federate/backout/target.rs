//! Which sovereign and work a backout targets.

use super::*;

/// A sovereign id (federation-package-spec.md §3): 2-16 of a-z0-9-, and the
/// only kind of word that reaches a play, a path or a URL from here.
pub fn is_sovereign_id(s: &str) -> bool {
    (2..=16).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !s.starts_with('-')
}

/// `sha256:` and 64 lowercase hex digits: the only shape a core digest takes.
pub fn is_digest(s: &str) -> bool {
    s.strip_prefix("sha256:")
        .map(|h| {
            h.len() == 64
                && h.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
        .unwrap_or(false)
}

/// A working directory whose agreement names other parties is another
/// peering's: backing out from it would name the wrong partner's files.
pub fn work_belongs_to(work: &str, partner: &str) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(format!("{work}/agreement.json")) else {
        return Ok(());
    };
    let v: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("{work}/agreement.json is not JSON: {e}"))?;
    let ids: Vec<&str> = v
        .get("parties")
        .and_then(|p| p.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|p| p.get("sovereign_id").and_then(|s| s.as_str()))
                .collect()
        })
        .unwrap_or_default();
    if ids.contains(&partner) {
        Ok(())
    } else {
        Err(format!("{work}/agreement.json is between {ids:?}, not with {partner}: --work (or FED_WORK) points at another peering"))
    }
}

/// A path or group name that may sit inside single quotes in a `bash -c` line.
pub(super) fn plain(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/:@+,~=-".contains(c))
}

/// Where everything of this peering is: groups, working directory.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub partner: String,
    pub edge_group: String,
    pub core_group: String,
    pub work: String,
    /// The core's seed, org fragment and live configuration, when the core is
    /// a goat-zenoh role core: the paths admission wrote (admit_role), passed
    /// to the play as peering_backout_core_{seed,org,config}.
    pub core_files: Vec<(&'static str, String)>,
}

pub fn target(o: &Options) -> Result<Target> {
    if !is_sovereign_id(o.partner) {
        return Err(goat_errors::coded("GB-220", format!("'{}' is not a sovereign id (2-16 characters of a-z0-9-): backout takes the partner whose peering it removes", o.partner)).into());
    }
    if config::RESERVED_PEERING_NAMES.contains(&o.partner) {
        return Err(goat_errors::coded(
            "GB-220",
            format!(
                "'{}' is a goatbuilder federate subcommand, never a partner",
                o.partner
            ),
        )
        .into());
    }
    let work = o.work.map(String::from).unwrap_or_else(|| {
        env_or(
            "FED_WORK",
            format!("/var/lib/goat-federation/{}", o.partner),
        )
    });
    let edge_group = o
        .edge_group
        .map(String::from)
        .unwrap_or_else(|| format!("{}_edge", o.partner));
    let core_group = format!("{}_core", o.partner);
    for (what, v) in [("--work", &work), ("--edge-group", &edge_group)] {
        if !plain(v) {
            return Err(goat_errors::coded(
                "GB-220",
                format!("{what} '{v}' holds characters a plan line cannot carry safely"),
            )
            .into());
        }
    }
    Ok(Target {
        partner: o.partner.to_string(),
        edge_group,
        core_group,
        work,
        core_files: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn a_partner_is_a_sovereign_id_and_never_a_subcommand() {
        for bad in [
            "", "x", "XAB", "x/../y", "-xab", "a b", "backout", "apply", "status",
        ] {
            assert!(target(&opts(bad)).is_err(), "{bad} must be refused");
        }
        assert!(target(&opts("xac")).is_ok());
        assert!(config::RESERVED_PEERING_NAMES.contains(&VERB));
    }

    #[test]
    fn a_work_path_a_plan_line_cannot_carry_is_refused() {
        let mut o = opts("xac");
        o.work = Some("/tmp/x'; rm -rf /");
        assert!(target(&o).is_err());
        let mut o = opts("xac");
        o.edge_group = Some("xac_edge $(id)");
        assert!(target(&o).is_err());
    }

    #[test]
    fn a_digest_is_sha256_hex_and_nothing_else() {
        assert!(is_digest(&format!("sha256:{}", "a".repeat(64))));
        for bad in [
            "sha256:abc",
            "",
            "sha256:'; id #",
            &format!("sha256:{}", "A".repeat(64)),
        ] {
            assert!(!is_digest(bad), "{bad}");
        }
    }

    #[test]
    fn a_working_directory_of_another_peering_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let w = d.path().display().to_string();
        assert!(
            work_belongs_to(&w, "xac").is_ok(),
            "no agreement yet: nothing to contradict"
        );
        std::fs::write(
            d.path().join("agreement.json"),
            r#"{"parties":[{"sovereign_id":"xaa"},{"sovereign_id":"xab"}]}"#,
        )
        .unwrap();
        assert!(work_belongs_to(&w, "xac").is_err());
        assert!(work_belongs_to(&w, "xab").is_ok());
    }
}
