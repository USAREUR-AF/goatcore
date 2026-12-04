//! `goatbuilder federate rotate <partner> ca [<stage>]`: the stages of our
//! CA's rotation (ADR 1242; docs/design/federation-key-rotation.md §4).

#[cfg(test)]
mod tests {
    use super::*;
    use crate::federate::ca_rotation::Record;

    fn code(e: &anyhow::Error) -> &str {
        e.downcast_ref::<goat_errors::Coded>()
            .map(|c| c.code.as_str())
            .unwrap_or_default()
    }

    /// A certificate, PEM: a CA unless `leaf`, valid for `days` from now.
    fn cert(cn: &str, leaf: bool, days: i64) -> String {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
        p.distinguished_name.push(rcgen::DnType::CommonName, cn);
        if !leaf {
            p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        }
        let now = time::OffsetDateTime::now_utc();
        p.not_before = now - time::Duration::days(1);
        p.not_after = now + time::Duration::days(days);
        p.self_signed(&key).unwrap().pem()
    }

    fn fp(pem: &str) -> String {
        crate::federate::confirm::pem_fingerprints(pem.as_bytes())[0].clone()
    }

    const OURS: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

    fn facts(v2: bool, record: Option<Record>) -> Facts {
        Facts {
            partner: "xab".into(),
            v2,
            record,
            current: OURS.into(),
            next_ca: None,
            compromised: false,
            agreement_our_next: None,
            phase_14_since_stage: false,
            leaves: None,
            min_valid_seconds: 86_400,
        }
    }

    fn record(stage: &str, next: Option<&str>) -> Record {
        let mut r = Record::new(stage, OURS);
        r.next = next.map(String::from);
        r
    }

    // --- the stage word (GB-282) ----------------------------------------------------

    #[test]
    fn no_stage_word_is_the_status_and_each_stage_word_is_known() {
        assert_eq!(stage_of("xab", None).unwrap(), None);
        for (w, s) in [
            ("announce", Stage::Announce),
            ("switch", Stage::Switch),
            ("retire", Stage::Retire),
            ("gap", Stage::Gap),
            ("distrust", Stage::Distrust),
        ] {
            assert_eq!(stage_of("xab", Some(w)).unwrap(), Some(s));
        }
    }

    /// An unknown word is GB-282, in the text its catalog entry matches.
    #[test]
    fn an_unknown_stage_word_is_gb_282_naming_every_stage() {
        let e = stage_of("xab", Some("annouce")).unwrap_err();
        assert_eq!(code(&e), "GB-282");
        let m = e.to_string();
        assert!(m.contains("`rotate xab ca annouce` names no stage of the CA rotation"), "{m}");
        for w in STAGES {
            assert!(m.contains(w), "{m} names {w}");
        }
        assert!(m.contains("nothing ran"), "{m}");
    }

    // --- the status, no stage word ------------------------------------------------

    #[test]
    fn the_status_names_the_next_stage() {
        let s = status(&facts(true, None));
        assert!(s.contains("no rotation of our CA is under way") && s.contains("announce"), "{s}");
        let s = status(&facts(false, None));
        assert!(s.contains("gap") && s.contains("package v1"), "{s}");
        let next = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
        let s = status(&facts(true, Some(record("announced", Some(next)))));
        assert!(s.contains("announced") && s.contains(next) && s.contains("switch"), "{s}");
        let s = status(&facts(true, Some(record("switched", Some(next)))));
        assert!(s.contains("switched") && s.contains("retire"), "{s}");
    }

    // --- announce (GB-318, GB-319) ------------------------------------------------

