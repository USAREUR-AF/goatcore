//! Phase 5's exchange: the values read aloud, and replacing the partner's CA.

use super::*;

/// The values a person gives for confirmation 1, by flag or at a terminal.
#[derive(Default)]
pub struct Values {
    /// `--confirm`: ask at a terminal for what no flag gives.
    pub ask: bool,
    pub partner_key: Option<String>,
    /// `--partner-ca-fingerprint`, once per CA fingerprint the partner's
    /// package names: its current CA and, on package v2 during a planned
    /// rotation, its announced next CA (ADR 1242). Order does not matter.
    pub partner_ca_fingerprint: Vec<String>,
    pub agreement_digest: Option<String>,
    /// `--place-pointer-package <digest>`: place the package their single
    /// pointer named, the one with this digest (see `pointer`).
    pub pointer_package: Option<String>,
    /// `--accept-partner-package <digest>`: take the partner's new package,
    /// signed by the key already bound, the one with this digest (see
    /// `incoming`; ADR 1229).
    pub partner_package: Option<String>,
}

impl Values {
    /// Whether confirmation 1 was asked for at all.
    pub fn active(&self) -> bool {
        self.ask
            || self.partner_key.is_some()
            || !self.partner_ca_fingerprint.is_empty()
            || self.agreement_digest.is_some()
            || self.pointer_package.is_some()
            || self.partner_package.is_some()
    }
}

/// A sovereign id as it may appear in the keyring: plain characters only, so
/// a value from a partner's package can never write a second keyring line.
pub(super) fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Whether `package` is signed by `key` (base64): the check compose makes,
/// made here so a misheard key stops at phase 5 instead of at compose.
pub(super) fn signed_by(package: &[u8], key: &str) -> Result<bool, String> {
    let pkg = goat_federation::package::parse_package(package).map_err(|f| format!("{f:?}"))?;
    let raw = base64::engine::general_purpose::STANDARD
        .decode(squeeze(key).as_bytes())
        .map_err(|e| e.to_string())?;
    let raw: [u8; 32] = raw.try_into().map_err(|_| "not 32 bytes".to_string())?;
    let vk = ed25519_dalek::VerifyingKey::from_bytes(&raw).map_err(|e| e.to_string())?;
    let sig = ed25519_dalek::Signature::from_bytes(&pkg.signature_bytes);
    Ok(ed25519_dalek::Verifier::verify(&vk, pkg.signing_input().as_bytes(), &sig).is_ok())
}

/// The CA rotation record a partner-side replacement is recorded in: its
/// place (FED_CA_ROTATION_RECORD, outside the working folder) and the record
/// there, if any. A message without its code when it cannot be used.
fn replacement_record(
    paths: &Paths,
) -> std::result::Result<Option<(PathBuf, crate::federate::ca_rotation::Record)>, String> {
    let strip = |e: anyhow::Error| format!("{e:#}").trim_start_matches("GB-319: ").to_string();
    let Some(p) = paths.ca_rotation.as_ref() else {
        return Err("no place is set for the peering's CA rotation record (FED_CA_ROTATION_RECORD), where a replaced CA set is recorded".into());
    };
    let p = crate::federate::ca_rotation::record_path(Path::new(""), "", "", Some(p), &paths.work)
        .map_err(strip)?;
    match crate::federate::ca_rotation::read(&p).map_err(strip)? {
        Some(r) => Ok(Some((p, r))),
        None => Ok(None),
    }
}

/// The first CA of `set` the peering's CA rotation record names as
/// distrusted (a CA this peering distrusted is never trusted again), read by
/// phase 5 on its normal path and its fast path (`keys_unchanged`) and by
/// admission. No place for the record, or no record there: none. A message without its code when the record cannot be read.
pub(in crate::federate) fn distrusted_in(
    paths: &Paths,
    set: &[String],
) -> std::result::Result<Option<String>, String> {
    if paths.ca_rotation.is_none() {
        return Ok(None);
    }
    Ok(replacement_record(paths)?
        .and_then(|(_, r)| set.iter().find(|f| r.is_partner_retired(f)).cloned()))
}

