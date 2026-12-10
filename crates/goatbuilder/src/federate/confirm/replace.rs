//! Replacing the counterparty's package: staging, setting aside, placing, and migrating
//! an older layout.

use super::*;

/// A package's `issued` date (YYYY-MM-DD), as the parser checked it.
pub(super) fn issued(package: &[u8]) -> Option<String> {
    goat_federation::package::parse_package(package)
        .ok()
        .map(|p| p.issued)
}

/// The key the keyring binds for `id`, as written by `write_keyring`.
pub(super) fn keyring_key(path: &Path, id: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().find_map(|l| {
        squeeze(l)
            .strip_prefix(&format!("{id}="))
            .map(String::from)
            .filter(|k| !k.is_empty())
    })
}

/// The members that differ between two packages, as dotted paths
/// (`transport_offer.public_key`), the signature left out.
pub(super) fn changed_members(
    a: &serde_json::Value,
    b: &serde_json::Value,
    at: &str,
    out: &mut Vec<String>,
) {
    match (a, b) {
        (serde_json::Value::Object(x), serde_json::Value::Object(y)) => {
            let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                if at.is_empty() && k == "signature" {
                    continue;
                }
                let p = if at.is_empty() {
                    k.clone()
                } else {
                    format!("{at}.{k}")
                };
                match (x.get(k), y.get(k)) {
                    (Some(u), Some(v)) => changed_members(u, v, &p, out),
                    _ => out.push(p),
                }
            }
        }
        _ if a != b => out.push(if at.is_empty() {
            "(the whole package)".into()
        } else {
            at.into()
        }),
        _ => {}
    }
}

/// `path` renamed to `<path>.<tag>-<UTC time>`, keeping any earlier copy.
pub(super) fn set_aside(path: &Path, tag: &str) -> std::io::Result<std::path::PathBuf> {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let name = path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut aside = path.with_file_name(format!("{name}.{tag}-{stamp}"));
    let mut n = 1;
    while aside.exists() {
        n += 1;
        aside = path.with_file_name(format!("{name}.{tag}-{stamp}-{n}"));
    }
    std::fs::rename(path, &aside)?;
    Ok(aside)
}

/// A copy of `path` at `<path>.<tag>-<UTC time>`, keeping any earlier copy;
/// `path` itself is left where it is.
fn copy_aside(path: &Path, tag: &str) -> std::io::Result<std::path::PathBuf> {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let name = path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut aside = path.with_file_name(format!("{name}.{tag}-{stamp}"));
    let mut n = 1;
    while aside.exists() {
        n += 1;
        aside = path.with_file_name(format!("{name}.{tag}-{stamp}-{n}"));
    }
    // On disk before the new package is placed: after a crash the old one is
    // still somewhere, even if the rename landed and the copy had not. And its
    // name in the folder (POSIX: a file's fsync does not sync the directory
    // entry that names it). A copy that is not all on disk is removed, so no
    // stray copy is left beside a package that was never replaced.
    let kept = std::fs::copy(path, &aside)
        .and_then(|_| std::fs::File::open(&aside)?.sync_all())
        .and_then(|_| sync_dir(&aside));
    if let Err(e) = kept {
        let _ = std::fs::remove_file(&aside);
        return Err(e);
    }
    Ok(aside)
}

/// `body` written (0600) to a file beside `path` and synced to disk, ready to
/// be renamed over it: the bytes reach the disk before the rename makes them
/// the package.
fn write_staged(path: &Path, body: &[u8]) -> std::io::Result<std::path::PathBuf> {
    let tmp = path.with_extension("placing");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    std::io::Write::write_all(&mut f, body)?;
    f.sync_all()?;
    Ok(tmp)
}

/// Sync `path`'s folder, so a rename in it reaches the disk before anything is
/// journaled about it.
pub(super) fn sync_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Write `body` to `path` (0600) through a file beside it, so a reader sees
/// the old package or the new one, never part of one. `hook` runs at each
/// stage (a test injects a failure there).
pub(super) fn place(
    path: &Path,
    body: &[u8],
    hook: &mut dyn FnMut(Stage) -> std::io::Result<()>,
) -> Result<(), ReplaceError> {
    let before = hook(Stage::BeforePlace)
        .and_then(|_| write_staged(path, body))
        .and_then(|tmp| std::fs::rename(&tmp, path));
    if let Err(e) = before {
        let _ = std::fs::remove_file(path.with_extension("placing"));
        return Err(ReplaceError::BeforeRename(e));
    }
    hook(Stage::AfterRename)
        .and_then(|_| sync_dir(path))
        .map_err(ReplaceError::SyncAfterRename)
}

