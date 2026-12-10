//! PEM certificates and verifying keys: fingerprints, strict parsing and the keyring.

use super::*;

pub fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// `sha256:<hex>` over DER, for every certificate in a PEM file.
pub fn pem_fingerprints(pem: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(pem);
    let mut out = Vec::new();
    let mut body: Option<String> = None;
    for line in text.lines() {
        let l = line.trim();
        if l == "-----BEGIN CERTIFICATE-----" {
            body = Some(String::new());
        } else if l == "-----END CERTIFICATE-----" {
            if let Some(b) = body.take() {
                if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(b.as_bytes()) {
                    out.push(sha256(&der));
                }
            }
        } else if let Some(b) = body.as_mut() {
            b.push_str(l);
        }
    }
    out
}

/// What every refusal of a CA file's form says.
pub const STANDARD_FORM: &str = "a CA file holds only CERTIFICATE blocks in the standard form";

/// The DER of every certificate in a CA file read for trust. The file holds
/// only CERTIFICATE blocks in the standard form, with blank lines between them
/// (CRLF line ends are accepted); anything else in it is refused, and so is a
/// block that does not decode or is not closed: a file read for trust is the
/// set its blocks are, or it is not used.
pub fn pem_ders_strict(pem: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let text = String::from_utf8_lossy(pem);
    let mut out = Vec::new();
    let mut body: Option<String> = None;
    for (n, raw) in text.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        match body.as_mut() {
            None if line.trim().is_empty() => {}
            None if line == BEGIN => body = Some(String::new()),
            None if line == END => {
                return Err(format!("line {} closes a certificate block never opened; {STANDARD_FORM}", n + 1))
            }
            None => return Err(format!("line {} is not part of a CERTIFICATE block; {STANDARD_FORM}", n + 1)),
            Some(_) if line == BEGIN => {
                return Err(format!("a certificate block opened before line {} is not closed; {STANDARD_FORM}", n + 1))
            }
            Some(b) if line == END => {
                let der = base64::engine::general_purpose::STANDARD
                    .decode(b.as_bytes())
                    .map_err(|_| format!("the certificate block ending at line {} does not decode; {STANDARD_FORM}", n + 1))?;
                if der.is_empty() {
                    return Err(format!("the certificate block ending at line {} is empty; {STANDARD_FORM}", n + 1));
                }
                out.push(der);
                body = None;
            }
            Some(b) if !line.is_empty() && line.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=')) => {
                b.push_str(line)
            }
            Some(_) => {
                return Err(format!("line {} inside a certificate block is not base64, so the block does not decode; {STANDARD_FORM}", n + 1))
            }
        }
    }
    if body.is_some() {
        return Err(format!(
            "the last certificate block is not closed; {STANDARD_FORM}"
        ));
    }
    Ok(out)
}

/// `sha256:<hex>` over DER for every certificate in a CA file read for trust
/// (`pem_ders_strict`).
pub fn pem_fingerprints_strict(pem: &[u8]) -> Result<Vec<String>, String> {
    Ok(pem_ders_strict(pem)?.iter().map(|d| sha256(d)).collect())
}

/// The certificates a CA file holds, as `pem_ders_strict` read them, written
/// again in standard form (64-column base64, LF line ends), in the file's order:
/// the edge's CA files are written from the certificates the check read, in
/// standard form.
pub fn pem_reencoded(pem: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = String::new();
    for der in pem_ders_strict(pem)? {
        let b = base64::engine::general_purpose::STANDARD.encode(der);
        out.push_str("-----BEGIN CERTIFICATE-----\n");
        for chunk in b.as_bytes().chunks(64) {
            out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
            out.push('\n');
        }
        out.push_str("-----END CERTIFICATE-----\n");
    }
    Ok(out.into_bytes())
}

/// Our verifying key, base64, from the Ed25519 seed that signs our package
/// (FED_SIGNING_KEY: 64 hex characters or 32 bytes base64, as the directory
/// step reads it).
pub fn our_verifying_key(seed_path: &str) -> Result<String, String> {
    if seed_path.is_empty() {
        return Err("FED_SIGNING_KEY is not set".into());
    }
    let text = std::fs::read_to_string(seed_path).map_err(|e| format!("{seed_path}: {e}"))?;
    let t = text.trim();
    let not_seed =
        || format!("{seed_path}: not an Ed25519 seed (64 hex characters or 32 bytes base64)");
    let seed: Vec<u8> = if t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        (0..32)
            .map(|i| u8::from_str_radix(&t[2 * i..2 * i + 2], 16).unwrap_or(0))
            .collect()
    } else {
        base64::engine::general_purpose::STANDARD
            .decode(t)
            .map_err(|_| not_seed())?
    };
    let seed: [u8; 32] = seed.try_into().map_err(|_| not_seed())?;
    let sk = ed25519_dalek::SigningKey::from_bytes(&seed);
    Ok(base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().as_bytes()))
}

