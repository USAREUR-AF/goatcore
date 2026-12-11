//! Confirmation 1: the keys read aloud at phase 5, and the agreement digest
//! compared after phase 6.
//!
//! A key that arrives inside the package it verifies proves nothing, so the
//! partner's verifying key is bound by a person: read aloud on a call, then
//! typed or confirmed here, and written to the keyring by this command. The
//! partner's CA fingerprint is taken from their package and checked against
//! the CA certificate that arrived; the person confirms it is the one they
//! heard. After compose, both sides compare the agreement digest the same way.
//!
//! This runs only when asked for: `--confirm` (ask at a terminal), or the
//! values themselves (`--partner-key`, `--partner-ca-fingerprint`,
//! `--agreement-digest`, read aloud on the call). Without a terminal nothing
//! is taken as confirmed: every value comes by flag, a missing one stops the
//! run where it always stopped, and `--yes` confirms nothing. Every value
//! given is recorded in the journal with how it was given.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine;

use crate::federate::prompt::{self, groups};
use crate::federate::run::{Paths, Surface};
use crate::federate::state::State;
use crate::Check;

mod agreement;
mod exchange;
mod incoming;
mod keys;
mod pointer;
mod replace;

pub use agreement::*;
pub use exchange::*;
pub use incoming::*;
pub use keys::*;
pub use pointer::*;
pub use replace::*;

/// What a confirmation step decided.
pub enum Verdict {
    /// Done; carry on.
    Continue,
    /// Waiting for a person; the run stops, exit 0, as a by-hand stop does.
    Stop(String),
    /// Failed; the run stops, exit 1.
    Fail(String),
}

pub struct Step {
    pub rows: Vec<Check>,
    pub verdict: Verdict,
}

pub(in crate::federate) fn ok(name: &str, detail: impl Into<String>) -> Check {
    Check {
        name: name.into(),
        ok: true,
        detail: detail.into(),
        fix: None,
    }
}

pub(in crate::federate) fn fail(
    code: &str,
    detail: impl Into<String>,
    fix: impl Into<String>,
) -> Step {
    let d = format!("{code}: {}", detail.into());
    Step {
        rows: vec![Check {
            name: "failed".into(),
            ok: false,
            detail: d.clone(),
            fix: Some(fix.into()),
        }],
        verdict: Verdict::Fail(d),
    }
}

fn stop(detail: impl Into<String>, fix: impl Into<String>) -> Step {
    let d = format!("GB-192: {}", detail.into());
    Step {
        rows: vec![Check {
            name: "stopped".into(),
            ok: true,
            detail: d.clone(),
            fix: Some(fix.into()),
        }],
        verdict: Verdict::Stop(d),
    }
}

fn field(v: &serde_json::Value, path: &[&str]) -> Option<String> {
    let mut cur = v;
    for k in path {
        cur = cur.get(*k)?;
    }
    cur.as_str().map(String::from)
}

/// Where the directory step, or a person on the hand path, leaves a new
/// package from the partner that phase 5 has not placed yet (ADR 1229).
pub const INCOMING: &str = "theirs.incoming.json";

/// Beside `INCOMING` when the directory step took the package through the
/// partner's single pointer (no slot for this peering), so it may be the
/// package of another of their peerings.
pub const INCOMING_POINTER: &str = "theirs.incoming.json.pointer";

/// Where the directory step, or a person on the hand path, leaves a package
/// from the partner signed by a new signing key, not the one the keyring binds
/// for them (ADR 1289). Phase 5 places it only as a re-binding of their key.
pub const REKEY: &str = "theirs.rekey.json";

/// Beside `REKEY` when the directory step saved it: the key the directory now
/// binds for the partner, the one the package is signed by.
pub const REKEY_KEY: &str = "theirs.rekey.json.key";

/// The journal kind of a re-binding of the partner's signing key (ADR 1289).
pub const REBOUND: &str = "partner-key-rebound";

/// How many days past our UTC date an offered package's `issued` may be. One
/// further ahead would make every honest later package read as older (GB-308).
pub const ISSUED_AHEAD_DAYS: i64 = 7;

