//! An incoming package from the partner, and rebinding to it.

use super::*;

/// Phase 5, before the keys: a new package from the partner under the key
/// already bound (ADR 1229). It is new when the directory step, or a person
/// on the hand path, left a package at `<work>/theirs.incoming.json` that
/// differs from the one on disk, or when the package on disk is not the one
/// the last keys confirmation was given for and no confirmation names it (a
/// copy over the placed file by hand). A signature says who signed a
/// package, not which of two is current, so it is placed only once a person
/// confirms its digest, read on the call as the keys are: `yes` at a
/// terminal, or `--accept-partner-package <digest>`. The old package is kept
/// at `<work>/theirs.canonical.json.previous-<UTC time>`, and the
/// confirmation is journaled bound to the digest, so a later package is a
/// new question. A package issued before the one held is refused (a replay
/// is never asked about), even with its digest given. `None` when there is
/// none, or before their key is bound (the first exchange places theirs).
/// The partner this peering declares: FED_COUNTERPARTY_ID (goatbuilder.yaml
/// `peerings: with`, the value [`exchange`] checks their half against), else the
/// peering's own name.
fn declared_partner(st: &State) -> String {
    crate::federate::runenv::var("FED_COUNTERPARTY_ID")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| st.peering.clone())
}

/// A package of the partner's waiting at `theirs.incoming.json`, not the one
/// held and not the one confirmed: a run that carries on from the confirmed
/// package without asking about it says so, as a warning, since nothing is
/// placed and the confirmed set still stands. A package under a new signing
/// key is named with the two values that bind it (ADR 1289). `None` when
/// nothing waits.
pub fn incoming_waiting(paths: &Paths, st: &State) -> Option<String> {
    // A package under a new signing key (ADR 1289) is a question of its own.
    if let Ok(body) = std::fs::read(paths.work.join(REKEY)) {
        if !std::fs::read(&paths.counterparty)
            .ok()
            .is_some_and(|b| b == body)
        {
            let (digest, them) = (sha256(&body), declared_partner(st));
            return Some(format!(
                "a package from {them} signed by a new signing key is waiting and not bound ({digest}); if {them} gave you their new key on the call, run phase 5 with --partner-key <their new key> --accept-partner-package {digest} to bind it"
            ));
        }
    }
    let body = std::fs::read(paths.work.join(INCOMING)).ok()?;
    let digest = sha256(&body);
    if std::fs::read(&paths.counterparty)
        .ok()
        .is_some_and(|b| b == body)
        || confirmed_package(st).is_some_and(|(d, _)| d == digest)
    {
        return None;
    }
    Some(format!(
        "a package from {} is waiting and not confirmed ({digest}); run phase 5 with --accept-partner-package {digest} to confirm it",
        declared_partner(st)
    ))
}

