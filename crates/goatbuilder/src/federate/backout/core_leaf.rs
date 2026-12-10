//! `CoreLeaf`: one leaf on the role's core and what backing it out does.

use super::*;

/// Our core router's leaf as admission placed it (FED_CORE_CERT and
/// FED_CORE_KEY, or where a goat-zenoh role core reads it on this machine:
/// admit_leaf.rs `router_leaf`), each path with phase 8's file it was placed
/// from, in the peering's working folder.
pub struct CoreLeaf {
    work: PathBuf,
    targets: Vec<(PathBuf, PathBuf)>,
    /// The goat-zenoh role core that delivers the leaf to its host, when the
    /// leaf is the one the role reads (`role_leaf`).
    pub(super) role: Option<crate::federate::admit_role::RoleCore>,
}

/// What a leaf path holds, and what the back-out does with it.
enum Leaf {
    /// Nothing at the path, and no admission backup of it: left alone.
    Missing,
    /// Another's bytes at the path (or this peering's leaf cannot be read to
    /// compare): left alone.
    Foreign,
    /// This peering's, and another peering uses it too: its working folder
    /// holds the same leaf, or that peering is still set up from this machine
    /// and our core serves one leaf to every peering. Kept, with why.
    Shared(String),
    /// This peering's: put back to what was there before its first
    /// admission, from this backup.
    Restore(Vec<u8>, PathBuf),
    /// This peering's, and admission recorded that nothing was there
    /// before, in this record: removed.
    Remove(PathBuf),
    /// This peering's, and what was there before cannot be read from the
    /// admission records (none, a corrupt one, an unreadable backup): left
    /// alone, and the back-out stops on it.
    Unknown(String),
}

/// The earliest admission record of a path.
enum Record {
    /// What was there, kept as this backup.
    Backup(PathBuf),
    /// Nothing was there: this record says so.
    Absent(PathBuf),
}

impl CoreLeaf {
    pub(super) fn new(work: &Path, cert: Option<PathBuf>, key: Option<PathBuf>) -> CoreLeaf {
        let pki = work.join("pki");
        CoreLeaf {
            work: work.to_path_buf(),
            targets: [(cert, "core.pem"), (key, "core-key.pem")]
                .into_iter()
                .filter_map(|(t, ours)| t.map(|t| (t, pki.join(ours))))
                .collect(),
            role: None,
        }
    }

    /// How many leaf paths go back to what was there, and how many are
    /// removed.
    pub(super) fn counts(&self) -> (usize, usize) {
        let plans = self.plans();
        (
            plans
                .iter()
                .filter(|l| matches!(l, Leaf::Restore(..)))
                .count(),
            plans
                .iter()
                .filter(|l| matches!(l, Leaf::Remove(_)))
                .count(),
        )
    }

