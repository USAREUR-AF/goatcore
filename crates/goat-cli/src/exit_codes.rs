// Documented, stable exit codes per docs/design/goat-cli.md
// "Error UX — informative, structural, ZTOL-aware" §Exit codes.
// CI scripts grep on these; changing a value is a breaking change.

pub const EXIT_SUCCESS: i32 = 0;
pub const EXIT_GENERIC: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_PROFILE: i32 = 3;
pub const EXIT_PORTAL: i32 = 4;
pub const EXIT_OFF_MESH: i32 = 5;
pub const EXIT_CERT: i32 = 6;
/// The portal answered HTTP 404: the thing named is not registered (#2087).
pub const EXIT_PORTAL_NOT_FOUND: i32 = 7;
/// The portal answered HTTP 429: rate-limited; retrying later can succeed.
pub const EXIT_PORTAL_RATE_LIMITED: i32 = 8;
/// The portal answered HTTP 5xx: it is up and failed on its own side.
pub const EXIT_PORTAL_SERVER_ERROR: i32 = 9;

// `goat federate` exits with goat-federation's own codes 20 to 24
// (`goat_federation::verbs::EXIT_FED_*`, docs/design/federation-package-spec.md).

// 124 is not one of goat's codes: it is what timeout(1) returns when it stops a
// goat run, so callers read it as "timed out" and goat never returns it itself
// (ADR 1313, docs/design/goat-cli-v1-gate.md).

pub const EXIT_SIGINT: i32 = 130;

#[cfg(test)]
mod tests {
    /// Every `pub const` in this file, so a code added later is checked too. A
    /// `pub const` line this cannot read fails the test rather than being skipped.
    fn constants() -> Vec<(String, i32)> {
        include_str!("exit_codes.rs")
            .lines()
            .filter_map(|l| l.strip_prefix("pub const "))
            .map(|rest| {
                let read = rest.split_once(": i32 = ").and_then(|(name, value)| {
                    let value = value.split(';').next()?.trim().parse().ok()?;
                    Some((name.to_string(), value))
                });
                read.unwrap_or_else(|| panic!("cannot read `pub const {rest}` as NAME: i32 = N"))
            })
            .collect()
    }

    #[test]
    fn no_code_is_124_and_only_sigint_is_130() {
        let all = constants();
        assert!(
            all.iter()
                .any(|(n, v)| n == "EXIT_SIGINT" && *v == super::EXIT_SIGINT),
            "the file's constants were not read: {all:?}"
        );
        let at = |code: i32| -> Vec<&str> {
            all.iter()
                .filter(|(_, v)| *v == code)
                .map(|(n, _)| n.as_str())
                .collect()
        };
        assert!(
            at(124).is_empty(),
            "124 is what timeout(1) returns, never goat's own code: {:?}",
            at(124)
        );
        assert_eq!(at(130), ["EXIT_SIGINT"]);
    }
}