/// The code for a partner's package older than the one we hold (ADR 1229).
pub const OLDER_PACKAGE: &str = "GB-308";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::federate::prompt::Scripted;

    pub(super) struct World {
        pub(super) _d: tempfile::TempDir,
        pub(super) paths: Paths,
        pub(super) their_key: String,
        pub(super) their_fp: String,
    }

    fn vectors() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/federation/vectors")
    }

    fn seed_hex(party: &str) -> String {
        std::fs::read_to_string(vectors().join(format!("testkeys/{party}.seed.hex")))
            .unwrap()
            .trim()
            .to_string()
    }

    /// A conformance-vector package, with its CA fingerprint replaced, signed
    /// again with the committed test seed (worthless keys, public on purpose).
    pub fn resigned(party: &str, fp: &str) -> Vec<u8> {
        package(party, fp, None, party)
    }

    /// `party`'s conformance package with its CA fingerprint replaced and,
    /// when given, its `transport_offer.public_key` (a rotated WireGuard
    /// key), signed with `signer`'s committed test seed.
    pub fn package(party: &str, fp: &str, transport_key: Option<&str>, signer: &str) -> Vec<u8> {
        package_issued(party, fp, transport_key, signer, None)
    }

    /// As `package`, with its `issued` date replaced when given.
    pub fn package_issued(
        party: &str,
        fp: &str,
        transport_key: Option<&str>,
        signer: &str,
        issued: Option<&str>,
    ) -> Vec<u8> {
        use goat_federation::json::{canonical, parse_document, JVal};
        let bytes =
            std::fs::read(vectors().join(format!("compose-full/package-{party}.canonical.json")))
                .unwrap();
        let JVal::Obj(mut top) = parse_document(&bytes).unwrap().without_member("signature") else {
            panic!()
        };
        for (k, v) in top.iter_mut() {
            if k == "identity" {
                if let JVal::Obj(id) = v {
                    for (ik, iv) in id.iter_mut() {
                        if ik == "ca_fingerprint" {
                            *iv = JVal::Str(fp.into());
                        }
                    }
                }
            }
            if let (Some(date), "issued") = (issued, k.as_str()) {
                *v = JVal::Str(date.into());
            }
            if let (Some(key), "transport_offer", JVal::Obj(t)) =
                (transport_key, k.as_str(), &mut *v)
            {
                for (tk, tv) in t.iter_mut() {
                    if tk == "public_key" {
                        *tv = JVal::Str(key.into());
                    }
                }
            }
        }
        let unsigned = JVal::Obj(top.clone());
        let hex = seed_hex(signer);
        let seed: [u8; 32] = (0..32)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect::<Vec<u8>>()
            .try_into()
            .unwrap();
        let sk = ed25519_dalek::SigningKey::from_bytes(&seed);
        let sig = ed25519_dalek::Signer::sign(&sk, canonical(&unsigned).as_bytes());
        top.push((
            "signature".into(),
            JVal::Str(base64::engine::general_purpose::STANDARD.encode(sig.to_bytes())),
        ));
        canonical(&JVal::Obj(top)).into_bytes()
    }

    pub(super) fn public_b64(party: &str) -> String {
        std::fs::read_to_string(vectors().join(format!("testkeys/{party}.public.b64")))
            .unwrap()
            .trim()
            .to_string()
    }

    pub(super) fn world() -> World {
        let d = tempfile::tempdir().unwrap();
        let w = d.path().display().to_string();
        let mut paths = Paths::new(&w);
        let der = b"fake-ca-der";
        let their_fp = sha256(der);
        std::fs::write(
            &paths.their_ca,
            format!(
                "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                base64::engine::general_purpose::STANDARD.encode(der)
            ),
        )
        .unwrap();
        std::fs::write(&paths.ours, resigned("xaa", &sha256(b"our-ca-der"))).unwrap();
        std::fs::write(&paths.counterparty, resigned("xab", &their_fp)).unwrap();
        std::fs::write(&paths.agreement, "{\"a\":1}").unwrap();
        let seed = d.path().join("seed");
        std::fs::write(&seed, seed_hex("xaa")).unwrap();
        paths.signing = Some(seed);
        World {
            _d: d,
            paths,
            their_key: public_b64("xab"),
            their_fp,
        }
    }

    pub(super) fn surface(values: Values, answers: &[&str]) -> Surface {
        Surface {
            values,
            ask: Some(Box::new(Scripted::new(answers))),
            ..Default::default()
        }
    }

    pub(super) fn code(step: &Step) -> String {
        match &step.verdict {
            Verdict::Fail(d) | Verdict::Stop(d) => d.split(':').next().unwrap_or("").to_string(),
            Verdict::Continue => "continue".into(),
        }
    }

    #[test]
    fn a_package_held_back_by_the_directory_is_placed_only_once_confirmed() {
        let w = world();
        let theirs = std::fs::read(&w.paths.counterparty).unwrap();
        std::fs::remove_file(&w.paths.counterparty).unwrap();
        std::fs::write(w.paths.work.join("theirs.pointer.json"), &theirs).unwrap();
        let digest = sha256(&theirs);
        let (cp, held) = (
            w.paths.counterparty.clone(),
            w.paths.work.join("theirs.pointer.json"),
        );
        let place = move || std::fs::copy(&held, &cp).is_ok();
        let mut st = State::new("xab");
        // No flag and no terminal: the stop names the digest; nothing placed.
        let mut s = surface(
            Values {
                partner_key: Some(w.their_key.clone()),
                ..Default::default()
            },
            &[],
        );
        let step = pointer(&w.paths, &mut s, &mut st, "r1", None, &place).unwrap();
        assert_eq!(code(&step), "GB-192");
        assert!(step.rows.iter().any(|r| r.detail.contains(&digest)));
        assert!(!w.paths.counterparty.exists());
        // Another digest fails.
        let mut s = surface(
            Values {
                pointer_package: Some("sha256:00".into()),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            code(&pointer(&w.paths, &mut s, &mut st, "r1", None, &place).unwrap()),
            "GB-191"
        );
        // At a terminal, only yes; then it is placed, journaled, and no longer held.
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &["y"],
        );
        assert_eq!(
            code(&pointer(&w.paths, &mut s, &mut st, "r1", None, &place).unwrap()),
            "GB-192"
        );
        let mut s = surface(
            Values {
                pointer_package: Some(digest.clone()),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            code(&pointer(&w.paths, &mut s, &mut st, "r1", None, &place).unwrap()),
            "continue"
        );
        assert!(st.confirmed("pointer-package", 5, &digest).is_some());
        assert!(
            pointer(&w.paths, &mut s, &mut st, "r1", None, &place).is_none(),
            "placed: nothing held now"
        );
    }

    #[test]
    fn a_rerun_that_places_another_package_is_undone_and_still_held() {
        let w = world();
        let theirs = std::fs::read(&w.paths.counterparty).unwrap();
        std::fs::remove_file(&w.paths.counterparty).unwrap();
        std::fs::remove_file(&w.paths.their_ca).unwrap();
        std::fs::write(w.paths.work.join("theirs.pointer.json"), &theirs).unwrap();
        let digest = sha256(&theirs);
        let (cp, ca) = (w.paths.counterparty.clone(), w.paths.their_ca.clone());
        // The pointer now names another package: the directory places that.
        let other = move || {
            std::fs::write(&cp, b"{\"other\":1}").is_ok() && std::fs::write(&ca, b"x").is_ok()
        };
        let mut st = State::new("xab");
        let mut s = surface(
            Values {
                pointer_package: Some(digest.clone()),
                ..Default::default()
            },
            &[],
        );
        let step = pointer(&w.paths, &mut s, &mut st, "r1", None, &other).unwrap();
        assert_eq!(code(&step), "GB-191");
        assert!(
            !w.paths.counterparty.exists() && !w.paths.their_ca.exists(),
            "what it placed is taken away"
        );
        assert!(st.confirmations.is_empty());
        // A package placed by an earlier run and never confirmed is still held.
        std::fs::write(&w.paths.counterparty, &theirs).unwrap();
        let mut s = surface(
            Values {
                partner_key: Some(w.their_key.clone()),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            code(&pointer(&w.paths, &mut s, &mut st, "r1", None, &|| true).unwrap()),
            "GB-192"
        );
        // A pointer file older than this run's directory step is not offered.
        std::fs::remove_file(&w.paths.counterparty).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        assert!(pointer(&w.paths, &mut s, &mut st, "r1", Some(later), &|| true).is_none());
    }

    /// A transport key other than the vector's: the partner rotated it (K4).
    pub(super) const ROTATED: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    /// The world after confirmation 1: their key in the keyring, and the
    /// keys journaled for the package on disk.
    pub(super) fn bound() -> (World, State) {
        let w = world();
        let mut st = State::new("xab");
        let mut s = surface(
            Values {
                partner_key: Some(w.their_key.clone()),
                partner_ca_fingerprint: vec![w.their_fp.clone()],
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            code(&exchange(&w.paths, &mut s, &mut st, "r1", &|| true)),
            "continue"
        );
        (w, st)
    }

    pub(super) fn previous_copies(w: &World) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(&w.paths.work)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("theirs.canonical.json.previous-")
            })
            .collect()
    }

    #[test]
    fn a_new_package_under_the_bound_key_is_placed_only_once_confirmed() {
        let (w, mut st) = bound();
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        let incoming = w.paths.work.join(INCOMING);
        std::fs::write(&incoming, &new).unwrap();
        let digest = sha256(&new);
        // No flag and no terminal: the stop names the digest and what changed; nothing placed.
        let mut s = surface(
            Values {
                partner_key: Some(w.their_key.clone()),
                ..Default::default()
            },
            &[],
        );
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-192");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains(&digest) && text.contains("transport_offer.public_key"),
            "{text}"
        );
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), old);
        // Another digest fails; a "y" is not a yes.
        let mut s = surface(
            Values {
                partner_package: Some("sha256:00".into()),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "GB-191");
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &["y"],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "GB-192");
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), old);
        assert!(st.confirmed("partner-package", 5, &digest).is_none());
        // At a terminal, the typed word: placed, the old one kept aside, journaled.
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &["yes"],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), new);
        assert!(!incoming.exists());
        let kept = previous_copies(&w);
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read(&kept[0]).unwrap(), old);
        let c = st
            .confirmed("partner-package", 5, &digest)
            .expect("journaled");
        assert_eq!(c.how, "terminal");
        assert_eq!(c.values["previous"], sha256(&old));
        assert!(
            incoming_step_opt(&w, &mut s, &mut st).is_none(),
            "placed: nothing to ask"
        );
    }

    #[test]
    fn the_flag_places_a_new_package_whose_digest_it_names() {
        let (w, mut st) = bound();
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
        let mut s = surface(
            Values {
                partner_package: Some(sha256(&new)),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), new);
        assert_eq!(
            st.confirmed("partner-package", 5, &sha256(&new))
                .unwrap()
                .how,
            "flag"
        );
    }

    #[test]
    fn a_package_not_signed_by_the_bound_key_is_refused_and_set_aside() {
        let (w, mut st) = bound();
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        // xab's package, signed by another party's key.
        let forged = package("xab", &w.their_fp, Some(ROTATED), "xaa");
        let incoming = w.paths.work.join(INCOMING);
        std::fs::write(&incoming, &forged).unwrap();
        let mut s = surface(
            Values {
                partner_package: Some(sha256(&forged)),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "GB-191");
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), old);
        assert!(
            !incoming.exists(),
            "set aside, so the next run does not ask again"
        );
        assert!(previous_copies(&w).is_empty());
    }

    #[test]
    fn the_package_already_on_disk_offered_again_is_not_a_question() {
        let (w, mut st) = bound();
        let incoming = w.paths.work.join(INCOMING);
        std::fs::copy(&w.paths.counterparty, &incoming).unwrap();
        let mut s = surface(Values::default(), &[]);
        assert!(incoming_step_opt(&w, &mut s, &mut st).is_none());
        assert!(!incoming.exists());
    }

    /// The code for a package older than the one held (the rule decided on
    /// ADR 1229): refused, never asked about.
    pub(super) const OLDER: &str = "GB-308";
    /// The vector packages are issued on 2026-09-05.
    pub(super) const EARLIER: &str = "2026-09-01";
    pub(super) const LATER: &str = "2026-09-20";

    pub(super) fn flag(digest: &str) -> Values {
        Values {
            partner_package: Some(digest.into()),
            ..Default::default()
        }
    }

    /// A replay of an older package would become a rollback approved by
    /// habit, so it is refused even with its own digest given, and set aside.
    #[test]
    fn an_older_package_is_refused_even_with_its_digest() {
        let (w, mut st) = bound();
        let held = std::fs::read(&w.paths.counterparty).unwrap();
        let older = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(EARLIER));
        let incoming = w.paths.work.join(INCOMING);
        std::fs::write(&incoming, &older).unwrap();
        let mut s = surface(flag(&sha256(&older)), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), OLDER);
        assert!(
            matches!(step.verdict, Verdict::Fail(_)),
            "a refusal, not a stop"
        );
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), held);
        assert!(!incoming.exists(), "set aside, so it is not offered again");
        assert!(st
            .confirmed("partner-package", 5, &sha256(&older))
            .is_none());
        // A typed yes changes nothing either.
        std::fs::write(&incoming, &older).unwrap();
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &["yes"],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), OLDER);
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), held);
    }

    #[test]
    fn a_newer_package_and_one_of_the_same_day_are_asked_about() {
        for issued in [LATER, "2026-09-05"] {
            let (w, mut st) = bound();
            let new = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(issued));
            std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
            let mut s = surface(
                Values {
                    partner_key: Some(w.their_key.clone()),
                    ..Default::default()
                },
                &[],
            );
            assert_eq!(
                code(&incoming_step(&w, &mut s, &mut st)),
                "GB-192",
                "{issued}"
            );
            let mut s = surface(flag(&sha256(&new)), &[]);
            assert_eq!(
                code(&incoming_step(&w, &mut s, &mut st)),
                "continue",
                "{issued}"
            );
            assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), new);
        }
    }

    /// Two packages of one day are not ordered: the stop shows both digests.
    #[test]
    fn a_package_of_the_same_day_shows_both_digests() {
        let (w, mut st) = bound();
        let held = std::fs::read(&w.paths.counterparty).unwrap();
        let new = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some("2026-09-05"));
        std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
        let mut s = surface(Values::default(), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-192");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains(&groups(&sha256(&new))) && text.contains(&groups(&sha256(&held))),
            "{text}"
        );
        // A later package shows only its own.
        let (w, mut st) = bound();
        let held = std::fs::read(&w.paths.counterparty).unwrap();
        let new = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(LATER));
        std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
        let step = incoming_step(&w, &mut s, &mut st);
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!text.contains(&groups(&sha256(&held))), "{text}");
    }

    #[test]
    fn a_package_copied_over_the_placed_one_by_hand_is_asked_about() {
        let (w, mut st) = bound();
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        std::fs::write(&w.paths.counterparty, &new).unwrap();
        let mut s = surface(
            Values {
                partner_key: Some(w.their_key.clone()),
                ..Default::default()
            },
            &[],
        );
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-192");
        assert!(step.rows.iter().any(|r| r.detail.contains(&sha256(&new))));
        let mut s = surface(
            Values {
                partner_package: Some(sha256(&new)),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        assert!(st.confirmed("partner-package", 5, &sha256(&new)).is_some());
        assert!(incoming_step_opt(&w, &mut s, &mut st).is_none());
    }

    /// An asker that copies another file over the package while the person is
    /// being asked, then says yes.
    struct SwapsThenYes {
        path: std::path::PathBuf,
        with: Vec<u8>,
    }

    impl prompt::Ask for SwapsThenYes {
        fn interactive(&self) -> bool {
            true
        }
        fn say(&mut self, _text: &str) {}
        fn ask(&mut self, _question: &str) -> Option<String> {
            std::fs::write(&self.path, &self.with).unwrap();
            Some("yes".into())
        }
    }

    /// Item 2: on the hand path, the bytes confirmed are the bytes placed, even
    /// when another package is copied over the file while the person is asked.
    #[test]
    fn on_the_hand_path_the_confirmed_bytes_are_placed() {
        let (w, mut st) = bound();
        let held = std::fs::read(&w.paths.counterparty).unwrap();
        let new = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(LATER));
        std::fs::write(&w.paths.counterparty, &new).unwrap();
        let mut s = Surface {
            values: Values {
                ask: true,
                ..Default::default()
            },
            ask: Some(Box::new(SwapsThenYes {
                path: w.paths.counterparty.clone(),
                with: held.clone(),
            })),
            ..Default::default()
        };
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        assert_eq!(
            std::fs::read(&w.paths.counterparty).unwrap(),
            new,
            "the package confirmed is the one on disk"
        );
        assert!(st.confirmed("partner-package", 5, &sha256(&new)).is_some());
    }

    /// A state as a build before ADR 1229 left it: the keys confirmed, the
    /// package they were given for not recorded.
    pub(super) fn bound_before_1229() -> (World, State) {
        let (w, mut st) = bound();
        for c in st.confirmations.iter_mut() {
            c.values.remove("partner_package");
            c.values.remove("partner_package_issued");
        }
        (w, st)
    }

    /// A migration records a package as confirmed without a person, so it prints
    /// the digest, in the groups read aloud, to compare with the partner at the
    /// next call.
    #[test]
    fn a_migration_prints_the_digest_to_compare_at_the_next_call() {
        let (w, mut st) = bound_before_1229();
        let held = std::fs::read(&w.paths.counterparty).unwrap();
        let step = migrate(&w.paths, &mut st, "r2").expect("a migration is recorded");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains(&groups(&sha256(&held))), "{text}");
        assert!(
            text.contains("compare it with the partner at the next call"),
            "{text}"
        );
    }

    /// Item 5: before any phase after 5, the package on disk must be the one
    /// the last confirmation names.
    #[test]
    fn compose_refuses_a_package_that_is_not_the_one_confirmed_naming_phase_5() {
        let (w, st) = bound();
        assert!(
            compose_guard(&w.paths, &st, 6).is_none(),
            "the confirmed package passes"
        );
        let other = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(LATER));
        std::fs::write(&w.paths.counterparty, &other).unwrap();
        let step = compose_guard(&w.paths, &st, 6).expect("refused");
        assert_eq!(code(&step), "GB-191");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("phase 5") && text.contains(&sha256(&other)),
            "{text}"
        );
        // Before their key is bound there is nothing to compare against.
        let w2 = world();
        assert!(compose_guard(&w2.paths, &State::new("xab"), 6).is_none());
    }

    /// Lab finding (window 6): after a new package is confirmed and placed,
    /// confirmation 1 is not asked again when the keys it confirmed are unchanged;
    /// it is when the new package carries another CA fingerprint, or the keyring
    /// binds another key.
    #[test]
    fn a_confirmed_new_package_with_unchanged_keys_does_not_ask_the_keys_again() {
        let (w, mut st) = bound();
        assert!(
            keys_unchanged(&w.paths, &st),
            "the keys confirmed for the package on disk"
        );
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
        let mut s = surface(flag(&sha256(&new)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        assert!(
            keys_unchanged(&w.paths, &st),
            "a transport rotation leaves the keys as confirmed"
        );
        // Another CA fingerprint in the package: the keys are asked again.
        let other_fp = format!("sha256:{}", "ab".repeat(32));
        std::fs::write(
            &w.paths.counterparty,
            package("xab", &other_fp, Some(ROTATED), "xab"),
        )
        .unwrap();
        assert!(!keys_unchanged(&w.paths, &st));
        // Another key in the keyring: asked again.
        std::fs::write(&w.paths.counterparty, &new).unwrap();
        let ring = std::fs::read_to_string(&w.paths.keyring).unwrap();
        std::fs::write(
            &w.paths.keyring,
            ring.replace(&w.their_key, "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB="),
        )
        .unwrap();
        assert!(!keys_unchanged(&w.paths, &st));
        // No keys confirmation at all (keys bound by hand): asked.
        let (w2, mut st2) = bound();
        st2.confirmations.retain(|c| c.kind != "keys");
        assert!(!keys_unchanged(&w2.paths, &st2));
    }

    /// backout 3: a package that came through the partner's single pointer is
    /// asked about saying so: it may be the package of another of their peerings.
    #[test]
    fn a_package_through_their_pointer_is_asked_about_saying_so() {
        let (w, mut st) = bound();
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
        std::fs::write(w.paths.work.join(INCOMING_POINTER), "").unwrap();
        let mut s = surface(Values::default(), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-192");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("pointer") && text.contains("another of"),
            "{text}"
        );
        // Confirmed and placed: the marker goes with the saved copy.
        let mut s = surface(flag(&sha256(&new)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        assert!(!w.paths.work.join(INCOMING_POINTER).exists());
    }

    // ---- ADR 1242 P4: a partner on package v2 that announces a next CA is
    // ---- confirmed with both fingerprints, each read aloud.

    /// `party`'s package as v2, announcing `next` as its next CA, signed by
    /// `party`'s test seed.
    fn package_v2_next(party: &str, fp: &str, next: &str) -> Vec<u8> {
        use goat_federation::json::{canonical, parse_document, JVal};
        let b = package(party, fp, None, party);
        let JVal::Obj(mut top) = parse_document(&b).unwrap().without_member("signature") else {
            panic!()
        };
        for (k, v) in top.iter_mut() {
            if k == "spec" {
                *v = JVal::Str("federation-package/v2".into());
            }
            if k == "identity" {
                if let JVal::Obj(id) = v {
                    id.push(("ca_fingerprint_next".into(), JVal::Str(next.into())));
                }
            }
        }
        let hex = seed_hex(party);
        let seed: [u8; 32] = (0..32)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect::<Vec<u8>>()
            .try_into()
            .unwrap();
        let sk = ed25519_dalek::SigningKey::from_bytes(&seed);
        let sig = ed25519_dalek::Signer::sign(&sk, canonical(&JVal::Obj(top.clone())).as_bytes());
        top.push((
            "signature".into(),
            JVal::Str(base64::engine::general_purpose::STANDARD.encode(sig.to_bytes())),
        ));
        canonical(&JVal::Obj(top)).into_bytes()
    }

    pub(super) fn pems_of(ders: &[&[u8]]) -> String {
        ders.iter()
            .map(|d| {
                format!(
                    "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                    base64::engine::general_purpose::STANDARD.encode(d)
                )
            })
            .collect()
    }

    /// The world with xab on v2 announcing a next CA; their CA file holds
    /// `ders`. Returns the world and the next CA's fingerprint.
    pub(super) fn world_v2_next(ders: &[&[u8]]) -> (World, String) {
        let w = world();
        let next = sha256(b"fake-next-ca-der");
        std::fs::write(
            &w.paths.counterparty,
            package_v2_next("xab", &w.their_fp, &next),
        )
        .unwrap();
        std::fs::write(&w.paths.their_ca, pems_of(ders)).unwrap();
        (w, next)
    }

    pub(super) fn with_fps(w: &World, fps: &[&str]) -> Surface {
        surface(
            Values {
                partner_key: Some(w.their_key.clone()),
                partner_ca_fingerprint: fps.iter().map(|f| f.to_string()).collect(),
                ..Default::default()
            },
            &[],
        )
    }

    #[test]
    fn a_partner_announcing_a_next_ca_is_confirmed_with_both_fingerprints_in_any_order() {
        for reversed in [false, true] {
            let (w, next) = world_v2_next(&[b"fake-ca-der", b"fake-next-ca-der"]);
            let mut st = State::new("xab");
            let fps: Vec<&str> = if reversed {
                vec![&next, &w.their_fp]
            } else {
                vec![&w.their_fp, &next]
            };
            let step = exchange(&w.paths, &mut with_fps(&w, &fps), &mut st, "r1", &|| true);
            assert_eq!(code(&step), "continue", "{:?}", step.rows);
            let c = st
                .confirmations
                .iter()
                .rev()
                .find(|c| c.kind == "keys")
                .unwrap();
            assert_eq!(
                c.values
                    .get("partner_ca_fingerprint_next")
                    .map(String::as_str),
                Some(next.as_str())
            );
            assert!(
                keys_unchanged(&w.paths, &st),
                "the set confirmed holds while nothing changes"
            );
        }
    }

    // --- a partner's changed CA set, placed by phase 5 (ADR 1242 decisions 4 and 5) ---

    /// The world with their CA file holding `on_disk` and the directory's
    /// held set `held` beside it; the package names `pkg_next` as their next
    /// CA (None: their package is v1 naming `pkg_current` alone). The CA
    /// rotation record goes in a folder outside the working folder.
    pub(super) fn world_replacing(
        on_disk: &[&[u8]],
        held: &[&[u8]],
        pkg_current: &[u8],
        pkg_next: Option<&[u8]>,
    ) -> (World, tempfile::TempDir) {
        let mut w = world();
        let cur = sha256(pkg_current);
        let pkg = match pkg_next {
            Some(n) => package_v2_next("xab", &cur, &sha256(n)),
            None => resigned("xab", &cur),
        };
        std::fs::write(&w.paths.counterparty, pkg).unwrap();
        w.their_fp = cur;
        std::fs::write(&w.paths.their_ca, pems_of(on_disk)).unwrap();
        std::fs::write(
            w.paths.their_ca.with_file_name("theirs-ca.pem.replacement"),
            pems_of(held),
        )
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        w.paths.ca_rotation = Some(state.path().join("xaa-ca/xab-ca-rotation.json"));
        (w, state)
    }

    pub(super) fn kept_aside(w: &World) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(&w.paths.work)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .is_some_and(|f| f.to_string_lossy().starts_with("theirs-ca.pem.replaced-"))
            })
            .collect()
    }

    #[test]
    fn a_grown_partner_set_confirmed_this_run_replaces_their_ca_file_kept_aside_and_recorded() {
        use std::os::unix::fs::PermissionsExt;
        let (w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        let next = sha256(b"fake-next-ca-der");
        let old = std::fs::read(&w.paths.their_ca).unwrap();
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp, &next]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_eq!(code(&step), "continue", "{:?}", step.rows);
        assert_eq!(
            std::fs::read_to_string(&w.paths.their_ca).unwrap(),
            pems_of(&[b"fake-ca-der", b"fake-next-ca-der"])
        );
        assert!(
            !w.paths
                .their_ca
                .with_file_name("theirs-ca.pem.replacement")
                .exists(),
            "the held set is placed, not copied"
        );
        let aside = kept_aside(&w);
        assert_eq!(aside.len(), 1, "the old file is kept aside once");
        assert_eq!(std::fs::read(&aside[0]).unwrap(), old);
        assert_eq!(
            std::fs::metadata(&aside[0]).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let r = crate::federate::ca_rotation::read(w.paths.ca_rotation.as_ref().unwrap())
            .unwrap()
            .expect("a record");
        let e = r
            .partner_replaced
            .last()
            .expect("the replacement is recorded");
        assert_eq!(e.from, vec![w.their_fp.clone()]);
        assert_eq!(e.to, vec![w.their_fp.clone(), next.clone()]);
        assert_eq!(e.kept_at, aside[0].display().to_string());
        assert!(
            st.confirmations.iter().any(|c| c.kind == "keys"),
            "phase 5 confirms as usual"
        );
    }

    /// The bytes placed are the ones phase 5 checked: a held file written
    /// again after the check is not what lands in their CA file.
    #[test]
    fn the_set_placed_is_the_set_checked_not_the_held_file_as_it_is_later() {
        let (w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        let held = w.paths.their_ca.with_file_name("theirs-ca.pem.replacement");
        let checked = pems_of(&[b"fake-ca-der", b"fake-next-ca-der"]);
        std::fs::write(&held, pems_of(&[b"fake-ca-der", b"another-ca-der"])).unwrap();
        let from = vec![w.their_fp.clone()];
        let to = vec![w.their_fp.clone(), sha256(b"fake-next-ca-der")];
        replace_their_ca(
            &w.paths,
            &from,
            &to,
            checked.as_bytes(),
            &held,
            &sha256(b"our-ca-der"),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&w.paths.their_ca).unwrap(), checked);
        assert!(
            !held.exists(),
            "the held file is removed once the set is placed"
        );
    }

    /// Their CA file is written from the certificates the check read, in
    /// standard form.
    #[test]
    fn their_ca_file_is_written_from_the_certificates_the_check_read() {
        let (w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        let held = w.paths.their_ca.with_file_name("theirs-ca.pem.replacement");
        let standard = pems_of(&[b"fake-ca-der", b"fake-next-ca-der"]);
        let given = format!("\r\n{}", standard.replace('\n', "\r\n"));
        std::fs::write(&held, &given).unwrap();
        let from = vec![w.their_fp.clone()];
        let to = vec![w.their_fp.clone(), sha256(b"fake-next-ca-der")];
        replace_their_ca(
            &w.paths,
            &from,
            &to,
            given.as_bytes(),
            &held,
            &sha256(b"our-ca-der"),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&w.paths.their_ca).unwrap(),
            standard
        );
    }

    /// Their CA file is replaced in one rename: a replacement that fails
    /// leaves the old file where it was, whole.
    #[test]
    fn a_replacement_that_fails_leaves_their_ca_file_in_place() {
        let (w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        let before = std::fs::read(&w.paths.their_ca).unwrap();
        let held = w.paths.their_ca.with_file_name("theirs-ca.pem.replacement");
        // Nothing can be written where the new file is staged.
        let staged = w.paths.their_ca.with_file_name("theirs-ca.pem.placing");
        std::fs::create_dir(&staged).unwrap();
        std::fs::write(staged.join("x"), b"x").unwrap();
        std::fs::remove_file(&held).unwrap();
        let checked = pems_of(&[b"fake-ca-der", b"fake-next-ca-der"]);
        let from = vec![w.their_fp.clone()];
        let to = vec![w.their_fp.clone(), sha256(b"fake-next-ca-der")];
        let e = replace_their_ca(
            &w.paths,
            &from,
            &to,
            checked.as_bytes(),
            &held,
            &sha256(b"our-ca-der"),
        )
        .unwrap_err();
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-319"),
            "{e:#}"
        );
        assert_eq!(
            std::fs::read(&w.paths.their_ca).unwrap(),
            before,
            "their CA file is where it was, whole"
        );
    }

    /// With no place for the CA rotation record, nothing is written anywhere,
    /// least of all relative to the current directory.
    #[test]
    fn a_replacement_with_no_place_for_the_record_writes_nothing() {
        let (mut w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        w.paths.ca_rotation = None;
        let before = std::fs::read(&w.paths.their_ca).unwrap();
        let held = w.paths.their_ca.with_file_name("theirs-ca.pem.replacement");
        let checked = pems_of(&[b"fake-ca-der", b"fake-next-ca-der"]);
        let from = vec![w.their_fp.clone()];
        let to = vec![w.their_fp.clone(), sha256(b"fake-next-ca-der")];
        let e = replace_their_ca(
            &w.paths,
            &from,
            &to,
            checked.as_bytes(),
            &held,
            &sha256(b"our-ca-der"),
        )
        .unwrap_err();
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-319"),
            "{e:#}"
        );
        assert_eq!(std::fs::read(&w.paths.their_ca).unwrap(), before);
        assert!(kept_aside(&w).is_empty());
        assert!(
            !std::path::Path::new("-ca").exists(),
            "nothing written relative to the current directory"
        );
    }

    /// Any other combination is GB-319 and nothing moves.
    pub(super) fn assert_nothing_moved(w: &World, before: &[u8], step: &Step) {
        assert_eq!(code(step), "GB-319", "{:?}", step.rows);
        assert_eq!(
            std::fs::read(&w.paths.their_ca).unwrap(),
            before,
            "their CA file is unchanged"
        );
        assert!(
            w.paths
                .their_ca
                .with_file_name("theirs-ca.pem.replacement")
                .exists(),
            "the held set stays held"
        );
        assert!(kept_aside(w).is_empty(), "nothing is kept aside");
    }

    #[test]
    fn a_changed_partner_set_naming_a_distrusted_ca_moves_nothing() {
        let (w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        let next = sha256(b"fake-next-ca-der");
        let mut r = crate::federate::ca_rotation::Record::new("retired", &sha256(b"our-ca-der"));
        r.distrust_partner(&next, "2026-11-15T00:00:00Z");
        crate::federate::ca_rotation::write(w.paths.ca_rotation.as_ref().unwrap(), &r).unwrap();
        let before = std::fs::read(&w.paths.their_ca).unwrap();
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp, &next]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_nothing_moved(&w, &before, &step);
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains(&next), "names the distrusted CA: {text}");
    }

    #[test]
    fn a_changed_partner_set_with_no_place_for_the_record_moves_nothing() {
        let (mut w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        w.paths.ca_rotation = None;
        let next = sha256(b"fake-next-ca-der");
        let before = std::fs::read(&w.paths.their_ca).unwrap();
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp, &next]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_nothing_moved(&w, &before, &step);
    }

    #[test]
    fn a_held_set_other_than_the_packages_moves_nothing() {
        let (w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"another-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        let next = sha256(b"fake-next-ca-der");
        let before = std::fs::read(&w.paths.their_ca).unwrap();
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp, &next]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_nothing_moved(&w, &before, &step);
    }

    #[test]
    fn a_record_inside_the_working_folder_moves_nothing() {
        let (mut w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        w.paths.ca_rotation = Some(w.paths.work.join("pki/xab-ca-rotation.json"));
        let next = sha256(b"fake-next-ca-der");
        let before = std::fs::read(&w.paths.their_ca).unwrap();
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp, &next]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_nothing_moved(&w, &before, &step);
    }

    /// A v1 partner has one CA: a second fingerprint given is refused, and its
    /// one fingerprint is confirmed.
    #[test]
    fn a_v1_partner_is_confirmed_with_its_one_fingerprint_only() {
        let w = world();
        let mut st = State::new("xab");
        let other = sha256(b"fake-next-ca-der");
        assert_eq!(
            code(&exchange(
                &w.paths,
                &mut with_fps(&w, &[&w.their_fp, &other]),
                &mut st,
                "r1",
                &|| true
            )),
            "GB-191"
        );
        let mut st = State::new("xab");
        assert_eq!(
            code(&exchange(
                &w.paths,
                &mut with_fps(&w, &[&w.their_fp]),
                &mut st,
                "r1",
                &|| true
            )),
            "continue"
        );
    }

    /// The set confirmed is what compose checks: with the next CA's certificate
    /// gone from their CA file, the keys no longer hold.
    #[test]
    fn keys_unchanged_holds_only_while_their_ca_file_carries_the_confirmed_set() {
        let (w, next) = world_v2_next(&[b"fake-ca-der", b"fake-next-ca-der"]);
        let mut st = State::new("xab");
        assert_eq!(
            code(&exchange(
                &w.paths,
                &mut with_fps(&w, &[&w.their_fp, &next]),
                &mut st,
                "r1",
                &|| true
            )),
            "continue"
        );
        std::fs::write(&w.paths.their_ca, pems_of(&[b"fake-ca-der"])).unwrap();
        assert!(!keys_unchanged(&w.paths, &st));
    }

    /// The fast path that skips confirmation 1 vouches for what the normal
    /// path checks: a block that is not a certificate, or a CA the record now
    /// names as distrusted, ends it.
    #[test]
    fn keys_unchanged_fails_on_a_block_that_is_not_a_certificate_or_a_distrusted_ca() {
        let mut w = world();
        let state = tempfile::tempdir().unwrap();
        let rec = state.path().join("xaa-ca/xab-ca-rotation.json");
        w.paths.ca_rotation = Some(rec.clone());
        let mut st = State::new("xab");
        assert_eq!(
            code(&exchange(
                &w.paths,
                &mut with_fps(&w, &[&w.their_fp]),
                &mut st,
                "r1",
                &|| true
            )),
            "continue"
        );
        assert!(keys_unchanged(&w.paths, &st));
        let good = std::fs::read(&w.paths.their_ca).unwrap();
        let mut junk = good.clone();
        junk.extend_from_slice(JUNK_BLOCK.as_bytes());
        std::fs::write(&w.paths.their_ca, &junk).unwrap();
        assert!(
            !keys_unchanged(&w.paths, &st),
            "a block that is not a certificate"
        );
        std::fs::write(&w.paths.their_ca, &good).unwrap();
        let mut r = crate::federate::ca_rotation::Record::new("retired", &sha256(b"our-ca-der"));
        r.distrust_partner(&w.their_fp, "2026-11-15T00:00:00Z");
        crate::federate::ca_rotation::write(&rec, &r).unwrap();
        assert!(!keys_unchanged(&w.paths, &st), "a CA the record distrusts");
    }

    /// backout 3: with a keys confirmation journaled, a package compose cannot read
    /// for its keys (not JSON, or a sovereign id that is not a plain id) fails closed.
    #[test]
    fn compose_fails_closed_on_a_package_it_cannot_read_for_its_keys() {
        for garbage in [
            &b"not json"[..],
            &br#"{"sovereign_id":"xab
xac=x"}"#[..],
        ] {
            let (w, mut st) = bound();
            std::fs::write(&w.paths.counterparty, garbage).unwrap();
            st.confirm(
                "r",
                5,
                "partner-package",
                "flag",
                &sha256(garbage),
                BTreeMap::new(),
            );
            let step = compose_guard(&w.paths, &st, 6).expect("fails closed");
            assert_eq!(code(&step), "GB-191");
        }
    }

    pub(super) fn incoming_step_opt(w: &World, s: &mut Surface, st: &mut State) -> Option<Step> {
        incoming(&w.paths, s, st, "r2")
    }

    pub(super) fn incoming_step(w: &World, s: &mut Surface, st: &mut State) -> Step {
        incoming_step_opt(w, s, st).expect("a new package is offered")
    }

    pub(super) const JUNK_BLOCK: &str =
        "-----BEGIN CERTIFICATE-----\n!!!not base64!!!\n-----END CERTIFICATE-----\n";

    /// A CA this peering distrusted is never trusted again: phase 5 refuses a
    /// package naming it on every path, not only when it replaces a set.
    #[test]
    fn a_package_naming_a_distrusted_ca_is_refused_even_with_the_set_unchanged() {
        let mut w = world();
        let state = tempfile::tempdir().unwrap();
        let rec = state.path().join("xaa-ca/xab-ca-rotation.json");
        w.paths.ca_rotation = Some(rec.clone());
        let mut r = crate::federate::ca_rotation::Record::new("retired", &sha256(b"our-ca-der"));
        r.distrust_partner(&w.their_fp, "2026-11-15T00:00:00Z");
        crate::federate::ca_rotation::write(&rec, &r).unwrap();
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_eq!(code(&step), "GB-319", "{:?}", step.rows);
        assert!(st.confirmations.is_empty(), "nothing is confirmed");
    }

    #[test]
    fn the_agreement_digest_is_compared_by_flag_or_at_a_terminal() {
        let w = world();
        let digest = sha256(b"{\"a\":1}");
        let mut st = State::new("xab");
        let mut s = surface(
            Values {
                agreement_digest: Some(groups(&digest).split(": ").nth(1).unwrap().into()),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            code(&agreement(&w.paths, &mut s, &mut st, "r1")),
            "continue"
        );
        assert!(st.confirmed("agreement", 6, &digest).is_some());
        let mut s = surface(
            Values {
                agreement_digest: Some("sha256:00".into()),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(code(&agreement(&w.paths, &mut s, &mut st, "r1")), "GB-191");
        // The same agreement, its digest confirmed before: not asked again (ADR 1229:
        // a transport rotation leaves the agreement as it was).
        let mut s = surface(
            Values {
                partner_key: Some("k".into()),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            code(&agreement(&w.paths, &mut s, &mut st, "r1")),
            "continue"
        );
        // Another agreement: asked.
        std::fs::write(&w.paths.agreement, b"{\"a\":2}").unwrap();
        assert_eq!(code(&agreement(&w.paths, &mut s, &mut st, "r1")), "GB-192");
        std::fs::write(&w.paths.agreement, b"{\"a\":1}").unwrap();
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &["yes"],
        );
        assert_eq!(
            code(&agreement(&w.paths, &mut s, &mut st, "r1")),
            "continue"
        );
    }

    // ADR 1289 decisions 2 and 3: a package from the partner under a new
    // signing key, saved by the directory step at theirs.rekey.json with the
    // key beside it, is placed only when a person gives both the new key and
    // the package's digest read aloud on the call.

    /// The seed of the partner's new signing key in these tests (a fixed,
    /// worthless test value).
    pub(super) const NEW_SEED: [u8; 32] = [0x2a; 32];
    /// Another seed, for a key that is not the one the package is signed by.
    pub(super) const OTHER_SEED: [u8; 32] = [0x2b; 32];
    pub(super) const REKEY_FILE: &str = "theirs.rekey.json";
    pub(super) const REKEY_KEY_FILE: &str = "theirs.rekey.json.key";
    pub(super) const REBOUND_KIND: &str = "partner-key-rebound";

    pub(super) fn key_of(seed: &[u8; 32]) -> String {
        let sk = ed25519_dalek::SigningKey::from_bytes(seed);
        base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().as_bytes())
    }

    /// `party`'s package with a rotated transport key and `issued` when given,
    /// signed with `seed`.
    pub(super) fn signed_with(
        seed: &[u8; 32],
        party: &str,
        fp: &str,
        issued: Option<&str>,
    ) -> Vec<u8> {
        use goat_federation::json::{canonical, parse_document, JVal};
        let bytes = package_issued(party, fp, Some(ROTATED), party, issued);
        let JVal::Obj(mut top) = parse_document(&bytes).unwrap().without_member("signature") else {
            panic!()
        };
        let sk = ed25519_dalek::SigningKey::from_bytes(seed);
        let sig = ed25519_dalek::Signer::sign(&sk, canonical(&JVal::Obj(top.clone())).as_bytes());
        top.push((
            "signature".into(),
            JVal::Str(base64::engine::general_purpose::STANDARD.encode(sig.to_bytes())),
        ));
        canonical(&JVal::Obj(top)).into_bytes()
    }

    /// The world after confirmation 1, with `package` saved where the directory
    /// step saves a package under a new key, and `key` beside it.
    pub(super) fn rekey_saved(package: &[u8], key: &str) -> (World, State) {
        let (w, st) = bound();
        std::fs::write(w.paths.work.join(REKEY_FILE), package).unwrap();
        std::fs::write(w.paths.work.join(REKEY_KEY_FILE), format!("{key}\n")).unwrap();
        (w, st)
    }

    /// The usual case: xab's package under the new key, issued later than the
    /// one held, and its digest.
    pub(super) fn rekey_waiting() -> (World, State, Vec<u8>, String) {
        let probe = world();
        let new = signed_with(&NEW_SEED, "xab", &probe.their_fp, Some(LATER));
        let (w, st) = rekey_saved(&new, &key_of(&NEW_SEED));
        let d = sha256(&new);
        (w, st, new, d)
    }

    pub(super) fn rebind_values(key: Option<String>, digest: Option<String>) -> Values {
        Values {
            partner_key: key,
            partner_package: digest,
            ..Default::default()
        }
    }

    pub(super) fn said(step: &Step) -> String {
        let mut t: Vec<String> = step
            .rows
            .iter()
            .map(|r| format!("{} {}", r.detail, r.fix.clone().unwrap_or_default()))
            .collect();
        if let Verdict::Fail(d) | Verdict::Stop(d) = &step.verdict {
            t.push(d.clone());
        }
        t.join("\n")
    }

    /// Nothing placed, the keyring as it was, nothing journaled as a re-binding.
    pub(super) fn assert_nothing_rebound(w: &World, st: &State, old: &[u8], why: &str) {
        assert_eq!(
            std::fs::read(&w.paths.counterparty).unwrap(),
            old,
            "{why}: placed"
        );
        assert_eq!(
            keyring_key(&w.paths.keyring, "xab").as_deref(),
            Some(w.their_key.as_str()),
            "{why}: the keyring changed"
        );
        assert!(
            previous_copies(w).is_empty(),
            "{why}: a copy was kept aside"
        );
        assert!(
            !st.confirmations.iter().any(|c| c.kind == REBOUND_KIND),
            "{why}: journaled"
        );
    }

    #[test]
    fn after_a_re_binding_every_check_requires_the_new_key() {
        let (w, mut st, _new, d) = rekey_waiting();
        let mut s = surface(rebind_values(Some(key_of(&NEW_SEED)), Some(d)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        // Compose's check holds for the package placed under the new key, and the
        // keys confirmed before are unchanged apart from it.
        assert!(
            compose_guard(&w.paths, &st, 6).is_none(),
            "compose refused the re-bound package"
        );
        assert!(keys_unchanged(&w.paths, &st));
        // A package under the old key is now refused, even with its digest.
        let under_old =
            package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some("2026-09-25"));
        std::fs::write(w.paths.work.join(INCOMING), &under_old).unwrap();
        let mut s = surface(flag(&sha256(&under_old)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "GB-191");
        // A later package under the new key is ADR 1229's question, under the new key.
        let later = signed_with(&NEW_SEED, "xab", &w.their_fp, Some("2026-09-26"));
        std::fs::write(w.paths.work.join(INCOMING), &later).unwrap();
        let mut s = surface(flag(&sha256(&later)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        assert!(compose_guard(&w.paths, &st, 6).is_none());
        // The old key put back in the keyring by hand: compose refuses.
        write_keyring(&w.paths.keyring, &[("xab", &w.their_key)]).unwrap();
        let step = compose_guard(&w.paths, &st, 6).expect("refused under the old key");
        assert_eq!(code(&step), "GB-191");
    }

    #[test]
    fn a_new_signing_key_typed_at_a_terminal_and_a_yes_bind_it() {
        let (w, mut st, new, _d) = rekey_waiting();
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &[&key_of(&NEW_SEED), "yes"],
        );
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "continue", "{}", said(&step));
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), new);
        assert_eq!(
            keyring_key(&w.paths.keyring, "xab"),
            Some(key_of(&NEW_SEED))
        );
        let c = st
            .confirmations
            .iter()
            .find(|c| c.kind == REBOUND_KIND)
            .unwrap();
        assert_eq!(c.how, "terminal");
        assert_eq!(c.values["new_key_how"], "terminal");
        assert_eq!(c.values["digest_how"], "terminal");
    }

    #[test]
    fn with_no_rekey_file_a_new_package_is_asked_about_as_before() {
        let (w, mut st) = bound();
        assert!(incoming_waiting(&w.paths, &st).is_none());
        let mut s = surface(rebind_values(Some(w.their_key.clone()), None), &[]);
        assert!(incoming_step_opt(&w, &mut s, &mut st).is_none());
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
        let text = incoming_waiting(&w.paths, &st).unwrap();
        assert!(!text.contains("--partner-key"), "{text}");
        let mut s = surface(flag(&sha256(&new)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        assert_eq!(
            keyring_key(&w.paths.keyring, "xab"),
            Some(w.their_key.clone())
        );
        assert!(!st.confirmations.iter().any(|c| c.kind == REBOUND_KIND));
    }
}