/// Replace the package at `path` with `body`, keeping the old one at
/// `<path>.<tag>-<UTC time>`. `hook` runs at each [`Stage`]: after the old one
/// is kept and before the new one is written, and after the rename (a test
/// injects a failure or a crash there).
///
/// The old package is COPIED aside and the new one is renamed over it, so at
/// every moment, a crash included, `path` holds the old package or the new
/// one, never neither. A failure before the rename removes the copy, and the
/// old package is where it was ([`ReplaceError::BeforeRename`]). A failure
/// after it keeps the copy, and the new package is in place
/// ([`ReplaceError::AfterRename`]).
pub(super) fn replace_counterparty(
    path: &Path,
    body: &[u8],
    tag: &str,
    hook: &mut dyn FnMut(Stage) -> std::io::Result<()>,
) -> Result<std::path::PathBuf, ReplaceError> {
    let aside = copy_aside(path, tag).map_err(ReplaceError::CopyAside)?;
    let before = hook(Stage::BeforePlace)
        .and_then(|_| write_staged(path, body))
        .and_then(|tmp| std::fs::rename(&tmp, path));
    if let Err(e) = before {
        let _ = std::fs::remove_file(&aside);
        let _ = std::fs::remove_file(path.with_extension("placing"));
        return Err(ReplaceError::BeforeRename(e));
    }
    // The rename has landed: the new package is in place and the old one is
    // only in the aside copy, so the copy stays and the caller says so.
    if let Err(error) = hook(Stage::AfterRename).and_then(|_| sync_dir(path)) {
        return Err(ReplaceError::AfterRename { aside, error });
    }
    Ok(aside)
}

/// What a failed replacement of the partner's package says, by the state it
/// left (GB-191 when no package was held, else GB-184).
pub(super) fn replace_failed(them: &str, paths: &Paths, held: &Path, e: ReplaceError) -> Step {
    match e {
        ReplaceError::CopyAside(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fail(
                "GB-191",
                format!("no package held at {}; nothing was placed", paths.counterparty.display()),
                format!("run phase 5 again with them, the keys read aloud: goatbuilder federate {them} --from 5 --partner-key <key> --partner-ca-fingerprint <fp>"),
            )
        }
        ReplaceError::CopyAside(e) => {
            fail(
                "GB-184",
                format!("cannot write the working folder: {} could not be copied aside ({e}); nothing was placed", paths.counterparty.display()),
                "check the working folder is writable, then run phase 5 again",
            )
        }
        // SyncAfterRename is place()'s alone; replace_counterparty never returns it.
        ReplaceError::BeforeRename(e) | ReplaceError::SyncAfterRename(e) => {
            fail(
                "GB-184",
                format!("cannot write the working folder: {them}'s new package could not be placed at {} ({e}); the old one is still in place, and no copy of it was kept", paths.counterparty.display()),
                "check the working folder is writable, then run phase 5 again",
            )
        }
        ReplaceError::AfterRename { aside, error } => {
            fail(
                "GB-184",
                format!("{them}'s new package is in place at {} but the folder could not be synced ({error}), so it was not recorded as confirmed; the old one is kept at {}", paths.counterparty.display(), aside.display()),
                format!("check the working folder's disk, then run phase 5 again: it asks again about {them}'s held incoming package ({}), the one now in place", held.display()),
            )
        }
    }
}

/// Where replace_counterparty is (a test injects a failure or a crash there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The old package is copied aside; nothing is written yet.
    BeforePlace,
    /// The new package is renamed into place; the folder is not synced yet.
    AfterRename,
}

/// How replace_counterparty failed, by the state it left.
#[derive(Debug)]
pub(crate) enum ReplaceError {
    /// The old package could not be copied aside: nothing changed.
    CopyAside(std::io::Error),
    /// Before the rename: the old package is in place, the copy removed.
    BeforeRename(std::io::Error),
    /// After the rename: the NEW package is in place and the old one is kept
    /// at `aside`; the folder's sync failed, so the rename may not survive a
    /// crash.
    AfterRename {
        aside: std::path::PathBuf,
        error: std::io::Error,
    },
    /// place() after the rename: the bytes given are in place, the folder's
    /// sync failed (no copy aside: place keeps none).
    SyncAfterRename(std::io::Error),
}

