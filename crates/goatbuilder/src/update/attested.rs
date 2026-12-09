//! The check before use (ADR 1318 decision 6; docs/design/
//! sbom-and-provenance.md section 5): a release's file is used only when its
//! provenance and its SBOM both verify. Every caller asks here, so the three
//! that check before use (`goatbuilder update` and `update verify-release`,
//! the goat-get serving deploy through `verify-release`, and the pin path)
//! hold a file to one rule.
//!
//! A release carries each attestation as JSON Lines, one Sigstore bundle a
//! line (`<component>.intoto.jsonl`, `<component>.spdx.intoto.jsonl`). The
//! first line that verifies as the kind asked for is the file's attestation;
//! a file that is missing, or where no line verifies, is a refusal naming
//! which attestation failed and why for each line.

use super::signature::attestation::Kind;
use super::signature::{self, Attested, Component, Refusal, TrustRoot};

/// The two attestations a file is used with.
#[derive(Debug)]
pub struct Attestations {
    pub provenance: Attested,
    pub sbom: Attested,
}

/// Why a file's attestation did not verify, and which one it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unattested {
    pub kind: Kind,
    pub detail: String,
}

impl std::fmt::Display for Unattested {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

/// At most this many lines' refusals are named; the rest are counted.
const SHOWN: usize = 5;

/// The provenance and the SBOM of the file `name`, whose SHA-256 is `sha256`
/// (computed by the caller from its bytes), each from its attestation file's
/// text (`None` when the file is missing), held to `expect`'s identity.
pub fn both(
    name: &str,
    sha256: &str,
    provenance: Option<&[u8]>,
    sbom: Option<&[u8]>,
    expect: &Component,
    root: &TrustRoot,
) -> Result<Attestations, Unattested> {
    let one = |kind: Kind, lines: Option<&[u8]>| {
        first_verified(kind, name, lines, |line| signature::verify_attestation(kind, name, sha256, line, expect, root))
    };
    Ok(Attestations {
        provenance: one(Kind::Provenance, provenance)?,
        sbom: one(Kind::Sbom, sbom)?,
    })
}

/// The first line of `lines` that `verify` accepts as `name`'s `kind`
/// attestation.
pub(crate) fn first_verified(
    kind: Kind,
    name: &str,
    lines: Option<&[u8]>,
    verify: impl Fn(&str) -> Result<Attested, Refusal>,
) -> Result<Attested, Unattested> {
    let refused = |detail: String| Unattested { kind, detail };
    let Some(lines) = lines else {
        return Err(refused(format!("{name} has no {kind} attestation: its file is missing")));
    };
    let mut why = Vec::new();
    for (n, line) in String::from_utf8_lossy(lines).lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        match verify(line.trim()) {
            Ok(a) => return Ok(a),
            Err(r) => why.push(format!("line {}: {r}", n + 1)),
        }
    }
    if why.is_empty() {
        return Err(refused(format!("{name} has no {kind} attestation: its file holds none")));
    }
    let more = why.len().saturating_sub(SHOWN);
    why.truncate(SHOWN);
    if more > 0 {
        why.push(format!("and {more} more"));
    }
    Err(refused(format!("no {kind} attestation of {name} verifies: {}", why.join("; "))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::signature::stand_in;
    use sha2::{Digest, Sha256};

    const REPO: &str = "example-org/example-tool";
    const SIGNER: &str = "https://github.com/example-org/example-tool/.github/workflows/_release-binary.yml";
    const FILE: &str = "tool.tar.gz";
    const BYTES: &[u8] = b"a build\n";

    struct Release {
        s: stand_in::Sigstore,
        w: stand_in::Workflow,
        root: TrustRoot,
        sha: String,
    }

    fn release() -> Release {
        let s = stand_in::Sigstore::new();
        let w = stand_in::Workflow { repo: REPO.into(), workflow: "goatbuilder-release.yml".into(), tag: "tool/v1.2.0".into() };
        let root = TrustRoot::parse(&s.trusted_root(), "stand-in").unwrap();
        Release { s, w, root, sha: format!("{:x}", Sha256::digest(BYTES)) }
    }

    impl Release {
        fn check(&self, provenance: Option<&str>, sbom: Option<&str>, expect: &Component) -> Result<Attestations, Unattested> {
            both(FILE, &self.sha, provenance.map(str::as_bytes), sbom.map(str::as_bytes), expect, &self.root)
        }
        fn provenance(&self) -> String {
            self.s.attestation_v03(&[(FILE, BYTES)], &self.w)
        }
        fn sbom(&self) -> String {
            self.s.sbom_v03(&[(FILE, BYTES)], &self.w)
        }
    }

    const C: Component = Component { repo: REPO, tag: "tool/v1.2.0", signer: SIGNER };

    #[test]
    fn a_file_with_both_attestations_is_accepted() {
        let r = release();
        let got = r.check(Some(&r.provenance()), Some(&r.sbom()), &C).unwrap();
        for a in [&got.provenance, &got.sbom] {
            assert_eq!(a.verified.identity, format!("{SIGNER}@refs/tags/tool/v1.2.0"));
        }
        let st: serde_json::Value = serde_json::from_slice(&got.sbom.statement).unwrap();
        assert_eq!(st["predicateType"], signature::attestation::SBOM_PREDICATE_TYPE);
        // A file of several lines: the first that verifies is taken.
        let other = stand_in::Sigstore::new().attestation_v03(&[(FILE, BYTES)], &r.w);
        let lines = format!("{other}\n\n{}\n", r.provenance());
        r.check(Some(&lines), Some(&r.sbom()), &C).unwrap();
    }

    #[test]
    fn a_missing_attestation_is_refused_and_named() {
        let r = release();
        let e = r.check(None, Some(&r.sbom()), &C).unwrap_err();
        assert_eq!(e.kind, Kind::Provenance);
        assert!(e.detail.contains("no provenance attestation: its file is missing"), "{e}");
        let e = r.check(Some(&r.provenance()), None, &C).unwrap_err();
        assert_eq!(e.kind, Kind::Sbom);
        let e = r.check(Some(&r.provenance()), Some("\n \n"), &C).unwrap_err();
        assert!(e.kind == Kind::Sbom && e.detail.contains("its file holds none"), "{e}");
    }

    #[test]
    fn each_attestation_is_read_only_as_its_own_kind() {
        let r = release();
        // The provenance in the SBOM's file, or the SBOM in the provenance's, is refused.
        let e = r.check(Some(&r.provenance()), Some(&r.provenance()), &C).unwrap_err();
        assert!(e.kind == Kind::Sbom && e.detail.contains("line 1: statement:"), "{e}");
        let e = r.check(Some(&r.sbom()), Some(&r.sbom()), &C).unwrap_err();
        assert!(e.kind == Kind::Provenance && e.detail.contains("line 1: statement:"), "{e}");
    }

    #[test]
    fn an_attestation_for_another_repository_tag_workflow_or_file_is_refused() {
        let r = release();
        let (p, s) = (r.provenance(), r.sbom());
        for (what, expect) in [
            ("repository", Component { repo: "example-org/other", ..C }),
            ("tag", Component { tag: "tool/v1.1.0", ..C }),
            ("workflow", Component { signer: "https://github.com/example-org/example-tool/.github/workflows/other.yml", ..C }),
        ] {
            let e = r.check(Some(&p), Some(&s), &expect).unwrap_err();
            assert!(e.kind == Kind::Provenance && e.detail.contains("identity:"), "{what}: {e}");
        }
        // Signed for this identity, but of another file.
        let theirs = r.s.sbom_v03(&[("other.tar.gz", BYTES)], &r.w);
        let e = r.check(Some(&p), Some(&theirs), &C).unwrap_err();
        assert!(e.kind == Kind::Sbom && e.detail.contains("statement:"), "{e}");
        // An SBOM signed by another log than the trusted root's.
        let foreign = stand_in::Sigstore::new().sbom_v03(&[(FILE, BYTES)], &r.w);
        assert_eq!(r.check(Some(&p), Some(&foreign), &C).unwrap_err().kind, Kind::Sbom);
    }

    #[test]
    fn every_line_refused_is_named_up_to_five() {
        let refuse = |_: &str| -> Result<Attested, Refusal> { Err(Refusal { check: "bundle", detail: "no".into() }) };
        let e = first_verified(Kind::Sbom, FILE, Some(b"a\n\nb\n"), refuse).unwrap_err();
        assert_eq!(e.detail, "no SBOM attestation of tool.tar.gz verifies: line 1: bundle: no; line 3: bundle: no");
        let e = first_verified(Kind::Sbom, FILE, Some("x\n".repeat(7).as_bytes()), refuse).unwrap_err();
        assert!(e.detail.ends_with("line 5: bundle: no; and 2 more"), "{e}");
    }
}