    /// The earliest record of `target` in this peering's admission runs, in
    /// order (admit.rs `publish`). `Ok(None)` when no run recorded it; `Err`
    /// naming the record when the earliest one cannot be read as a backup or
    /// as an explicit [`crate::federate::admit::ABSENT`] of exactly this path. A backup
    /// with no record beside it (an older admission) is taken as of a file of
    /// its name.
    fn first_record(&self, target: &Path) -> Result<Option<Record>, String> {
        let Some(base) = target.file_name().map(|f| f.to_string_lossy().to_string()) else {
            return Ok(None);
        };
        let side = format!("{base}.target");
        // (path it is of, its second line), or why it cannot be read.
        let read = |p: &Path| -> Result<(PathBuf, Option<String>), String> {
            let t = std::fs::read_to_string(p).map_err(|e| {
                format!("the admission record {} cannot be read ({e})", p.display())
            })?;
            let mut lines = t.lines().map(str::trim);
            let of = lines
                .next()
                .filter(|l| !l.is_empty())
                .ok_or_else(|| format!("the admission record {} names no path", p.display()))?;
            Ok((
                PathBuf::from(of),
                lines.next().filter(|l| !l.is_empty()).map(String::from),
            ))
        };
        // The runs in the order they started: the run journal's list, which
        // a clock stepping back or two runs in one second cannot reorder.
        let journal: Vec<String> = match crate::federate::state::State::read(&self.work) {
            Ok(st) => st.map(|s| s.runs.into_iter().map(|r| r.id).collect()).unwrap_or_default(),
            Err(e) => {
                return Err(format!(
                    "the run journal in {} cannot be read, so the admission runs cannot be ordered ({e:#})",
                    self.work.display()
                ))
            }
        };
        let runs: Vec<PathBuf> = std::fs::read_dir(self.work.join("admission"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("backup"))
            .filter(|p| p.is_dir())
            .collect();
        let mut earliest: Option<(usize, u64, Result<Record, String>)> = None;
        for backup in runs {
            let mut found: Vec<(u64, Result<Record, String>)> = Vec::new();
            for p in std::fs::read_dir(&backup).into_iter().flatten().flatten() {
                let p = p.path();
                let Some((n, rest)) = p
                    .file_name()
                    .and_then(|f| f.to_str())
                    .and_then(|f| f.split_once('-'))
                else {
                    continue;
                };
                if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                let n: u64 = n.parse().unwrap_or(u64::MAX);
                if rest == base {
                    // A backup: of this path when its record says so, or
                    // when it has none (an older admission).
                    let rec = p.with_file_name(format!("{n}-{side}"));
                    if !rec.exists() {
                        found.push((n, Ok(Record::Backup(p))));
                        continue;
                    }
                    match read(&rec) {
                        Ok((of, _)) if of != target => {}
                        Ok((_, None)) => found.push((n, Ok(Record::Backup(p)))),
                        Ok((_, Some(w))) => found.push((
                            n,
                            Err(format!(
                                "the admission record {} says '{w}' beside a backup",
                                rec.display()
                            )),
                        )),
                        Err(e) => found.push((n, Err(e))),
                    }
                } else if rest == side {
                    match read(&p) {
                        Ok((of, _)) if of != target => {}
                        Ok((_, Some(w))) if w == crate::federate::admit::ABSENT => {
                            found.push((n, Ok(Record::Absent(p.clone()))))
                        }
                        // A record with a backup is decided beside the backup.
                        Ok((_, None)) if p.with_file_name(format!("{n}-{base}")).exists() => {}
                        Ok((_, w)) => found.push((
                            n,
                            Err(format!(
                                "the admission record {} is neither a backup's nor '{}' ({})",
                                p.display(),
                                crate::federate::admit::ABSENT,
                                w.unwrap_or_else(|| "no second line".into())
                            )),
                        )),
                        Err(e) => found.push((n, Err(e))),
                    }
                }
            }
            found.sort_by_key(|(n, _)| *n);
            let Some((n, r)) = found.into_iter().next() else {
                continue;
            };
            let folder = backup.parent().unwrap_or(&backup);
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            let Some(at) = journal.iter().position(|id| *id == name) else {
                return Err(format!(
                    "the admission folder {} is not in the run journal, so which run touched this path first is not known",
                    folder.display()
                ));
            };
            if earliest.as_ref().is_none_or(|(a, ..)| at < *a) {
                earliest = Some((at, n, r));
            }
        }
        earliest.map(|(_, _, r)| r.map(Some)).unwrap_or(Ok(None))
    }

    fn plan(&self, target: &Path, ours: &Path) -> Leaf {
        let Ok(now) = std::fs::read(target) else {
            // Gone since admission (deleted by hand): what was there before
            // comes back when admission kept it; with no backup the half is
            // left missing.
            // A record that cannot be read leaves what was there unknown.
            if target.symlink_metadata().is_err() {
                match self.first_record(target) {
                    Ok(Some(Record::Backup(b))) => {
                        return match std::fs::read(&b) {
                            Ok(bytes) => Leaf::Restore(bytes, b),
                            Err(e) => Leaf::Unknown(format!(
                                "the admission backup {} cannot be read ({e})",
                                b.display()
                            )),
                        }
                    }
                    Err(e) => return Leaf::Unknown(e),
                    Ok(_) => {}
                }
            }
            return Leaf::Missing;
        };
        let Ok(mine) = std::fs::read(ours) else {
            return Leaf::Foreign;
        };
        if now != mine {
            return Leaf::Foreign;
        }
        let name = ours.file_name().unwrap_or_default();
        if let Some(parent) = self.work.parent() {
            let shared = std::fs::read_dir(parent)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| *p != self.work)
                .find(|p| std::fs::read(p.join("pki").join(name)).is_ok_and(|b| b == mine));
            if let Some(p) = shared {
                return Leaf::Shared(format!(
                    "the same leaf is in {}, another peering's",
                    p.display()
                ));
            }
        }
        // Our core router serves this one leaf to every peering. While another
        // peering is still set up from here, its edge reaches our core through
        // the leaf the core serves now; putting back what was there before
        // this peering, or removing it, could leave that peering without one.
        if let Some(p) = self.other_peering() {
            return Leaf::Shared(format!(
                "our core serves one leaf to every peering, and {} holds another peering's agreement: kept so that peering keeps its leaf",
                p.display()
            ));
        }
        // What was there before the peering: what the earliest admission that
        // touched this path found there. A later run's backup is this
        // peering's own earlier leaf (phase 8 renews it), never what was there.
        // Only an explicit record removes the leaf; anything else is a guess.
        match self.first_record(target) {
            Ok(Some(Record::Backup(b))) => match std::fs::read(&b) {
                Ok(bytes) => Leaf::Restore(bytes, b),
                Err(e) => Leaf::Unknown(format!(
                    "the admission backup {} cannot be read ({e})",
                    b.display()
                )),
            },
            Ok(Some(Record::Absent(r))) => Leaf::Remove(r),
            Ok(None) => Leaf::Unknown(format!(
                "holds this peering's leaf, and no admission run in {} recorded what was there before",
                self.work.join("admission").display()
            )),
            Err(e) => Leaf::Unknown(e),
        }
    }