/// The package digest the last confirmation of this peering names, and its
/// `issued` date when it was readable: the keys confirmation of phase 5, a
/// partner-package confirmation (ADR 1229), a re-binding of their signing key
/// (ADR 1289), or the migration record a build writes for a peering confirmed
/// before it recorded the package. The most
/// recent of them, in journal order. `None` before their key is bound.
pub fn confirmed_package(st: &State) -> Option<(String, Option<String>)> {
    let nonempty = |v: Option<&String>| v.filter(|d| !d.is_empty()).cloned();
    st.confirmations
        .iter()
        .rev()
        .filter(|c| c.phase == 5)
        .find_map(|c| match c.kind.as_str() {
            "keys" => nonempty(c.values.get("partner_package"))
                .map(|d| (d, nonempty(c.values.get("partner_package_issued")))),
            "partner-package" | MIGRATED | REBOUND => {
                Some((c.bound_to.clone(), nonempty(c.values.get("issued"))))
                    .filter(|(d, _)| !d.is_empty())
            }
            _ => None,
        })
}

/// The journal kind of the migration record.
pub const MIGRATED: &str = "partner-package-recorded";

/// The code for a held package that cannot be read when a peering confirmed
/// before this build is recorded (ADR 1229 migration).
pub const UNREADABLE_HELD: &str = "GB-310";

