//! The agreement digest compared after phase 6, and the guards that read it.

use super::*;

/// The partner's CA set phase 5 confirmed, for the directory step to place
/// (ADR 1242): the values given in this run, else the set the last keys
/// confirmation recorded; empty before any. Each as `sha256:<hex>`, lower
/// case, the way a package names it; a value that is not one is left out
/// (phase 5 refuses it itself).
pub fn confirmed_ca_set(values: &Values, st: Option<&State>) -> Vec<String> {
    let norm = |v: &String| -> Option<String> {
        let s: String = v.chars().filter(|c| !c.is_whitespace()).collect();
        let hex = s.strip_prefix("sha256:").unwrap_or(&s).to_ascii_lowercase();
        (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| format!("sha256:{hex}"))
    };
    if !values.partner_ca_fingerprint.is_empty() {
        return values
            .partner_ca_fingerprint
            .iter()
            .filter_map(norm)
            .collect();
    }
    let Some(keys) = st.and_then(|st| {
        st.confirmations
            .iter()
            .rev()
            .find(|c| c.kind == "keys" && c.phase == 5)
    }) else {
        return Vec::new();
    };
    ["partner_ca_fingerprint", "partner_ca_fingerprint_next"]
        .iter()
        .filter_map(|k| keys.values.get(*k).and_then(norm))
        .collect()
}

/// Whether the last keys confirmation holds for the partner's package `bytes`:
/// the key the keyring binds and the package's CA fingerprint are the ones it
/// names. `None` when no keys confirmation is journaled (keys bound by hand).
/// The CA a package announces as its next, read only from a v2 package
/// (`identity.ca_fingerprint_next`; ADR 1242). A v1 package's grammar has no
/// such member, so a v1 package carrying one names no next CA.
pub(super) fn next_ca(pkg: &serde_json::Value) -> Option<String> {
    (field(pkg, &["spec"]).as_deref() == Some("federation-package/v2"))
        .then(|| field(pkg, &["identity", "ca_fingerprint_next"]))
        .flatten()
}

/// Whether a recorded next-CA fingerprint and a package's agree: both absent,
/// or the same value.
fn same_next(recorded: Option<&String>, package: Option<&String>) -> bool {
    match (recorded.filter(|v| !v.is_empty()), package) {
        (None, None) => true,
        (Some(a), Some(b)) => prompt::same_value(a, b),
        _ => false,
    }
}

/// The partner's verifying key as last confirmed: by the keys confirmation,
/// or by a re-binding journaled after it (ADR 1289). `None` before either.
fn confirmed_partner_key(st: &State) -> Option<String> {
    st.confirmations
        .iter()
        .rev()
        .filter(|c| c.phase == 5)
        .find_map(|c| match c.kind.as_str() {
            "keys" => Some(c.values.get("partner_key").cloned().unwrap_or_default()),
            REBOUND => Some(c.values.get("new_key").cloned().unwrap_or_default()),
            _ => None,
        })
        .filter(|k| !k.is_empty())
}

fn partner_keys_hold(paths: &Paths, st: &State, bytes: &[u8]) -> Option<bool> {
    let keys = st
        .confirmations
        .iter()
        .rev()
        .find(|c| c.kind == "keys" && c.phase == 5)?;
    // With a keys confirmation journaled, a package that cannot be read for its
    // keys (not JSON, or a sovereign id that is not a plain id) does not hold:
    // fail closed.
    let Some(theirs) = serde_json::from_slice::<serde_json::Value>(bytes).ok() else {
        return Some(false);
    };
    let Some(them) = field(&theirs, &["sovereign_id"]).filter(|id| plain_id(id)) else {
        return Some(false);
    };
    let got = |k: &str| keys.values.get(k).filter(|v| !v.is_empty());
    // The key exactly (base64); the fingerprint as hex (same_value).
    let key_same = matches!((confirmed_partner_key(st), keyring_key(&paths.keyring, &them)), (Some(a), Some(b)) if a.trim() == b.trim());
    let fp_same = matches!((got("partner_ca_fingerprint"), field(&theirs, &["identity", "ca_fingerprint"])), (Some(a), Some(b)) if prompt::same_value(a, &b))
        && same_next(
            keys.values.get("partner_ca_fingerprint_next"),
            next_ca(&theirs).as_ref(),
        );
    Some(key_same && fp_same)
}

