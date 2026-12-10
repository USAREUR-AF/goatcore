//! The admit play: its environment, tags and the tasks it may change, and the
//! diff of what it rendered.

use super::*;

/// What every ansible call admission makes on the core runs under, so the
/// output read is the text Ansible renders in the form this module reads:
/// colour off (`ANSIBLE_NOCOLOR=1`, and `ANSIBLE_FORCE_COLOR=0`, since a
/// forced colour wins over `ANSIBLE_NOCOLOR` in ansible-core 2.20 and an
/// environment value overrides an ansible.cfg's `force_color`); the default
/// stdout callback, with skipped hosts shown (so a skipped render is seen),
/// no check-mode markers and no task arguments in banners; results as JSON;
/// verbosity 0. An ESC anywhere in the output is refused all the same
/// ([`render_diff`]): that refusal is what holds whatever the configuration.
pub const ANSIBLE_ENV: &str = "env -u ANSIBLE_VERBOSITY ANSIBLE_NOCOLOR=1 ANSIBLE_FORCE_COLOR=0 \
ANSIBLE_STDOUT_CALLBACK=default ANSIBLE_DISPLAY_SKIPPED_HOSTS=true ANSIBLE_CHECK_MODE_MARKERS=false \
ANSIBLE_DISPLAY_ARGS_TO_STDOUT=false ANSIBLE_CALLBACK_RESULT_FORMAT=json \
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES";

/// The tag of the goat-zenoh tasks admission runs ([`ADMIT_TASKS`]): both
/// of its dry runs and its restart run `--tags zenoh-admit`, never the whole
/// role, so a task outside the subset (the CA bundle and trust roots, the
/// image, the orphaned-store record, the rollback ledger) never runs under
/// an admission. The compose file's render is in the subset, as a task that
/// must not change ([`TaskClass::Fixed`]): the restart reads it.
pub const ADMIT_TAG: &str = "zenoh-admit";

/// The play the subset is listed for: the fleet pins' deploy play for the
/// router. Admission refuses a core whose pins name another.
pub const ADMIT_PLAY: &str = "zenoh-deploy.yml";
/// A door's inventory: the door's group variables over the site's groups,
/// with no machine of its own ([`RoleCore::inventory_args`]).
pub(super) const DOOR_INVENTORY: &str = "inventory/doors-groupvars.ini";

/// What a task of the subset may do to the core host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskClass {
    /// Nothing: a fact, an assertion, a stat, a slurp, or a read that runs
    /// in check mode and never reports a change.
    Read,
    /// Render the core's configuration, which admission shows and binds.
    Render,
    /// Deliver the router leaf certificate or key admission places.
    Leaf,
    /// Render a file the restart uses that admission does not change (the
    /// compose file): it runs so the subset fails on what it cannot render,
    /// and any change it reports is refused.
    Fixed,
    /// Notify the restart, on admission's own run only
    /// ([`ADMIT_RESTART_VAR`]).
    Restart,
}

/// The extra variable admission's restart passes (`=true`), and only it:
/// the role's `Admission | restart the router on an admission's run` task
/// notifies the restart when it is set, so the router is recreated even when
/// the render and the leaf change nothing (a re-run after a failed restart).
pub const ADMIT_RESTART_VAR: &str = "goat_zenoh_admit_restart";

/// The extra variable that owes the router's restart (`=true`): the role's
/// restart handler writes the core's mark in /var/lib/goat/restart-owed
/// instead of recreating the router, and the last play of
/// peering-republisher.yml restarts it beside the edge and the republisher.
pub const RESTART_OWED_VAR: &str = "goat_zenoh_restart_owed";

/// The render task's name.
pub const RENDER_TASK: &str = "Render zenoh config.json5 directly (slot-pool mode)";

/// Every task that carries [`ADMIT_TAG`], as (role, name, class); the role is
/// empty for the play's own tasks. A unit test reads the role and the play
/// and fails on any tagged task not listed here, so a new one cannot join the
/// subset unexamined.
pub const ADMIT_TASKS: &[(&str, &str, TaskClass)] = &[
    (
        "",
        "Read the host's network facts afresh (the mesh interface may be minutes old)",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | edge-queryable lockdown carries its re-grants",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | the data router listens on its NetBird address",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | every fabric-wide read grant is a complete, reviewable line",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | no cross-tenant shape is the fabric-wide grant in disguise",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | no partner anchor holds the fabric-wide read",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | with several sovereign peerings, each reads its own sets only",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | a sovereign read narrowed to sets keeps its interest on the wire name",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | flatten the pre-cut partner slot ranges (ADR 1138)",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | no pre-cut partner slot holds the fabric-wide read",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | lazy storage — read the live slot set from the portal registry",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | lazy storage — refuse to render an anchor list that is not the live one",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Pre-flight | slot-pool salt must be non-empty in per-uuid-slot-pool mode",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Deliver the goatnet's router leaf cert to host",
        TaskClass::Leaf,
    ),
    (
        "goat-zenoh",
        "Deliver the goatnet's router leaf key to host",
        TaskClass::Leaf,
    ),
    (
        "goat-zenoh",
        "F-258 | resolve identity-model branch",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "GHSA-rr3p | read the portal's slot fragment",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "GHSA-rr3p | refuse to render slot subjects without the fragment",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "GHSA-rr3p | refuse an empty slot fragment",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "GHSA-rr3p | carry the fragment into the render",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "GHSA-rr3p | the fragment's digest matches its content and it declares every pool slot",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Lazy storage | discover active slot anchors (dirs holding rocksdb data)",
        TaskClass::Read,
    ),
    (
        "goat-zenoh",
        "Lazy storage | set zenoh_active_slot_anchors from discovery",
        TaskClass::Read,
    ),
    ("goat-zenoh", RENDER_TASK, TaskClass::Render),
    (
        "goat-zenoh",
        "Admission | restart the router on an admission's run",
        TaskClass::Restart,
    ),
    (
        "goat-zenoh",
        "Render zenoh docker-compose.yml",
        TaskClass::Fixed,
    ),
    (
        "goat-zenoh",
        "An owed restart refuses a changed compose file",
        TaskClass::Read,
    ),
];

/// The role's handlers the render and the leaf notify: they run whatever the
/// tags, after the subset, only on the restart (skipped in check mode).
pub const RESTART_HANDLERS: &[&str] = &[
    "Restart zenoh router",
    "Wait for zenoh router after restart",
    "Owe zenoh router restart",
];