    #[test]
    fn announce_on_a_v1_peering_is_refused_naming_gap() {
        let next = cert("next", false, 400);
        let mut f = facts(false, None);
        f.next_ca = Some(next.into_bytes());
        let e = check(Stage::Announce, &f).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("rotate xab ca gap"), "{e}");
    }

    #[test]
    fn announce_takes_a_good_next_ca_and_names_its_fingerprint() {
        let next = cert("next", false, 400);
        for r in [None, Some(record("retired", None))] {
            let mut f = facts(true, r);
            f.next_ca = Some(next.clone().into_bytes());
            assert_eq!(check(Stage::Announce, &f).unwrap(), Some(fp(&next)));
        }
    }

    #[test]
    fn announce_while_a_rotation_is_under_way_or_compromised_is_refused() {
        let next = cert("next", false, 400);
        let mut f = facts(true, Some(record("announced", Some("sha256:22"))));
        f.next_ca = Some(next.clone().into_bytes());
        let e = check(Stage::Announce, &f).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("under way"), "{e}");
        let mut r = record("retired", None);
        r.compromised = true;
        let mut f = facts(true, Some(r));
        f.next_ca = Some(next.into_bytes());
        let e = check(Stage::Announce, &f).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("compromised"), "{e}");
    }

    #[test]
    fn announce_refuses_a_next_ca_that_is_not_one_ca_certificate() {
        let a = cert("a", false, 400);
        let b = cert("b", false, 400);
        let cases: Vec<(Option<String>, &str)> = vec![
            (None, "--next-ca"),
            (Some(format!("{a}{b}")), "exactly one certificate"),
            (Some(format!("{a}-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n")), "private key"),
            (Some(cert("leaf", true, 400)), "not a CA"),
            (Some(cert("short", false, 0)), "valid for"),
            (Some("not a certificate".into()), "exactly one certificate"),
        ];
        for (pem, want) in cases {
            let mut f = facts(true, None);
            f.next_ca = pem.map(String::into_bytes);
            let e = check(Stage::Announce, &f).unwrap_err();
            assert_eq!(code(&e), "GB-318", "{want}: {e}");
            assert!(e.to_string().contains(want), "{want}: {e}");
        }
    }

    #[test]
    fn announce_refuses_our_current_ca_or_a_retired_one() {
        let next = cert("next", false, 400);
        let mut f = facts(true, None);
        f.current = fp(&next);
        f.next_ca = Some(next.clone().into_bytes());
        let e = check(Stage::Announce, &f).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("our current CA"), "{e}");
        let mut r = record("retired", None);
        r.retired.push(fp(&next));
        let mut f = facts(true, Some(r));
        f.next_ca = Some(next.into_bytes());
        let e = check(Stage::Announce, &f).unwrap_err();
        assert_eq!(code(&e), "GB-319");
        assert!(e.to_string().contains("retired"), "{e}");
    }

    // --- switch -------------------------------------------------------------------

    #[test]
    fn switch_needs_the_record_the_agreement_and_announces_phase_14() {
        let next = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
        let e = check(Stage::Switch, &facts(true, None)).unwrap_err();
        assert_eq!(code(&e), "GB-319");
        let e = check(Stage::Switch, &facts(true, Some(record("retired", None)))).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("announce"), "{e}");
        let mut f = facts(true, Some(record("announced", Some(next))));
        f.agreement_our_next = Some("sha256:3333333333333333333333333333333333333333333333333333333333333333".into());
        f.phase_14_since_stage = true;
        let e = check(Stage::Switch, &f).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("agreement"), "{e}");
        f.agreement_our_next = Some(next.into());
        f.phase_14_since_stage = false;
        let e = check(Stage::Switch, &f).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("phase 14"), "{e}");
        f.phase_14_since_stage = true;
        assert_eq!(check(Stage::Switch, &f).unwrap(), Some(next.to_string()));
    }

    // --- retire -------------------------------------------------------------------

    #[test]
    fn retire_needs_every_leaf_read_back_under_the_next_ca() {
        let next = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
        let e = check(Stage::Retire, &facts(true, Some(record("announced", Some(next))))).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("switch"), "{e}");
        let mut f = facts(true, Some(record("switched", Some(next))));
        let e = check(Stage::Retire, &f).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("read back"), "{e}");
        f.leaves = Some(vec![
            ("edge outward".into(), next.into()),
            ("core republisher".into(), OURS.into()),
        ]);
        let e = check(Stage::Retire, &f).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("core republisher"), "{e}");
        f.leaves = Some(vec![("edge outward".into(), next.into()), ("core republisher".into(), next.into())]);
        assert_eq!(check(Stage::Retire, &f).unwrap(), Some(next.to_string()));
    }

    // --- gap ----------------------------------------------------------------------

    #[test]
    fn gap_is_for_a_v1_peering_or_a_compromised_ca() {
        let next = cert("next", false, 400);
        let mut f = facts(true, None);
        f.next_ca = Some(next.clone().into_bytes());
        let e = check(Stage::Gap, &f).unwrap_err();
        assert_eq!(code(&e), "GB-318");
        assert!(e.to_string().contains("announce"), "{e}");
        let mut f = facts(false, None);
        f.next_ca = Some(next.clone().into_bytes());
        assert_eq!(check(Stage::Gap, &f).unwrap(), Some(fp(&next)));
        // Compromised: even during a planned rotation.
        let mut f = facts(true, Some(record("announced", Some("sha256:22"))));
        f.next_ca = Some(next.clone().into_bytes());
        f.compromised = true;
        assert_eq!(check(Stage::Gap, &f).unwrap(), Some(fp(&next)));
        // A planned gap on v1 during another rotation is refused.
        let mut f = facts(false, Some(record("gap", Some("sha256:22"))));
        f.next_ca = Some(next.into_bytes());
        assert_eq!(code(&check(Stage::Gap, &f).unwrap_err()), "GB-318");
    }
}
