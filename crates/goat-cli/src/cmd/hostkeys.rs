//! The SSH options with which goat reaches a goatnet machine itself: its host key
//! is checked against the goatnet's own known_hosts, never taken on first use.
//! GOAT_KNOWN_HOSTS names that file by its absolute path
//! (`<overlay>/inventory/<goatnet>/known_hosts`), and it must be the file of the
//! goatnet the command is for (GOAT_GOATNET, else the context), as for
//! goatbuilder and the plays; a machine whose key is not recorded there, or
//! differs, is refused by ssh. A mesh address can be given to a later peer, so
//! no key is accepted because the address answers.

/// `-o` options for ssh, or why there are none. `goatnet`: the context's; a
/// GOAT_GOATNET that names another goatnet is refused, never preferred.
pub fn ssh_opts(goatnet: Option<&str>) -> Result<Vec<String>, String> {
    let want = goatnet_of(std::env::var("GOAT_GOATNET").ok(), goatnet)?;
    let file = std::env::var("GOAT_KNOWN_HOSTS").ok();
    // The file as it resolves: a link to another goatnet's file is that file.
    // (Resolved whether or not the file is there yet: a link on the way counts.)
    let real = file.as_deref().filter(|f| f.starts_with('/')).map(|f| {
        let p = std::path::Path::new(f);
        std::fs::canonicalize(p)
            .ok()
            .or_else(|| {
                Some(
                    std::fs::canonicalize(p.parent()?)
                        .ok()?
                        .join(p.file_name()?),
                )
            })
            .map(|r| r.display().to_string())
            .unwrap_or_else(|| f.to_string())
    });
    opts_for(file.as_deref(), real.as_deref(), want.as_deref())
}

fn opts_for(
    file: Option<&str>,
    real: Option<&str>,
    goatnet: Option<&str>,
) -> Result<Vec<String>, String> {
    let shape = "<overlay>/inventory/<goatnet>/known_hosts";
    let f = match file {
        Some(f) if !f.is_empty() => f,
        _ => {
            return Err(format!(
                "GB-457: GOAT_KNOWN_HOSTS is not set; export the goatnet's known_hosts, {shape} \
                 (the overlay's .envrc does this)"
            ))
        }
    };
    if !f.starts_with('/') || f.chars().any(char::is_whitespace) {
        return Err(format!(
            "GB-457: GOAT_KNOWN_HOSTS is '{f}', not an absolute path without a space; export {shape}"
        ));
    }
    let checked = real.unwrap_or(f);
    let name = match checked.rsplitn(4, '/').collect::<Vec<_>>().as_slice() {
        ["known_hosts", name, "inventory", root]
            if !root.is_empty()
                && name.starts_with(|c: char| c.is_ascii_alphanumeric())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) =>
        {
            name.to_string()
        }
        _ => {
            return Err(format!(
            "GB-457: GOAT_KNOWN_HOSTS is {checked}, which is not a goatnet's known_hosts ({shape})"
        ))
        }
    };
    match goatnet {
        None => Err(format!(
            "GB-457: this command's goatnet is not known, so GOAT_KNOWN_HOSTS ({checked}) cannot be \
             checked against it: set GOAT_GOATNET, or use a context named for the goatnet"
        )),
        Some(g) if g != name => Err(format!(
            "GB-457: GOAT_KNOWN_HOSTS is goatnet {name}'s known_hosts, and this command is for {g}"
        )),
        Some(_) => Ok(vec![
            "-o".into(),
            "StrictHostKeyChecking=yes".into(),
            "-o".into(),
            format!("UserKnownHostsFile={f}"),
            "-o".into(),
            "GlobalKnownHostsFile=/dev/null".into(),
            // Overrides a KnownHostsCommand in the operator's ssh config, which
            // would vouch for keys beside the file (OpenSSH 8.5 or later).
            "-o".into(),
            "KnownHostsCommand=none".into(),
            // Nor may DNS vouch for a key, nor a server add its own to the file.
            "-o".into(),
            "VerifyHostKeyDNS=no".into(),
            "-o".into(),
            "UpdateHostKeys=no".into(),
        ]),
    }
}

/// The goatnet whose known_hosts applies: the shell's GOAT_GOATNET or the
/// context's, and a refusal when they name two goatnets.
fn goatnet_of(shell: Option<String>, context: Option<&str>) -> Result<Option<String>, String> {
    let shell = shell.filter(|g| !g.is_empty());
    match (shell, context) {
        (Some(s), Some(c)) if s != c => Err(format!(
            "GB-457: GOAT_GOATNET is {s} and this context's goatnet is {c}: a machine's host key is one goatnet's"
        )),
        (Some(s), _) => Ok(Some(s)),
        (None, c) => Ok(c.map(String::from)),
    }
}

#[cfg(test)]
mod tests {
    use super::{goatnet_of, opts_for};

    #[test]
    fn a_shell_goatnet_that_is_not_the_contexts_is_refused() {
        let e = goatnet_of(Some("zagros".into()), Some("beta")).unwrap_err();
        assert!(
            e.contains("GOAT_GOATNET is zagros") && e.contains("beta"),
            "{e}"
        );
        assert_eq!(
            goatnet_of(Some("beta".into()), Some("beta"))
                .unwrap()
                .as_deref(),
            Some("beta")
        );
        assert_eq!(
            goatnet_of(None, Some("beta")).unwrap().as_deref(),
            Some("beta")
        );
        assert_eq!(
            goatnet_of(Some("zagros".into()), None).unwrap().as_deref(),
            Some("zagros")
        );
        assert_eq!(goatnet_of(Some(String::new()), None).unwrap(), None);
    }

    #[test]
    fn the_key_is_checked_against_this_goatnets_file_and_never_taken() {
        let good = "/o/inventory/zagros/known_hosts";
        let o = opts_for(Some(good), None, Some("zagros"))
            .unwrap()
            .join(" ");
        assert!(o.contains("StrictHostKeyChecking=yes"), "{o}");
        assert!(
            o.contains("UserKnownHostsFile=/o/inventory/zagros/known_hosts"),
            "{o}"
        );
        assert!(
            o.contains("KnownHostsCommand=none")
                && o.contains("VerifyHostKeyDNS=no")
                && o.contains("UpdateHostKeys=no")
                && !o.contains("accept-new"),
            "{o}"
        );
        for (file, real, goatnet, says) in [
            (None, None, Some("zagros"), "is not set"),
            (Some(""), None, Some("zagros"), "is not set"),
            (Some("kh"), None, Some("zagros"), "not an absolute path"),
            (
                Some("/o d/inventory/zagros/known_hosts"),
                None,
                Some("zagros"),
                "not an absolute path",
            ),
            (
                Some("/home/u/.ssh/known_hosts"),
                None,
                Some("zagros"),
                "not a goatnet's known_hosts",
            ),
            (
                Some("/inventory/zagros/known_hosts"),
                None,
                Some("zagros"),
                "not a goatnet's known_hosts",
            ),
            (
                Some(good),
                None,
                Some("beta"),
                "goatnet zagros's known_hosts, and this command is for beta",
            ),
            (Some(good), None, None, "goatnet is not known"),
            // A link named for zagros that resolves to beta's file is beta's file.
            (
                Some(good),
                Some("/o/inventory/beta/known_hosts"),
                Some("zagros"),
                "goatnet beta's known_hosts",
            ),
        ] {
            let e = opts_for(file, real, goatnet).unwrap_err();
            assert!(
                e.starts_with("GB-457") && e.contains(says),
                "{file:?} {real:?} {goatnet:?}: {e}"
            );
        }
    }
}
