//! The SSH options with which goat reaches a goatnet machine itself: its host key
//! is checked against the goatnet's own known_hosts, never taken on first use.
//! GOAT_KNOWN_HOSTS names that file by its absolute path
//! (`<overlay>/inventory/<goatnet>/known_hosts`), as for goatbuilder and the
//! plays; a machine whose key is not recorded there, or differs, is refused by
//! ssh. A mesh address can be given to a later peer, so no key is accepted
//! because the address answers.

/// `-o` options for ssh, or why there are none (GOAT_KNOWN_HOSTS unset or relative).
pub fn ssh_opts() -> Result<Vec<String>, String> {
    opts_for(std::env::var("GOAT_KNOWN_HOSTS").ok().as_deref())
}

fn opts_for(file: Option<&str>) -> Result<Vec<String>, String> {
    match file {
        Some(f) if f.starts_with('/') && !f.chars().any(char::is_whitespace) => Ok(vec![
            "-o".into(),
            "StrictHostKeyChecking=yes".into(),
            "-o".into(),
            format!("UserKnownHostsFile={f}"),
            "-o".into(),
            "GlobalKnownHostsFile=/dev/null".into(),
        ]),
        Some(f) if !f.is_empty() => Err(format!(
            "GB-457: GOAT_KNOWN_HOSTS is '{f}', not an absolute path without a space; \
             export the goatnet's known_hosts, <overlay>/inventory/<goatnet>/known_hosts"
        )),
        _ => Err("GB-457: GOAT_KNOWN_HOSTS is not set; export the goatnet's known_hosts, \
                  <overlay>/inventory/<goatnet>/known_hosts (the overlay's .envrc does this)"
            .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::opts_for;

    #[test]
    fn the_key_is_checked_against_the_goatnets_file_and_never_taken() {
        let o = opts_for(Some("/o/inventory/zagros/known_hosts")).unwrap().join(" ");
        assert!(o.contains("StrictHostKeyChecking=yes"), "{o}");
        assert!(o.contains("UserKnownHostsFile=/o/inventory/zagros/known_hosts"), "{o}");
        assert!(!o.contains("accept-new"), "{o}");
        for bad in [None, Some(""), Some("kh"), Some("/o d/known_hosts")] {
            assert!(opts_for(bad).unwrap_err().starts_with("GB-457"), "{bad:?}");
        }
    }
}