pub fn incoming(paths: &Paths, s: &mut Surface, st: &mut State, run: &str) -> Option<Step> {
    let held = paths.work.join(INCOMING);
    let pointer_marker = paths.work.join(INCOMING_POINTER);
    // Every way the offered file goes (placed, refused, the same as held) takes
    // its marker with it.
    let drop_marker = || {
        let _ = std::fs::remove_file(paths.work.join(INCOMING_POINTER));
    };
    let placed = match std::fs::read(&paths.counterparty) {
        Ok(b) => b,
        // After their key is bound and a package confirmed, a package missing from
        // the place is a lost file, named as such (not a folder problem).
        Err(_) if confirmed_package(st).is_some() && held.exists() => {
            let them = st.peering.clone();
            return Some(fail(
                "GB-191",
                format!(
                    "no package held at {} (the one confirmed at phase 5 is {}); a new package is offered at {}, and nothing was placed",
                    paths.counterparty.display(),
                    confirmed_package(st).map(|(d, _)| d).unwrap_or_default(),
                    held.display()
                ),
                format!("run phase 5 again with them, the keys read aloud: goatbuilder federate {them} --from 5 --partner-key <key> --partner-ca-fingerprint <fp>"),
            ));
        }
        Err(_) => return None,
    };
    let placed_v: serde_json::Value = serde_json::from_slice(&placed).ok()?;
    let named = field(&placed_v, &["sovereign_id"]).filter(|id| plain_id(id))?;
    // The partner is the one the peering declares, never the one a file names: a
    // package that names another party is refused before its signature is checked.
    let them = declared_partner(st);
    if named != them {
        return Some(fail(
            "GB-191",
            format!(
                "{} names '{named}', and this peering's partner is '{them}'; nothing was placed",
                paths.counterparty.display()
            ),
            format!("put {them}'s package back at {}, or ask {them} to publish their current package again", paths.counterparty.display()),
        ));
    }
    let their_key = keyring_key(&paths.keyring, &them)?;
    if let Some(step) = rebind(paths, s, st, run, &placed, &placed_v, &them, &their_key) {
        return Some(step);
    }
    let (body, by_hand) = match std::fs::read(&held) {
        Ok(b) if b == placed => {
            let _ = std::fs::remove_file(&held);
            drop_marker();
            return None;
        }
        Ok(b) => (b, false),
        Err(_) => {
            // The hand path's other door: a file copied over the placed one.
            let (bound_for, _) = confirmed_package(st)?;
            if bound_for == sha256(&placed) {
                return None;
            }
            (placed.clone(), true)
        }
    };
    let digest = sha256(&body);
    let new_v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    if !by_hand {
        if let Some(other) = field(&new_v, &["sovereign_id"]).filter(|id| id != &them) {
            drop_marker();
            let aside = match set_aside(&held, "refused") {
                Ok(p) => format!("it was set aside at {}", p.display()),
                Err(e) => format!("it could not be set aside ({e}); remove {}", held.display()),
            };
            return Some(fail(
                "GB-191",
                format!("the package offered as {them}'s new one names '{other}', and this peering's partner is '{them}'; {aside}; nothing was placed"),
                "do not use it; tell the partner, and ask them to publish their current package again",
            ));
        }
    }
    // The parser's refusal first: a package it refuses (an `issued` that is not
    // a date among them) is not checked for a signature, ordered or asked about.
    if let Err(f) = goat_federation::package::parse_package(&body) {
        let what = if by_hand {
            format!(
                "{} is not a well-formed package ({f:?})",
                paths.counterparty.display()
            )
        } else {
            drop_marker();
            match set_aside(&held, "refused") {
                Ok(p) => format!("the package offered as {them}'s new one is not a well-formed package ({f:?}); it was set aside at {}", p.display()),
                Err(e) => format!("the package offered as {them}'s new one is not a well-formed package ({f:?}), and it could not be set aside ({e}); remove {}", held.display()),
            }
        };
        return Some(fail(
            "GB-191",
            format!("{what}; nothing was placed"),
            "do not use it; tell the partner, and ask them to publish their current package again",
        ));
    }
    // An issued date far ahead of ours would make every honest later package
    // read as older (GB-308), locking the peering: refused as not well formed.
    if let Some(d) = issued(&body) {
        let today = chrono::Utc::now().date_naive();
        if let Ok(when) = chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d") {
            if (when - today).num_days() > ISSUED_AHEAD_DAYS {
                let what = if by_hand {
                    format!("{} is not a well-formed package: its issued date {d} is more than {ISSUED_AHEAD_DAYS} days after today's UTC date ({today})", paths.counterparty.display())
                } else {
                    drop_marker();
                    let aside = match set_aside(&held, "refused") {
                        Ok(p) => format!("it was set aside at {}", p.display()),
                        Err(e) => {
                            format!("it could not be set aside ({e}); remove {}", held.display())
                        }
                    };
                    format!("the package offered as {them}'s new one is not a well-formed package: its issued date {d} is more than {ISSUED_AHEAD_DAYS} days after today's UTC date ({today}); {aside}")
                };
                return Some(fail(
                    "GB-191",
                    format!("{what}. A date that far ahead would make every later package read as older; nothing was placed"),
                    "ask the partner to publish their package again with today's date (and check the clock that signed it)",
                ));
            }
        }
    }
    let signed = matches!(signed_by(&body, &their_key), Ok(true));
    if !signed || field(&new_v, &["sovereign_id"]).as_deref() != Some(them.as_str()) {
        let what = if by_hand {
            format!("{} is not the package their last confirmation was for, and it is not {them}'s package signed by the key bound for them", paths.counterparty.display())
        } else {
            drop_marker();
            match set_aside(&held, "refused") {
                Ok(p) => format!("the package offered as {them}'s new one is not signed by the key bound for them; it was set aside at {}", p.display()),
                Err(e) => format!("the package offered as {them}'s new one is not signed by the key bound for them, and it could not be set aside ({e}); remove {}", held.display()),
            }
        };
        return Some(fail(
            "GB-191",
            format!("{what}; nothing was placed"),
            "do not use it; tell the partner, and ask them to publish their current package again",
        ));
    }
    // A package older than the one held is refused, never asked about:
    // asking again would turn a replay into a rollback approved by habit.
    // `issued` (YYYY-MM-DD, checked by the parser) is the only member that
    // orders a party's packages; same day, different digest is asked about.
    // The package held: the last one confirmed (or recorded by the migration),
    // else the one on disk.
    let record = confirmed_package(st);
    let held_issued = match &record {
        Some((_, d)) => d.clone(),
        None if by_hand => None,
        None => issued(&placed),
    };
    let new_issued = issued(&body);
    let held_digest = match &record {
        Some((d, _)) => d.clone(),
        None if by_hand => String::new(),
        None => sha256(&placed),
    };
    // Older, or not orderable against a known date: refused, never asked.
    let refusal = match (held_issued.as_deref(), new_issued.as_deref()) {
        (Some(was), Some(now)) if now < was => Some((
            format!("issued {now}"),
            format!(
                "older than the one {}",
                if by_hand { "confirmed" } else { "we hold" }
            ),
            was.to_string(),
        )),
        (Some(was), None) => Some((
            "with no readable issued date".to_string(),
            "so it cannot be ordered against the one we hold".to_string(),
            was.to_string(),
        )),
        _ => None,
    };
    if let Some((what_it_is, why, was)) = refusal {
        let what = if by_hand {
            format!(
                "{} was replaced by hand with a package of {them}'s {what_it_is}, {why} ({was})",
                paths.counterparty.display()
            )
        } else {
            drop_marker();
            let aside = match set_aside(&held, "refused") {
                Ok(p) => format!("it was set aside at {}", p.display()),
                Err(e) => format!("it could not be set aside ({e}); remove {}", held.display()),
            };
            format!("the package offered as {them}'s new one was {what_it_is}, {why} (issued {was}); {aside}")
        };
        return Some(fail(
            OLDER_PACKAGE,
            format!("{what}. A package that is older, or has no date to order it by, is never taken, even with its digest confirmed; nothing was placed"),
            "ask the partner which package is current; if they rolled back on purpose, they publish it again with a later issued date",
        ));
    }
    let mut changed = Vec::new();
    let old_v = if by_hand {
        serde_json::Value::Null
    } else {
        placed_v
    };
    if !by_hand {
        changed_members(&old_v, &new_v, "", &mut changed);
    }
    let changed_text = if by_hand {
        "not known: the package it replaced was copied over by hand".to_string()
    } else {
        changed.join(", ")
    };
    let interactive = s.values.ask && s.asker().interactive();
    // Two packages of one day are not ordered by anything in them: show
    // both digests, so the call settles which is current.
    let same_day = match (held_issued.as_deref(), new_issued.as_deref()) {
        (Some(was), Some(now)) if was == now && !held_digest.is_empty() => format!(
            "\n    both issued {now}: nothing in them says which is current.\n    the one held: {}",
            groups(&held_digest)
        ),
        (None, _) => format!(
            "\n    order unknown: the package held has no readable issued date{}",
            if held_digest.is_empty() {
                String::new()
            } else {
                format!("\n    the one held: {}", groups(&held_digest))
            }
        ),
        _ => String::new(),
    };
    let via_pointer = !by_hand && pointer_marker.exists();
    let pointer_note = if via_pointer {
        format!("\n    it came through {them}'s single pointer, not a package they host for this peering:\n    it may be the package of another of {them}'s peerings. Confirm on the call that it is this one.")
    } else {
        String::new()
    };
    let text = format!(
        "\nPhase 5: {them} has a new package\n  It is signed by the key you bound for {them}, and it differs from the one\n  on disk. A signature does not say which of two packages is current, so\n  compare this digest with {them} on the call before it is used.\n    changed:  {changed_text}\n    digest:   {}\n    saved at: {}{same_day}{pointer_note}\n",
        groups(&digest),
        if by_hand { paths.counterparty.display() } else { held.display() }
    );
    let how = match s.values.partner_package.clone() {
        Some(d) if prompt::same_value(&d, &digest) => "flag",
        Some(d) => {
            return Some(fail(
                "GB-191",
                format!(
                "--accept-partner-package {d} is not the digest of {them}'s new package ({digest})"
            ),
                "read the digest again with the partner; a different package arrived",
            ))
        }
        None if interactive => {
            s.asker().say(&text);
            if !prompt::is_yes(&s.asker().ask(&format!("Did {them} read this digest on the call? Type yes to use the new package, or press Enter to stop:"))) {
                return Some(stop(
                    format!("{them}'s new package was not confirmed; nothing was placed"),
                    "run the same command again once the digest is compared on the call",
                ));
            }
            "terminal"
        }
        None => {
            let mut step = stop(
                format!("{them} has a new package signed by the key bound for them: compare its digest on the call, then pass --accept-partner-package {digest}"),
                "run the same command again with the flag",
            );
            step.rows.insert(0, ok("partner-package", text));
            return Some(step);
        }
    };
    let mut rows = Vec::new();
    if !by_hand {
        match replace_counterparty(&paths.counterparty, &body, "previous", &mut |_| Ok(())) {
            Ok(p) => rows.push(ok(
                "partner-package",
                format!("the package it replaces is kept at {}", p.display()),
            )),
            Err(e) => return Some(replace_failed(&them, paths, &held, e)),
        }
        let _ = std::fs::remove_file(&held);
        drop_marker();
    } else {
        // The bytes confirmed are the bytes placed, whatever was copied over
        // the file while the person was asked.
        match place(&paths.counterparty, &body, &mut |_| Ok(())) {
            Ok(()) => {}
            Err(ReplaceError::SyncAfterRename(e)) => {
                return Some(fail(
                    "GB-184",
                    format!("the package confirmed is in place at {} but the folder could not be synced ({e}), so it was not recorded as confirmed", paths.counterparty.display()),
                    "check the working folder's disk, then run phase 5 again: it asks about the package on disk",
                ));
            }
            Err(e) => {
                return Some(fail(
                    "GB-184",
                    format!("cannot write the working folder: the package confirmed could not be written to {} ({}); the file there is as it was", paths.counterparty.display(), match &e { ReplaceError::BeforeRename(e) | ReplaceError::CopyAside(e) | ReplaceError::SyncAfterRename(e) | ReplaceError::AfterRename { error: e, .. } => e }),
                    "check the working folder is writable, then run phase 5 again",
                ));
            }
        }
    }
    st.confirm(
        run,
        5,
        "partner-package",
        how,
        &digest,
        BTreeMap::from([
            ("partner".to_string(), them.clone()),
            ("digest".to_string(), digest.clone()),
            ("changed".to_string(), changed_text),
        ])
        .into_iter()
        .chain((!by_hand).then(|| ("previous".to_string(), sha256(&placed))))
        .chain(new_issued.clone().map(|d| ("issued".to_string(), d)))
        .collect(),
    );
    rows.push(ok(
        "confirm",
        format!("{them}'s new package {digest} was confirmed ({how}) and placed; the phases after 5 use it"),
    ));
    Some(Step {
        rows,
        verdict: Verdict::Continue,
    })
}