/// Replace their CA file with the set phase 5 checked (`set`, the held
/// file's bytes as read for the check): the record first (a run killed after
/// it names what it was doing), then a copy of the old file kept aside
/// (0600), then the checked bytes written beside their CA file, synced, and
/// renamed over it in one step, so their CA file is always one whole set.
/// The held file is removed last. Returns where the old file is kept.
pub(super) fn replace_their_ca(
    paths: &Paths,
    from: &[String],
    to: &[String],
    set: &[u8],
    held: &Path,
    our_fp: &str,
) -> anyhow::Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let Some(place) = paths.ca_rotation.as_deref() else {
        return Err(goat_errors::coded(
            "GB-319",
            format!("no place is set for the peering's CA rotation record (FED_CA_ROTATION_RECORD); {} was left as it is", paths.their_ca.display()),
        )
        .into());
    };
    let p =
        crate::federate::ca_rotation::record_path(Path::new(""), "", "", Some(place), &paths.work)?;
    // A peering with no rotation of ours under way gets a record that says so.
    let mut r = crate::federate::ca_rotation::read(&p)?
        .unwrap_or_else(|| crate::federate::ca_rotation::Record::new("retired", our_fp));
    let at = crate::federate::state::now();
    let stamp: String = at.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let mut kept = paths
        .their_ca
        .with_file_name(format!("theirs-ca.pem.replaced-{stamp}"));
    let mut n = 1;
    while kept.exists() {
        n += 1;
        kept = paths
            .their_ca
            .with_file_name(format!("theirs-ca.pem.replaced-{stamp}-{n}"));
    }
    r.replaced_partner_set(from, to, &kept.display().to_string(), &at);
    crate::federate::ca_rotation::write(&p, &r)?;
    let moved = |what: &str, e: std::io::Error| {
        anyhow::Error::from(goat_errors::coded(
            "GB-319",
            format!("the CA rotation record {} names this replacement, but {what} failed ({e}); {} is as it was", p.display(), paths.their_ca.display()),
        ))
    };
    let set = &pem_reencoded(set).map_err(|e| {
        anyhow::Error::from(goat_errors::coded(
            "GB-319",
            format!(
                "the confirmed set cannot be read again ({e}); {} is as it was",
                paths.their_ca.display()
            ),
        ))
    })?;
    let mode = std::fs::metadata(&paths.their_ca)
        .map(|m| m.permissions().mode() & 0o777)
        .map_err(|e| moved("reading their CA file", e))?;
    std::fs::copy(&paths.their_ca, &kept)
        .map_err(|e| moved("keeping a copy of the old file", e))?;
    std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| moved("making the kept copy 0600", e))?;
    let staged = paths.their_ca.with_file_name("theirs-ca.pem.placing");
    if let Err(e) = std::fs::remove_file(&staged) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(moved("clearing the staging file", e));
        }
    }
    // Each step's io error reaches `moved`, which codes it GB-319.
    let write = || {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
            .and_then(|mut f| {
                f.set_permissions(std::fs::Permissions::from_mode(mode))
                    .and_then(|()| f.write_all(set))
                    .and_then(|()| f.sync_all())
            })
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&staged);
        return Err(moved("staging the checked set", e));
    }
    if let Err(e) = std::fs::rename(&staged, &paths.their_ca) {
        let _ = std::fs::remove_file(&staged);
        return Err(moved("placing the checked set", e));
    }
    // The rename lasts only once the folder holding it is synced.
    sync_dir(&paths.their_ca).map_err(|e| moved("syncing the folder of their CA file", e))?;
    // The set is placed; a held file left behind is the same set and is not read again.
    let _ = std::fs::remove_file(held);
    Ok(kept)
}

