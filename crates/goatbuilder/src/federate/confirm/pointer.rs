//! The pointer to the confirmed package, and the one held before it.

use super::*;

/// The package the directory held back: their single pointer named it
/// because they host no package for us, so it may be the package of another
/// of their peerings (the directory step saved it at
/// `<work>/theirs.pointer.json`). It is held when this run's directory step
/// wrote it and nothing is placed, or when it is placed and was never
/// confirmed. `None` when nothing is held.
fn held_pointer(
    paths: &Paths,
    st: &State,
    since: Option<std::time::SystemTime>,
) -> Option<Vec<u8>> {
    let file = paths.work.join("theirs.pointer.json");
    let body = std::fs::read(&file).ok()?;
    match std::fs::read(&paths.counterparty) {
        Ok(placed) if placed == body => st
            .confirmed("pointer-package", 5, &sha256(&body))
            .is_none()
            .then_some(body),
        Ok(_) => None,
        Err(_) => {
            let fresh = match (since, std::fs::metadata(&file).and_then(|m| m.modified())) {
                (Some(t), Ok(m)) => m >= t,
                _ => true,
            };
            fresh.then_some(body)
        }
    }
}

/// Phase 5, after the directory step: when it held back a package their
/// pointer named, a person confirms it is the package for this peering (or
/// `--place-pointer-package <its digest>`), and `rerun` runs the directory
/// step again with FED_DIRECTORY_PLACE_POINTER_PACKAGE=1, which places it
/// and fetches the CA and bundle it vouches for. What it placed must be the
/// package confirmed. `None` when nothing is held.
pub fn pointer(
    paths: &Paths,
    s: &mut Surface,
    st: &mut State,
    run: &str,
    since: Option<std::time::SystemTime>,
    rerun: &dyn Fn() -> bool,
) -> Option<Step> {
    let body = held_pointer(paths, st, since)?;
    let digest = sha256(&body);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let them = field(&v, &["sovereign_id"]).unwrap_or_else(|| "(no sovereign_id)".into());
    let expires = field(&v, &["expires"]).unwrap_or_default();
    let interactive = s.values.ask && s.asker().interactive();
    let text = format!(
        "\nPhase 5: the directory held back a package\n  {them} hosts no package for us, so the directory fetched the package their\n  single pointer names. It may be the package of another of {them}'s peerings,\n  signed by the same key. Confirm on the call that it is the package for this one.\n    sovereign id:  {them}\n    expires:       {expires}\n    digest:        {}\n    saved at:      {}\n",
        groups(&digest),
        paths.work.join("theirs.pointer.json").display()
    );
    let how = match s.values.pointer_package.clone() {
        Some(d) if prompt::same_value(&d, &digest) => "flag",
        Some(d) => {
            return Some(fail(
                "GB-191",
                format!(
                "--place-pointer-package {d} is not the digest of the package held back ({digest})"
            ),
                "read the digest again with the partner; a different package arrived",
            ))
        }
        None if interactive => {
            s.asker().say(&text);
            if !prompt::is_yes(&s.asker().ask("Is this the package for this peering? Type yes to place it, or press Enter to stop:")) {
                return Some(stop("the package their pointer names was not confirmed; nothing was placed", "ask them to publish a package for us, or run again once it is confirmed on the call"));
            }
            "terminal"
        }
        None => {
            let mut step = stop(
                format!("the package their pointer names is held back: confirm on the call that it is the package for this peering, then pass --place-pointer-package {digest}"),
                "run the same command again with the flag, or ask them to publish a package for us",
            );
            step.rows.insert(0, ok("pointer-package", text));
            return Some(step);
        }
    };
    // Placed already (an earlier run placed it and never confirmed it):
    // the confirmation is all that was missing. Otherwise the directory step
    // places it now; what it placed must be what was confirmed, or it is
    // taken away again with the CA and bundle it brought.
    if std::fs::read(&paths.counterparty).ok().as_deref() != Some(body.as_slice()) {
        let brought = [
            paths.counterparty.clone(),
            paths.their_ca.clone(),
            paths.work.join("theirs.spiffe-bundle"),
        ];
        let before: Vec<bool> = brought.iter().map(|p| p.exists()).collect();
        let placed =
            rerun() && std::fs::read(&paths.counterparty).ok().as_deref() == Some(body.as_slice());
        if !placed {
            for (p, was) in brought.iter().zip(before) {
                if !was {
                    let _ = std::fs::remove_file(p);
                }
            }
            return Some(fail(
                "GB-191",
                format!("the directory step did not place the confirmed package {digest} at {}; what it placed instead was taken away", paths.counterparty.display()),
                "run phase 5 again; if their pointer now names another package, confirm that one",
            ));
        }
    }
    st.confirm(
        run,
        5,
        "pointer-package",
        how,
        &digest,
        BTreeMap::from([
            ("partner".to_string(), them.clone()),
            ("digest".to_string(), digest.clone()),
        ]),
    );
    Some(Step { rows: vec![ok("confirm", format!("the package {them}'s pointer names was confirmed for this peering ({how}) and placed"))], verdict: Verdict::Continue })
}