/// Whether this run re-bound the partner's signing key (ADR 1289): the key it
/// was given is the one now bound, so the keys are not asked again.
pub fn rebound_in(st: &State, run: &str) -> bool {
    st.confirmations
        .iter()
        .any(|c| c.kind == REBOUND && c.phase == 5 && c.run == run)
}

/// Phase 5, before the keys: a package from the partner signed by a new
/// signing key, waiting at `<work>/theirs.rekey.json` (ADR 1289 decisions 2
/// and 3). It is placed only when a person gives both values read aloud on
/// the call: the partner's new verifying key (`--partner-key`, or typed at a
/// terminal), equal to the key the directory step saved beside it at
/// `theirs.rekey.json.key` when there is one, and the package's digest
/// (`--accept-partner-package`, or `yes` at a terminal); and the package must
/// verify under that key and name the declared partner. The checks of a new
/// package under the bound key apply unchanged (`incoming`): well formed, not
/// issued far ahead, never older than the one held. Then the old package is
/// kept aside as ADR 1229 keeps it, the new one placed, the partner's keyring
/// line rewritten with the new key, the re-binding journaled
/// (`partner-key-rebound`), and the rekey files removed. A missing value stops
/// (GB-192) and a wrong one fails (GB-191), naming it; nothing is placed and
/// the keyring is untouched. `None` when no such package waits.
#[allow(clippy::too_many_arguments)]
fn rebind(
    paths: &Paths,
    s: &mut Surface,
    st: &mut State,
    run: &str,
    placed: &[u8],
    placed_v: &serde_json::Value,
    them: &str,
    old_key: &str,
) -> Option<Step> {
    let file = paths.work.join(REKEY);
    let key_file = paths.work.join(REKEY_KEY);
    let body = std::fs::read(&file).ok()?;
    let drop_key_file = || {
        let _ = std::fs::remove_file(paths.work.join(REKEY_KEY));
    };
    if body == placed {
        let _ = std::fs::remove_file(&file);
        drop_key_file();
        return None;
    }
    // A package that fails a check of its own is set aside, with the key saved
    // beside it, so the next run does not ask about it again.
    let refuse = |code: &str, what: String, fix: &str| -> Step {
        drop_key_file();
        let aside = match set_aside(&file, "refused") {
            Ok(p) => format!("it was set aside at {}", p.display()),
            Err(e) => format!("it could not be set aside ({e}); remove {}", file.display()),
        };
        fail(code, format!("the package offered as {them}'s new one under a new signing key {what}; {aside}; nothing was placed and the keyring is unchanged"), fix)
    };
    let republish =
        "do not use it; tell the partner, and ask them to publish their current package again";
    let saved_key = match std::fs::read_to_string(&key_file) {
        Ok(t) => Some(squeeze(&t)),
        Err(_) => None,
    };
    if let Some(k) = saved_key.as_deref().filter(|k| !is_verifying_key(k)) {
        return Some(refuse(
            "GB-191",
            format!(
                "is saved beside a key that is not a verifying key ('{k}' in {})",
                key_file.display()
            ),
            "run phase 5 again: the directory step saves the package and its key again",
        ));
    }
    let digest = sha256(&body);
    let new_v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    if let Some(other) = field(&new_v, &["sovereign_id"]).filter(|id| id != them) {
        return Some(refuse(
            "GB-191",
            format!("names '{other}', and this peering's partner is '{them}'"),
            republish,
        ));
    }
    if let Err(f) = goat_federation::package::parse_package(&body) {
        return Some(refuse(
            "GB-191",
            format!("is not a well-formed package ({f:?})"),
            republish,
        ));
    }
    let new_issued = issued(&body);
    if let Some(d) = &new_issued {
        let today = chrono::Utc::now().date_naive();
        if let Ok(when) = chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d") {
            if (when - today).num_days() > ISSUED_AHEAD_DAYS {
                return Some(refuse(
                    "GB-191",
                    format!("is not a well-formed package: its issued date {d} is more than {ISSUED_AHEAD_DAYS} days after today's UTC date ({today}). A date that far ahead would make every later package read as older"),
                    "ask the partner to publish their package again with today's date (and check the clock that signed it)",
                ));
            }
        }
    }
    if let Some(k) = &saved_key {
        if !matches!(signed_by(&body, k), Ok(true)) {
            return Some(refuse(
                "GB-191",
                format!(
                    "is not signed by the key saved beside it ({})",
                    key_file.display()
                ),
                republish,
            ));
        }
    }
    // Older than the package held, or not orderable against it: refused, as
    // for a package under the bound key.
    let record = confirmed_package(st);
    let held_issued = match &record {
        Some((_, d)) => d.clone(),
        None => issued(placed),
    };
    let refusal = match (held_issued.as_deref(), new_issued.as_deref()) {
        (Some(was), Some(now)) if now < was => Some(format!("was issued {now}, older than the one we hold (issued {was})")),
        (Some(was), None) => Some(format!("has no readable issued date, so it cannot be ordered against the one we hold (issued {was})")),
        _ => None,
    };
    if let Some(what) = refusal {
        return Some(refuse(
            OLDER_PACKAGE,
            format!("{what}. A package that is older, or has no date to order it by, is never taken, even with its key and digest confirmed"),
            "ask the partner which package is current; if they rolled back on purpose, they publish it again with a later issued date",
        ));
    }
    let mut changed = Vec::new();
    changed_members(placed_v, &new_v, "", &mut changed);
    let changed_text = changed.join(", ");
    let text = format!(
        "\nPhase 5: {them} has a new package under a NEW signing key\n  It is not signed by the key you bound for {them}. Bind the new key only\n  if {them} gave it to you on the call: type the key they read aloud, and\n  compare this digest with them.\n    changed:  {changed_text}\n    digest:   {}\n    saved at: {}\n",
        groups(&digest),
        file.display()
    );
    let wrong_key = |given: &str| -> Option<Step> {
        let why = if !is_verifying_key(given) {
            format!("'{given}' is not a verifying key (32 bytes, base64, 44 characters)")
        } else if saved_key.as_deref().is_some_and(|k| k != given) {
            format!("the key given for {them} (--partner-key) is not the new key their package at {} is signed by", file.display())
        } else if !matches!(signed_by(&body, given), Ok(true)) {
            format!(
                "{them}'s package at {} is not signed by the key given (--partner-key)",
                file.display()
            )
        } else {
            return None;
        };
        Some(fail(
            "GB-191",
            format!("{why}; nothing was placed and the keyring is unchanged"),
            format!("read their new key back with {them} group by group; if {them} has not given you a new key on the call, do not bind it, and tell them"),
        ))
    };
    let wrong_digest = |given: &str| -> Step {
        fail(
            "GB-191",
            format!("--accept-partner-package {given} is not the digest of {them}'s package under a new signing key ({digest}); nothing was placed and the keyring is unchanged"),
            "read the digest again with the partner; a different package arrived",
        )
    };
    // A value given that is wrong fails before anything is asked.
    if let Some(k) = s.values.partner_key.as_deref() {
        if let Some(step) = wrong_key(&squeeze(k)) {
            return Some(step);
        }
    }
    if let Some(d) = s.values.partner_package.as_deref() {
        if !prompt::same_value(d, &digest) {
            return Some(wrong_digest(d));
        }
    }
    let interactive = s.values.ask && s.asker().interactive();
    let mut missing = Vec::new();
    if s.values.partner_key.is_none() {
        missing.push("--partner-key <their new key>".to_string());
    }
    if s.values.partner_package.is_none() {
        missing.push(format!("--accept-partner-package {digest}"));
    }
    if !missing.is_empty() && !interactive {
        let mut step = stop(
            format!(
                "{them} has a new package under a new signing key, and binding it takes both values read aloud on the call; missing: {}",
                missing.join(" and ")
            ),
            format!("if {them} gave you their new key on the call, run the same command again with --partner-key <their new key> --accept-partner-package {digest}"),
        );
        step.rows.insert(0, ok("partner-package", text));
        return Some(step);
    }
    if !missing.is_empty() {
        s.asker().say(&text);
    }
    let (new_key, key_how) = match s.values.partner_key.as_deref() {
        Some(k) => (squeeze(k), "flag"),
        None => match s.asker().ask(&format!("Type the new verifying key {them} reads aloud (44 characters), or press Enter to stop:")).filter(|t| !t.is_empty()) {
            Some(k) => {
                let k = squeeze(&k);
                if let Some(step) = wrong_key(&k) {
                    return Some(step);
                }
                (k, "terminal")
            }
            None => {
                return Some(stop(
                    format!("{them}'s new signing key was not given; nothing was placed and the keyring is unchanged"),
                    "run the same command again once the key is read aloud on the call",
                ))
            }
        },
    };
    let digest_how = match s.values.partner_package {
        Some(_) => "flag",
        None => {
            if !prompt::is_yes(&s.asker().ask(&format!("Did {them} read this digest on the call? Type yes to bind their new key and use the new package, or press Enter to stop:"))) {
                return Some(stop(
                    format!("{them}'s package under a new signing key was not confirmed; nothing was placed and the keyring is unchanged"),
                    "run the same command again once the digest is compared on the call",
                ));
            }
            "terminal"
        }
    };
    let mut rows = Vec::new();
    let aside = match replace_counterparty(&paths.counterparty, &body, "previous", &mut |_| Ok(()))
    {
        Ok(p) => p,
        Err(e) => return Some(replace_failed(them, paths, &file, e)),
    };
    rows.push(ok(
        "partner-package",
        format!("the package it replaces is kept at {}", aside.display()),
    ));
    if let Err(e) = write_keyring(&paths.keyring, &[(them, &new_key)]) {
        let state = match std::fs::rename(&aside, &paths.counterparty) {
            Ok(()) => "the old package is back in place".to_string(),
            Err(r) => format!(
                "the new package is in place at {} and the old one is kept at {} ({r})",
                paths.counterparty.display(),
                aside.display()
            ),
        };
        return Some(fail(
            "GB-184",
            format!("cannot write the keyring {}: {e}; {state}, and the keyring still holds the old key", paths.keyring.display()),
            "check the keyring's folder is writable (FED_KEYRING or <work>/keys.txt), then run phase 5 again with both values",
        ));
    }
    let _ = std::fs::remove_file(&file);
    drop_key_file();
    let how = if key_how == "flag" && digest_how == "flag" {
        "flag"
    } else {
        "terminal"
    };
    st.confirm(
        run,
        5,
        REBOUND,
        how,
        &digest,
        BTreeMap::from([
            ("partner".to_string(), them.to_string()),
            ("old_key".to_string(), old_key.to_string()),
            ("new_key".to_string(), new_key.clone()),
            ("new_key_how".to_string(), key_how.to_string()),
            ("digest".to_string(), digest.clone()),
            ("digest_how".to_string(), digest_how.to_string()),
            ("previous".to_string(), sha256(placed)),
            ("changed".to_string(), changed_text),
        ])
        .into_iter()
        .chain(new_issued.map(|d| ("issued".to_string(), d)))
        .collect(),
    );
    rows.push(ok("keyring", format!("{them}'s line in {} now holds their new key; compose and every later run check their packages under it", paths.keyring.display())));
    rows.push(ok(
        "confirm",
        format!("{them}'s new signing key was bound ({how}) and their package {digest} placed; the phases after 5 use them"),
    ));
    Some(Step {
        rows,
        verdict: Verdict::Continue,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn a_waiting_re_binding_is_named_with_both_flags() {
        let (w, st, _new, d) = rekey_waiting();
        let text = incoming_waiting(&w.paths, &st).expect("named");
        assert!(text.contains("new signing key"), "{text}");
        assert!(text.contains("--partner-key"), "{text}");
        assert!(
            text.contains(&format!("--accept-partner-package {d}")),
            "{text}"
        );
    }
}
