//! Edits to the pin table: setting a deviation, folding and moving a fleet.

use super::*;

// --- the typed edits the drivers make (release, fastlane) ------------------------------
//
// fleet-pins.yaml's comments are load-bearing review context, so the table is
// edited as TEXT, block by block, exactly as rc.sh and fastlane.sh edit it:
// the component's block is the lines from `  <comp>:` to the next `  <name>:`.

pub(super) fn component_block(s: &str, comp: &str) -> Option<(usize, usize)> {
    let head = format!("  {comp}:\n");
    let start = if s.starts_with(&head) {
        Some(0)
    } else {
        s.find(&format!("\n{head}")).map(|i| i + 1)
    }?;
    let after = start + head.len();
    let re = regex::Regex::new(r"(?m)^  [A-Za-z0-9_-]+:\n").unwrap();
    let end = re
        .find(&s[after..])
        .map(|m| after + m.start())
        .unwrap_or(s.len());
    Some((start, end))
}

/// Drop goatnet `g`'s VALUE deviation (its `      g:` line followed by a
/// `        value:` line, through the line before the next 6-space key).
pub(super) fn drop_value_deviation(block: &str, g: &str) -> String {
    let lines: Vec<&str> = block.split_inclusive('\n').collect();
    // The entry ends at the next line indented six spaces or fewer: the next
    // goatnet's entry, or a row key after the map (source_commit:, exempt:).
    let key_re = regex::Regex::new(r"^ {0,6}\S").unwrap();
    let mut out = String::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i] == format!("      {g}:\n")
            && i + 1 < lines.len()
            && lines[i + 1].starts_with("        value:")
        {
            i += 1;
            while i < lines.len() && !key_re.is_match(lines[i]) {
                i += 1;
            }
            continue;
        }
        out.push_str(lines[i]);
        i += 1;
    }
    out
}

