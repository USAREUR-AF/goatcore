//! Rechecking the slot pool and dropping the role's stores.

use super::*;

/// The slot-list recheck before the core router restarts. The same check the
/// admission path runs (federation-preflight.md "The restart recheck"):
/// `ops/scripts/sync-slot-anchors.py --env <env> --check`. Returns the outcome
/// word and whether the restart may go ahead.
pub fn slot_recheck(repo: &Path, env: Option<&str>, run: bool) -> (String, bool, String) {
    let Some(env) = env.filter(|e| !e.is_empty()) else {
        return ("BLOCKED".into(), false, "no environment to read the slot list of: declare the peering in goatbuilder.yaml peerings:, or set FED_SLOT_ENV".into());
    };
    let file = repo.join(format!(
        "ops/ansible/group_vars/{}_hosts/zenoh-lazy-storage.yml",
        env.replace('-', "_")
    ));
    if !file.is_file() {
        return (
            "NOT APPLICABLE".into(),
            true,
            format!(
                "no {}: this deployment declares no lazy slot storage",
                file.strip_prefix(repo).unwrap_or(&file).display()
            ),
        );
    }
    let mut argv = vec![
        repo.join("ops/scripts/sync-slot-anchors.py")
            .display()
            .to_string(),
        "--env".into(),
        env.to_string(),
        "--check".into(),
    ];
    let store = env_or("FED_SLOT_REGISTRY_STORE", "sqlite".into());
    if store == "postgres" {
        let ssh = env_or("FED_SLOT_PG_SSH", String::new());
        if ssh.is_empty() {
            return (
                "BLOCKED".into(),
                false,
                "FED_SLOT_REGISTRY_STORE=postgres needs FED_SLOT_PG_SSH".into(),
            );
        }
        argv.extend([
            "--registry-store".into(),
            "postgres".into(),
            "--pg-ssh".into(),
            ssh,
        ]);
    } else {
        let db = env_or("FED_SLOT_DB", String::new());
        if db.is_empty() {
            return ("BLOCKED".into(), false, "the slot registry is not named: FED_SLOT_DB, or FED_SLOT_REGISTRY_STORE=postgres with FED_SLOT_PG_SSH".into());
        }
        argv.extend(["--db".into(), db]);
    }
    if !run {
        return (
            "NOT RUN".into(),
            false,
            format!("python3 {}", argv.join(" ")),
        );
    }
    match crate::federate::runenv::command("python3")
        .args(&argv)
        .current_dir(repo)
        .output()
    {
        Ok(o) => {
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
            .trim()
            .lines()
            .take(4)
            .collect::<Vec<_>>()
            .join(" / ");
            match o.status.code() {
                Some(0) => ("PASS".into(), true, said),
                Some(1) => (
                    "FAIL".into(),
                    false,
                    format!("the slot list differs from the registry (GB-134): {said}"),
                ),
                _ => (
                    "FAIL".into(),
                    false,
                    format!("the registry could not be read (GB-135): {said}"),
                ),
            }
        }
        Err(e) => ("FAIL".into(), false, format!("python3: {e}")),
    }
}

/// A role core the back-out takes a partner out of: the role, and either the
/// rewritten `peerings.yml` with the command that drops the store, or why
/// the entry is kept.
/// On a goat-zenoh role core in per-uuid-slot-pool mode, which keeps no org
/// fragment, the core admits the partner through its `zenoh_sovereign_peerings`
/// entry alone. The row for it: in the file admission wrote it into, to
/// remove (the back-out takes it out and runs the role's play); one the
/// back-out cannot take out, or declared in another of the group's files, is
/// kept and the back-out does not converge (GB-227). None when no file of
/// the group lists the partner.
pub(super) fn slot_pool_rows(
    repo: &Path,
    role: &crate::federate::admit_role::RoleCore,
    partner: &str,
) -> Vec<Row> {
    let shown = |f: &Path| f.strip_prefix(repo).unwrap_or(f).display().to_string();
    let file = crate::federate::admit_role::peerings_file(repo, &role.group);
    let resource = |f: &Path| {
        format!(
            "zenoh_sovereign_peerings[sovereign={partner}] in {}",
            shown(f)
        )
    };
    let row = |f: &Path, action: &str, note: String| Row {
        component: "core admission".into(),
        resource: resource(f),
        state: "present".into(),
        action: action.into(),
        note,
    };
    match crate::federate::admit_role::remove_peering(repo, &role.group, partner) {
        Ok(Some(_)) => vec![row(&file, "remove", format!("per-uuid-slot-pool: the goat-zenoh role renders this core's whole access control, {partner}'s rules from this entry; it leaves the list and the role's play on [{}] restarts the router without it", role.group))],
        Err(e) => vec![row(&file, "kept", e)],
        Ok(None) => match crate::federate::admit_role::declaring_file(repo, &role.group, partner) {
            Some(f) => vec![row(&f, "kept", format!("declared where admission does not write it: remove the entry from {} by review and run the role's play on [{}]", shown(&f), role.group))],
            None => Vec::new(),
        },
    }
}

pub(super) type RoleDrop = (
    crate::federate::admit_role::RoleCore,
    Result<(String, String), String>,
);

/// The play that drops a backed-out partner's store whole on a goat-zenoh
/// role core (ADR 1234), on the role's own inventory group, after the role's
/// play has restarted the router without it. The role's store and
/// configuration paths and its stack name are passed as the role resolves
/// them, since the play reads the task file by path and not the role's
/// defaults. Refused (GB-236) when one does not resolve to a plain value.
pub(super) fn store_drop_cmd(
    repo: &Path,
    role: &crate::federate::admit_role::RoleCore,
    partner: &str,
) -> Result<String, String> {
    let mut extra = format!(" -e goat_zenoh_drop_partner_store='{partner}'");
    for key in [
        "goat_zenoh_storage_path",
        "goat_zenoh_config_path",
        "zenoh_stack",
    ] {
        let v = role.resolved(repo, key)?;
        if !plain(&v) {
            return Err(format!(
                "{key} '{v}' holds characters a plan line cannot carry safely (GB-236)"
            ));
        }
        extra.push_str(&format!(" -e {key}='{v}'"));
    }
    let play = crate::federate::admit_role::RoleCore {
        play: "zenoh-drop-partner-store.yml".into(),
        ..role.clone()
    };
    Ok(format!("{}{extra}", play.play_cmd(repo, false)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slot_recheck_is_not_applicable_without_lazy_storage_and_blocked_without_a_registry() {
        let d = tempfile::tempdir().unwrap();
        let (w, ok, _) = slot_recheck(d.path(), Some("dev"), true);
        assert_eq!((w.as_str(), ok), ("NOT APPLICABLE", true));
        let (w, ok, _) = slot_recheck(d.path(), None, true);
        assert_eq!((w.as_str(), ok), ("BLOCKED", false));
        let f = d.path().join("ops/ansible/group_vars/dev_hosts");
        std::fs::create_dir_all(&f).unwrap();
        std::fs::write(
            f.join("zenoh-lazy-storage.yml"),
            "zenoh_active_slot_anchors: []\n",
        )
        .unwrap();
        if crate::federate::runenv::var("FED_SLOT_DB").is_err()
            && crate::federate::runenv::var("FED_SLOT_REGISTRY_STORE").is_err()
        {
            let (w, ok, said) = slot_recheck(d.path(), Some("dev"), true);
            assert_eq!((w.as_str(), ok), ("BLOCKED", false), "{said}");
        }
    }
}
