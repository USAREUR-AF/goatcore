//! Phase 10's admission on a core deployed by the goat-zenoh role
//! (docs/design/goatbuilder.md, "Admission on a goat-zenoh role core").
//!
//! A core the goat-zenoh role deploys is already declared: an inventory group
//! of the site inventory whose group_vars configure the role, the play that
//! runs the role (the fleet pin of the component whose image variable those
//! group_vars set, `deploy_playbook:`), and the role's own `site_id`. This
//! finds that declaration, so admission restarts the core by running the
//! role's play on that group with `-e target=<group> -e site_id=<site_id>`
//! (`--check --diff` for the dry run), with no restart command typed for it.
//!
//! Used only when the deployment names no route of its own (FED_CORE_PLAY or
//! FED_CORE_RESTART stay overrides). Nothing found: admission asks for those
//! settings as before. Found but not resolvable (several groups, no
//! `site_id`, no play): refused with GB-236, naming what was looked for and
//! where.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The goat-zenoh role's `zenoh_identity_model` for a core that renders its
/// whole access control from the role's template (no org fragment).
pub const SLOT_POOL: &str = "per-uuid-slot-pool";

mod compose;
mod diff;
mod peerings;
mod results;
mod role_core;
mod tasks;

pub use compose::*;
pub use diff::*;
pub use peerings::*;
pub use results::*;
pub use role_core::*;
pub use tasks::*;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn checkout(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let base: &[(&str, &str)] = &[
            ("ops/ansible/roles/goat-zenoh/defaults/main.yml", "zenoh_router_image: \"x\"\nzenoh_sovereign_peerings: []\n"),
            ("ops/ansible/zenoh-deploy.yml", "- hosts: \"{{ target | mandatory }}\"\n"),
            ("ops/pins/fleet-pins.yaml", "components:\n  zenoh-router:\n    var: zenoh_router_image\n    ledger_component: zagros-zenoh\n    deploy_playbook: zenoh-deploy.yml\n  other:\n    var: other_image\n"),
        ];
        for (rel, text) in base.iter().chain(files.iter()) {
            let f = d.path().join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        d
    }

    pub(super) const INV: (&str, &str) = (
        "ops/ansible/inventory/core-router.ini",
        "[core_router]\nzagros-core ansible_host=192.0.2.10 ansible_user=goat\n",
    );
    pub(super) const GV: (&str, &str) = (
        "ops/ansible/group_vars/core_router/zenoh.yml",
        "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: zagros\n",
    );

    /// A removed or added line of the configuration that reads like a diff
    /// header ("-- before: ..." removed prints as "--- before: ...") stays in
    /// the diff: a block ends only after the lines its hunks count.
    #[test]
    fn a_diff_line_that_reads_like_a_header_stays_in_the_diff() {
        let out = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/x/config.json5\n+++ after: /tmp/a/config.json5.j2\n@@ -1,3 +1,2 @@\n--- before: /etc/y\n+++ after: z\n keep\n-gone\n\nchanged: [h]\n";
        let d = file_diff(out, "/etc/x/config.json5");
        assert_eq!(
            d,
            "--- before: /etc/x/config.json5\n+++ after\n@@ -1,3 +1,2 @@\n--- before: /etc/y\n+++ after: z\n keep\n-gone\n",
            "{d}"
        );
        assert_eq!(render_diff(out, "/etc/x/config.json5").unwrap(), d);
    }

    /// A control byte in a diff (an ESC inside a configuration string) is
    /// refused, never taken out: the router reads the render with it.
    #[test]
    fn a_control_byte_in_a_diff_is_refused_and_never_taken_out() {
        let out = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/x/config.json5\n+++ after: /tmp/a/config.json5.j2\n@@ -1,1 +1,1 @@\n-        cert_common_names: [\"op\"],\n+        cert_common_names: [\"x\\\u{1b}[m\", 'fed.xab.xaa.01'], //\"],\n\nchanged: [h]\n";
        let e = render_diff(out, "/etc/x/config.json5").unwrap_err();
        assert!(e.contains("U+001B"), "{e}");
        assert!(
            file_diff(out, "/etc/x/config.json5").contains('\u{1b}'),
            "never edited"
        );
    }

    /// The tags of a task, play or role entry as Ansible reads them: a list,
    /// or a string Ansible splits at commas (each part trimmed). A templated
    /// tag fails the walk.
    fn tags_of(v: &serde_yaml::Value) -> BTreeSet<String> {
        let t: BTreeSet<String> = match v.get("tags") {
            Some(serde_yaml::Value::String(s)) => s
                .split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect(),
            Some(serde_yaml::Value::Sequence(s)) => s
                .iter()
                .map(|x| {
                    x.as_str()
                        .map(String::from)
                        .expect("a tag that is not a string")
                })
                .collect(),
            None => BTreeSet::new(),
            Some(o) => panic!("tags that are not a list of strings: {o:?}"),
        };
        for x in &t {
            assert!(
                !x.contains("{{") && !x.contains("{%"),
                "a templated tag: {x}"
            );
        }
        t
    }

    /// What a play holds, as the walk reads it: every task it runs with its
    /// role and tags, every handler its roles and plays hold (with its
    /// role), and each meta dependency read from a role's meta file, as
    /// (role, dependency).
    #[derive(Default)]
    pub(super) struct Walk {
        pub(super) tasks: Vec<(String, serde_yaml::Value, BTreeSet<String>)>,
        pub(super) handlers: Vec<(String, serde_yaml::Value)>,
        pub(super) metas: BTreeSet<(String, String)>,
    }

    /// Every task `play` (under `root`) runs, with its role and the tags it
    /// carries, directly or inherited ([`walk_play`]).
    pub(super) fn play_tasks_in(
        root: &Path,
        play: &str,
    ) -> Vec<(String, serde_yaml::Value, BTreeSet<String>)> {
        walk_play(root, play).tasks
    }

    /// The file `stem` in `dir` as Ansible finds it: `stem`, `stem.yml`,
    /// `stem.yaml` or `stem.json`. Two of them fail the walk (which one
    /// Ansible reads is not this test's to guess).
    fn ansible_file(dir: &Path, stem: &str) -> Option<std::path::PathBuf> {
        let found: Vec<std::path::PathBuf> = ["", ".yml", ".yaml", ".json"]
            .iter()
            .map(|e| dir.join(format!("{stem}{e}")))
            .filter(|p| p.is_file())
            .collect();
        assert!(
            found.len() < 2,
            "two files Ansible may read as one: {found:?}"
        );
        found.into_iter().next()
    }

    /// A play as Ansible runs it: its own tasks, its roles', each role's
    /// meta dependencies (Ansible runs a dependency's main whatever
    /// `tasks_from` its entry names, and runs a role's dependencies
    /// whichever of its task files is included), blocks, imported or
    /// included task files and roles, and imported playbooks; with the
    /// handlers of every role reached and of every play. An import is
    /// looked for beside the file that names it first, then in the role's
    /// tasks folder; an include the other way round.
    pub(super) fn walk_play(root: &Path, play: &str) -> Walk {
        // A file the walk reads holds no YAML anchor, alias, merge key or
        // explicit key, in block or flow style: serde_yaml and Ansible's
        // loader would not read them alike.
        let load = |p: &Path| -> serde_yaml::Value {
            let text =
                std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            if let Some((what, l)) = yaml_indicator(&text) {
                panic!(
                    "{}: {what} ({l}): the walk reads no YAML anchor, alias or merge key, nor an explicit key",
                    p.display()
                );
            }
            let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
            fn merge(v: &serde_yaml::Value) -> bool {
                match v {
                    serde_yaml::Value::Mapping(m) => {
                        m.iter().any(|(k, v)| k.as_str() == Some("<<") || merge(v))
                    }
                    serde_yaml::Value::Sequence(s) => s.iter().any(merge),
                    _ => false,
                }
            }
            assert!(
                !merge(&v),
                "{}: a YAML anchor, alias or merge key (a '<<' key)",
                p.display()
            );
            v
        };
        // Every spelling Ansible accepts for the include and import modules.
        fn module<'a>(t: &'a serde_yaml::Value, m: &str) -> Option<&'a serde_yaml::Value> {
            [
                format!("ansible.builtin.{m}"),
                format!("ansible.legacy.{m}"),
                m.to_string(),
            ]
            .iter()
            .find_map(|k| t.get(k.as_str()))
        }
        struct W<'a> {
            root: &'a Path,
            load: &'a dyn Fn(&Path) -> serde_yaml::Value,
            out: std::cell::RefCell<Walk>,
            roles: std::cell::RefCell<BTreeSet<String>>,
        }
        impl W<'_> {
            fn role(&self, name: &str, file: &str, inherited: &BTreeSet<String>) {
                let dir = self.root.join("roles").join(name);
                if let Some(meta) = ansible_file(&dir.join("meta"), "main") {
                    let m = (self.load)(&meta);
                    for d in m
                        .get("dependencies")
                        .and_then(|d| d.as_sequence())
                        .cloned()
                        .unwrap_or_default()
                    {
                        let dn = d
                            .get("role")
                            .and_then(|r| r.as_str())
                            .or(d.as_str())
                            .unwrap()
                            .to_string();
                        self.out
                            .borrow_mut()
                            .metas
                            .insert((name.to_string(), dn.clone()));
                        let mut tags = inherited.clone();
                        tags.extend(tags_of(&d));
                        self.role(&dn, "main", &tags);
                    }
                }
                if self.roles.borrow_mut().insert(name.to_string()) {
                    if let Some(h) = ansible_file(&dir.join("handlers"), "main") {
                        for t in (self.load)(&h).as_sequence().cloned().unwrap_or_default() {
                            self.out.borrow_mut().handlers.push((name.to_string(), t));
                        }
                    }
                }
                let base = dir.join("tasks");
                let f = ansible_file(&base, file)
                    .unwrap_or_else(|| panic!("{}: no task file {file}", base.display()));
                let tasks = (self.load)(&f);
                self.list(name, &base, &base, &tasks, inherited);
            }
            /// `base` is the role's tasks folder (the playbook's folder for
            /// a play's own tasks), `cur` the folder of the file listed.
            fn list(
                &self,
                role: &str,
                base: &Path,
                cur: &Path,
                tasks: &serde_yaml::Value,
                inherited: &BTreeSet<String>,
            ) {
                for t in tasks.as_sequence().cloned().unwrap_or_default() {
                    let mut tags = inherited.clone();
                    tags.extend(tags_of(&t));
                    for k in ["block", "rescue", "always"] {
                        if let Some(c) = t.get(k) {
                            self.list(role, base, cur, c, &tags);
                        }
                    }
                    for m in ["include_tasks", "include_role"] {
                        if let Some(v) = module(&t, m) {
                            assert!(
                                v.get("apply").and_then(|a| a.get("tags")).is_none(),
                                "{m} with apply tags: {v:?}"
                            );
                        }
                    }
                    // An import's tasks carry its tags and those it inherits;
                    // an include's tasks carry only those it inherits (from
                    // the play, the role entry, a meta dependency's entry or
                    // a block), not the include's own. An import is looked
                    // for beside its file first, an include in the role's
                    // tasks folder first.
                    for (m, import) in [("import_tasks", true), ("include_tasks", false)] {
                        if let Some(v) = module(&t, m) {
                            let f = v
                                .as_str()
                                .or_else(|| v.get("file").and_then(|f| f.as_str()))
                                .unwrap();
                            let order = if import { [cur, base] } else { [base, cur] };
                            let p = order
                                .iter()
                                .map(|d| d.join(f))
                                .find(|p| p.is_file())
                                .unwrap_or_else(|| panic!("{f}: not found from {}", cur.display()));
                            let c = (self.load)(&p);
                            let dir = p.parent().unwrap().to_path_buf();
                            self.list(role, base, &dir, &c, if import { &tags } else { inherited });
                        }
                    }
                    for (m, import) in [("import_role", true), ("include_role", false)] {
                        if let Some(v) = module(&t, m) {
                            assert!(
                                v.get("handlers_from").is_none(),
                                "{m} with handlers_from, which this walk does not follow: {v:?}"
                            );
                            let n = v.get("name").and_then(|n| n.as_str()).unwrap();
                            let f = v
                                .get("tasks_from")
                                .and_then(|n| n.as_str())
                                .unwrap_or("main");
                            self.role(n, f, if import { &tags } else { inherited });
                        }
                    }
                    self.out
                        .borrow_mut()
                        .tasks
                        .push((role.to_string(), t.clone(), tags));
                }
            }
            /// A playbook's plays, and the playbooks it imports (whose
            /// plays carry the import's tags).
            fn playbook(&self, file: &Path, inherited: &BTreeSet<String>) {
                let dir = file.parent().unwrap().to_path_buf();
                for play in (self.load)(file).as_sequence().cloned().unwrap() {
                    let mut ptags = inherited.clone();
                    ptags.extend(tags_of(&play));
                    if let Some(v) = module(&play, "import_playbook") {
                        let f = v.as_str().unwrap();
                        self.playbook(&dir.join(f), &ptags);
                        continue;
                    }
                    for k in ["pre_tasks", "tasks", "post_tasks"] {
                        if let Some(ts) = play.get(k) {
                            self.list("", &dir, &dir, ts, &ptags);
                        }
                    }
                    for h in play
                        .get("handlers")
                        .and_then(|h| h.as_sequence())
                        .cloned()
                        .unwrap_or_default()
                    {
                        self.out.borrow_mut().handlers.push((String::new(), h));
                    }
                    for r in play
                        .get("roles")
                        .and_then(|r| r.as_sequence())
                        .cloned()
                        .unwrap_or_default()
                    {
                        let n = r
                            .get("role")
                            .and_then(|x| x.as_str())
                            .or(r.as_str())
                            .unwrap()
                            .to_string();
                        let mut tags = ptags.clone();
                        tags.extend(tags_of(&r));
                        self.role(&n, "main", &tags);
                    }
                }
            }
        }
        let w = W {
            root,
            load: &load,
            out: Default::default(),
            roles: Default::default(),
        };
        w.playbook(&root.join(play), &BTreeSet::new());
        w.out.into_inner()
    }

    pub(super) fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (rel, text) in files {
            let f = d.path().join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        d
    }

    /// What the walk cannot read as Ansible does fails it: a merge key in
    /// flow style or written as an explicit key, any explicit key, a merge
    /// key at a CR line break, a role imported with `handlers_from`, and two
    /// task files Ansible may read as one.
    #[test]
    fn the_tag_walk_refuses_what_it_cannot_read_as_ansible_does() {
        for (files, what) in [
            (
                vec![(
                    "roles/r/tasks/main.yml",
                    "- {name: flow, <<: {tags: [zenoh-admit]}, debug: {msg: m}}\n",
                )],
                "merge key",
            ),
            (
                vec![(
                    "roles/r/tasks/main.yml",
                    "- name: explicit\n  ? <<\n  : {tags: [zenoh-admit]}\n  debug: {msg: m}\n",
                )],
                "explicit key",
            ),
            (
                vec![(
                    "roles/r/tasks/main.yml",
                    "- ? name\n  : explicit\n  debug: {msg: m}\n",
                )],
                "explicit key",
            ),
            (
                vec![(
                    "roles/r/tasks/main.yml",
                    "- name: cr\r  <<: {tags: [zenoh-admit]}\r  debug: {msg: m}\r",
                )],
                "merge key",
            ),
            (
                vec![
                    (
                        "roles/r/tasks/main.yml",
                        "- name: hf\n  import_role:\n    name: s\n    handlers_from: other\n",
                    ),
                    ("roles/s/tasks/main.yml", "- name: s\n  debug: {msg: s}\n"),
                ],
                "handlers_from",
            ),
            (
                vec![
                    ("roles/r/tasks/main.yml", "- name: a\n  debug: {msg: a}\n"),
                    ("roles/r/tasks/main.yaml", "- name: b\n  debug: {msg: b}\n"),
                ],
                "two files",
            ),
        ] {
            let mut all = vec![("play.yml", "- hosts: localhost\n  roles: [r]\n")];
            all.extend(files);
            let d = tree(&all);
            let e = std::panic::catch_unwind(|| walk_play(d.path(), "play.yml"))
                .map(|_| ())
                .expect_err(what);
            let msg = e.downcast_ref::<String>().cloned().unwrap_or_default();
            assert!(msg.contains(what), "{what}: {msg}");
        }
    }

    /// A merge key, anchor or alias in a file the walk reads fails it:
    /// Ansible's loader applies a merge key's tags, which the walk would not
    /// see.
    #[test]
    fn the_tag_walk_refuses_a_merge_key_anchor_or_alias() {
        for task in [
            "- name: merged\n  <<: {tags: [zenoh-admit]}\n  debug: {msg: m}\n",
            "- name: anchored\n  tags: &t [zenoh-admit]\n  debug: {msg: a}\n- name: aliased\n  tags: *t\n  debug: {msg: b}\n",
        ] {
            let d = tree(&[
                ("play.yml", "- hosts: localhost\n  roles: [r]\n"),
                ("roles/r/tasks/main.yml", task),
            ]);
            let r = std::panic::catch_unwind(|| play_tasks_in(d.path(), "play.yml"));
            let e = r.expect_err(task);
            let msg = e
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_default();
            assert!(msg.contains("anchor, alias or merge key"), "{msg}");
        }
    }

    /// Only the restart asks for the restart, by the extra variable the
    /// role's admission task reads; the dry runs never do.
    #[test]
    fn only_the_restart_asks_for_the_restart() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        let ask = format!("-e {ADMIT_RESTART_VAR}=true ");
        assert!(c.admit_restart_cmd(r.path()).contains(&ask));
        assert!(!c.check_cmd_full_diff(r.path()).contains(ADMIT_RESTART_VAR));
        assert!(!c
            .check_cmd_with_vars(r.path(), Path::new("/w/v.json"))
            .contains(ADMIT_RESTART_VAR));
        assert!(!c.play_cmd(r.path(), false).contains(ADMIT_RESTART_VAR));
    }

    /// The owed restart asks for the restart and for it to be owed to phase
    /// 12's joint restart; the restart run now never owes it.
    #[test]
    fn the_owed_restart_asks_for_the_restart_owed() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        let owe = c.admit_owe_cmd(r.path());
        assert!(
            owe.contains(&format!("-e {ADMIT_RESTART_VAR}=true ")),
            "{owe}"
        );
        assert!(
            owe.contains(&format!("-e {RESTART_OWED_VAR}=true ")),
            "{owe}"
        );
        assert!(!c.admit_restart_cmd(r.path()).contains(RESTART_OWED_VAR));
        assert!(!c.check_cmd_full_diff(r.path()).contains(RESTART_OWED_VAR));
    }

    /// Admission restarts through the role's core only when the deployment
    /// names no route of its own; a blank setting is no setting.
    #[test]
    fn admission_uses_the_role_core_only_when_the_deployment_names_no_route() {
        let r = checkout(&[INV, GV]);
        let core = |pairs: &[(&str, &str)]| {
            let m: BTreeMap<String, String> = pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            crate::federate::admit::role_core(r.path(), "xab", move |k| m.get(k).cloned()).unwrap()
        };
        assert_eq!(core(&[]).map(|c| c.group), Some("core_router".to_string()));
        assert_eq!(
            core(&[("FED_CORE_PLAY", "  ")]).map(|c| c.group),
            Some("core_router".to_string())
        );
        assert!(core(&[("FED_CORE_PLAY", "core.yml")]).is_none());
        assert!(core(&[("FED_CORE_RESTART", "systemctl restart zenoh")]).is_none());
    }
}