/// rc.sh `set_deviation`: declare `reference` on goatnet `g` for `comp`, with the reason.
/// `source_commit`, when known, is the full commit the image was built from; it
/// is written beside `value` (ADR 1318 decision 7).
pub fn edit_set_deviation(
    path: &Path,
    comp: &str,
    g: &str,
    reference: &str,
    source_commit: Option<&str>,
    reason: &str,
) -> Result<()> {
    let s = std::fs::read_to_string(path)
        .map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", path.display())))?;
    let table = load_table(path)?;
    if !table.components.contains_key(comp) {
        return Err(goat_errors::coded(
            "GB-001",
            format!(
                "AssertionError: {comp} is not a component of {}",
                path.display()
            ),
        )
        .into());
    }
    let (start, end) = component_block(&s, comp).ok_or_else(|| {
        goat_errors::coded(
            "GB-257",
            format!("{comp}: no component block in {}", path.display()),
        )
    })?;
    // A goatnet that already declares this value keeps its deviation as it
    // stands, reason included: the reason carries the day it was declared, so
    // rewriting it on a re-run from a later day changed the table and landed a
    // PR for nothing (rc.sh `set_deviation` holds the same rule).
    if s[start..end].contains(&format!("      {g}:\n        value: \"{reference}\"\n")) {
        return Ok(());
    }
    // A row that says whether its image needs storage TLS (the portal's) gets that
    // fact beside the new value, copied from the row: the candidate may be a
    // different image, so the reason says to check its label (issue #1555; rc.sh
    // `set_deviation` holds the same rule).
    let row_tls = table
        .components
        .get(comp)
        .and_then(|c| get(c, "storage_tls"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let (tls_line, reason) = match &row_tls {
        Some(t) => (
            format!("        storage_tls: {t}\n"),
            format!("{reason}\n{STORAGE_TLS_COPIED}"),
        ),
        None => (String::new(), reason.to_string()),
    };
    let src_line = source_commit
        .map(|c| format!("        source_commit: {c}\n"))
        .unwrap_or_default();
    let entry = format!(
        "      {g}:\n        value: \"{reference}\"\n{src_line}{tls_line}        reason: >-\n          {}\n",
        reason.split('\n').collect::<Vec<_>>().join("\n          ")
    );
    // An existing value deviation for `g` is replaced where it stands: re-declaring
    // the same value must leave the table byte-identical, so a re-run of a landed
    // step has nothing to land (moving it to the top reordered the map and opened
    // a PR on every re-run; found by the hermetic e2e tier).
    let original = &s[start..end];
    let dropped = drop_value_deviation(original, g);
    if dropped.len() != original.len() {
        let at = original
            .find(&format!("      {g}:\n        value:"))
            .unwrap_or(0);
        let block = format!("{}{entry}{}", &original[..at], &dropped[at..]);
        return std::fs::write(path, format!("{}{block}{}", &s[..start], &s[end..])).map_err(|e| {
            anyhow::Error::from(goat_errors::coded(
                "GB-254",
                format!("{}: {e}", path.display()),
            ))
        });
    }
    let mut block = dropped;
    if let Some(i) = regex::Regex::new(r"(?m)^    deviations:\n")
        .unwrap()
        .find(&block)
        .map(|m| m.end())
    {
        block.insert_str(i, &entry);
    } else if let Some(i) = regex::Regex::new(r"(?m)^    fleet: .*\n")
        .unwrap()
        .find(&block)
        .map(|m| m.end())
    {
        block.insert_str(i, &format!("    deviations:\n{entry}"));
    }
    std::fs::write(path, format!("{}{block}{}", &s[..start], &s[end..])).map_err(|e| {
        anyhow::Error::from(goat_errors::coded(
            "GB-254",
            format!("{}: {e}", path.display()),
        ))
    })
}

/// rc.sh's fold step: the candidate becomes `fleet:`; the deviations that carried it are gone.
/// `source_commit`, when known, replaces the row's `source_commit:` (or is added
/// after `fleet:`), so the row names the commit its new image was built from.
#[allow(clippy::too_many_arguments)]
pub fn edit_fold_fleet(
    path: &Path,
    comp: &str,
    reference: &str,
    source_commit: Option<&str>,
    old: &str,
    tag: &str,
    rec: &str,
    goatnets: &[String],
) -> Result<()> {
    let s = std::fs::read_to_string(path).map_err(|e| {
        anyhow::Error::from(goat_errors::coded(
            "GB-254",
            format!("{}: {e}", path.display()),
        ))
    })?;
    let (start, end) = component_block(&s, comp).ok_or_else(|| {
        anyhow::Error::from(goat_errors::coded(
            "GB-257",
            format!("{comp}: no component block"),
        ))
    })?;
    let mut block = s[start..end].to_string();
    let today = chrono::Local::now().date_naive();
    let rollback = if old.is_empty() {
        "<none>".to_string()
    } else {
        old.rsplit('/').next().unwrap_or(old).to_string()
    };
    let cmt = format!("  # {today} graduate {tag} (ADR 1120/1173, record {rec}): the preprod candidate\n  # becomes the fleet value; the per-rung deviations that carried it are gone.\n  # ROLLBACK: {rollback}\n");
    let re = regex::Regex::new(r"(?m)^    fleet: .*\n").unwrap();
    let m = re.find(&block).ok_or_else(|| {
        anyhow::Error::from(goat_errors::coded(
            "GB-257",
            format!("AssertionError: {comp}: no fleet: line"),
        ))
    })?;
    block.replace_range(
        m.start()..m.end(),
        &format!("{cmt}    fleet: \"{reference}\"\n"),
    );
    if let Some(c) = source_commit {
        let src = regex::Regex::new(r"(?m)^    source_commit: .*\n").unwrap();
        let line = format!("    source_commit: {c}\n");
        if let Some(m) = src.find(&block) {
            block.replace_range(m.start()..m.end(), &line);
        } else if let Some(m) = re.find(&block) {
            block.insert_str(m.end(), &line);
        }
    }
    for g in goatnets {
        block = drop_value_deviation(&block, g);
    }
    // an empty `deviations:` map left behind
    let lines: Vec<&str> = block.split_inclusive('\n').collect();
    let sib = regex::Regex::new(r"^(    [a-z_]+:|  [A-Za-z0-9_-]+:)").unwrap();
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if *l == "    deviations:\n" && (i + 1 == lines.len() || sib.is_match(lines[i + 1])) {
            continue;
        }
        out.push_str(l);
    }
    std::fs::write(path, format!("{}{out}{}", &s[..start], &s[end..])).map_err(|e| {
        anyhow::Error::from(goat_errors::coded(
            "GB-254",
            format!("{}: {e}", path.display()),
        ))
    })
}

/// The rungs a graduation folds, and the (rung, value) pairs it keeps.
pub type FoldPlan = (Vec<String>, Vec<(String, String)>);

/// rc.sh's step 8 rung filter: which of `rungs` a graduation of `reference`
/// folds. A rung folds when it has no value deviation, when its deviation is
/// this candidate (same digest), or, on `prod`, when an open hotfix record
/// carries it. Any other value deviation is a newer candidate already on its
/// rung and is kept; returned with its value so the run can say so.
pub fn fold_rungs(
    path: &Path,
    comp: &str,
    reference: &str,
    prod: &str,
    hotfix_refs: &[String],
    rungs: &[String],
) -> Result<FoldPlan> {
    let pins = read_yaml(path)?;
    let devs = pins
        .get("components")
        .and_then(|c| c.get(comp))
        .and_then(|c| c.get("deviations"));
    let dig = |v: &str| v.rsplit('@').next().unwrap_or(v).to_string();
    let hot: Vec<String> = hotfix_refs.iter().map(|r| dig(r)).collect();
    let (mut fold, mut kept) = (Vec::new(), Vec::new());
    for g in rungs {
        match devs
            .and_then(|d| d.get(g.as_str()))
            .and_then(|d| d.get("value"))
            .and_then(|v| v.as_str())
        {
            // Same candidate = same digest, or the same image tag (a dry run's
            // reference carries a digest placeholder).
            Some(v)
                if dig(v) != dig(reference)
                    && v.split('@').next() != reference.split('@').next()
                    && !(g == prod && hot.contains(&dig(v))) =>
            {
                kept.push((g.clone(), v.to_string()))
            }
            _ => fold.push(g.clone()),
        }
    }
    Ok((fold, kept))
}

/// fastlane.sh's step 4: move the value of record; clear VALUE deviations; keep `absent: true`.
/// Returns the lines the script prints.
pub fn edit_move_fleet(
    path: &Path,
    comp: &str,
    new_ref: &str,
    old_ref: &str,
    reason: &str,
    ack: &str,
) -> Result<Vec<String>> {
    let src = std::fs::read_to_string(path)
        .map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", path.display())))?;
    let head = format!("  {comp}:\n");
    let m = if src.starts_with(&head) {
        Some(0)
    } else {
        src.find(&format!("\n{head}")).map(|i| i + 1)
    };
    let start = match m {
        Some(i) => i + head.len(),
        None => {
            return Err(goat_errors::coded(
                "GB-001",
                format!("fastlane: component {comp} not found in fleet-pins.yaml"),
            )
            .into())
        }
    };
    let nxt = regex::Regex::new(r"(?m)^  [a-z0-9][a-z0-9-]*:\n")
        .unwrap()
        .find(&src[start..])
        .map(|m| start + m.start())
        .unwrap_or(src.len());
    let block = &src[start..nxt];
    let today = chrono::Local::now().date_naive();
    let banner = format!("    # FASTLANE {today} (ADR 1127, ack {ack}): {reason}\n    # Went to EVERY goatnet at once with NO soak. Debt is recorded as a\n    # hotfix-class record and renders as hotfix-backfill-owed until this\n    # ref graduates normally.\n    # ROLLBACK: {old_ref}\n");
    let fleet_re = regex::Regex::new(r"(?m)^    fleet: .*$").unwrap();
    let n = fleet_re.find_iter(block).count();
    if n != 1 {
        return Err(goat_errors::coded(
            "GB-021",
            format!("fastlane: expected exactly one `fleet:` line in {comp}, found {n}"),
        )
        .into());
    }
    let fm = fleet_re.find(block).unwrap();
    let mut new_block = format!(
        "{}{banner}    fleet: \"{new_ref}\"{}",
        &block[..fm.start()],
        &block[fm.end()..]
    );
    let mut printed = Vec::new();
    if let Some(dm) = regex::Regex::new(r"(?m)^    deviations:\n")
        .unwrap()
        .find(&new_block)
    {
        let dev_start = dm.end();
        let dev_end = regex::Regex::new(r"(?m)^    [a-z_]+:")
            .unwrap()
            .find(&new_block[dev_start..])
            .map(|m| dev_start + m.start())
            .unwrap_or(new_block.len());
        let body = new_block[dev_start..dev_end].to_string();
        let key_re = regex::Regex::new(r"^      [A-Za-z_][\w-]*:\s*$").unwrap();
        let absent_re = regex::Regex::new(r"^\s*absent:\s*true\s*$").unwrap();
        let mut kept: Vec<&str> = Vec::new();
        let mut cur: Vec<&str> = Vec::new();
        let mut keep_cur = false;
        for line in body.split_inclusive('\n') {
            if key_re.is_match(line.trim_end_matches('\n')) {
                if !cur.is_empty() && keep_cur {
                    kept.extend(cur.iter());
                }
                cur = vec![line];
                keep_cur = false;
            } else if !cur.is_empty() {
                cur.push(line);
                if absent_re.is_match(line.trim_end_matches('\n')) {
                    keep_cur = true;
                }
            }
        }
        if !cur.is_empty() && keep_cur {
            kept.extend(cur.iter());
        }
        if !kept.is_empty() {
            new_block = format!(
                "{}{}{}",
                &new_block[..dev_start],
                kept.concat(),
                &new_block[dev_end..]
            );
            printed.push(
                "    deviations: cleared (absent: true markers PRESERVED — topology, not skew)"
                    .to_string(),
            );
        } else {
            new_block = format!("{}{}", &new_block[..dm.start()], &new_block[dev_end..]);
            printed.push(
                "    deviations for this component: cleared (fastlane converges the fleet)"
                    .to_string(),
            );
        }
    }
    std::fs::write(path, format!("{}{new_block}{}", &src[..start], &src[nxt..])).map_err(|e| {
        anyhow::Error::from(goat_errors::coded(
            "GB-254",
            format!("{}: {e}", path.display()),
        ))
    })?;
    printed.push(format!("    fleet: -> {new_ref}"));
    Ok(printed)
}

#[cfg(test)]
mod edit_tests {
    use super::*;

    const TABLE: &str = "goatnets:\n  g:\n    members: [m]\ncomponents:\n  alpha:\n    var: alpha_image\n    # kept comment\n    fleet: \"a@sha256:0000000000000000000000000000000000000000000000000000000000000000\"\n    deviations:\n      g:\n        value: \"a@sha256:1111111111111111111111111111111111111111111111111111111111111111\"\n        reason: old\n      h:\n        absent: true\n        reason: topology\n  beta:\n    var: beta_image\n    fleet: \"b@sha256:0000000000000000000000000000000000000000000000000000000000000000\"\n";

    fn table_file(dir: &Path) -> PathBuf {
        let p = dir.join("fleet-pins.yaml");
        std::fs::write(&p, TABLE).unwrap();
        p
    }

    fn scratch(name: &str) -> crate::testdir::Held<PathBuf> {
        let d = crate::testdir::path(&format!("goatbuilder-pins-edit-{name}-"));
        std::fs::create_dir_all(d.join("ops/ansible/group_vars/m")).unwrap();
        d
    }

    #[test]
    fn set_deviation_replaces_the_value_and_keeps_absent_and_comments() {
        let d = scratch("set");
        let p = table_file(&d);
        edit_set_deviation(
            &p,
            "alpha",
            "g",
            "a@sha256:2222222222222222222222222222222222222222222222222222222222222222",
            None,
            "RC x\nline two",
        )
        .unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains("    # kept comment\n"));
        assert!(s.contains("    deviations:\n      g:\n        value: \"a@sha256:2222222222222222222222222222222222222222222222222222222222222222\"\n        reason: >-\n          RC x\n          line two\n      h:\n        absent: true\n"), "{s}");
        assert!(!s.contains("reason: old"));
        assert!(s.contains("  beta:\n    var: beta_image\n"));
        // a component with no deviations block gets one after fleet:
        edit_set_deviation(
            &p,
            "beta",
            "g",
            "b@sha256:3333333333333333333333333333333333333333333333333333333333333333",
            None,
            "r",
        )
        .unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.ends_with("  beta:\n    var: beta_image\n    fleet: \"b@sha256:0000000000000000000000000000000000000000000000000000000000000000\"\n    deviations:\n      g:\n        value: \"b@sha256:3333333333333333333333333333333333333333333333333333333333333333\"\n        reason: >-\n          r\n"), "{s}");
    }

    #[test]
    fn set_deviation_copies_the_rows_storage_tls_with_the_check_the_label_reason() {
        let d = scratch("settls");
        let p = d.join("ops/pins/fleet-pins.yaml");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "goatnets:\n  g:\n    members: [m]\ncomponents:\n  portal:\n    var: portal_image\n    storage_tls: none\n    fleet: \"p@sha256:0000000000000000000000000000000000000000000000000000000000000000\"\n").unwrap();
        let r = "p@sha256:1111111111111111111111111111111111111111111111111111111111111111";
        edit_set_deviation(&p, "portal", "g", r, None, "RC x").unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains(&format!("      g:\n        value: \"{r}\"\n        storage_tls: none\n        reason: >-\n          RC x\n          {STORAGE_TLS_COPIED}\n")), "{s}");
        // Re-declaring the same value leaves it as it stands.
        let before = s.clone();
        edit_set_deviation(&p, "portal", "g", r, None, "RC x, a later day").unwrap();
        assert_eq!(before, std::fs::read_to_string(&p).unwrap());
        // And the table still passes the row rule.
        let t = load_table(&p).unwrap();
        check_storage_tls("portal", t.components.get("portal").unwrap()).unwrap();
    }

    #[test]
    fn set_deviation_twice_is_byte_identical_whatever_the_order() {
        let d = scratch("setidem");
        let p = table_file(&d);
        // A later rung's deviation lands above g (as preprod's lands above dev's);
        // re-declaring g exactly as it stands must then change nothing.
        let r = "a@sha256:2222222222222222222222222222222222222222222222222222222222222222";
        edit_set_deviation(
            &p,
            "alpha",
            "g",
            "a@sha256:1111111111111111111111111111111111111111111111111111111111111111",
            None,
            "old",
        )
        .unwrap();
        edit_set_deviation(&p, "alpha", "h2", r, None, "a later rung").unwrap();
        let before = std::fs::read_to_string(&p).unwrap();
        assert!(before.find("      h2:").unwrap() < before.find("      g:").unwrap());
        edit_set_deviation(
            &p,
            "alpha",
            "g",
            "a@sha256:1111111111111111111111111111111111111111111111111111111111111111",
            None,
            "old",
        )
        .unwrap();
        let after = std::fs::read_to_string(&p).unwrap();
        assert_eq!(
            before, after,
            "re-declaring an unchanged deviation must not move it"
        );
    }

    #[test]
    fn fold_fleet_moves_the_value_and_drops_only_value_deviations() {
        let d = scratch("fold");
        let p = table_file(&d);
        edit_fold_fleet(
            &p,
            "alpha",
            "a@sha256:1111111111111111111111111111111111111111111111111111111111111111",
            None,
            "a@sha256:0000000000000000000000000000000000000000000000000000000000000000",
            "alpha/v1.0.0-rc.1",
            "rec.yaml",
            &["g".into(), "h".into()],
        )
        .unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains("  # ROLLBACK: a@sha256:0000000000000000000000000000000000000000000000000000000000000000\n    fleet: \"a@sha256:1111111111111111111111111111111111111111111111111111111111111111\"\n    deviations:\n      h:\n        absent: true\n        reason: topology\n  beta:\n"), "{s}");
        assert!(!s.contains("reason: old"));
    }

    #[test]
    fn set_deviation_writes_source_commit_beside_the_value() {
        let d = scratch("setsrc");
        let p = table_file(&d);
        let c = "0123456789abcdef0123456789abcdef01234567";
        let r = "b@sha256:3333333333333333333333333333333333333333333333333333333333333333";
        edit_set_deviation(&p, "beta", "g", r, Some(c), "RC y").unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(
            s.contains(&format!(
                "      g:\n        value: \"{r}\"\n        source_commit: {c}\n        reason: >-\n          RC y\n"
            )),
            "{s}"
        );
        let t = read_yaml(&p).unwrap();
        assert_eq!(
            t["components"]["beta"]["deviations"]["g"]["source_commit"].as_str(),
            Some(c)
        );
    }

    #[test]
    fn fold_fleet_names_the_new_images_commit_on_the_row() {
        let d = scratch("foldsrc");
        let p = table_file(&d);
        let (c1, c2) = (
            "1111111111111111111111111111111111abcdef",
            "2222222222222222222222222222222222abcdef",
        );
        let a1 = "a@sha256:1111111111111111111111111111111111111111111111111111111111111111";
        // A row with no source_commit gets one after fleet:.
        edit_fold_fleet(&p, "alpha", a1, Some(c1), "", "t", "r.yaml", &["g".into()]).unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(
            s.contains(&format!("    fleet: \"{a1}\"\n    source_commit: {c1}\n")),
            "{s}"
        );
        // A row that names one has it replaced, once.
        let a2 = a1.replace("sha256:1111", "sha256:2222");
        edit_fold_fleet(&p, "alpha", &a2, Some(c2), a1, "t2", "r2.yaml", &[]).unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains(&format!("    source_commit: {c2}\n")), "{s}");
        assert!(!s.contains(c1), "{s}");
        assert_eq!(s.matches("source_commit:").count(), 1, "{s}");
        // Without a commit the row's line is left as it stands.
        edit_fold_fleet(&p, "alpha", a1, None, &a2, "t3", "r3.yaml", &[]).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains(c2));
    }

    #[test]
    fn a_dropped_deviation_keeps_the_row_keys_after_the_map() {
        let d = scratch("dropkeep");
        let p = table_file(&d);
        let c = "0123456789abcdef0123456789abcdef01234567";
        let s0 = TABLE.replace(
            "    fleet: \"b@sha256:0000000000000000000000000000000000000000000000000000000000000000\"\n",
            &format!("    fleet: \"b@sha256:0000000000000000000000000000000000000000000000000000000000000000\"\n    source_commit: {c}\n"),
        );
        std::fs::write(&p, s0).unwrap();
        // The new deviations map lands between fleet: and source_commit:.
        let r = "b@sha256:3333333333333333333333333333333333333333333333333333333333333333";
        edit_set_deviation(&p, "beta", "g", r, None, "RC y").unwrap();
        edit_set_deviation(&p, "beta", "g", &r.replace("3333", "4444"), None, "RC z").unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains(&format!("    source_commit: {c}\n")), "{s}");
        edit_fold_fleet(&p, "beta", r, None, "", "t", "r.yaml", &["g".into()]).unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.ends_with(&format!("    source_commit: {c}\n")), "{s}");
        let beta = &s[s.find("  beta:\n").unwrap()..];
        assert!(!beta.contains("deviations:"), "{s}");
    }

    #[test]
    fn fold_fleet_removes_an_emptied_deviations_map() {
        let d = scratch("fold2");
        let p = table_file(&d);
        let s0 = TABLE.replace(
            "      h:\n        absent: true\n        reason: topology\n",
            "",
        );
        std::fs::write(&p, s0).unwrap();
        edit_fold_fleet(
            &p,
            "alpha",
            "a@sha256:1111111111111111111111111111111111111111111111111111111111111111",
            None,
            "",
            "t",
            "r.yaml",
            &["g".into()],
        )
        .unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("deviations:"), "{s}");
        assert!(s.contains("  # ROLLBACK: <none>\n"));
    }

    #[test]
    fn move_fleet_clears_values_keeps_absent_and_reports_as_the_script() {
        let d = scratch("move");
        let p = table_file(&d);
        let printed = edit_move_fleet(
            &p,
            "alpha",
            "a@sha256:4444444444444444444444444444444444444444444444444444444444444444",
            "a@sha256:0000000000000000000000000000000000000000000000000000000000000000",
            "why",
            "Ack",
        )
        .unwrap();
        assert_eq!(printed, vec!["    deviations: cleared (absent: true markers PRESERVED — topology, not skew)".to_string(), "    fleet: -> a@sha256:4444444444444444444444444444444444444444444444444444444444444444".to_string()]);
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains("    # FASTLANE "));
        assert!(s.contains("    fleet: \"a@sha256:4444444444444444444444444444444444444444444444444444444444444444\"\n    deviations:\n      h:\n        absent: true\n        reason: topology\n  beta:\n"), "{s}");
        assert!(!s.contains("1111111111"));
    }

    #[test]
    fn nothing_to_land_is_true_for_signatures_only() {
        assert!(nothing_to_land(&[]));
        assert!(nothing_to_land(&[
            "ops/consistency/intent/zagros/intent.json.sig".into()
        ]));
        assert!(!nothing_to_land(&[
            "ops/consistency/intent/zagros/intent.json.sig".into(),
            "ops/pins/fleet-pins.yaml".into()
        ]));
    }
}

