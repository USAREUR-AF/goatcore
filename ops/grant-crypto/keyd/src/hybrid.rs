//! Member hybrid keys: where grant-keyd looks up each member's suite `v2`
//! (X-Wing) public key.
//!
//! A member publishes its hybrid public key as a signed
//! [`HybridKeyPackage`] (format: `WIRE-FORMAT.md` § "Member hybrid key package"),
//! placed next to its recipient PEM in the member-key directory:
//! `<dir>/<member-id>.xwing.json`, or `<dir>/federated/<trust-domain>/<path>.xwing.json`
//! for a federated member. [`SvidHybridKeys`] accepts a package only when:
//!
//! 1. it names exactly the member's SPIFFE ID;
//! 2. the SVID it carries chains to the SPIRE trust root and carries that SPIFFE ID,
//!    checked at the package's issue time (the member signed while its SVID was valid);
//! 3. the signature verifies under that SVID's key;
//! 4. it is not expired, not issued in the future (beyond a small clock skew), and
//!    its lifetime is within the configured cap.
//!
//! Any failure fails the member, and with it the whole audience, exactly as a
//! missing recipient key does. Rotation: the member generates a new hybrid key,
//! signs a new package with its current SVID, and replaces the file; the daemon
//! sees the changed key in the audience fingerprint and rotates the release-set.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use p256::ecdsa::VerifyingKey;
use p256::PublicKey;

use grant_crypto::keypackage::HybridKeyPackage;
use grant_crypto::pqc::HybridPublic;
use grant_crypto::service::ServiceError;

use crate::recipient::{expected_spiffe_id, member_pem_path, RecipientKeys};
use crate::svid::SvidValidator;

/// The longest package lifetime accepted unless the configuration sets another.
pub const DEFAULT_MAX_LIFETIME_SECS: u64 = 30 * 24 * 3600;

/// How far in the future a package's issue time may be (clock skew).
const ISSUE_SKEW_SECS: u64 = 300;

fn crypto(msg: String) -> ServiceError {
    ServiceError::Crypto(format!("hybrid key: {msg}"))
}

/// Where a member's hybrid key package lives under the member-key directory.
pub fn package_path(dir: &std::path::Path, member_id: &str) -> Result<PathBuf, ServiceError> {
    Ok(member_pem_path(dir, member_id)?.with_extension("xwing.json"))
}

/// Reads and verifies member hybrid key packages, anchored to SPIRE.
pub struct SvidHybridKeys {
    dir: PathBuf,
    validator: SvidValidator,
    max_lifetime_secs: u64,
}

impl SvidHybridKeys {
    pub fn new(dir: impl Into<PathBuf>, validator: SvidValidator, max_lifetime_secs: u64) -> Self {
        Self {
            dir: dir.into(),
            validator,
            max_lifetime_secs,
        }
    }

    /// The member's verified hybrid public key.
    pub fn hybrid_key(&self, member_id: &str) -> Result<HybridPublic, ServiceError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| crypto(format!("clock: {e}")))?
            .as_secs();
        self.hybrid_key_at(member_id, now)
    }

    fn hybrid_key_at(&self, member_id: &str, now: u64) -> Result<HybridPublic, ServiceError> {
        let expected = expected_spiffe_id(self.validator.trust_domain(), member_id);
        let path = package_path(&self.dir, member_id)?;
        let bytes =
            std::fs::read(&path).map_err(|e| crypto(format!("read {}: {e}", path.display())))?;
        let pkg = HybridKeyPackage::from_json(&bytes)
            .map_err(|e| crypto(format!("parse {}: {e:?}", path.display())))?;
        if pkg.member != expected {
            return Err(crypto(format!(
                "package for {:?} found where {expected:?} was expected",
                pkg.member
            )));
        }
        if pkg.not_after <= now {
            return Err(crypto(format!("package for {expected:?} has expired")));
        }
        if pkg.issued_at > now + ISSUE_SKEW_SECS {
            return Err(crypto(format!(
                "package for {expected:?} is issued in the future"
            )));
        }
        if pkg.not_after.saturating_sub(pkg.issued_at) > self.max_lifetime_secs {
            return Err(crypto(format!(
                "package for {expected:?} lives longer than {} s",
                self.max_lifetime_secs
            )));
        }
        let svid_key: PublicKey =
            self.validator
                .validate_at_unix(&pkg.svid, &expected, pkg.issued_at)?;
        pkg.verify_signature(&VerifyingKey::from(svid_key))
            .map_err(|e| crypto(format!("package for {expected:?}: {e:?}")))
    }
}