pub(super) fn squeeze(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// A verifying key is 32 bytes, base64 (44 characters).
pub fn is_verifying_key(k: &str) -> bool {
    base64::engine::general_purpose::STANDARD
        .decode(squeeze(k).as_bytes())
        .map(|b| b.len() == 32)
        .unwrap_or(false)
}

/// The keyring with `id=key` set for each pair, other lines kept as they were.
pub fn write_keyring(path: &Path, pairs: &[(&str, &str)]) -> std::io::Result<()> {
    let old = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut lines: Vec<String> = old
        .lines()
        .filter(|l| {
            let c = squeeze(l);
            !pairs.iter().any(|(id, _)| c.starts_with(&format!("{id}=")))
        })
        .map(String::from)
        .collect();
    for (id, key) in pairs {
        lines.push(format!("{id}={}", squeeze(key)));
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, lines.join("\n") + "\n")?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn an_unreadable_keyring_is_not_replaced() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("keys.txt");
        std::fs::create_dir_all(&p).unwrap();
        assert!(write_keyring(&p, &[("xaa", "k")]).is_err());
    }

    #[test]
    fn the_keys_confirmation_records_the_package_it_was_given_for() {
        let (w, st) = bound();
        let theirs = std::fs::read(&w.paths.counterparty).unwrap();
        let c = st.confirmations.iter().find(|c| c.kind == "keys").unwrap();
        assert_eq!(c.values["partner_package"], sha256(&theirs));
    }

    #[test]
    fn a_replayed_older_package_is_refused_after_a_newer_one_was_taken() {
        let (w, mut st) = bound();
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        let new = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(LATER));
        std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
        let mut s = surface(flag(&sha256(&new)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        // The package it replaced, still signed by the same key, offered again.
        std::fs::write(w.paths.work.join(INCOMING), &old).unwrap();
        let mut s = surface(flag(&sha256(&old)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), OLDER);
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), new);
    }

    #[test]
    fn an_older_package_copied_over_the_placed_one_by_hand_is_refused() {
        let (w, mut st) = bound();
        let older = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(EARLIER));
        std::fs::write(&w.paths.counterparty, &older).unwrap();
        let mut s = surface(flag(&sha256(&older)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), OLDER);
        assert!(st
            .confirmed("partner-package", 5, &sha256(&older))
            .is_none());
    }

    /// Item 4(a): an offered package whose issued date is missing or cannot be
    /// read, while the held one's is known, is refused, never asked about.
    #[test]
    fn an_offered_package_without_a_readable_date_is_refused_when_the_held_date_is_known() {
        for bad in ["2026-13-45", "yesterday"] {
            let (w, mut st) = bound();
            let held = std::fs::read(&w.paths.counterparty).unwrap();
            let offered = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(bad));
            std::fs::write(w.paths.work.join(INCOMING), &offered).unwrap();
            let mut s = surface(flag(&sha256(&offered)), &[]);
            let step = incoming_step(&w, &mut s, &mut st);
            // The parser refuses an issued that is not a date: that refusal
            // (GB-191, naming the package as not well formed) comes first.
            let text: String = step
                .rows
                .iter()
                .map(|r| r.detail.clone())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                code(&step) == OLDER
                    || (code(&step) == "GB-191" && text.contains("not a well-formed package")),
                "{bad}: {text}"
            );
            assert!(matches!(step.verdict, Verdict::Fail(_)), "{bad}");
            assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), held, "{bad}");
        }
    }

    /// backout 1: an offered `issued` far in the future would lock the peering
    /// (every honest later package would read as older). One more than seven days
    /// past our UTC date is refused as not well formed; nothing is placed.
    #[test]
    fn an_offered_package_issued_far_in_the_future_is_refused() {
        let (w, mut st) = bound();
        let held = std::fs::read(&w.paths.counterparty).unwrap();
        let future = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some("2099-01-01"));
        std::fs::write(w.paths.work.join(INCOMING), &future).unwrap();
        let mut s = surface(flag(&sha256(&future)), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-191");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("2099-01-01") && text.contains("days"),
            "{text}"
        );
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), held);
        // Within the seven days: asked as usual.
        let (w, mut st) = bound();
        let soon = (chrono::Utc::now().date_naive() + chrono::Duration::days(3))
            .format("%Y-%m-%d")
            .to_string();
        let near = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(&soon));
        std::fs::write(w.paths.work.join(INCOMING), &near).unwrap();
        let mut s = surface(flag(&sha256(&near)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
    }

    /// A package of another party, `xac`, signed by `xac`'s own key, with its
    /// verifying key returned for the keyring.
    fn another_partys_package(w: &World, issued: Option<&str>) -> (Vec<u8>, String) {
        use goat_federation::json::{canonical, parse_document, JVal};
        let b = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", issued);
        let JVal::Obj(mut top) = parse_document(&b).unwrap().without_member("signature") else {
            panic!()
        };
        for (k, v) in top.iter_mut() {
            if k == "sovereign_id" {
                *v = JVal::Str("xac".into());
            }
        }
        let sk = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let sig = ed25519_dalek::Signer::sign(&sk, canonical(&JVal::Obj(top.clone())).as_bytes());
        top.push((
            "signature".into(),
            JVal::Str(base64::engine::general_purpose::STANDARD.encode(sig.to_bytes())),
        ));
        let key = base64::engine::general_purpose::STANDARD.encode(sk.verifying_key().to_bytes());
        (canonical(&JVal::Obj(top)).into_bytes(), key)
    }

    fn with_xac_in_the_keyring(w: &World, key: &str) {
        let ring = std::fs::read_to_string(&w.paths.keyring).unwrap();
        std::fs::write(
            &w.paths.keyring,
            format!(
                "{}xac={key}\n",
                if ring.ends_with('\n') {
                    ring.clone()
                } else {
                    format!("{ring}\n")
                }
            ),
        )
        .unwrap();
    }

    /// Phase 5 checks the package names the peering's partner, on the hand path:
    /// a package of another party whose key is in the keyring, copied over the
    /// placed one, is refused, and nothing is confirmed.
    #[test]
    fn a_package_naming_another_party_is_refused_on_the_hand_path() {
        let (w, mut st) = bound();
        let (c, key) = another_partys_package(&w, None);
        with_xac_in_the_keyring(&w, &key);
        std::fs::write(&w.paths.counterparty, &c).unwrap();
        let before = serde_json::to_string(&st).unwrap();
        let mut s = surface(flag(&sha256(&c)), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-191");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("'xac'") && text.contains("'xab'"), "{text}");
        assert_eq!(
            serde_json::to_string(&st).unwrap(),
            before,
            "nothing journaled"
        );
        assert_eq!(
            std::fs::read(&w.paths.counterparty).unwrap(),
            c,
            "the placed file is left as it was"
        );
    }

    /// The same on the directory path: a package of another party offered as
    /// the partner's new one is refused, and the held package stays in place.
    #[test]
    fn a_package_naming_another_party_is_refused_on_the_directory_path() {
        let (w, mut st) = bound();
        let held = std::fs::read(&w.paths.counterparty).unwrap();
        let (c, key) = another_partys_package(&w, Some(LATER));
        with_xac_in_the_keyring(&w, &key);
        std::fs::write(w.paths.work.join(INCOMING), &c).unwrap();
        let before = serde_json::to_string(&st).unwrap();
        let mut s = surface(flag(&sha256(&c)), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-191");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("'xac'") && text.contains("this peering's partner"),
            "{text}"
        );
        assert_eq!(
            serde_json::to_string(&st).unwrap(),
            before,
            "nothing journaled"
        );
        assert_eq!(
            std::fs::read(&w.paths.counterparty).unwrap(),
            held,
            "the held package is unchanged"
        );
        assert!(
            !w.paths.work.join(INCOMING).exists(),
            "the offered package is set aside"
        );
    }

    /// backout 2: with no package held (it was lost) and a new one offered, the
    /// step names the missing package and phase 5, not a writable working folder.
    #[test]
    fn a_missing_held_package_is_named_not_reported_as_a_folder_problem() {
        let (w, mut st) = bound();
        std::fs::remove_file(&w.paths.counterparty).unwrap();
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
        let mut s = surface(flag(&sha256(&new)), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(matches!(step.verdict, Verdict::Fail(_)), "{text}");
        assert!(
            text.contains("no package held at") && text.contains("phase 5"),
            "{text}"
        );
        assert!(!text.contains("writable"), "{text}");
    }

    #[test]
    fn a_package_that_does_not_verify_under_the_given_key_is_refused() {
        // Signed by one new key, saved with another beside it; the person gives
        // the one beside it.
        let probe = world();
        let new = signed_with(&NEW_SEED, "xab", &probe.their_fp, Some(LATER));
        let (w, mut st) = rekey_saved(&new, &key_of(&OTHER_SEED));
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        let mut s = surface(
            rebind_values(Some(key_of(&OTHER_SEED)), Some(sha256(&new))),
            &[],
        );
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-191", "{}", said(&step));
        assert!(said(&step).contains("not signed by"), "{}", said(&step));
        assert_nothing_rebound(&w, &st, &old, "not signed by the key given");
        assert!(
            !w.paths.work.join(REKEY_FILE).exists(),
            "set aside, so it is not asked about again"
        );
    }

    #[test]
    fn a_new_key_package_for_another_party_or_older_than_the_one_held_is_refused() {
        let probe = world();
        let other_party = signed_with(&NEW_SEED, "xaa", &probe.their_fp, Some(LATER));
        let (w, mut st) = rekey_saved(&other_party, &key_of(&NEW_SEED));
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        let mut s = surface(
            rebind_values(Some(key_of(&NEW_SEED)), Some(sha256(&other_party))),
            &[],
        );
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-191", "{}", said(&step));
        assert_nothing_rebound(&w, &st, &old, "another party's package");

        let older = signed_with(&NEW_SEED, "xab", &probe.their_fp, Some(EARLIER));
        let (w, mut st) = rekey_saved(&older, &key_of(&NEW_SEED));
        let mut s = surface(
            rebind_values(Some(key_of(&NEW_SEED)), Some(sha256(&older))),
            &[],
        );
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), OLDER, "{}", said(&step));
        assert_nothing_rebound(&w, &st, &old, "an older package");
    }
}