/// Phase 5, after the directory step: bind the partner's key and CA
/// fingerprint, write the keyring.
pub fn exchange(
    paths: &Paths,
    s: &mut Surface,
    st: &mut State,
    run: &str,
    rerun_directory: &dyn Fn() -> bool,
) -> Step {
    let interactive = s.values.ask && s.asker().interactive();
    let Ok(ours_bytes) = std::fs::read(&paths.ours) else {
        return fail(
            "GB-191",
            format!("our half is not at {}", paths.ours.display()),
            "run phase 3 again: goatbuilder federate <partner> --from 3",
        );
    };
    let ours: serde_json::Value = serde_json::from_slice(&ours_bytes).unwrap_or_default();
    let (Some(us), Some(our_fp)) = (
        field(&ours, &["sovereign_id"]),
        field(&ours, &["identity", "ca_fingerprint"]),
    ) else {
        return fail(
            "GB-191",
            format!(
                "{} has no sovereign_id or identity.ca_fingerprint",
                paths.ours.display()
            ),
            "run phase 3 again: goatbuilder federate <partner> --from 3",
        );
    };
    let seed = paths
        .signing
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let our_key = match our_verifying_key(&seed) {
        Ok(k) => k,
        Err(e) => {
            return fail(
                "GB-193",
                format!("our verifying key cannot be read: {e}"),
                "set FED_SIGNING_KEY to the Ed25519 seed that signed our package",
            )
        }
    };
    if !matches!(signed_by(&ours_bytes, &our_key), Ok(true)) {
        return fail(
            "GB-193",
            format!("FED_SIGNING_KEY is not the seed that signed our half ({}): the key we would read aloud does not verify it", paths.ours.display()),
            "set FED_SIGNING_KEY to the seed phase 3 signed with, or run phase 3 again with this one",
        );
    }
    let Ok(theirs_bytes) = std::fs::read(&paths.counterparty) else {
        return stop(
            format!("their half is not at {} yet", paths.counterparty.display()),
            "run phase 5 again after they publish theirs (the same command)",
        );
    };
    let theirs: serde_json::Value = serde_json::from_slice(&theirs_bytes).unwrap_or_default();
    let (Some(them), Some(their_fp)) = (
        field(&theirs, &["sovereign_id"]),
        field(&theirs, &["identity", "ca_fingerprint"]),
    ) else {
        return fail(
            "GB-191",
            format!(
                "{} has no sovereign_id or identity.ca_fingerprint",
                paths.counterparty.display()
            ),
            "ask the partner to publish their package again",
        );
    };
    if !plain_id(&them) || !plain_id(&us) || them == us {
        return fail("GB-191", format!("the sovereign ids in the two halves ('{us}', '{them}') must be two different plain ids"), "check both halves are the right packages");
    }
    if let Some(want) = crate::federate::runenv::var("FED_COUNTERPARTY_ID")
        .ok()
        .filter(|v| !v.is_empty())
    {
        if want != them {
            return fail("GB-191", format!("their half is from '{them}', and this peering's counterparty is '{want}' (FED_COUNTERPARTY_ID)"), "ask which package is theirs; do not carry on with another party's");
        }
    }
    // Their CA: in place, or saved by the directory as `.unconfirmed` until
    // their key is bound (per-counterparty mode); either way it must carry
    // their package's fingerprint.
    let unconfirmed_ca = paths.their_ca.with_file_name(format!(
        "{}.unconfirmed",
        paths
            .their_ca
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default()
    ));
    let (ca_file, ca_unconfirmed) = if paths.their_ca.exists() {
        (paths.their_ca.clone(), false)
    } else {
        (unconfirmed_ca.clone(), true)
    };
    // Their CA set: the current CA, and on package v2 the next CA they announce
    // (ADR 1242). Each is a certificate in their CA file and each is read aloud.
    let their_next = next_ca(&theirs);
    let their_set: Vec<String> = std::iter::once(their_fp.clone())
        .chain(their_next.clone())
        .collect();
    // Their set changed (ADR 1242 decisions 4 and 5): the directory step
    // held the set it fetched beside their CA file, because it never replaces
    // the file. Phase 5 places it only when this run's values confirm the
    // package's set, keeping the old file aside and recording the replacement
    // in the CA rotation record; any other combination is GB-319.
    let held_path = paths.their_ca.with_file_name("theirs-ca.pem.replacement");
    let same_set = |pem: &[u8]| {
        let Ok(mut got) = pem_fingerprints_strict(pem) else {
            return false;
        };
        let mut want = their_set.clone();
        got.sort();
        want.sort();
        got == want
    };
    match distrusted_in(paths, &their_set) {
        Ok(None) => {}
        Ok(Some(f)) => {
            return fail(
                "GB-319",
                format!("their package names {f}, a CA this peering distrusted; it is never trusted again, and nothing was confirmed"),
                "ask the partner for a set without it, read it aloud, and run phase 5 again",
            )
        }
        Err(e) => return fail("GB-319", format!("{e}; nothing was confirmed"), "make the CA rotation record readable (FED_CA_ROTATION_RECORD), then run phase 5 again"),
    }
    let mut replacing: Option<(Vec<String>, Vec<u8>)> = None;
    match std::fs::read(&ca_file) {
        Ok(pem) if !ca_unconfirmed && !same_set(&pem) && held_path.exists() => {
            let held = std::fs::read(&held_path).unwrap_or_default();
            if !same_set(&held) {
                return fail(
                    "GB-319",
                    format!("{} holds {}, not the CA set their package names ({}); nothing was moved", held_path.display(), pem_fingerprints(&held).join(", "), their_set.join(", ")),
                    "run phase 5 again with the values read aloud; the directory step holds the set their package names",
                );
            }
            // The directory step held the package's set because this run's
            // flags named it; at a terminal it was given the set last
            // confirmed, so a typed yes alone does not place a changed set.
            if s.values.partner_ca_fingerprint.is_empty() {
                return fail(
                    "GB-319",
                    format!("their package names another CA set ({}) than {} holds ({}); it is placed only with this run's --partner-ca-fingerprint for each CA, and nothing was moved", their_set.join(", "), paths.their_ca.display(), pem_fingerprints(&pem).join(", ")),
                    "read their CA fingerprints aloud with them, then: goatbuilder federate <partner> --from 5 --partner-key <key> with --partner-ca-fingerprint <fp> once for each CA their package names",
                );
            }
            let record = match replacement_record(paths) {
                Ok(r) => r,
                Err(e) => return fail("GB-319", format!("{e}; {} was left as it is, and nothing was moved", paths.their_ca.display()), "set FED_CA_ROTATION_RECORD outside the working folder (goatbuilder federate derives it beside the CA state), then run phase 5 again"),
            };
            if let Some(f) = record
                .as_ref()
                .and_then(|(_, r)| their_set.iter().find(|f| r.is_partner_retired(f)))
            {
                return fail(
                    "GB-319",
                    format!("their package names {f}, a CA this peering distrusted; it is never trusted again, and nothing was moved"),
                    "ask the partner for a set without it, read it aloud, and run phase 5 again",
                );
            }
            replacing = Some((pem_fingerprints(&pem), held));
        }
        Ok(pem) if same_set(&pem) => {}
        Ok(pem) => {
            let got = match pem_fingerprints_strict(&pem) {
                Ok(g) => g,
                Err(e) => return fail(
                    "GB-191",
                    format!("{} is not a file of certificates: {e}", ca_file.display()),
                    "do not use it; ask the partner which CAs their package names and place each certificate there",
                ),
            };
            let missing: Vec<String> = their_set
                .iter()
                .filter(|f| !got.contains(f))
                .map(|f| {
                    if Some(f) == their_next.as_ref() {
                        format!("{f} (the next CA it announces)")
                    } else {
                        f.clone()
                    }
                })
                .collect();
            let why = if !missing.is_empty() {
                format!(
                    "no certificate in {} has their package's CA fingerprint {}",
                    ca_file.display(),
                    missing.join(" or ")
                )
            } else {
                // A certificate the package does not name, or one held twice.
                let mut extra: Vec<String> = Vec::new();
                for (i, f) in got.iter().enumerate() {
                    if (!their_set.contains(f) || got[..i].contains(f)) && !extra.contains(f) {
                        extra.push(f.clone());
                    }
                }
                format!(
                    "{} holds {}, beyond the CA set their package names ({})",
                    ca_file.display(),
                    extra.join(", "),
                    their_set.join(", ")
                )
            };
            return fail(
                "GB-191",
                why,
                "do not use it; ask the partner which CAs their package names and place exactly those certificates there",
            );
        }
        Err(_) => {
            return stop(
                format!(
                    "their CA certificate is not at {} yet",
                    paths.their_ca.display()
                ),
                "run phase 5 again once it is there",
            )
        }
    }

    let mut rows = Vec::new();
    if interactive {
        s.asker().say(&format!(
            "\nPhase 5: read the keys aloud\n  On one call with {them}, read yours and listen to theirs. Each side reads\n  the other's back. A key that arrives inside their package proves nothing.\n\n  Yours ({us}):\n    verifying key:   {}\n    CA fingerprint:  {}\n{}  Theirs ({them}), from their package and the CA certificate that arrived:\n    CA fingerprint:  {}\n{}",
            groups(&our_key),
            groups(&our_fp),
            next_ca(&ours).map(|n| format!("    next CA:         {}\n", groups(&n))).unwrap_or_default(),
            groups(&their_fp),
            their_next.as_ref().map(|n| format!("    next CA:         {}\n", groups(n))).unwrap_or_default()
        ));
    } else {
        rows.push(ok(
            "read-aloud",
            format!(
                "read these to {them}: our verifying key {our_key}, our CA fingerprint {our_fp}{}",
                next_ca(&ours)
                    .map(|n| format!(", our next CA {n}"))
                    .unwrap_or_default()
            ),
        ));
    }

    // Their CA fingerprint: a flag's value must be theirs; at a terminal the
    // person says it is the one they heard.
    let given = &s.values.partner_ca_fingerprint;
    let fp_how = match given.is_empty() {
        false => {
            let mismatch = if replacing.is_some() {
                "GB-319"
            } else {
                "GB-191"
            };
            if let Some(v) = given
                .iter()
                .find(|v| !their_set.iter().any(|f| prompt::same_value(v, f)))
            {
                return fail(
                    mismatch,
                    format!("--partner-ca-fingerprint {v} is not one of their package's CA fingerprints ({})", their_set.join(", ")),
                    "check the value read aloud with the partner; do not carry on with a fingerprint that differs",
                );
            }
            if let Some(f) = their_set
                .iter()
                .find(|f| !given.iter().any(|v| prompt::same_value(v, f)))
            {
                return fail(
                    mismatch,
                    format!("their package also names {f} as its next CA, and no --partner-ca-fingerprint gave it; each CA fingerprint is read aloud and given once"),
                    "read their next CA's fingerprint aloud with the partner, then pass --partner-ca-fingerprint once for each",
                );
            }
            "flag"
        }
        true if interactive => {
            let what = if their_next.is_some() {
                "both CA fingerprints"
            } else {
                "this CA fingerprint"
            };
            let a = s.asker().ask(&format!(
                "Did {them} read {what} aloud? Type yes, or press Enter to stop:"
            ));
            if !prompt::is_yes(&a) {
                return stop(
                    "their CA fingerprint was not confirmed; nothing was written",
                    "run the same command again when you are ready",
                );
            }
            "terminal"
        }
        true => "",
    };
    if replacing.is_some() && fp_how.is_empty() {
        return fail(
            "GB-319",
            format!("their package names the CA set {}, and {} holds another; it is replaced only when this run's values confirm the package's set, and none were given, so nothing was moved", their_set.join(", "), paths.their_ca.display()),
            "read their CA fingerprints aloud with them, then run phase 5 with --partner-ca-fingerprint once for each CA their package names",
        );
    }

    // Their verifying key: given by flag, or typed as it is read aloud. It is
    // never offered from anything that arrived over the wire.
    let (their_key, key_how) = match s.values.partner_key.clone() {
        Some(k) => (squeeze(&k), "flag"),
        None if interactive => {
            match s.asker().ask(&format!("Type the verifying key {them} reads aloud (44 characters), or press Enter to stop:")).filter(|t| !t.is_empty()) {
                Some(k) => (squeeze(&k), "terminal"),
                None => return stop("their verifying key was not confirmed; nothing was written", "run the same command again when you are ready"),
            }
        }
        None => (String::new(), ""),
    };
    let mut missing = Vec::new();
    if key_how.is_empty() {
        missing.push("--partner-key");
    }
    if fp_how.is_empty() {
        missing.push("--partner-ca-fingerprint");
    }
    if !missing.is_empty() {
        let mut st = stop(
            format!(
                "waiting for the keys read aloud: pass {} (or --confirm at a terminal)",
                missing.join(" and ")
            ),
            "run the same command again with the values read aloud on the call",
        );
        st.rows.splice(0..0, rows);
        return st;
    }
    if !is_verifying_key(&their_key) {
        return fail(
            "GB-191",
            format!("'{their_key}' is not a verifying key (32 bytes, base64, 44 characters)"),
            "read it back with the partner group by group, then run phase 5 again",
        );
    }
    match signed_by(&theirs_bytes, &their_key) {
        Ok(true) => {}
        Ok(false) => {
            return fail(
                "GB-191",
                format!("their half ({}) is not signed by the key read aloud; nothing was written", paths.counterparty.display()),
                "read the key back with the partner group by group; if it is right, their package is not the one they signed",
            )
        }
        Err(e) => return fail("GB-191", format!("their half ({}) is not a package whose signature can be checked: {e}", paths.counterparty.display()), "ask the partner to publish their package again"),
    }
    if let Some((from, set)) = &replacing {
        match replace_their_ca(paths, from, &their_set, set, &held_path, &our_fp) {
            Ok(kept) => rows.push(ok(
                "theirs-ca.pem",
                format!("their CA set {} replaced {} as confirmed this run; the old file is kept at {}, and the replacement is recorded", their_set.join(", "), from.join(", "), kept.display()),
            )),
            Err(e) => return fail("GB-319", format!("{e}"), "run phase 5 again; the CA rotation record names what was done"),
        }
    }
    if let Err(e) = write_keyring(&paths.keyring, &[(&us, &our_key), (&them, &their_key)]) {
        return fail(
            "GB-184",
            format!("cannot write the keyring {}: {e}", paths.keyring.display()),
            "check the keyring's folder is writable (FED_KEYRING or <work>/keys.txt)",
        );
    }
    // With their key bound, the directory step checks and places the CA and
    // bundle it held as `.unconfirmed`.
    if ca_unconfirmed || paths.work.join("theirs.spiffe-bundle.unconfirmed").exists() {
        let _ = rerun_directory();
        let ok_now = std::fs::read(&paths.their_ca)
            .map(|pem| same_set(&pem))
            .unwrap_or(false);
        if !ok_now {
            return fail(
                "GB-191",
                format!("the directory step did not place their CA at {} once their key was bound", paths.their_ca.display()),
                "run phase 5 again; the keyring now holds their key, so the directory step can check the CA",
            );
        }
        rows.push(ok(
            "directory",
            "the directory step placed their CA (and bundle) now that their key is bound",
        ));
    }
    let how = if key_how == "flag" && fp_how == "flag" {
        "flag"
    } else {
        "terminal"
    };
    // Recorded with what it was given for: their half and their CA as they
    // arrived (a new package is a new question on the next run).
    let ca_bytes = std::fs::read(&paths.their_ca).unwrap_or_default();
    let bound = crate::federate::state::digest(&[
        ("theirs", theirs_bytes.as_slice()),
        ("theirs-ca", ca_bytes.as_slice()),
    ]);
    st.confirm(
        run,
        5,
        "keys",
        how,
        &bound,
        BTreeMap::from([
            ("us".to_string(), us),
            ("our_key".to_string(), our_key),
            ("our_ca_fingerprint".to_string(), our_fp),
            ("partner".to_string(), them.clone()),
            ("partner_key".to_string(), their_key),
            ("partner_key_how".to_string(), key_how.to_string()),
            ("partner_ca_fingerprint".to_string(), their_fp),
            ("partner_ca_fingerprint_how".to_string(), fp_how.to_string()),
            ("partner_package".to_string(), sha256(&theirs_bytes)),
        ])
        .into_iter()
        .chain(issued(&theirs_bytes).map(|d| ("partner_package_issued".to_string(), d)))
        .chain(
            their_next
                .clone()
                .map(|n| ("partner_ca_fingerprint_next".to_string(), n)),
        )
        .chain(next_ca(&ours).map(|n| ("our_ca_fingerprint_next".to_string(), n)))
        .collect(),
    );
    rows.push(ok("confirm", format!("keys confirmed ({how}): {them}'s verifying key verifies their half, and their CA fingerprint is the one read aloud; both keys written to {}", paths.keyring.display())));
    Step {
        rows,
        verdict: Verdict::Continue,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn flags_bind_the_keys_and_write_the_keyring() {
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
        let step = exchange(&w.paths, &mut s, &mut st, "r1", &|| true);
        assert_eq!(code(&step), "continue");
        let ring = std::fs::read_to_string(&w.paths.keyring).unwrap();
        assert!(
            ring.contains(&format!("xab={}", w.their_key)) && ring.contains("xaa="),
            "{ring}"
        );
        let c = st.confirmations.iter().find(|c| c.kind == "keys").unwrap();
        assert_eq!((c.how.as_str(), c.phase), ("flag", 5));
        assert_eq!(c.values["partner_key"], w.their_key);
    }

    #[test]
    fn a_value_that_differs_fails_and_a_missing_one_stops() {
        let w = world();
        let mut st = State::new("xab");
        let mut s = surface(
            Values {
                partner_key: Some(w.their_key.clone()),
                partner_ca_fingerprint: vec!["sha256:00".into()],
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            code(&exchange(&w.paths, &mut s, &mut st, "r1", &|| true)),
            "GB-191"
        );
        let mut s = surface(
            Values {
                partner_key: Some(w.their_key.clone()),
                ..Default::default()
            },
            &[],
        );
        let step = exchange(&w.paths, &mut s, &mut st, "r1", &|| true);
        assert_eq!(
            code(&step),
            "GB-192",
            "no fingerprint, no terminal: the old stop"
        );
        assert!(step
            .rows
            .iter()
            .any(|r| r.detail.contains("--partner-ca-fingerprint")));
        assert!(!w.paths.keyring.exists(), "nothing written");
        let mut s = surface(
            Values {
                partner_key: Some("not-a-key".into()),
                partner_ca_fingerprint: vec![w.their_fp.clone()],
                ..Default::default()
            },
            &[],
        );
        assert_eq!(
            code(&exchange(&w.paths, &mut s, &mut st, "r1", &|| true)),
            "GB-191"
        );
    }

    #[test]
    fn a_key_that_does_not_verify_their_half_fails_and_writes_nothing() {
        let w = world();
        let mut st = State::new("xab");
        // A real key, but another party's.
        let wrong = public_b64("xaa");
        let mut s = surface(
            Values {
                partner_key: Some(wrong),
                partner_ca_fingerprint: vec![w.their_fp.clone()],
                ..Default::default()
            },
            &[],
        );
        let step = exchange(&w.paths, &mut s, &mut st, "r1", &|| true);
        assert_eq!(code(&step), "GB-191");
        assert!(step
            .rows
            .iter()
            .any(|r| r.detail.contains("not signed by the key read aloud")));
        assert!(!w.paths.keyring.exists());
    }

    #[test]
    fn a_seed_that_did_not_sign_our_half_fails() {
        let mut w = world();
        let other = w._d.path().join("other-seed");
        std::fs::write(&other, "22".repeat(32)).unwrap();
        w.paths.signing = Some(other);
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
            "GB-193"
        );
    }

    #[test]
    fn a_sovereign_id_can_never_write_a_second_keyring_line() {
        assert!(plain_id("xab") && plain_id("x.a-b_1"));
        for bad in ["", "x\nxaa=k", "xab=k", "x b"] {
            assert!(!plain_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_partner_announcing_a_next_ca_is_refused_with_one_fingerprint() {
        let (w, next) = world_v2_next(&[b"fake-ca-der", b"fake-next-ca-der"]);
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_eq!(code(&step), "GB-191");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains(&next),
            "names the next CA it was not given: {text}"
        );
        assert!(st.confirmations.is_empty());
    }

    #[test]
    fn a_next_ca_whose_certificate_has_not_arrived_is_refused() {
        let (w, next) = world_v2_next(&[b"fake-ca-der"]);
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp, &next]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_eq!(code(&step), "GB-191");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains(&next) && text.contains("no certificate"),
            "{text}"
        );
    }

    /// A changed set is placed only with this run's --partner-ca-fingerprint
    /// for each CA: at a terminal the directory step was given the set last
    /// confirmed, so a typed yes alone places nothing, and the refusal names
    /// the flags.
    #[test]
    fn a_changed_partner_set_is_not_placed_by_a_yes_at_a_terminal_alone() {
        let (w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        let before = std::fs::read(&w.paths.their_ca).unwrap();
        let mut s = surface(
            Values {
                ask: true,
                partner_key: Some(w.their_key.clone()),
                ..Default::default()
            },
            &["yes"],
        );
        let mut st = State::new("xab");
        let step = exchange(&w.paths, &mut s, &mut st, "r1", &|| true);
        assert_nothing_moved(&w, &before, &step);
        let text: String = step
            .rows
            .iter()
            .map(|r| format!("{} {}", r.detail, r.fix.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("--partner-ca-fingerprint"),
            "names the flags: {text}"
        );
    }

    #[test]
    fn a_shrunk_partner_set_confirmed_this_run_replaces_their_ca_file() {
        // They retired their old CA: the package names the next CA alone.
        let (w, _state) = world_replacing(
            &[b"fake-ca-der", b"fake-next-ca-der"],
            &[b"fake-next-ca-der"],
            b"fake-next-ca-der",
            None,
        );
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_eq!(code(&step), "continue", "{:?}", step.rows);
        assert_eq!(
            std::fs::read_to_string(&w.paths.their_ca).unwrap(),
            pems_of(&[b"fake-next-ca-der"])
        );
        assert_eq!(kept_aside(&w).len(), 1);
    }

    #[test]
    fn a_changed_partner_set_without_this_runs_values_moves_nothing() {
        let (w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        let before = std::fs::read(&w.paths.their_ca).unwrap();
        let mut st = State::new("xab");
        let step = exchange(&w.paths, &mut with_fps(&w, &[]), &mut st, "r1", &|| true);
        assert_nothing_moved(&w, &before, &step);
        assert!(st.confirmations.is_empty());
    }

    #[test]
    fn a_changed_partner_set_with_values_that_differ_moves_nothing() {
        let (w, _state) = world_replacing(
            &[b"fake-ca-der"],
            &[b"fake-ca-der", b"fake-next-ca-der"],
            b"fake-ca-der",
            Some(b"fake-next-ca-der"),
        );
        let before = std::fs::read(&w.paths.their_ca).unwrap();
        let mut st = State::new("xab");
        let step = exchange(
            &w.paths,
            &mut with_fps(&w, &[&w.their_fp]),
            &mut st,
            "r1",
            &|| true,
        );
        assert_nothing_moved(&w, &before, &step);
    }

    #[test]
    fn before_their_key_is_bound_nothing_is_a_new_package() {
        let w = world();
        let mut st = State::new("xab");
        std::fs::write(
            w.paths.work.join(INCOMING),
            package("xab", &w.their_fp, Some(ROTATED), "xab"),
        )
        .unwrap();
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &["yes"],
        );
        assert!(incoming_step_opt(&w, &mut s, &mut st).is_none());
    }

    #[test]
    fn an_unconfirmed_ca_is_placed_by_the_directory_once_the_key_is_bound() {
        let w = world();
        let unconfirmed = w.paths.their_ca.with_file_name("theirs-ca.pem.unconfirmed");
        std::fs::rename(&w.paths.their_ca, &unconfirmed).unwrap();
        let (from, to) = (unconfirmed.clone(), w.paths.their_ca.clone());
        let place = move || std::fs::rename(&from, &to).is_ok();
        let mut st = State::new("xab");
        let mut s = surface(
            Values {
                partner_key: Some(w.their_key.clone()),
                partner_ca_fingerprint: vec![w.their_fp.clone()],
                ..Default::default()
            },
            &[],
        );
        let step = exchange(&w.paths, &mut s, &mut st, "r1", &place);
        assert_eq!(code(&step), "continue");
        assert!(w.paths.their_ca.exists() && !unconfirmed.exists());
        // A directory step that does not place it: refused.
        std::fs::rename(&w.paths.their_ca, &unconfirmed).unwrap();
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
            "GB-191"
        );
    }

    /// Their CA file holds exactly the set their package names: a certificate
    /// beyond it, or a certificate block that is not a certificate, is
    /// refused, and nothing is confirmed.
    #[test]
    fn their_ca_file_holding_more_than_the_set_is_refused() {
        for extra in [
            pems_of(&[b"fake-ca-der", b"extra-ca-der"]),
            format!("{}{JUNK_BLOCK}", pems_of(&[b"fake-ca-der"])),
        ] {
            let w = world();
            std::fs::write(&w.paths.their_ca, &extra).unwrap();
            let mut st = State::new("xab");
            let step = exchange(
                &w.paths,
                &mut with_fps(&w, &[&w.their_fp]),
                &mut st,
                "r1",
                &|| true,
            );
            assert_eq!(code(&step), "GB-191", "{extra}: {:?}", step.rows);
            assert!(st.confirmations.is_empty(), "{extra}: confirmed");
        }
    }

    /// After the directory step places their CA once their key is bound, the
    /// file must hold exactly the set too.
    #[test]
    fn a_ca_placed_after_the_key_is_bound_must_hold_exactly_the_set() {
        let w = world();
        let unconfirmed = w.paths.their_ca.with_file_name("theirs-ca.pem.unconfirmed");
        std::fs::rename(&w.paths.their_ca, &unconfirmed).unwrap();
        let to = w.paths.their_ca.clone();
        let place =
            move || std::fs::write(&to, pems_of(&[b"fake-ca-der", b"extra-ca-der"])).is_ok();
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
            code(&exchange(&w.paths, &mut s, &mut st, "r1", &place)),
            "GB-191"
        );
    }

    #[test]
    fn a_ca_certificate_that_is_not_theirs_fails() {
        let w = world();
        std::fs::write(
            &w.paths.their_ca,
            "-----BEGIN CERTIFICATE-----\nb3RoZXI=\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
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
            "GB-191"
        );
    }

    #[test]
    fn at_a_terminal_only_typed_answers_confirm() {
        let w = world();
        let mut st = State::new("xab");
        let key = w.their_key.clone();
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &["yes", &key],
        );
        let step = exchange(&w.paths, &mut s, &mut st, "r1", &|| true);
        assert_eq!(code(&step), "continue");
        assert_eq!(st.confirmations[0].how, "terminal");
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &["y"],
        );
        assert_eq!(
            code(&exchange(&w.paths, &mut s, &mut st, "r1", &|| true)),
            "GB-192",
            "only the word yes"
        );
    }

    #[test]
    fn a_missing_key_or_digest_stops_naming_it_and_binds_nothing() {
        let (w, mut st, _new, d) = rekey_waiting();
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        // The digest alone: the key is missing.
        let mut s = surface(rebind_values(None, Some(d.clone())), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-192", "{}", said(&step));
        assert!(said(&step).contains("--partner-key"), "{}", said(&step));
        assert_nothing_rebound(&w, &st, &old, "digest alone");
        // The key alone: the digest is missing, and the stop names it.
        let mut s = surface(rebind_values(Some(key_of(&NEW_SEED)), None), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-192", "{}", said(&step));
        assert!(
            said(&step).contains(&format!("--accept-partner-package {d}")),
            "{}",
            said(&step)
        );
        assert_nothing_rebound(&w, &st, &old, "key alone");
        // At a terminal: no key typed, or no yes for the digest.
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &[""],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "GB-192");
        assert_nothing_rebound(&w, &st, &old, "no key typed");
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &[&key_of(&NEW_SEED), "y"],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "GB-192");
        assert_nothing_rebound(&w, &st, &old, "a y is not a yes");
        // Still waiting for the next run.
        assert!(
            w.paths.work.join(REKEY_FILE).exists() && w.paths.work.join(REKEY_KEY_FILE).exists()
        );
    }

    #[test]
    fn a_wrong_key_or_digest_fails_naming_it_and_binds_nothing() {
        let (w, mut st, _new, d) = rekey_waiting();
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        for (key, why) in [
            (w.their_key.clone(), "the old key"),
            (public_b64("xaa"), "another key"),
            (key_of(&OTHER_SEED), "a third key"),
        ] {
            let mut s = surface(rebind_values(Some(key), Some(d.clone())), &[]);
            let step = incoming_step(&w, &mut s, &mut st);
            assert_eq!(code(&step), "GB-191", "{why}: {}", said(&step));
            assert!(
                said(&step).contains("--partner-key"),
                "{why}: {}",
                said(&step)
            );
            assert_nothing_rebound(&w, &st, &old, why);
        }
        let mut s = surface(
            rebind_values(Some(key_of(&NEW_SEED)), Some("sha256:00".into())),
            &[],
        );
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "GB-191", "{}", said(&step));
        assert!(
            said(&step).contains("--accept-partner-package"),
            "{}",
            said(&step)
        );
        assert_nothing_rebound(&w, &st, &old, "another digest");
        // A wrong key typed at a terminal fails the same way.
        let mut s = surface(
            Values {
                ask: true,
                ..Default::default()
            },
            &[&w.their_key, "yes"],
        );
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "GB-191");
        assert_nothing_rebound(&w, &st, &old, "a wrong key typed");
    }
}