/// A recipient-key source plus the member hybrid keys: `key` comes from the inner
/// source unchanged; `hybrid` is required for every member.
pub struct WithHybridKeys<R: RecipientKeys> {
    inner: R,
    hybrid: SvidHybridKeys,
}

impl<R: RecipientKeys> WithHybridKeys<R> {
    pub fn new(inner: R, hybrid: SvidHybridKeys) -> Self {
        Self { inner, hybrid }
    }
}

impl<R: RecipientKeys> RecipientKeys for WithHybridKeys<R> {
    fn key(&self, member_id: &str) -> Result<PublicKey, ServiceError> {
        self.inner.key(member_id)
    }
    fn hybrid(&self, member_id: &str) -> Result<Option<HybridPublic>, ServiceError> {
        self.hybrid.hybrid_key(member_id).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svid::TrustBundle;
    use grant_crypto::pqc::HybridSecret;
    use p256::ecdsa::SigningKey;
    use p256::pkcs8::DecodePrivateKey;
    use rcgen::{
        BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, KeyPair, SanType,
    };

    const TD: &str = "zagros.zagros.example";
    const ID: &str = "weather/a";
    const SPIFFE: &str = "spiffe://zagros.zagros.example/weather/a";
    // 2026-01-01T00:00:00Z and one hour of SVID validity from it.
    const T0: u64 = 1_767_225_600;

    struct Ca {
        cert: rcgen::Certificate,
        key: KeyPair,
    }
    fn ca() -> Ca {
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::new(vec![]).unwrap();
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let cert = p.self_signed(&key).unwrap();
        Ca { cert, key }
    }
    /// An SVID valid for one hour from T0, and its signing key.
    fn svid(ca: &Ca, spiffe_id: &str) -> (String, SigningKey) {
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::new(vec![]).unwrap();
        p.subject_alt_names = vec![SanType::URI(spiffe_id.try_into().unwrap())];
        p.extended_key_usages = vec![
            ExtendedKeyUsagePurpose::ClientAuth,
            ExtendedKeyUsagePurpose::ServerAuth,
        ];
        p.not_before = time::OffsetDateTime::from_unix_timestamp(T0 as i64).unwrap();
        p.not_after = time::OffsetDateTime::from_unix_timestamp((T0 + 3600) as i64).unwrap();
        let pem = p.signed_by(&key, &ca.cert, &ca.key).unwrap().pem();
        let sk = SigningKey::from_pkcs8_der(&key.serialize_der()).unwrap();
        (pem, sk)
    }
    fn source(ca: &Ca, dir: &std::path::Path) -> SvidHybridKeys {
        let v = SvidValidator::new(TD, TrustBundle::from_pem(&ca.cert.pem()).unwrap());
        SvidHybridKeys::new(dir, v, DEFAULT_MAX_LIFETIME_SECS)
    }
    fn write(dir: &std::path::Path, member: &str, pkg: &HybridKeyPackage) {
        let path = package_path(dir, member).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, pkg.to_json().unwrap()).unwrap();
    }
    fn package(
        svid: &(String, SigningKey),
        member: &str,
        issued: u64,
        life: u64,
    ) -> (HybridKeyPackage, HybridSecret) {
        let hs = HybridSecret::generate();
        let p = HybridKeyPackage::sign(
            member,
            &hs.public(),
            issued,
            issued + life,
            &svid.0,
            &svid.1,
        )
        .unwrap();
        (p, hs)
    }
    const DAY: u64 = 86_400;

