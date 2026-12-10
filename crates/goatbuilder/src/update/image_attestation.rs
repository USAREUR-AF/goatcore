//! A pinned image's attestations, checked before it is deployed (ADR 1324
//! decision 12; docs/design/sbom-and-provenance.md section 5, the third row).
//!
//! A pin that names an `image_workflow` in an attesting repository
//! ([`ATTESTING_REPOSITORIES`]) is deployed only when its index digest carries
//! both a provenance (SLSA v1) and an SBOM (SPDX 2.3) attestation that verify
//! under the pin's identity ([`signature::Image`]). The attestations are read
//! from GitHub's attestation API by digest ([`fetch`]). A missing attestation
//! is a refusal, never a reason to deploy unchecked.

use crate::signature::{self, attestation::Kind, Image, Refusal, TrustRoot};

/// True when the pin's image is held to attestations: it names an
/// `image_workflow` and its `image_repository` is one of `attesting`, the
/// repositories whose image workflows attest. goatbuilder compiles them in
/// (section 5, "What decides that attestations are required"): the
/// repositories of its declared release signers (ADR 1252), its own.
pub fn required(image_workflow: Option<&str>, image_repository: &str, attesting: &[&str]) -> bool {
    image_workflow.is_some_and(|w| !w.is_empty())
        && attesting
            .iter()
            .any(|r| r.eq_ignore_ascii_case(image_repository))
}

/// The attestation subject's name for a pinned image reference:
/// `ghcr.io/<owner>/<image>` from `ghcr.io/{{ ghcr_org }}/<image>[:tag]@sha256:...`,
/// the owner being `image_repository`'s, lowercased as the registry has it.
/// None when the reference names no image after a registry and owner.
pub fn subject_name(image_ref: &str, image_repository: &str) -> Option<String> {
    let name = image_ref.split('@').next()?;
    let mut parts = name.splitn(3, '/');
    let registry = parts.next()?;
    let _owner = parts.next()?;
    let image = parts.next()?;
    let image = image.split(':').next()?;
    let owner = image_repository.split('/').next()?;
    (!registry.is_empty() && !image.is_empty())
        .then(|| format!("{registry}/{}/{image}", owner.to_ascii_lowercase()))
}

/// What [`require`] found: the signer of each kind's first verified
/// attestation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attested {
    pub provenance: String,
    pub sbom: String,
}

/// Both kinds, each from at least one of `bundles` that verifies for `name`
/// at `sha256` (hex) under `pin`. A bundle that verifies as neither kind is
/// passed over; the refusal names the first reason each kind was refused.
pub fn require(
    name: &str,
    sha256: &str,
    bundles: &[String],
    pin: &Image,
    root: &TrustRoot,
) -> Result<Attested, Refusal> {
    let mut found = [None::<String>, None::<String>];
    let mut why = [None::<Refusal>, None::<Refusal>];
    for (k, kind) in [Kind::Provenance, Kind::Sbom].into_iter().enumerate() {
        for b in bundles {
            match signature::verify_image_attestation(kind, name, sha256, b, pin, root) {
                Ok(a) => {
                    found[k] = Some(a.verified.identity);
                    break;
                }
                Err(r) => {
                    why[k].get_or_insert(r);
                }
            }
        }
    }
    match found {
        [Some(provenance), Some(sbom)] => Ok(Attested { provenance, sbom }),
        _ => {
            let missing: Vec<String> = [Kind::Provenance, Kind::Sbom]
                .into_iter()
                .zip(found.iter().zip(why))
                .filter(|(_, (f, _))| f.is_none())
                .map(|(kind, (_, w))| match w {
                    Some(r) => format!("{kind}: {}: {}", r.check, r.detail),
                    None => format!("{kind}: no attestation of {name}@sha256:{sha256}"),
                })
                .collect();
            Err(Refusal {
                check: "attestations",
                detail: missing.join("; "),
            })
        }
    }
}

/// The bundles GitHub holds for `sha256` (hex) in `repo`: one JSON bundle per
/// attestation; none when it holds none (404). `token` is sent when given; a
/// public repository answers without one.
pub fn fetch(repo: &str, sha256: &str, token: Option<&str>) -> Result<Vec<String>, String> {
    let url =
        format!("https://api.github.com/repos/{repo}/attestations/sha256:{sha256}?per_page=100");
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(30))
        .build();
    let mut req = agent
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .set("X-GitHub-Api-Version", "2022-11-28");
    if let Some(t) = token {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    let body = match req.call() {
        Ok(r) => r.into_string().map_err(|e| format!("reading {url}: {e}"))?,
        Err(ureq::Error::Status(404, _)) => return Ok(Vec::new()),
        Err(ureq::Error::Status(code, _)) => return Err(format!("{url} answered {code}")),
        Err(e) => return Err(format!("{url}: {e}")),
    };
    bundles_of(&body)
}