#[cfg(test)]
mod fold_rungs_tests {
    use super::fold_rungs;

    #[test]
    fn a_newer_candidate_on_dev_is_kept_and_this_candidates_pins_fold() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("fleet-pins.yaml");
        std::fs::write(
            &p,
            "components:\n  portal:\n    fleet: \"img:old@sha256:aaaa\"\n    deviations:\n      dev:\n        value: \"img:rc.2@sha256:cccc\"\n      pre:\n        value: \"img:rc.1@sha256:bbbb\"\n      prod:\n        value: \"img:hot@sha256:dddd\"\n",
        )
        .unwrap();
        let rungs = ["dev".to_string(), "pre".to_string(), "prod".to_string()];
        let (fold, kept) = fold_rungs(
            &p,
            "portal",
            "other:rc.1@sha256:bbbb",
            "prod",
            &["img:hot@sha256:dddd".to_string()],
            &rungs,
        )
        .unwrap();
        // A dry run's reference carries no digest: the tag alone identifies it.
        let (dry, _) = fold_rungs(
            &p,
            "portal",
            "img:rc.1@sha256:<digest of img:rc.1>",
            "prod",
            &[],
            &rungs,
        )
        .unwrap();
        assert_eq!(dry, vec!["pre".to_string()]);
        assert_eq!(fold, vec!["pre".to_string(), "prod".to_string()]);
        assert_eq!(
            kept,
            vec![("dev".to_string(), "img:rc.2@sha256:cccc".to_string())]
        );

        // Without a hotfix record behind it, a different prod pin is kept too.
        let (fold, _) =
            fold_rungs(&p, "portal", "img:rc.1@sha256:bbbb", "prod", &[], &rungs).unwrap();
        assert_eq!(fold, vec!["pre".to_string()]);
    }
}