/// Before any phase after 5: the package on disk is the one the last
/// confirmation names (GB-191, naming phase 5), whatever phase the run
/// started from. `None` when it is, or before their key is bound.
pub fn compose_guard(paths: &Paths, st: &State, phase: u32) -> Option<Step> {
    let (want, _) = confirmed_package(st)?;
    let them = st.peering.clone();
    let fix = format!("run phase 5 again, which asks about a package that changed: goatbuilder federate {them} --from 5");
    match std::fs::read(&paths.counterparty) {
        Ok(b) if sha256(&b) == want => partner_keys_hold(paths, st, &b).filter(|held| !held).map(|_| {
            fail(
                "GB-191",
                format!(
                    "the partner's package at {} was confirmed at phase 5, but the keys confirmed there do not hold for it: its CA fingerprint, or the key the keyring binds, is not the one read aloud; phase {phase} did not run",
                    paths.counterparty.display()
                ),
                format!("confirm the keys again with them on the call: goatbuilder federate {them} --from 5 --partner-key <key> --partner-ca-fingerprint <fp>"),
            )
        }),
        Ok(b) => Some(fail(
            "GB-191",
            format!(
                "{} holds package {}, not the one confirmed at phase 5 ({want}); it changed after phase 5, so phase {phase} did not run",
                paths.counterparty.display(),
                sha256(&b)
            ),
            fix,
        )),
        Err(e) => Some(fail(
            "GB-191",
            format!(
                "{} cannot be read ({e}); the package confirmed at phase 5 is {want}, so phase {phase} did not run",
                paths.counterparty.display()
            ),
            fix,
        )),
    }
}

/// [`compose_guard`] for `goatbuilder federate compose` run as a verb: each
/// package given that lies in a peering's working folder (one with a run
/// journal), other than our own half there, must be the one confirmed at phase 5
/// in that journal, with the keys confirmed for it. A package outside any such
/// folder is composed as before. Refused with GB-191.
pub fn compose_verb_guard(packages: &[&Path]) -> anyhow::Result<()> {
    for p in packages {
        if p.file_name().and_then(|n| n.to_str()) == Some("ours.canonical.json") {
            continue;
        }
        let dir = match p.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        let Some(st) = State::read(dir)? else {
            continue;
        };
        let mut paths = Paths::new(&dir.display().to_string());
        paths.counterparty = p.to_path_buf();
        if let Some(step) = compose_guard(&paths, &st, 6) {
            let detail = match &step.verdict {
                Verdict::Fail(d) | Verdict::Stop(d) => d.clone(),
                Verdict::Continue => String::new(),
            };
            let detail = detail
                .strip_prefix("GB-191: ")
                .unwrap_or(&detail)
                .to_string();
            return Err(goat_errors::coded(
                "GB-191",
                format!("goatbuilder federate compose: {detail}"),
            )
            .into());
        }
    }
    Ok(())
}

/// Whether the agreement on disk is the one whose digest was compared with
/// the partner at phase 6 (journaled as the agreement confirmation).
/// The command that compares the agreement digest (phase 6 alone), with the
/// run's scope: `--env`, and `--edge-group` and `--work` when not the
/// defaults; `--yes` when there is no terminal (GB-008).
pub fn agreement_command(
    with: &str,
    env: Option<&str>,
    edge_group: &str,
    work: &Path,
    digest: &str,
    yes: bool,
) -> String {
    let mut c = format!("goatbuilder federate {with}");
    if let Some(e) = env.filter(|e| !e.is_empty()) {
        c.push_str(&format!(" --env {e}"));
    }
    if edge_group != format!("{with}_edge") {
        c.push_str(&format!(" --edge-group {edge_group}"));
    }
    if work != Path::new(&format!("/var/lib/goat-federation/{with}")) {
        c.push_str(&format!(" --work {}", work.display()));
    }
    c.push_str(&format!(" --from 6 --to 6 --agreement-digest {digest}"));
    if yes {
        c.push_str(" --yes");
    }
    c
}

/// The agreement in place, when its digest has not been compared with the
/// partner: its digest. None when it was, or there is no agreement yet.
pub fn agreement_unconfirmed(paths: &Paths, st: &State) -> Option<String> {
    let d = sha256(&std::fs::read(&paths.agreement).ok()?);
    st.confirmed("agreement", 6, &d).is_none().then_some(d)
}

pub fn agreement_unchanged(paths: &Paths, st: &State) -> bool {
    std::fs::read(&paths.agreement)
        .map(|b| st.confirmed("agreement", 6, &sha256(&b)).is_some())
        .unwrap_or(false)
}

/// After a new package from the partner is confirmed and placed (ADR 1229):
/// whether the keys confirmation journaled before still holds for it. True
/// when the last keys confirmation, or a re-binding after it (ADR 1289), names
/// the partner key the keyring binds,
/// the CA fingerprint the placed package carries, and our own verifying key
/// and CA fingerprint as they are now. Then confirmation 1 is not asked
/// again: the digest compared on the call was the new question.
/// The CA fingerprints a partner's package names: its current CA and, on v2,
/// the next CA it announces.
fn fps_named(pkg: &serde_json::Value) -> Vec<String> {
    field(pkg, &["identity", "ca_fingerprint"])
        .into_iter()
        .chain(next_ca(pkg))
        .collect()
}