/// The bundles of an attestation API answer, each as JSON text.
pub fn bundles_of(body: &str) -> Result<Vec<String>, String> {
    let v: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| format!("the attestation API answer is not JSON: {e}"))?;
    let list = v
        .get("attestations")
        .and_then(|a| a.as_array())
        .ok_or("the attestation API answer has no attestations list")?;
    list.iter()
        .map(|a| {
            a.get("bundle")
                .filter(|b| b.is_object())
                .map(|b| b.to_string())
                .ok_or_else(|| "an attestation has no bundle".to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str =
        include_str!("../../tests/fixtures/image-attestations/goat-ory-kratos-fips-fc113040.json");
    const HELD: &[&str] = &["USAREUR-AF/goatcore"];
    const DIGEST: &str = "fc113040d09c1d535f3d1287939c5b45a42e7143d4abda61e6afba4b4fc10409";
    const PIN: Image = Image {
        repo: "USAREUR-AF/goatcore",
        workflow: ".github/workflows/ory-fips-image.yml",
        source_commit: "5e257e97855b46bb0ba3f087882d04056a6d7e5e",
    };

    fn root() -> TrustRoot {
        TrustRoot::parse(signature::EMBEDDED_ROOT, "embedded").unwrap()
    }

    fn name() -> String {
        subject_name(
            "ghcr.io/{{ ghcr_org }}/goat-ory-kratos-fips@sha256:fc113040d09c1d535f3d1287939c5b45a42e7143d4abda61e6afba4b4fc10409",
            "USAREUR-AF/goatcore",
        )
        .unwrap()
    }

    #[test]
    fn the_subject_name_is_the_registry_image_under_the_owner() {
        assert_eq!(name(), "ghcr.io/usareur-af/goat-ory-kratos-fips");
        assert_eq!(
            subject_name(
                "ghcr.io/{{ ghcr_org }}/ui:sha-ef94e9a@sha256:00",
                "USAREUR-AF/goatcore"
            )
            .unwrap(),
            "ghcr.io/usareur-af/ui"
        );
        assert_eq!(
            subject_name("postgres@sha256:00", "USAREUR-AF/goatcore"),
            None
        );
    }

    #[test]
    fn only_a_workflow_in_an_attesting_repository_is_held() {
        assert!(required(
            Some(".github/workflows/x.yml"),
            "USAREUR-AF/goatcore",
            HELD
        ));
        assert!(required(
            Some(".github/workflows/x.yml"),
            "usareur-af/goatcore",
            HELD
        ));
        assert!(!required(
            Some(".github/workflows/x.yml"),
            "USAREUR-AF/goatstuff",
            HELD
        ));
        assert!(!required(None, "USAREUR-AF/goatcore", HELD));
        assert!(!required(Some(""), "USAREUR-AF/goatcore", HELD));
    }

    #[test]
    fn both_kinds_from_the_api_answer() {
        let bundles = bundles_of(ANSWER).unwrap();
        let a = require(&name(), DIGEST, &bundles, &PIN, &root()).unwrap();
        assert!(
            a.provenance.ends_with("@refs/heads/main"),
            "{}",
            a.provenance
        );
        assert!(a.sbom.ends_with("@refs/heads/main"), "{}", a.sbom);
    }

    #[test]
    fn one_kind_missing_is_refused_by_name() {
        let bundles = bundles_of(ANSWER).unwrap();
        for b in &bundles {
            let one = vec![b.clone()];
            let r = require(&name(), DIGEST, &one, &PIN, &root()).unwrap_err();
            assert_eq!(r.check, "attestations");
            assert!(
                r.detail.contains("provenance") || r.detail.contains("SBOM"),
                "{}",
                r.detail
            );
        }
        let r = require(&name(), DIGEST, &[], &PIN, &root()).unwrap_err();
        assert!(r.detail.contains("no attestation of"), "{}", r.detail);
    }

    #[test]
    fn an_answer_without_a_list_is_an_error() {
        assert!(bundles_of("{}").is_err());
        assert!(bundles_of("not json").is_err());
        assert_eq!(bundles_of(r#"{"attestations": []}"#).unwrap().len(), 0);
    }
}