    /// Another peering's working folder beside this one (the default
    /// `/var/lib/goat-federation/<partner>` layout) that holds its agreement:
    /// that peering is set up from this machine and may still reach our core.
    fn other_peering(&self) -> Option<PathBuf> {
        let parent = self.work.parent()?;
        let mut found: Vec<PathBuf> = std::fs::read_dir(parent)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| *p != self.work)
            .filter(|p| {
                p.file_name()
                    .and_then(|f| f.to_str())
                    .is_some_and(is_sovereign_id)
            })
            .filter(|p| p.join("agreement.json").is_file())
            .collect();
        found.sort();
        found.into_iter().next()
    }

    /// Each path's plan, with the certificate and key taken as one unit: if
    /// one would be put back and the other removed, or one is unknown or
    /// holds another's bytes beside a half that would change, the leaf could
    /// not serve afterwards, so both read unknown and nothing changes. A
    /// missing half is neutral.
    fn plans(&self) -> Vec<Leaf> {
        let plans: Vec<Leaf> = self.targets.iter().map(|(t, o)| self.plan(t, o)).collect();
        let restore = plans.iter().any(|l| matches!(l, Leaf::Restore(..)));
        let remove = plans.iter().any(|l| matches!(l, Leaf::Remove(_)));
        let unknown = plans
            .iter()
            .any(|l| matches!(l, Leaf::Unknown(_) | Leaf::Foreign));
        if !(restore && remove) && !(unknown && (restore || remove)) {
            return plans;
        }
        let said: Vec<String> = self
            .targets
            .iter()
            .zip(&plans)
            .map(|((t, _), l)| match l {
                Leaf::Restore(_, b) => {
                    format!("{} would be put back from {}", t.display(), b.display())
                }
                Leaf::Remove(r) => format!("{} would be removed by {}", t.display(), r.display()),
                Leaf::Unknown(why) => format!("{}: {why}", t.display()),
                Leaf::Foreign => format!("{} holds another leaf", t.display()),
                Leaf::Missing | Leaf::Shared(_) => format!("{} is left as it is", t.display()),
            })
            .collect();
        let why = format!(
            "the certificate and key are one leaf, and its two halves would not be left as one: {}",
            said.join("; ")
        );
        plans
            .into_iter()
            .map(|l| match l {
                Leaf::Restore(..) | Leaf::Remove(_) | Leaf::Unknown(_) | Leaf::Foreign => {
                    Leaf::Unknown(why.clone())
                }
                other => other,
            })
            .collect()
    }

    /// One survey row per leaf path.
    pub(super) fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for ((target, ours), plan) in self.targets.iter().zip(self.plans()) {
            let t = target.display().to_string();
            let row = |state: &str, action: &str, note: String| Row {
                component: "core leaf".into(),
                resource: t.clone(),
                state: state.into(),
                action: action.into(),
                note,
            };
            rows.push(match plan {
                Leaf::Missing => row("absent", "none", String::new()),
                Leaf::Foreign => row(
                    "present",
                    "kept",
                    format!("does not hold {}", ours.display()),
                ),
                Leaf::Shared(why) => row("present", "kept", why),
                Leaf::Restore(..) => row(
                    "present",
                    "remove",
                    "put back to what was there before the peering".into(),
                ),
                Leaf::Remove(_) => row(
                    "present",
                    "remove",
                    "nothing was there before the peering".into(),
                ),
                Leaf::Unknown(why) => row(
                    "unknown",
                    "kept",
                    format!("{why}; nothing is changed: decide by hand whether to put back what was there before this peering or remove it, then run the back-out again"),
                ),
            });
        }
        rows
    }

    /// Put each leaf path back, or remove it, keeping what was there in
    /// `backups` (in `bdir`). Run again, it changes nothing: a path put back
    /// no longer holds this peering's leaf.
    pub(super) fn take_back(
        &self,
        backups: &mut Vec<crate::federate::admit::Placed>,
        bdir: &Path,
    ) -> Result<(), String> {
        for ((target, _), plan) in self.targets.iter().zip(self.plans()) {
            let r = match plan {
                Leaf::Restore(bytes, _) => {
                    crate::federate::admit::publish(&bytes, target, backups, bdir)
                }
                Leaf::Remove(_) => crate::federate::admit::publish(b"", target, backups, bdir)
                    .and_then(|_| std::fs::remove_file(target)),
                Leaf::Missing | Leaf::Foreign | Leaf::Shared(_) | Leaf::Unknown(_) => Ok(()),
            };
            r.map_err(|e| format!("cannot take back {} ({e})", target.display()))?;
        }
        Ok(())
    }
}

