//! The SSH options that check a goatnet machine's host key against the
//! goatnet's own known_hosts, as every play does (ops/ansible/ansible.cfg) and
//! the operator scripts do (ops/scripts/lib/goat-known-hosts.sh). The file is
//! GOAT_KNOWN_HOSTS, else ops/ansible/inventory/known_hosts in the checkout;
//! ops/scripts/goatnet-known-hosts.py records keys in it. A machine whose key
//! is not recorded, or differs, is refused by ssh.

use std::path::Path;

/// The goatnet's known_hosts for this checkout.
pub(crate) fn file(repo: &Path) -> String {
    std::env::var("GOAT_KNOWN_HOSTS").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| repo.join("ops/ansible/inventory/known_hosts").display().to_string())
}

/// ssh's words, one per element, checking against `file`.
pub(crate) fn opts(file: &str) -> Vec<String> {
    vec!["-o".into(), "StrictHostKeyChecking=yes".into(), "-o".into(), format!("UserKnownHostsFile={file}"), "-o".into(), "GlobalKnownHostsFile=/dev/null".into()]
}

/// The same, as words for a shell command line.
pub(crate) fn shell(repo: &Path) -> String {
    format!("-o StrictHostKeyChecking=yes -o UserKnownHostsFile={} -o GlobalKnownHostsFile=/dev/null", crate::standup::sh_quote(&file(repo)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_options_check_against_the_goatnet_file() {
        let o = super::opts(&super::file(std::path::Path::new("/t")));
        let joined = o.join(" ");
        assert!(joined.contains("StrictHostKeyChecking=yes"), "{joined}");
        assert!(joined.contains("GlobalKnownHostsFile=/dev/null"), "{joined}");
        assert!(!joined.contains("StrictHostKeyChecking=no") && !joined.contains("accept-new"), "{joined}");
    }
}