/// Whether a task or handler (`role : name` banner) may report a change in
/// admission's runs: the render, the leaf, and the restart handlers.
pub(super) fn change_allowed(role: &str, name: &str, handler: bool) -> bool {
    if handler {
        return role == "goat-zenoh" && RESTART_HANDLERS.contains(&name);
    }
    ADMIT_TASKS.iter().any(|(r, n, c)| {
        *r == role
            && *n == name
            && matches!(c, TaskClass::Render | TaskClass::Leaf | TaskClass::Restart)
    })
}

/// The diff of `path` from a slot-pool role core's dry run ([`file_diff`]),
/// read from the role's render task (its banner `goat-zenoh : <name>`,
/// whole). Refused, with the reason: an ESC anywhere in the output, and any
/// other control byte but tab in a diff it printed; a task or handler that
/// reports a change other than the render, the leaf ([`ADMIT_TASKS`]) and the
/// restart handlers ([`RESTART_HANDLERS`]); a diff
/// Ansible skipped ("diff skipped"), the render task skipped on the host, a
/// render that changes a file other than `path`, and a render that reports a
/// change but prints no diff of `path`.
pub fn render_diff(output: &str, path: &str) -> Result<String, String> {
    // The render task's own output: from its `TASK [` line to the next task.
    let mut render = false;
    let mut seen = false;
    let mut changed = false;
    let mut task = String::new();
    let mut allowed = false;
    let all: Vec<&str> = output.split('\n').collect();
    // Colour is off for every call; an escape anywhere means it is not, and
    // a coloured header or result line would not be read as one.
    if let Some(i) = all.iter().position(|l| l.contains('\u{1b}')) {
        return Err(format!(
            "the dry run's output holds the control character U+001B (an escape sequence) on its line {} ({}), though ansible runs with colour off; it cannot be read as printed",
            i + 1,
            all[i].escape_debug()
        ));
    }
    let kinds = line_kinds(&all);
    for (i, &l) in all.iter().enumerate() {
        let in_diff = kinds[i] != LineKind::Other || (i > 0 && kinds[i - 1] == LineKind::Header);
        if in_diff {
            if let Some(c) = l.chars().find(|c| c.is_control() && *c != '\t') {
                return Err(format!(
                    "the dry run's diff holds the control character U+{:04X} on its output line {} ({}), which the router reads as part of the text and a reader of the diff does not see",
                    c as u32,
                    i + 1,
                    l.escape_debug()
                ));
            }
        }
        if kinds[i] == LineKind::Hunk {
            continue;
        }
        if l.starts_with("TASK [") || l.starts_with("RUNNING HANDLER [") || l.starts_with("PLAY ") {
            // `TASK [<role> : <name>] ****`, read whole: the role and the name.
            let inner = l
                .split_once('[')
                .and_then(|(_, r)| r.rsplit_once(']'))
                .map(|(n, _)| n)
                .unwrap_or_default();
            task = (*inner).to_string();
            let (role, name) = inner.split_once(" : ").unwrap_or(("", inner));
            let handler = l.starts_with("RUNNING HANDLER [");
            allowed = !l.starts_with("PLAY ") && change_allowed(role, name, handler);
            render = l.starts_with("TASK [") && role == "goat-zenoh" && name == RENDER_TASK;
            seen |= render;
            continue;
        }
        if l.starts_with("changed: [") && !allowed {
            return Err(format!(
                "the role's dry run also changes '{task}' ({}), which the restart would apply and this admission neither shows nor places; only the render, the router leaf and the restart may change",
                l.trim_end(),
            ));
        }
        if !render {
            continue;
        } else if l.contains("diff skipped") {
            return Err(format!(
                "Ansible printed no diff of {path} ('{}'), so what the core would load cannot be shown",
                l.trim()
            ));
        } else if l.starts_with("skipping: [") {
            return Err(format!(
                "the role skipped rendering {path} on the core host ('{}'), so it would not load these rules",
                l.trim()
            ));
        } else if let Some(p) = l
            .strip_prefix("--- before: ")
            .filter(|_| kinds[i] == LineKind::Header)
        {
            if p.trim_end() != path {
                return Err(format!(
                    "the role's render changes {} where the core's configuration is {path}",
                    p.trim_end()
                ));
            }
        } else if l.starts_with("changed: [") {
            changed = true;
        }
    }
    if !seen {
        return Err(format!(
            "the role's dry run ran no task rendering {path} (\"Render zenoh config.json5\")"
        ));
    }
    let diff = file_diff(output, path);
    if changed && diff.is_empty() {
        return Err(format!(
            "the role's render of {path} reports a change but Ansible printed no diff of it"
        ));
    }
    Ok(diff)
}

/// The certificates of a PEM bundle, as (`sha256:<hex of the DER>`,
/// subject), in the bundle's order. Refused: a bundle that holds no
/// certificate, and a PEM block that is not one.
pub fn pem_certs(pem: &[u8]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for (i, p) in x509_parser::pem::Pem::iter_from_buffer(pem).enumerate() {
        let p = p.map_err(|e| format!("its PEM block {} does not parse ({e})", i + 1))?;
        if p.label != "CERTIFICATE" {
            return Err(format!(
                "its PEM block {} is a {}, not a certificate",
                i + 1,
                p.label
            ));
        }
        let c = p
            .parse_x509()
            .map_err(|e| format!("its certificate {} does not parse ({e})", i + 1))?;
        out.push((
            crate::federate::confirm::sha256(&p.contents),
            c.subject().to_string(),
        ));
    }
    if out.is_empty() {
        return Err("it holds no certificate".into());
    }
    Ok(out)
}