/// A peering whose phase 5 was confirmed by a build that did not record the
/// package: record the package held now as the confirmed one, journaled as a
/// migration, not as a person's confirmation. Stops (GB-310) when the held
/// package cannot be read. `None` when there is nothing to record.
pub fn migrate(paths: &Paths, st: &mut State, run: &str) -> Option<Step> {
    let keys = st
        .confirmations
        .iter()
        .any(|c| c.kind == "keys" && c.phase == 5);
    if !keys || confirmed_package(st).is_some() {
        return None;
    }
    let them = st.peering.clone();
    let bytes = match std::fs::read(&paths.counterparty) {
        Ok(b) => b,
        Err(e) => {
            return Some(fail(
                UNREADABLE_HELD,
                format!(
                    "the package held for {them} cannot be read, so it cannot be recorded as confirmed ({}: {e}); nothing ran",
                    paths.counterparty.display()
                ),
                format!("put the package confirmed with {them} back at {}, or run phase 5 again with them: goatbuilder federate {them} --from 5", paths.counterparty.display()),
            ))
        }
    };
    let digest = sha256(&bytes);
    let when = issued(&bytes);
    let mut values = BTreeMap::from([
        ("partner".to_string(), them.clone()),
        ("digest".to_string(), digest.clone()),
    ]);
    if let Some(d) = &when {
        values.insert("issued".to_string(), d.clone());
    }
    st.record_migration(run, 5, MIGRATED, &digest, values);
    Some(Step {
        rows: vec![
            ok(
                "partner-package",
                format!(
                    "recorded the package held for {them} ({digest}{}) as the one confirmed: phase 5 was confirmed by a build that did not record it. A migration, not a confirmation; from now on a package older than it is refused and compose checks it",
                    when.map(|d| format!(", issued {d}")).unwrap_or_else(|| ", no readable issued date".into())
                ),
            ),
            // No person confirmed this package: its digest is read aloud at the next call.
            ok(
                "partner-package-digest",
                format!("the digest recorded without a person, {}: compare it with the partner at the next call", groups(&digest)),
            ),
        ],
        verdict: Verdict::Continue,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    // ---- ADR 1229 fixes: the counterparty is never missing, the confirmed bytes
    // ---- are placed, older peerings are recorded, and compose checks the digest.

    /// Item 1: a failure, or a crash, between keeping the old package and placing
    /// the new one leaves the old package where it was, never no package.
    #[test]
    fn an_interrupted_replacement_leaves_the_old_package_in_place() {
        let (w, _st) = bound();
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        let r = replace_counterparty(&w.paths.counterparty, &new, "previous", &mut |at| {
            if at == Stage::BeforePlace {
                Err(std::io::Error::other("injected between the two steps"))
            } else {
                Ok(())
            }
        });
        assert!(r.is_err());
        assert_eq!(
            std::fs::read(&w.paths.counterparty).unwrap(),
            old,
            "a failure leaves the old package in place"
        );
        // A crash at the same point: the process dies there.
        let path = w.paths.counterparty.clone();
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = replace_counterparty(&path, &new, "previous", &mut |at| {
                if at == Stage::BeforePlace {
                    panic!("crash between the two steps")
                } else {
                    Ok(())
                }
            });
        }));
        assert!(crashed.is_err());
        assert_eq!(
            std::fs::read(&w.paths.counterparty).unwrap(),
            old,
            "a crash leaves the old package in place"
        );
        // And when nothing interrupts it: the new one is placed, the old one kept.
        replace_counterparty(&w.paths.counterparty, &new, "previous", &mut |_| Ok(())).unwrap();
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), new);
        assert!(previous_copies(&w)
            .iter()
            .any(|p| std::fs::read(p).unwrap() == old));
    }

    /// Owner's read, defect 1: a failure AFTER the rename (the folder's sync)
    /// leaves the NEW package in place, so the old one must stay kept aside, and
    /// the error must say that state, not "nothing placed".
    #[test]
    fn a_failure_after_the_rename_keeps_the_old_package_aside_and_says_the_new_one_is_in_place() {
        let (w, _st) = bound();
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        let r = replace_counterparty(&w.paths.counterparty, &new, "previous", &mut |at| {
            if at == Stage::AfterRename {
                Err(std::io::Error::other("injected after the rename"))
            } else {
                Ok(())
            }
        });
        match r {
            Err(ReplaceError::AfterRename { aside, .. }) => {
                assert_eq!(
                    std::fs::read(&aside).unwrap(),
                    old,
                    "the old package is kept aside"
                );
            }
            other => panic!("expected AfterRename, got {other:?}"),
        }
        assert_eq!(
            std::fs::read(&w.paths.counterparty).unwrap(),
            new,
            "the new package is in place"
        );
        assert!(previous_copies(&w)
            .iter()
            .any(|p| std::fs::read(p).unwrap() == old));
    }

    /// The by-hand placement (no copy aside): a failure after the rename is
    /// told apart from one before it, since the bytes given are then in place.
    /// What each failed replacement says is the state it left (the owner's
    /// read of bbedc23a: a message that tells the truth). Before the rename
    /// the old package is still in place and no copy is kept.
    #[test]
    fn each_failed_replacement_says_the_state_it_left() {
        let w = world();
        let held = w.paths.work.join(INCOMING);
        let say = |e| {
            let step = replace_failed("xab", &w.paths, &held, e);
            step.rows
                .iter()
                .map(|r| format!("{} {}", r.detail, r.fix.clone().unwrap_or_default()))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let before = say(ReplaceError::BeforeRename(std::io::Error::other("x")));
        assert!(before.contains("the old one is still in place"), "{before}");
        assert!(!before.contains("kept aside"), "{before}");
        let after = say(ReplaceError::AfterRename {
            aside: w.paths.work.join("theirs.canonical.json.previous-1"),
            error: std::io::Error::other("x"),
        });
        assert!(
            after.contains("new package is in place")
                && after.contains("previous-1")
                && after.contains(INCOMING),
            "{after}"
        );
        let copy = say(ReplaceError::CopyAside(std::io::Error::other("x")));
        assert!(copy.contains("nothing was placed"), "{copy}");
    }

    #[test]
    fn a_by_hand_placement_tells_a_failure_after_the_rename_from_one_before_it() {
        let w = world();
        let new = package("xab", &w.their_fp, Some(ROTATED), "xab");
        let r = place(&w.paths.counterparty, &new, &mut |at| {
            if at == Stage::AfterRename {
                Err(std::io::Error::other("injected after the rename"))
            } else {
                Ok(())
            }
        });
        assert!(matches!(r, Err(ReplaceError::SyncAfterRename(_))), "{r:?}");
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), new);
        let before = std::fs::read(&w.paths.counterparty).unwrap();
        let r = place(&w.paths.counterparty, b"other", &mut |at| {
            if at == Stage::BeforePlace {
                Err(std::io::Error::other("injected before"))
            } else {
                Ok(())
            }
        });
        assert!(matches!(r, Err(ReplaceError::BeforeRename(_))), "{r:?}");
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), before);
    }

    /// Item 3: the package held for a peering confirmed before this build is
    /// recorded once, as a migration (not a person's confirmation), and from
    /// then on an older package copied over it is refused.
    #[test]
    fn a_peering_confirmed_before_1229_records_its_held_package_as_a_migration() {
        let (w, mut st) = bound_before_1229();
        let held = std::fs::read(&w.paths.counterparty).unwrap();
        assert!(confirmed_package(&st).is_none());
        let step = migrate(&w.paths, &mut st, "r2").expect("a migration is recorded");
        assert_eq!(code(&step), "continue");
        let (digest, issued) = confirmed_package(&st).expect("recorded");
        assert_eq!(digest, sha256(&held));
        assert_eq!(issued.as_deref(), Some("2026-09-05"));
        let c = st.confirmations.last().unwrap();
        assert_eq!(
            c.how, "migration",
            "journaled as a migration, not a person's confirmation"
        );
        assert!(migrate(&w.paths, &mut st, "r3").is_none(), "recorded once");
        let older = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(EARLIER));
        std::fs::write(&w.paths.counterparty, &older).unwrap();
        let mut s = surface(flag(&sha256(&older)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), OLDER);
    }

    #[test]
    fn a_held_package_that_cannot_be_read_stops_the_migration_with_gb_310() {
        let (w, mut st) = bound_before_1229();
        std::fs::remove_file(&w.paths.counterparty).unwrap();
        let step = migrate(&w.paths, &mut st, "r2").expect("a stop");
        assert_eq!(code(&step), UNREADABLE_HELD);
        assert!(matches!(step.verdict, Verdict::Fail(_)));
        assert!(confirmed_package(&st).is_none(), "nothing recorded");
    }

    #[test]
    fn a_migrated_package_with_no_readable_date_records_none_and_asks_order_unknown() {
        let (w, mut st) = bound_before_1229();
        // A held package whose issued date cannot be read.
        let mut held: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&w.paths.counterparty).unwrap()).unwrap();
        held["issued"] = serde_json::Value::String("not a date".into());
        std::fs::write(&w.paths.counterparty, serde_json::to_vec(&held).unwrap()).unwrap();
        assert_eq!(code(&migrate(&w.paths, &mut st, "r2").unwrap()), "continue");
        let (_, issued) = confirmed_package(&st).unwrap();
        assert_eq!(issued, None);
        assert!(
            !st.confirmations
                .last()
                .unwrap()
                .values
                .values()
                .any(|v| v.is_empty()),
            "never journals an empty value"
        );
        // Item 4(b): a newer package, held date unknown: asked, saying the order is unknown.
        let new = package_issued("xab", &w.their_fp, Some(ROTATED), "xab", Some(LATER));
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
            text.contains("order unknown: the package held has no readable issued date"),
            "{text}"
        );
    }

    #[test]
    fn a_new_signing_key_is_bound_with_both_values_by_flag() {
        let (w, mut st, new, d) = rekey_waiting();
        let old = std::fs::read(&w.paths.counterparty).unwrap();
        let mut s = surface(rebind_values(Some(key_of(&NEW_SEED)), Some(d.clone())), &[]);
        let step = incoming_step(&w, &mut s, &mut st);
        assert_eq!(code(&step), "continue", "{}", said(&step));
        // Placed, the old package kept aside.
        assert_eq!(std::fs::read(&w.paths.counterparty).unwrap(), new);
        let kept = previous_copies(&w);
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read(&kept[0]).unwrap(), old);
        // The keyring line for the partner holds the new key; ours is kept.
        assert_eq!(
            keyring_key(&w.paths.keyring, "xab"),
            Some(key_of(&NEW_SEED))
        );
        assert!(keyring_key(&w.paths.keyring, "xaa").is_some());
        let ring = std::fs::read_to_string(&w.paths.keyring).unwrap();
        assert_eq!(
            ring.lines().filter(|l| l.starts_with("xab=")).count(),
            1,
            "{ring}"
        );
        // The rekey files are gone.
        assert!(!w.paths.work.join(REKEY_FILE).exists());
        assert!(!w.paths.work.join(REKEY_KEY_FILE).exists());
        // Journaled: the old key, the new key, the digest, and how each was given.
        let c = st
            .confirmations
            .iter()
            .find(|c| c.kind == REBOUND_KIND)
            .expect("journaled as partner-key-rebound");
        assert_eq!(
            (c.phase, c.how.as_str(), c.bound_to.as_str()),
            (5, "flag", d.as_str())
        );
        assert_eq!(c.values["old_key"], w.their_key);
        assert_eq!(c.values["new_key"], key_of(&NEW_SEED));
        assert_eq!(c.values["digest"], d);
        assert_eq!(c.values["new_key_how"], "flag");
        assert_eq!(c.values["digest_how"], "flag");
        // Nothing more to ask.
        let mut s = surface(rebind_values(Some(key_of(&NEW_SEED)), Some(d.clone())), &[]);
        assert!(incoming_step_opt(&w, &mut s, &mut st).is_none());
    }
}