    /// A fresh directory under the system temp dir, removed on drop.
    struct TmpDir(PathBuf);
    impl TmpDir {
        fn new() -> Self {
            let seed = hex::encode(&HybridSecret::generate().public().to_bytes()[..8]);
            let d = std::env::temp_dir().join(format!("keyd-hybrid-{seed}"));
            std::fs::create_dir_all(&d).unwrap();
            TmpDir(d)
        }
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_valid_package_resolves_after_its_svid_expired() {
        let ca = ca();
        let dir = TmpDir::new();
        let s = svid(&ca, SPIFFE);
        let (p, hs) = package(&s, SPIFFE, T0 + 60, 7 * DAY);
        write(dir.path(), ID, &p);
        // Three days later: the SVID is long expired, the package is not.
        let got = source(&ca, dir.path())
            .hybrid_key_at(ID, T0 + 3 * DAY)
            .unwrap();
        assert_eq!(got, hs.public());
    }

    #[test]
    fn package_refusals() {
        let ca = ca();
        let s = svid(&ca, SPIFFE);
        let later = T0 + DAY;
        let refused = |pkg: &HybridKeyPackage, src: &SvidHybridKeys, dir: &std::path::Path, now| {
            write(dir, ID, pkg);
            assert!(src.hybrid_key_at(ID, now).is_err());
        };
        let dir = TmpDir::new();
        let src = source(&ca, dir.path());

        // Missing file.
        assert!(src.hybrid_key_at(ID, later).is_err());
        // Expired.
        let (p, _) = package(&s, SPIFFE, T0 + 60, DAY / 2);
        refused(&p, &src, dir.path(), later);
        // Issued in the future.
        let (p, _) = package(&s, SPIFFE, T0 + 60, 7 * DAY);
        refused(&p, &src, dir.path(), T0 - 3600);
        // Lifetime over the cap.
        let (p, _) = package(&s, SPIFFE, T0 + 60, 31 * DAY);
        refused(&p, &src, dir.path(), later);
        // Signed outside the SVID's validity (issue time after it expired).
        let (p, _) = package(&s, SPIFFE, T0 + 7200, 7 * DAY);
        refused(&p, &src, dir.path(), later);
        // Names another member.
        let (p, _) = package(
            &s,
            "spiffe://zagros.zagros.example/weather/b",
            T0 + 60,
            7 * DAY,
        );
        refused(&p, &src, dir.path(), later);
        // Signed by another member's valid SVID for this member's id.
        let other = svid(&ca, "spiffe://zagros.zagros.example/weather/b");
        let (p, _) = package(&other, SPIFFE, T0 + 60, 7 * DAY);
        refused(&p, &src, dir.path(), later);
        // SVID from a different CA.
        let stranger = svid(&super::tests::ca(), SPIFFE);
        let (p, _) = package(&stranger, SPIFFE, T0 + 60, 7 * DAY);
        refused(&p, &src, dir.path(), later);
        // Tampered key.
        let (mut p, _) = package(&s, SPIFFE, T0 + 60, 7 * DAY);
        let (q, _) = package(&s, SPIFFE, T0 + 60, 7 * DAY);
        p.pk = q.pk;
        refused(&p, &src, dir.path(), later);
    }

    #[test]
    fn federated_member_package_path() {
        let dir = std::path::Path::new("/m");
        assert_eq!(
            package_path(dir, "spiffe://partner.example/svc/x").unwrap(),
            PathBuf::from("/m/federated/partner.example/svc/x.xwing.json")
        );
        assert_eq!(
            package_path(dir, ID).unwrap(),
            PathBuf::from("/m/weather/a.xwing.json")
        );
        assert!(package_path(dir, "../x").is_err());
    }
}