/// Our core router's leaf on a goat-zenoh role core admitted with no route of
/// its own (no FED_CORE_ACL_ORG): admission placed it on this machine where
/// the role reads it (admit_leaf.rs `router_leaf`, FED_CORE_CERT and
/// FED_CORE_KEY overriding), so the back-out takes it back there. `None`
/// when no leaf path resolves.
pub fn role_leaf(
    repo: &Path,
    partner: &str,
    work: &Path,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Option<CoreLeaf>> {
    let role = crate::federate::admit::role_core(repo, partner, &var)
        .map_err(|e| anyhow::Error::from(goat_errors::coded("GB-221", format!("{e} (GB-221)"))))?;
    let (cert, key) = crate::federate::admit::router_leaf_paths(repo, role.as_ref(), &var);
    let mut leaf = CoreLeaf::new(work, cert, key);
    leaf.role = role;
    Ok((!leaf.targets.is_empty()).then_some(leaf))
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    #[test]
    fn admission_and_the_back_out_compose_the_leaf_paths_with_one_function() {
        let repo = role_core_checkout();
        std::fs::write(
            repo.path().join("ops/ansible/group_vars/core_router/leaf.yml"),
            "zenoh_router_leaf_cert_path: \"/srv/leaves/router-cert.pem\"\nzenoh_router_leaf_key_path: \"/srv/leaves/router-key.pem\"\n",
        )
        .unwrap();
        let role = crate::federate::admit::role_core(repo.path(), "xab", |_| None)
            .unwrap()
            .expect("the role core");
        let work = Path::new("/nonexistent/peerings/xab");
        for vars in [
            vec![],
            vec![("FED_CORE_CERT", "/etc/x/cert.pem")],
            vec![
                ("FED_CORE_CERT", "/etc/x/cert.pem"),
                ("FED_CORE_KEY", "/etc/x/key.pem"),
            ],
            vec![("FED_CORE_KEY", "  ")],
        ] {
            let var = |k: &str| {
                vars.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
                    .or_else(|| (k == "FED_SLOT_CHECK").then(|| "skip".into()))
            };
            let paths = crate::federate::admit::router_leaf_paths(repo.path(), Some(&role), var);
            let core = crate::federate::admit::Core::from_vars(
                repo.path(),
                "xab",
                "zagros",
                Some(role.clone()),
                var,
            )
            .unwrap_or_else(|m| panic!("{m:?}"));
            assert_eq!(
                (core.cert.clone(), core.key.clone()),
                paths,
                "admission, {vars:?}"
            );
            let leaf = role_leaf(repo.path(), "xab", work, var)
                .unwrap()
                .expect("a leaf");
            let got: Vec<PathBuf> = leaf.targets.iter().map(|(t, _)| t.clone()).collect();
            let want: Vec<PathBuf> = [paths.0, paths.1].into_iter().flatten().collect();
            assert_eq!(got, want, "the back-out, {vars:?}");
        }
    }
}