pub fn keys_unchanged(paths: &Paths, st: &State) -> bool {
    let Some(keys) = st
        .confirmations
        .iter()
        .rev()
        .find(|c| c.kind == "keys" && c.phase == 5)
    else {
        return false;
    };
    let got = |k: &str| keys.values.get(k).filter(|v| !v.is_empty());
    let read = |p: &Path| -> Option<serde_json::Value> {
        serde_json::from_slice(&std::fs::read(p).ok()?).ok()
    };
    let (Some(theirs), Some(ours)) = (read(&paths.counterparty), read(&paths.ours)) else {
        return false;
    };
    let Some(them) = field(&theirs, &["sovereign_id"]).filter(|id| plain_id(id)) else {
        return false;
    };
    let seed = paths
        .signing
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    // Verifying keys are base64, where case is part of the value: compared exactly.
    // Fingerprints are hex: compared as same_value does (case and a sha256: prefix).
    let partner_same = matches!((confirmed_partner_key(st), keyring_key(&paths.keyring, &them)), (Some(a), Some(b)) if a.trim() == b.trim());
    let exact = [("our_key", our_verifying_key(&seed).ok())];
    let hex = [
        (
            "partner_ca_fingerprint",
            field(&theirs, &["identity", "ca_fingerprint"]),
        ),
        (
            "our_ca_fingerprint",
            field(&ours, &["identity", "ca_fingerprint"]),
        ),
    ];
    let keys_same = partner_same
        && exact
            .iter()
            .all(|(k, v)| matches!((got(k), v), (Some(a), Some(b)) if a.trim() == b.trim()));
    let fps_same = hex
        .iter()
        .all(|(k, v)| matches!((got(k), v), (Some(a), Some(b)) if prompt::same_value(a, b)))
        && same_next(
            keys.values.get("partner_ca_fingerprint_next"),
            next_ca(&theirs).as_ref(),
        )
        && same_next(
            keys.values.get("our_ca_fingerprint_next"),
            next_ca(&ours).as_ref(),
        );
    // And their CA certificate file carries exactly the set confirmed, as the
    // normal path checks it: one certificate per fingerprint, those ones.
    let ca_same = match (
        got("partner_ca_fingerprint"),
        std::fs::read(&paths.their_ca),
    ) {
        (Some(fp), Ok(pem)) => {
            let Ok(fps) = pem_fingerprints_strict(&pem) else {
                return false;
            };
            let mut want: Vec<&String> = vec![fp];
            want.extend(got("partner_ca_fingerprint_next"));
            fps.len() == want.len()
                && want
                    .iter()
                    .all(|w| fps.iter().any(|f| prompt::same_value(f, w)))
        }
        _ => false,
    };
    // A CA the record names as distrusted ends the fast path; the normal path
    // then refuses it by name. A record that cannot be read ends it too.
    let set: Vec<String> = fps_named(&theirs);
    let trusted = matches!(distrusted_in(paths, &set), Ok(None));
    keys_same && fps_same && ca_same && trusted
}

