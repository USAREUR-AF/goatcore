//! The CA rotation record of one peering (ADR 1242 decision 5, key-rotation design §4): a
//! library, not yet called by any stage.
//!
//! It lives beside our CA state, `<deploy.state_dir>/<site>-ca/<partner>-ca-rotation.json`,
//! one place and one rule for CA custody records, with the leaf key record. An
//! override path (FED_CA_ROTATION_RECORD) that resolves inside the peering's
//! working folder, links followed, is refused (GB-319): the working folder is
//! cleaned and rebuilt by the phases, and the record must outlive it.
//!
//! The record is read only as a regular file that is not a link, and written
//! whole, under a lock, to a temporary file in its folder that is then renamed
//! over it (mode 0600, folder 0700). It is written BEFORE anything a stage
//! places or mints, so a killed stage is finished from it, never decided again.
//! A missing record is refused for the stages that need one (GB-319); only the
//! stages that start a rotation create it.

#[cfg(test)]
mod tests {
    use super::*;

    fn code(e: &anyhow::Error) -> &str {
        e.downcast_ref::<goat_errors::Coded>()
            .map(|c| c.code.as_str())
            .unwrap_or_default()
    }

    const FP_A: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const FP_B: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn the_record_lives_beside_the_ca_state() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("state");
        let work = d.path().join("work/xab");
        let p = record_path(&state, "zagros", "xab", None, &work).unwrap();
        assert_eq!(p, state.join("zagros-ca/xab-ca-rotation.json"));
    }

    #[test]
    fn an_override_inside_the_working_folder_is_refused_links_followed() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("state");
        let work = d.path().join("work/xab");
        std::fs::create_dir_all(work.join("pki")).unwrap();
        for inside in [work.join("r.json"), work.join("pki/r.json")] {
            let e = record_path(&state, "zagros", "xab", Some(&inside), &work).unwrap_err();
            assert_eq!(code(&e), "GB-319", "{e}");
            assert!(e.to_string().contains("inside the working folder"), "{e}");
        }
        // A folder outside that is a link into the working folder counts as inside.
        let link = d.path().join("elsewhere");
        std::os::unix::fs::symlink(work.join("pki"), &link).unwrap();
        let e = record_path(&state, "zagros", "xab", Some(&link.join("r.json")), &work).unwrap_err();
        assert_eq!(code(&e), "GB-319", "{e}");
        let ok = d.path().join("custody/xab.json");
        assert_eq!(record_path(&state, "zagros", "xab", Some(&ok), &work).unwrap(), ok);
    }

    #[test]
    fn a_missing_record_is_refused_except_by_a_stage_that_creates_one() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("zagros-ca/xab-ca-rotation.json");
        assert!(read(&p).unwrap().is_none());
        for stage in ["switch", "retire"] {
            let e = require(&p, stage).unwrap_err();
            assert_eq!(code(&e), "GB-319", "{e}");
            assert!(e.to_string().contains("announce, gap or distrust"), "{stage}: {e}");
        }
        for stage in ["announce", "gap", "distrust"] {
            assert!(require(&p, stage).unwrap().is_none(), "{stage} creates the record");
        }
    }

    #[test]
    fn a_record_is_written_whole_for_the_owner_only_and_read_back() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("zagros-ca/xab-ca-rotation.json");
        let mut r = Record::new("announced", FP_A);
        r.next = Some(FP_B.into());
        r.retired.push("sha256:cc".into());
        write(&p, &r).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode = |q: &std::path::Path| std::fs::metadata(q).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&p), 0o600);
        assert_eq!(mode(p.parent().unwrap()), 0o700);
        let back = read(&p).unwrap().unwrap();
        assert_eq!(back, r);
        assert!(back.is_retired("sha256:cc") && !back.is_retired(FP_A));
        let left: Vec<_> = std::fs::read_dir(p.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(left, ["xab-ca-rotation.json"], "no temporary file is left");
        // A second write replaces it whole.
        r.stage = "switched".into();
        write(&p, &r).unwrap();
        assert_eq!(read(&p).unwrap().unwrap().stage, "switched");
    }

    #[test]
    fn a_record_that_is_a_link_or_not_a_record_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("zagros-ca");
        std::fs::create_dir_all(&dir).unwrap();
        let real = d.path().join("real.json");
        write(&real, &Record::new("announced", FP_A)).unwrap();
        let p = dir.join("xab-ca-rotation.json");
        std::os::unix::fs::symlink(&real, &p).unwrap();
        let e = read(&p).unwrap_err();
        assert_eq!(code(&e), "GB-319", "{e}");
        assert!(e.to_string().contains("link"), "{e}");
        let e = write(&p, &Record::new("announced", FP_A)).unwrap_err();
        assert_eq!(code(&e), "GB-319", "{e}");
        std::fs::remove_file(&p).unwrap();
        std::fs::write(&p, "{not json").unwrap();
        assert_eq!(code(&read(&p).unwrap_err()), "GB-319");
    }

    #[test]
    fn partner_side_entries_are_kept() {
        let mut r = Record::new("distrusted", FP_A);
        r.distrust_partner(FP_B, "2026-11-15T18:00:00Z");
        r.replaced_partner_set(&[FP_A.into()], &[FP_A.into(), FP_B.into()], "/w/theirs-ca.pem.replaced-x", "2026-11-15T18:01:00Z");
        assert!(r.is_partner_retired(FP_B) && !r.is_partner_retired(FP_A));
        assert_eq!(r.partner_replaced.len(), 1);
        assert_eq!(r.partner_replaced[0].from, [FP_A.to_string()]);
        assert_eq!(r.partner_replaced[0].kept_at, "/w/theirs-ca.pem.replaced-x");
    }
}