/// The CA bundle a rendered configuration makes the router load: its
/// `transport.link.tls.root_ca_certificate`. Refused: a render that names
/// none, and one that carries another root anywhere, as a key or inside a
/// string (an endpoint's `#root_ca_certificate_file=`, `_raw=` or
/// `_base64=` option, which Zenoh reads per endpoint); mTLS not exactly on,
/// globally or on an endpoint; and a listen or connect endpoint, in the list
/// or the per-mode form, that is not `tls/` or `quic/`.
pub fn rendered_root_ca(text: &str) -> Result<String, String> {
    use crate::federate::acl_entries::{Kind, Node};
    let root = crate::federate::acl_entries::parse(text)?;
    fn walk(n: &Node, path: &str) -> Result<(), String> {
        match &n.kind {
            Kind::Object(m) => {
                for (k, v) in m {
                    let p = format!("{path}.{k}");
                    if k.starts_with("root_ca_certificate")
                        && p != ".transport.link.tls.root_ca_certificate"
                    {
                        return Err(format!("the render sets {} ({}), a trust root besides the CA bundle admission binds", &p[1..], k));
                    }
                    walk(v, &p)?;
                }
            }
            Kind::Array(a) => {
                for v in a {
                    walk(v, path)?;
                }
            }
            Kind::Scalar(serde_json::Value::String(s)) => {
                if s.contains("enable_mtls") {
                    // An endpoint's options follow its '#', ';'-separated
                    // key=value pairs: enable_mtls must be one of them, once,
                    // and exactly true.
                    let opts: Vec<&str> = s
                        .split_once('#')
                        .map(|(_, o)| o.split(';').collect())
                        .unwrap_or_default();
                    let vals: Vec<&str> = opts
                        .iter()
                        .filter_map(|o| o.split_once('='))
                        .filter(|(k, _)| *k == "enable_mtls")
                        .map(|(_, v)| v)
                        .collect();
                    if s.matches("enable_mtls").count() != 1 || vals != ["true"] {
                        return Err(format!(
                            "the render's {} holds '{s}', whose enable_mtls option is not exactly one enable_mtls=true: mTLS off on that endpoint means its peers present no certificate, so no subject's CN matches",
                            &path[1..]
                        ));
                    }
                }
                for o in [
                    "root_ca_certificate_file",
                    "root_ca_certificate_raw",
                    "root_ca_certificate_base64",
                ] {
                    if s.contains(o) {
                        return Err(format!(
                            "the render's {} holds '{s}', whose {o} option gives Zenoh a trust root besides the CA bundle admission binds",
                            &path[1..]
                        ));
                    }
                }
            }
            Kind::Scalar(_) => {}
        }
        Ok(())
    }
    walk(&root, "")?;
    // Every link the router listens on or dials is TLS or QUIC: a tcp/,
    // ws/ or other endpoint carries no certificate.
    for k in ["listen", "connect"] {
        let Some(e) = root.get(k).and_then(|n| n.get("endpoints")) else {
            continue;
        };
        let mut eps: Vec<&Node> = Vec::new();
        match &e.kind {
            Kind::Array(a) => eps.extend(a),
            Kind::Object(m) => {
                for (mode, v) in m {
                    match &v.kind {
                        Kind::Array(a) => eps.extend(a),
                        _ => {
                            return Err(format!(
                                "the render's {k}.endpoints.{mode} is not a list of endpoints"
                            ))
                        }
                    }
                }
            }
            _ => {
                return Err(format!(
                    "the render's {k}.endpoints is neither a list nor a list per mode"
                ))
            }
        }
        for n in eps {
            let s = n.str().ok_or_else(|| {
                format!("the render's {k}.endpoints holds an endpoint that is not a string")
            })?;
            if !(s.starts_with("tls/") || s.starts_with("quic/")) {
                return Err(format!(
                    "the render's {k}.endpoints holds '{s}', which is not a tls/ or quic/ endpoint: its peers present no certificate, so no subject's CN matches"
                ));
            }
        }
    }
    let tls = root
        .get("transport")
        .and_then(|n| n.get("link"))
        .and_then(|n| n.get("tls"));
    let ca: String = tls
        .and_then(|n| n.get("root_ca_certificate"))
        .and_then(|n| n.str())
        .map(String::from)
        .ok_or("the render sets no transport.link.tls.root_ca_certificate, so the CA bundle the router loads is not known")?;
    if !matches!(
        tls.and_then(|n| n.get("enable_mtls")).map(|n| &n.kind),
        Some(Kind::Scalar(serde_json::Value::Bool(true)))
    ) {
        return Err("the render does not set transport.link.tls.enable_mtls: true, so the router's peers need present no certificate and no subject's CN matches".into());
    }
    Ok(ca)
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// A core configured through a door inventory, as a goatlite's is: every
    /// ansible call reads inventory/mgmt-hosts.ini first, so the core group's
    /// variables can name another machine of the goatnet by hostvars (a
    /// joining site's router, tutorial 2). With the door inventory alone that
    /// lookup failed and the dry run before approval stopped (GB-195).
    #[test]
    fn a_door_inventory_is_read_after_the_site_inventory() {
        let core = RoleCore {
            group: "zagros_hosts".into(),
            inventory: DOOR_INVENTORY.into(),
            site_id: "zagros".into(),
            play: ADMIT_PLAY.into(),
            machines: 1,
        };
        let r = checkout(&[("ops/ansible/inventory/mgmt-hosts.ini", "[zagros_hosts]\nmgmt-zagros-01 ansible_host=192.0.2.10\n[beta_hosts]\nbeta-core-1 ansible_host=192.0.2.11\n")]);
        let both = "-i 'inventory/mgmt-hosts.ini' -i 'inventory/doors-groupvars.ini' ";
        let play = core.play_cmd(r.path(), true);
        assert!(
            play.contains(&format!(
                "ansible-preflight.sh {both}-e target='zagros_hosts'"
            )),
            "{play}"
        );
        let fetch = core.fetch_cmd(r.path(), "/etc/x", Path::new("/w/x"));
        assert!(
            fetch.contains(&format!("ansible 'zagros_hosts' {both}-b ")),
            "{fetch}"
        );
        // No mgmt-hosts.ini in the checkout: the door inventory alone, as before.
        let bare = checkout(&[]);
        assert!(core
            .play_cmd(bare.path(), true)
            .contains("ansible-preflight.sh -i 'inventory/doors-groupvars.ini' -e "));
        // Any other inventory is read alone.
        let other = RoleCore {
            inventory: "inventory/core-router.ini".into(),
            ..core
        };
        assert!(other
            .play_cmd(r.path(), true)
            .contains("ansible-preflight.sh -i 'inventory/core-router.ini' -e "));
    }

    /// A check run printing `body` under the slot-pool render task.
    fn check_run(body: &str) -> String {
        format!("PLAY [core_router] ****\n\nTASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n{body}\nPLAY RECAP ****\n")
    }

    const CFG: &str = "/etc/xaa-zenoh/config.json5";

    #[test]
    fn the_render_tasks_diff_of_the_configuration_is_read_or_refused() {
        let hunk =
            "@@ -7,2 +7,3 @@\n       subjects: [\n+        { id: \"sovereign-xab\" },\n       ],\n";
        let ok = check_run(&format!(
            "--- before: {CFG}\n+++ after: /tmp/ansible-local-1/config.json5.j2\n{hunk}\nchanged: [xaa-core]\n"
        ));
        assert_eq!(
            render_diff(&ok, CFG).unwrap(),
            format!("--- before: {CFG}\n+++ after\n{hunk}")
        );
        // No change: nothing to read, and nothing refused.
        assert_eq!(
            render_diff(&check_run("ok: [xaa-core]\n"), CFG).unwrap(),
            ""
        );
        for (body, why) in [
            (
                "diff skipped: source file size is greater than 104448\nchanged: [xaa-core]\n".to_string(),
                "diff skipped",
            ),
            ("skipping: [xaa-core]\n".to_string(), "skipped rendering"),
            ("changed: [xaa-core]\n".to_string(), "printed no diff"),
            (
                format!("--- before: /etc/other/config.json5\n+++ after: /tmp/x\n{hunk}\nchanged: [xaa-core]\n"),
                "/etc/other/config.json5",
            ),
        ] {
            let e = render_diff(&check_run(&body), CFG).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
        // Under another task, a skipped diff is not the configuration's.
        let elsewhere = format!(
            "TASK [goat-zenoh : Deliver the goatnet's router leaf cert to host] ****\ndiff skipped: source file appears to be binary\nchanged: [xaa-core]\n\n{}",
            check_run("ok: [xaa-core]\n")
        );
        assert!(render_diff(&elsewhere, CFG).is_ok());
        // No render task at all.
        assert!(render_diff("TASK [x] ****\nok: [xaa-core]\n", CFG)
            .unwrap_err()
            .contains("no task rendering"));
    }

    /// Output in colour (an ESC anywhere) is refused: admission runs ansible
    /// with colour off, and a coloured header or result line would not be
    /// read as one.
    #[test]
    fn output_in_colour_is_refused() {
        let out = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n\x1b[0;31m--- before: /etc/x/config.json5\x1b[0m\n+++ after: /tmp/a\n@@ -1,1 +1,1 @@\n-a\n+b\n\n\x1b[0;33mchanged: [h]\x1b[0m\n";
        let e = render_diff(out, "/etc/x/config.json5").unwrap_err();
        assert!(e.contains("U+001B"), "{e}");
    }

    /// The restart runs the whole play: its dry run may change the render and
    /// the router leaf admission places (and the restart handler), nothing
    /// else.
    #[test]
    fn a_dry_run_may_change_the_render_and_the_router_leaf_only() {
        let render = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/x/config.json5\n+++ after: /tmp/a\n@@ -1,1 +1,1 @@\n-a\n+b\n\nchanged: [h]\n";
        let leaf = "TASK [goat-zenoh : Deliver the goatnet's router leaf cert to host] ****\nchanged: [h]\nTASK [goat-zenoh : Deliver the goatnet's router leaf key to host] ****\nchanged: [h]\n";
        let handler = "RUNNING HANDLER [goat-zenoh : Restart zenoh router] ****\nchanged: [h]\n";
        assert!(render_diff(&format!("{leaf}{render}{handler}"), "/etc/x/config.json5").is_ok());
        for other in [
            "TASK [goat-zenoh : Render zenoh docker-compose.yml] ****\nchanged: [h]\n",
            "TASK [goat-zenoh : Deliver repo-side extra trust roots to host] ****\nchanged: [h] => (item=a.pem)\n",
            "TASK [goat-zenoh : Deliver the goatnet's CA root cert to host] ****\nchanged: [h]\n",
        ] {
            let e = render_diff(&format!("{render}{other}"), "/etc/x/config.json5").unwrap_err();
            let name = other.split(" : ").nth(1).unwrap().split(']').next().unwrap();
            assert!(e.contains(name), "{e}");
        }
        // The handlers allowed are the role's own.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ops/ansible/roles/goat-zenoh");
        let handlers = std::fs::read_to_string(root.join("handlers/main.yml")).unwrap();
        for n in RESTART_HANDLERS {
            assert!(handlers.contains(&format!("name: {n}\n")), "{n}");
        }
    }

    /// The handlers a run under the tag runs: Ansible runs a notified
    /// handler whatever its tags, so every handler whose name or `listen`
    /// a task under the tag notifies, and every one those notify, as
    /// (role, handler).
    fn handlers_run(w: &Walk) -> Vec<(String, serde_yaml::Value)> {
        let names = |v: Option<&serde_yaml::Value>| -> Vec<String> {
            match v {
                Some(serde_yaml::Value::String(s)) => vec![s.clone()],
                Some(serde_yaml::Value::Sequence(s)) => s
                    .iter()
                    .map(|x| {
                        x.as_str()
                            .expect("a notify or listen that is not a string")
                            .to_string()
                    })
                    .collect(),
                None => vec![],
                Some(o) => panic!("a notify or listen that is not a list of strings: {o:?}"),
            }
        };
        let mut notified: BTreeSet<String> = w
            .tasks
            .iter()
            .filter(|(_, _, tags)| tags.contains(ADMIT_TAG))
            .flat_map(|(_, t, _)| names(t.get("notify")))
            .collect();
        let mut run: Vec<(String, serde_yaml::Value)> = Vec::new();
        loop {
            let more: Vec<&(String, serde_yaml::Value)> = w
                .handlers
                .iter()
                .filter(|h| !run.contains(h))
                .filter(|(_, h)| {
                    names(h.get("name"))
                        .iter()
                        .chain(names(h.get("listen")).iter())
                        .any(|n| notified.contains(n))
                })
                .collect();
            if more.is_empty() {
                return run;
            }
            for h in more {
                notified.extend(names(h.1.get("notify")));
                run.push(h.clone());
            }
        }
    }

    /// The tasks the walk finds under the tag are the ones Ansible runs with
    /// `--tags zenoh-admit` (ansible-core 2.20, `ansible-playbook --tags
    /// zenoh-admit` on these files, which name each task it ran): includes
    /// and imports in every spelling (`ansible.legacy.` too), an import
    /// beside the importing file in a subfolder, and an include's tasks
    /// under the tags inherited from the play, a role entry, a meta
    /// dependency's entry or a block, never the include's own.
    #[test]
    fn the_tag_walk_runs_what_ansible_runs_under_the_tag() {
        let d = tree(&[
            ("play.yml", "- hosts: localhost\n  tags: [zenoh-admit]\n  tasks:\n    - name: P include (untagged task, tagged play)\n      include_tasks: inc_p.yml\n- hosts: localhost\n  tasks:\n    - name: T include (tagged include task)\n      include_tasks: inc_t.yml\n      tags: [zenoh-admit]\n    - block:\n        - name: B include (inside tagged block)\n          include_tasks: inc_b.yml\n      tags: [zenoh-admit]\n  roles:\n    - role: r\n      tags: [zenoh-admit]\n    - role: m\n"),
            ("inc_p.yml", "- name: inside p\n  debug: {msg: p}\n"),
            ("inc_t.yml", "- name: inside t\n  debug: {msg: t}\n"),
            ("inc_b.yml", "- name: inside b\n  debug: {msg: b}\n"),
            ("roles/r/tasks/main.yml", "- name: R include\n  include_tasks: inc_r.yml\n- name: R legacy import\n  ansible.legacy.import_tasks: sub/s.yml\n- name: R legacy import_role\n  ansible.legacy.import_role:\n    name: d\n"),
            ("roles/r/tasks/inc_r.yml", "- name: inside r\n  debug: {msg: r}\n"),
            ("roles/r/tasks/sub/s.yml", "- name: sub s\n  debug: {msg: s}\n- name: sub rel import\n  import_tasks: t.yml\n"),
            ("roles/r/tasks/sub/t.yml", "- name: sub-dir t\n  debug: {msg: subdir}\n"),
            ("roles/r/tasks/t.yml", "- name: tasks-dir t\n  debug: {msg: tasksdir}\n"),
            ("roles/d/tasks/main.yml", "- name: D main\n  debug: {msg: d}\n"),
            ("roles/m/meta/main.yml", "dependencies:\n  - role: h\n    tags: [zenoh-admit]\n"),
            ("roles/m/tasks/main.yml", "- name: M main untagged\n  debug: {msg: m}\n"),
            ("roles/h/tasks/main.yml", "- name: H include\n  include_tasks: real.yml\n"),
            ("roles/h/tasks/real.yml", "- name: H real (in include)\n  debug: {msg: h}\n"),
        ]);
        let static_entry = |t: &serde_yaml::Value| {
            t.get("block").is_some()
                || ["import_tasks", "import_role"].iter().any(|m| {
                    ["ansible.builtin.", "ansible.legacy.", ""]
                        .iter()
                        .any(|p| t.get(format!("{p}{m}").as_str()).is_some())
                })
        };
        let got: BTreeSet<(String, String)> = play_tasks_in(d.path(), "play.yml")
            .into_iter()
            .filter(|(_, t, tags)| tags.contains(ADMIT_TAG) && !static_entry(t))
            .map(|(r, t, _)| {
                (
                    r,
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string(),
                )
            })
            .collect();
        let want: BTreeSet<(String, String)> = [
            ("", "P include (untagged task, tagged play)"),
            ("", "inside p"),
            ("r", "R include"),
            ("r", "inside r"),
            ("r", "sub s"),
            ("r", "sub-dir t"),
            ("d", "D main"),
            ("h", "H include"),
            ("h", "H real (in include)"),
            ("", "T include (tagged include task)"),
            ("", "B include (inside tagged block)"),
            ("", "inside b"),
        ]
        .iter()
        .map(|(r, n)| (r.to_string(), n.to_string()))
        .collect();
        assert_eq!(got, want);
    }

    /// The walk follows what ansible-core 2.20 runs with `--tags
    /// zenoh-admit` on these files (each task and handler it ran is named):
    /// a tagged task in an imported playbook and every task of a playbook
    /// imported with the tag; an include in a subfolder's file found in the
    /// role's tasks folder first and beside the file second, an import the
    /// other way round; a role's `meta/main.yaml` and `tasks/main.yaml`; and
    /// every handler a task under the tag notifies, by name or `listen`,
    /// and those it notifies, whatever their tags.
    #[test]
    fn the_tag_walk_follows_playbooks_includes_meta_files_and_handlers_as_ansible_does() {
        let d = tree(&[
            ("imp.yml", "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: S2 tagged task in imported playbook\n      debug: {msg: s2}\n      tags: [zenoh-admit]\n    - name: S2 untagged in imported playbook\n      debug: {msg: s2u}\n"),
            ("imp2.yml", "- hosts: localhost\n  gather_facts: false\n  tasks:\n    - name: S2b untagged task in tagged import_playbook\n      debug: {msg: s2b}\n"),
            ("play.yml", "- import_playbook: imp.yml\n- import_playbook: imp2.yml\n  tags: [zenoh-admit]\n- hosts: localhost\n  gather_facts: false\n  roles:\n    - role: r5\n      tags: [zenoh-admit]\n    - role: h3w\n    - role: r6\n"),
            ("roles/h3/tasks/main.yml", "- name: S3 dep via meta main.yaml\n  debug: {msg: h3}\n"),
            ("roles/h3w/meta/main.yaml", "dependencies:\n  - role: h3\n    tags: [zenoh-admit]\n"),
            ("roles/h3w/tasks/main.yaml", "- name: h3w main yaml task\n  debug: {msg: h3w}\n  tags: [zenoh-admit]\n"),
            ("roles/r5/tasks/main.yml", "- name: r5 import sub\n  import_tasks: sub/s.yml\n- name: r5 include sub\n  include_tasks: sub/i.yml\n"),
            ("roles/r5/tasks/t.yml", "- name: tasks-dir t\n  debug: {msg: tasksdir}\n"),
            ("roles/r5/tasks/sub/i.yml", "- name: S10 include from included sub\n  include_tasks: t.yml\n- name: S10 import from included sub\n  import_tasks: t.yml\n"),
            ("roles/r5/tasks/sub/only.yml", "- name: sub-dir only\n  debug: {msg: only}\n"),
            ("roles/r5/tasks/sub/s.yml", "- name: S5 include from imported sub\n  include_tasks: t.yml\n- name: S5 import from imported sub\n  import_tasks: t.yml\n- name: S5 include only-in-sub\n  include_tasks: only.yml\n"),
            ("roles/r5/tasks/sub/t.yml", "- name: sub-dir t\n  debug: {msg: subdir}\n"),
            ("roles/r6/handlers/main.yml", "- name: Restart zenoh router\n  debug: {msg: restart}\n  changed_when: true\n  notify: chained\n- name: S6 extra handler listening\n  debug: {msg: listen}\n  listen: Restart zenoh router\n  tags: [other]\n- name: S6 handler include\n  include_tasks: hinc.yml\n  listen: Restart zenoh router\n- name: S6 chained handler\n  debug: {msg: chained}\n  listen: chained\n- name: S6 not notified\n  debug: {msg: nn}\n"),
            ("roles/r6/tasks/hinc.yml", "- name: S6 task in a handler include (untagged)\n  debug: {msg: hinc}\n"),
            ("roles/r6/tasks/main.yml", "- name: S6 notifier\n  debug: {msg: n}\n  changed_when: true\n  notify: Restart zenoh router\n  tags: [zenoh-admit]\n"),
        ]);
        let walk = walk_play(d.path(), "play.yml");
        let static_entry = |t: &serde_yaml::Value| {
            ["import_tasks", "import_role"]
                .iter()
                .any(|m| t.get(*m).is_some())
        };
        let got: BTreeSet<(String, String)> = walk
            .tasks
            .iter()
            .filter(|(_, t, tags)| tags.contains(ADMIT_TAG) && !static_entry(t))
            .map(|(r, t, _)| {
                (
                    r.clone(),
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string(),
                )
            })
            .collect();
        let want: BTreeSet<(String, String)> = [
            ("", "S2 tagged task in imported playbook"),
            ("", "S2b untagged task in tagged import_playbook"),
            ("r5", "S5 include from imported sub"),
            ("r5", "tasks-dir t"),
            ("r5", "sub-dir t"),
            ("r5", "S5 include only-in-sub"),
            ("r5", "sub-dir only"),
            ("r5", "r5 include sub"),
            ("r5", "S10 include from included sub"),
            ("h3", "S3 dep via meta main.yaml"),
            ("h3w", "h3w main yaml task"),
            ("r6", "S6 notifier"),
        ]
        .iter()
        .map(|(r, n)| (r.to_string(), n.to_string()))
        .collect();
        assert_eq!(got, want);
        assert!(walk.metas.contains(&("h3w".to_string(), "h3".to_string())));
        // Ansible runs these four handlers (and the task the include in one
        // of them names), not "S6 not notified".
        let handlers: Vec<(String, String)> = handlers_run(&walk)
            .iter()
            .map(|(r, h)| {
                (
                    r.clone(),
                    h.get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string(),
                )
            })
            .collect();
        let want: Vec<(String, String)> = [
            "Restart zenoh router",
            "S6 extra handler listening",
            "S6 handler include",
            "S6 chained handler",
        ]
        .iter()
        .map(|n| ("r6".to_string(), n.to_string()))
        .collect();
        assert_eq!(handlers, want);
    }

    /// Admission runs the role's `zenoh-admit` subset only, and every task in
    /// it is one [`ADMIT_TASKS`] names with its class: the tasks the play runs
    /// (its own, its roles', their meta dependencies, blocks and imported or
    /// included files) that carry the tag, directly or inherited, are exactly
    /// that list; each class's tasks use the modules the class allows; no task
    /// is tagged `always` (it would run under any tag); no tagged task touches
    /// the CA bundle or a trust root; and no include or block is tagged.
    #[test]
    fn the_admit_tag_holds_exactly_the_listed_tasks_and_no_trust_root() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/ansible");
        let walk = walk_play(&root, ADMIT_PLAY);
        assert!(
            walk.metas
                .contains(&("goat-zenoh".to_string(), "rollback-ledger".to_string())),
            "the walk reads the role's meta dependency from its meta file: {:?}",
            walk.metas
        );
        // The handlers a run under the tag runs are the restart's two, in
        // the role, and neither includes or imports anything.
        let mut ran = Vec::new();
        for (role, h) in handlers_run(&walk) {
            let name = h
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            assert!(
                role == "goat-zenoh" && RESTART_HANDLERS.contains(&name.as_str()),
                "the handler '{role} : {name}' runs under {ADMIT_TAG} but is not one of RESTART_HANDLERS"
            );
            for m in [
                "include_tasks",
                "import_tasks",
                "include_role",
                "import_role",
                "block",
            ] {
                assert!(
                    ["ansible.builtin.", "ansible.legacy.", ""]
                        .iter()
                        .all(|p| h.get(format!("{p}{m}").as_str()).is_none()),
                    "the handler '{name}' uses {m}"
                );
            }
            ran.push(name);
        }
        for h in RESTART_HANDLERS {
            assert!(
                ran.iter().any(|n| n == h),
                "'{h}' does not run on admission's restart: {ran:?}"
            );
        }
        let tasks = walk.tasks;
        let mut seen = Vec::new();
        for (role, t, tags) in &tasks {
            let name = t
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            assert!(
                !tags.contains("always"),
                "'{role} : {name}' is tagged always"
            );
            if !tags.contains(ADMIT_TAG) {
                continue;
            }
            let class = ADMIT_TASKS
                .iter()
                .find(|(r, n, _)| r == role && *n == name)
                .map(|(_, _, c)| *c)
                .unwrap_or_else(|| {
                    panic!("'{role} : {name}' carries {ADMIT_TAG} but is not in ADMIT_TASKS")
                });
            let module = [
                "set_fact",
                "assert",
                "stat",
                "slurp",
                "setup",
                "debug",
                "command",
                "shell",
                "template",
                "copy",
                "include_tasks",
                "import_tasks",
                "include_role",
                "import_role",
                "block",
            ]
            .iter()
            .find(|m| {
                t.get(format!("ansible.builtin.{m}").as_str()).is_some()
                    || t.get(format!("ansible.legacy.{m}").as_str()).is_some()
                    || t.get(**m).is_some()
            })
            .unwrap_or_else(|| panic!("'{name}': a module this test does not know"));
            let flag = |k: &str| t.get(k).and_then(|v| v.as_bool());
            let ok = match class {
                TaskClass::Read => match *module {
                    "set_fact" | "assert" | "stat" | "slurp" | "setup" | "debug" => true,
                    "command" | "shell" => {
                        flag("check_mode") == Some(false) && flag("changed_when") == Some(false)
                    }
                    _ => false,
                },
                TaskClass::Render | TaskClass::Fixed => *module == "template",
                TaskClass::Leaf => *module == "copy",
                TaskClass::Restart => {
                    *module == "debug"
                        && t.get("notify").and_then(|v| v.as_str()) == Some(RESTART_HANDLERS[0])
                        && t.get("when")
                            .and_then(|v| v.as_str())
                            .is_some_and(|w| w.contains(ADMIT_RESTART_VAR))
                }
            };
            assert!(ok, "'{name}' ({class:?}) uses {module}");
            let body = serde_yaml::to_string(t).unwrap().to_lowercase();
            for w in ["ca-root", "extra_ca", "trust", "ca_root", "spire"] {
                assert!(
                    !body.contains(w),
                    "'{name}' carries {ADMIT_TAG} and mentions {w}"
                );
            }
            assert!(!tags.contains("trust-anchors"), "'{name}'");
            seen.push((role.clone(), name));
        }
        for (r, n, _) in ADMIT_TASKS {
            assert!(
                seen.iter().any(|(sr, sn)| sr == r && sn == n),
                "'{r} : {n}' is in ADMIT_TASKS but carries no {ADMIT_TAG}"
            );
        }
        // Every task that touches the CA bundle or a trust root is outside
        // the subset, and so is every rollback-ledger task (it reports a
        // change on every run).
        for (role, t, tags) in &tasks {
            let body = serde_yaml::to_string(t).unwrap();
            if body.contains("ca-root-cert")
                || body.contains("extra_ca")
                || tags.contains("trust-anchors")
                || role == "rollback-ledger"
            {
                assert!(!tags.contains(ADMIT_TAG), "{body}");
            }
        }
    }

    /// The subset is listed for one play: the play the fleet pins name for
    /// the router's image (what admission's [`RoleCore`] runs) is it.
    #[test]
    fn the_fleet_pins_deploy_the_router_with_the_admission_play() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let pins: serde_yaml::Value = serde_yaml::from_str(
            &std::fs::read_to_string(root.join("ops/pins/fleet-pins.yaml")).unwrap(),
        )
        .unwrap();
        let comps = pins.get("components").and_then(|c| c.as_mapping()).unwrap();
        let router: Vec<_> = comps
            .values()
            .filter(|c| c.get("var").and_then(|v| v.as_str()) == Some("zenoh_router_image"))
            .collect();
        assert_eq!(router.len(), 1);
        assert_eq!(
            router[0].get("deploy_playbook").and_then(|v| v.as_str()),
            Some(ADMIT_PLAY)
        );
    }

    /// The rendered configuration names the CA bundle the router loads, and
    /// nothing else may: an endpoint string or a key that carries its own
    /// root (Zenoh's `root_ca_certificate_file`, `_raw` and `_base64`
    /// options) is refused.
    #[test]
    fn the_render_names_one_ca_bundle() {
        let ok = r#"{ transport: { link: { tls: { root_ca_certificate: "/etc/x/tls/ca-root-cert.pem", enable_mtls: true } } },
          listen: { endpoints: ["tls/0.0.0.0:7447"] } }"#;
        assert_eq!(rendered_root_ca(ok).unwrap(), "/etc/x/tls/ca-root-cert.pem");
        for opt in [
            "root_ca_certificate_file=/tmp/a.pem",
            "root_ca_certificate_raw=x",
            "root_ca_certificate_base64=eA",
        ] {
            let bad = ok.replace("tls/0.0.0.0:7447", &format!("tls/192.0.2.9:7447#{opt}"));
            let e = rendered_root_ca(&bad).unwrap_err();
            assert!(e.contains(opt.split('=').next().unwrap()), "{e}");
        }
        let key = ok.replace(
            "root_ca_certificate: ",
            "root_ca_certificate_base64: \"eA\", root_ca_certificate: ",
        );
        assert!(rendered_root_ca(&key)
            .unwrap_err()
            .contains("root_ca_certificate_base64"));
        assert!(rendered_root_ca("{ a: 1 }")
            .unwrap_err()
            .contains("root_ca_certificate"));
    }

    /// An endpoint's `enable_mtls=` option is read whole: only `true`, and
    /// once.
    #[test]
    fn an_endpoints_mtls_option_is_read_exactly_and_once() {
        let r = |ep: &str| {
            rendered_root_ca(&format!(
                r#"{{ transport: {{ link: {{ tls: {{ root_ca_certificate: "/etc/x/tls/ca-root-cert.pem", enable_mtls: true }} }} }},
                  listen: {{ endpoints: ["{ep}"] }} }}"#
            ))
        };
        assert!(r("tls/0.0.0.0:7447#enable_mtls=true").is_ok());
        for bad in [
            "tls/0.0.0.0:7447#enable_mtls=truex",
            "tls/0.0.0.0:7447#enable_mtls=true;enable_mtls=false",
            "tls/0.0.0.0:7447#enable_mtls=false",
        ] {
            assert!(r(bad).unwrap_err().contains("enable_mtls"), "{bad}");
        }
    }

    /// With mTLS off, globally or on an endpoint, a peer presents no
    /// certificate and no subject's CN matches: refused.
    #[test]
    fn a_render_without_mtls_is_refused() {
        let ok = r#"{ transport: { link: { tls: { root_ca_certificate: "/etc/x/tls/ca-root-cert.pem", enable_mtls: true } } },
          listen: { endpoints: ["tls/0.0.0.0:7447"] } }"#;
        assert!(rendered_root_ca(ok).is_ok());
        for bad in [
            ok.replace("enable_mtls: true", "enable_mtls: false"),
            ok.replace(", enable_mtls: true", ""),
            ok.replace("tls/0.0.0.0:7447", "tls/0.0.0.0:7447#enable_mtls=false"),
        ] {
            assert!(
                rendered_root_ca(&bad).unwrap_err().contains("enable_mtls"),
                "{bad}"
            );
        }
    }

    /// A banner is matched whole, role and name: the same name under another
    /// role is neither the role's render nor its leaf.
    #[test]
    fn task_banners_are_matched_with_their_role() {
        let hunk = "--- before: /etc/x/config.json5\n+++ after: /tmp/a\n@@ -1,1 +1,1 @@\n-a\n+b\n\nchanged: [h]\n";
        let e = render_diff(
            &format!(
                "TASK [other : Render zenoh config.json5 directly (slot-pool mode)] ****\n{hunk}"
            ),
            "/etc/x/config.json5",
        )
        .unwrap_err();
        assert!(e.contains("other : Render zenoh config.json5"), "{e}");
        let e = render_diff(
            &format!("TASK [other : Deliver the goatnet's router leaf cert to host] ****\nchanged: [h]\nTASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n{hunk}"),
            "/etc/x/config.json5",
        )
        .unwrap_err();
        assert!(e.contains("other : Deliver"), "{e}");
    }

    /// Every ansible call admission makes pins the output it reads: colour
    /// off (forced colour off too, which an ansible.cfg could set), the
    /// default callback with skipped hosts shown, no check-mode markers, no
    /// task arguments in banners, JSON results, verbosity 0.
    #[test]
    fn every_ansible_call_pins_the_output_format() {
        for pin in [
            "ANSIBLE_NOCOLOR=1",
            "ANSIBLE_FORCE_COLOR=0",
            "ANSIBLE_STDOUT_CALLBACK=default",
            "ANSIBLE_DISPLAY_SKIPPED_HOSTS=true",
            "ANSIBLE_CHECK_MODE_MARKERS=false",
            "ANSIBLE_DISPLAY_ARGS_TO_STDOUT=false",
            "ANSIBLE_CALLBACK_RESULT_FORMAT=json",
            "-u ANSIBLE_VERBOSITY",
        ] {
            assert!(ANSIBLE_ENV.contains(pin), "{pin}");
        }
    }

    /// Every listen and connect endpoint is TLS or QUIC, in the list form
    /// and the per-mode form: a tcp/ or ws/ link carries no certificate.
    #[test]
    fn an_endpoint_that_is_not_tls_or_quic_is_refused() {
        let r = |listen: &str, connect: &str| {
            rendered_root_ca(&format!(
                r#"{{ transport: {{ link: {{ tls: {{ root_ca_certificate: "/etc/x/tls/ca-root-cert.pem", enable_mtls: true }} }} }},
                  listen: {{ endpoints: {listen} }}, connect: {{ endpoints: {connect} }} }}"#
            ))
        };
        assert!(r(
            r#"["tls/0.0.0.0:7447", "quic/0.0.0.0:7448"]"#,
            r#"["tls/198.51.100.7:7447"]"#
        )
        .is_ok());
        assert!(r(
            r#"{ router: ["tls/0.0.0.0:7447"], peer: ["quic/0.0.0.0:7448"] }"#,
            "[]"
        )
        .is_ok());
        for (listen, connect, what) in [
            (
                r#"["tls/0.0.0.0:7447", "tcp/0.0.0.0:7449"]"#,
                "[]",
                "tcp/0.0.0.0:7449",
            ),
            (
                r#"["tls/0.0.0.0:7447"]"#,
                r#"["tcp/198.51.100.7:7447"]"#,
                "tcp/198.51.100.7:7447",
            ),
            (
                r#"["tls/0.0.0.0:7447", "ws/0.0.0.0:7450"]"#,
                "[]",
                "ws/0.0.0.0:7450",
            ),
            (
                r#"{ router: ["tls/0.0.0.0:7447", "tcp/0.0.0.0:7449"] }"#,
                "[]",
                "tcp/0.0.0.0:7449",
            ),
            (
                r#"["tls/0.0.0.0:7447"]"#,
                r#"{ peer: ["udp/198.51.100.7:7447"] }"#,
                "udp/198.51.100.7:7447",
            ),
        ] {
            let e = r(listen, connect).expect_err(what);
            assert!(
                e.contains(what) && e.contains("not a tls/ or quic/ endpoint"),
                "{e}"
            );
        }
    }

    #[test]
    fn only_the_roles_own_restart_handlers_may_change() {
        assert!(change_allowed("goat-zenoh", "Restart zenoh router", true));
        assert!(!change_allowed(
            "goat-zenoh",
            "Render zenoh config.json5 directly (slot-pool mode)",
            true
        ));
        assert!(!change_allowed("other", "Restart zenoh router", true));
    }

    /// Every line of the diff is read for a control byte: a hunk's lines and
    /// the header's second line. A tab is text.
    #[test]
    fn a_control_byte_on_any_line_of_the_diff_is_refused_and_a_tab_is_not() {
        let run = |after: &str, line: &str| {
            format!("TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/x/config.json5\n+++ after{after}\n@@ -1,1 +1,1 @@\n-a\n+{line}\n\nchanged: [h]\n")
        };
        assert!(render_diff(&run("", "\tb"), "/etc/x/config.json5").is_ok());
        let e = render_diff(&run("", "b\u{7}"), "/etc/x/config.json5").unwrap_err();
        assert!(e.contains("U+0007"), "{e}");
        let e = render_diff(&run(": /tmp/\u{7}", "b"), "/etc/x/config.json5").unwrap_err();
        assert!(e.contains("U+0007") && e.contains("line 3"), "{e}");
    }

    /// A handler banner and a play line each start a new task: a change
    /// under another role's handler, or after a play line, is refused.
    #[test]
    fn a_change_under_a_handler_or_play_line_is_read_as_that_ones() {
        let render = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/x/config.json5\n+++ after: /tmp/a\n@@ -1,1 +1,1 @@\n-a\n+b\n\nchanged: [h]\n";
        for (other, name) in [
            (
                "RUNNING HANDLER [other : Restart zenoh router] ****\nchanged: [h]\n",
                "'other : Restart zenoh router'",
            ),
            ("PLAY [second] ****\nchanged: [h]\n", "'second'"),
        ] {
            let e = render_diff(&format!("{render}{other}"), "/etc/x/config.json5").unwrap_err();
            assert!(e.contains(name), "{name}: {e}");
        }
    }

    fn ca_pem(cn: &str) -> String {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
        p.distinguished_name.push(rcgen::DnType::CommonName, cn);
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        p.self_signed(&key).unwrap().pem()
    }

    #[test]
    fn a_pem_bundle_gives_each_certificate_in_order_and_refuses_anything_else() {
        let (a, b) = (ca_pem("zagros CA one"), ca_pem("zagros CA two"));
        let both = format!("{a}{b}");
        let got = pem_certs(both.as_bytes()).unwrap();
        assert_eq!(
            got.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>(),
            crate::federate::confirm::pem_fingerprints(both.as_bytes())
        );
        assert!(
            got[0].1.contains("zagros CA one") && got[1].1.contains("zagros CA two"),
            "{got:?}"
        );
        assert!(pem_certs(b"").unwrap_err().contains("no certificate"));
        let crl = format!("{a}-----BEGIN X509 CRL-----\nAAAA\n-----END X509 CRL-----\n");
        let e = pem_certs(crl.as_bytes()).unwrap_err();
        assert!(
            e.contains("block 2 is a X509 CRL, not a certificate"),
            "{e}"
        );
    }
}