/// After compose (phase 6): the agreement digest, compared with the partner.
pub fn agreement(paths: &Paths, s: &mut Surface, st: &mut State, run: &str) -> Step {
    let bytes = match std::fs::read(&paths.agreement) {
        Ok(b) => b,
        Err(e) => {
            return fail(
                "GB-191",
                format!(
                    "compose passed but {} cannot be read: {e}",
                    paths.agreement.display()
                ),
                "run phase 6 again",
            )
        }
    };
    let digest = sha256(&bytes);
    // The same agreement, its digest already compared with the partner: not a
    // new question. A transport rotation recomposes it unchanged, since the
    // agreement carries no WireGuard key (ADR 1229; key-rotation design, K4).
    if s.values.agreement_digest.is_none() {
        if let Some(c) = st.confirmed("agreement", 6, &digest) {
            return Step {
                rows: vec![ok(
                    "confirm",
                    format!("agreement digest {digest} was confirmed with the partner before ({}, run {}): the agreement is unchanged, so it is not asked again", c.how, c.run),
                )],
                verdict: Verdict::Continue,
            };
        }
    }
    let interactive = s.values.ask && s.asker().interactive();
    let how = match s.values.agreement_digest.clone() {
        Some(v) if prompt::same_value(&v, &digest) => "flag",
        Some(v) => {
            return fail(
                "GB-191",
                format!("--agreement-digest {v} is not this agreement's digest {digest}"),
                "compare digests with the partner; `goat federate diff` names the field that differs",
            )
        }
        None if interactive => {
            s.asker().say(&format!("\nPhase 6: compare the agreement digest\n  Read it to the partner and listen to theirs:\n    {}\n", groups(&digest)));
            if !prompt::is_yes(&s.asker().ask("Is theirs the same? Type yes, or press Enter to stop:")) {
                return stop("the agreement digest was not confirmed", "compare digests with the partner, then run the same command again");
            }
            "terminal"
        }
        None => {
            return stop(
                format!("waiting for the agreement digest to be compared: read {digest} to the partner, then pass --agreement-digest (or --confirm at a terminal)"),
                "run the same command again with --agreement-digest",
            )
        }
    };
    st.confirm(
        run,
        6,
        "agreement",
        how,
        &digest,
        BTreeMap::from([("digest".to_string(), digest.clone())]),
    );
    Step {
        rows: vec![ok(
            "confirm",
            format!("agreement digest {digest} confirmed with the partner ({how})"),
        )],
        verdict: Verdict::Continue,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// A new package with another CA fingerprint is confirmed and placed, and
    /// the run stops for the keys (exit 0). A resume past phase 5 must not
    /// compose it before that fingerprint is confirmed: the package matches the
    /// digest confirmed, but the keys confirmation does not hold for it.
    #[test]
    fn compose_refuses_a_placed_package_whose_keys_were_not_confirmed_again() {
        let (w, mut st) = bound();
        let other_fp = format!("sha256:{}", "ab".repeat(32));
        let new = package_issued("xab", &other_fp, Some(ROTATED), "xab", Some(LATER));
        std::fs::write(w.paths.work.join(INCOMING), &new).unwrap();
        let mut s = surface(flag(&sha256(&new)), &[]);
        assert_eq!(code(&incoming_step(&w, &mut s, &mut st)), "continue");
        assert!(!keys_unchanged(&w.paths, &st));
        let step =
            compose_guard(&w.paths, &st, 6).expect("refused until the keys are confirmed again");
        assert_eq!(code(&step), "GB-191");
        let text: String = step
            .rows
            .iter()
            .map(|r| r.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("phase 5") && text.contains("CA fingerprint"),
            "{text}"
        );
        // Keys bound by hand (no keys confirmation journaled): only the digest is checked.
        let (w2, mut st2) = bound();
        st2.confirmations.retain(|c| c.kind != "keys");
        st2.confirm(
            "r",
            5,
            "partner-package",
            "flag",
            &sha256(&std::fs::read(&w2.paths.counterparty).unwrap()),
            BTreeMap::new(),
        );
        assert!(compose_guard(&w2.paths, &st2, 6).is_none());
    }

    fn pem_of(der: &[u8]) -> String {
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            base64::engine::general_purpose::STANDARD.encode(der)
        )
    }

    /// backout 1: the skip path vouches for what the normal path checks: their CA
    /// certificate on disk carries exactly the fingerprint confirmed.
    #[test]
    fn keys_unchanged_requires_their_ca_file_to_carry_exactly_the_confirmed_fingerprint() {
        let (w, st) = bound();
        assert!(keys_unchanged(&w.paths, &st));
        let original = std::fs::read(&w.paths.their_ca).unwrap();
        std::fs::write(&w.paths.their_ca, pem_of(b"another-ca-der")).unwrap();
        assert!(!keys_unchanged(&w.paths, &st), "another certificate");
        let mut two = original.clone();
        two.extend_from_slice(pem_of(b"another-ca-der").as_bytes());
        std::fs::write(&w.paths.their_ca, two).unwrap();
        assert!(
            !keys_unchanged(&w.paths, &st),
            "the confirmed one and another"
        );
        std::fs::remove_file(&w.paths.their_ca).unwrap();
        assert!(!keys_unchanged(&w.paths, &st), "none");
    }

    /// backout 2: verifying keys are base64, where case is part of the value:
    /// compared exactly, never case-folded.
    #[test]
    fn verifying_keys_are_compared_exactly() {
        let swap = |k: &str| -> String {
            k.chars()
                .map(|c| {
                    if c.is_ascii_lowercase() {
                        c.to_ascii_uppercase()
                    } else {
                        c.to_ascii_lowercase()
                    }
                })
                .collect()
        };
        for key in ["partner_key", "our_key"] {
            let (w, mut st) = bound();
            let c = st
                .confirmations
                .iter_mut()
                .find(|c| c.kind == "keys")
                .unwrap();
            let v = c.values[key].clone();
            assert_ne!(swap(&v), v);
            c.values.insert(key.to_string(), swap(&v));
            assert!(!keys_unchanged(&w.paths, &st), "{key} differs in case only");
            if key == "partner_key" {
                assert!(
                    compose_guard(&w.paths, &st, 6).is_some(),
                    "{key}: compose refuses it"
                );
            }
        }
    }
}
