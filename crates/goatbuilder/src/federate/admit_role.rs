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

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The goat-zenoh role's `zenoh_identity_model` for a core that renders its
/// whole access control from the role's template (no org fragment).
pub const SLOT_POOL: &str = "per-uuid-slot-pool";

/// The diff an `ansible-playbook --check --diff` run printed for the file
/// `path`: every block from its `--- before: <path>` line up to the task's
/// result line (`changed:`, `ok:`, `fatal:` ...), the next task or the next
/// diff, with trailing blank lines taken out and nothing else: every ansible
/// call admission makes runs with colour off ([`ANSIBLE_ENV`]), and a control
/// byte in a diff is refused ([`render_diff`]), never edited away. The lines a
/// hunk's `@@` header counts are the hunk's whatever they read like, and a
/// next diff starts only with Ansible's `--- before` / `+++ after` pair, so a
/// configuration line that reads like a header stays in. Ansible names
/// the rendered side by a temporary path that differs on every run, so its
/// `+++ after: <path>` line is kept as `+++ after` alone: the same inputs
/// give the same text. Empty when the run would not change the file.
pub fn file_diff(output: &str, path: &str) -> String {
    let start = format!("--- before: {path}");
    // Ansible's own lines start at the first column; a line of the diff
    // starts with ' ', '+', '-', '@' or '\\', so a configuration line that
    // reads like one ("ok: [", "TASK [") never ends the block.
    let ends = |l: &str| {
        [
            "changed: [",
            "ok: [",
            "fatal: [",
            "failed: [",
            "skipping: [",
        ]
        .iter()
        .any(|p| l.starts_with(p))
            || l.starts_with("TASK [")
            || l.starts_with("RUNNING HANDLER [")
            || l.starts_with("PLAY ")
            || l.starts_with("--- before")
    };
    let mut out = String::new();
    let mut block: Option<Vec<&str>> = None;
    let all: Vec<&str> = output.split('\n').collect();
    let kinds = line_kinds(&all);
    for (i, &line) in all.iter().enumerate() {
        if let Some(b) = block.as_mut() {
            if kinds[i] == LineKind::Hunk {
                b.push(line);
                continue;
            }
            // A new file's diff starts only with Ansible's header pair.
            if !(kinds[i] == LineKind::Header || (ends(line) && !line.starts_with("--- before"))) {
                b.push(if b.len() == 1 && line.starts_with("+++ after") {
                    "+++ after"
                } else {
                    line
                });
                continue;
            }
            while b.last().is_some_and(|l| l.trim().is_empty()) {
                b.pop();
            }
            for l in b.drain(..) {
                out.push_str(l);
                out.push('\n');
            }
            block = None;
        }
        if kinds[i] == LineKind::Header && line == start {
            block = Some(vec![line]);
        }
    }
    if let Some(mut b) = block {
        while b.last().is_some_and(|l| l.trim().is_empty()) {
            b.pop();
        }
        for l in b {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LineKind {
    /// A hunk's `@@` line, or one of the lines its header counts.
    Hunk,
    /// Ansible's `--- before: <path>` line, followed by `+++ after`.
    Header,
    Other,
}

/// What each line of a dry run's output is. The lines a hunk's `@@` header
/// counts are the hunk's whatever they read like (a removed configuration
/// line "-- before: x" next to an added "++ after: y" prints as a header
/// pair), so only a `--- before` / `+++ after` pair outside them starts a
/// file's diff.
fn line_kinds(all: &[&str]) -> Vec<LineKind> {
    let at = regex::Regex::new(r"^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@").expect("regex");
    let mut owed = (0usize, 0usize);
    all.iter()
        .enumerate()
        .map(|(i, l)| {
            if owed != (0, 0) {
                match l.chars().next() {
                    Some('-') => owed.0 = owed.0.saturating_sub(1),
                    Some('+') => owed.1 = owed.1.saturating_sub(1),
                    Some('\\') => {}
                    _ => owed = (owed.0.saturating_sub(1), owed.1.saturating_sub(1)),
                }
                return LineKind::Hunk;
            }
            if let Some(c) = at.captures(l) {
                let n = |m: Option<regex::Match>| m.map_or(1, |m| m.as_str().parse().unwrap_or(0));
                owed = (n(c.get(1)), n(c.get(2)));
                return LineKind::Hunk;
            }
            if l.starts_with("--- before")
                && all.get(i + 1).is_some_and(|n| n.starts_with("+++ after"))
            {
                LineKind::Header
            } else {
                LineKind::Other
            }
        })
        .collect()
}

/// `ANSIBLE_MAX_DIFF_SIZE` for the core router's dry runs. Ansible prints no
/// diff for a file larger than 104448 bytes by default ("diff skipped"), and a
/// slot-pool core's configuration renders larger than that.
pub const MAX_DIFF_SIZE: &str = "16777216";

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
];

/// The role's handlers the render and the leaf notify: they run whatever the
/// tags, after the subset, only on the restart (skipped in check mode).
pub const RESTART_HANDLERS: &[&str] = &[
    "Restart zenoh router",
    "Wait for zenoh router after restart",
];

/// Whether a task or handler (`role : name` banner) may report a change in
/// admission's runs: the render, the leaf, and the restart handlers.
fn change_allowed(role: &str, name: &str, handler: bool) -> bool {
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
        out.push((super::confirm::sha256(&p.contents), c.subject().to_string()));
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
/// `_base64=` option, which Zenoh reads per endpoint).
pub fn rendered_root_ca(text: &str) -> Result<String, String> {
    use super::acl_entries::{Kind, Node};
    let root = super::acl_entries::parse(text)?;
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

/// The top-level keys the role's `templates/docker-compose.yml.j2` writes.
pub const COMPOSE_TOP_KEYS: [&str; 1] = ["services"];

/// The keys the template writes for its one service. Nothing else (an
/// `entrypoint`, `configs`, `secrets`, `env_file`, `volumes_from`,
/// `extends`) is accepted: each can change what the router runs or reads.
pub const COMPOSE_SERVICE_KEYS: [&str; 11] = [
    "command",
    "container_name",
    "deploy",
    "environment",
    "healthcheck",
    "image",
    "labels",
    "ports",
    "restart",
    "ulimits",
    "volumes",
];

/// The volume modes the template writes (a volume without one is
/// read-write).
pub const COMPOSE_VOLUME_MODES: [&str; 1] = ["ro"];

/// The router's command as the template writes it.
pub const COMPOSE_COMMAND: [&str; 2] = ["--config", "/etc/zenoh/config.json5"];

/// The environment variables the template sets.
pub const COMPOSE_ENVIRONMENT: [&str; 2] = ["RUST_LOG", "ZENOH_RUNTIME"];

/// The volumes of a compose file's one service, as (host source, container
/// target), once the file is shown to have the template's shape and no
/// more. Refused: a `$` anywhere (Compose interpolates it), a YAML anchor,
/// alias or merge key, a top-level key or a service key the template does
/// not write, a second service, a command other than the template's, an
/// environment other than its two keys or a value holding a quote or a line
/// break, a volume not written `source:target[:mode]` or with a relative
/// source, and two volumes with one target (Compose keeps the last).
pub fn compose_mounts(text: &str) -> Result<Vec<(String, String)>, String> {
    if text.contains('$') {
        return Err("it holds a '$', which Compose interpolates".into());
    }
    // A YAML tag (`!!binary`, `!!str`, Compose's `!reset` and `!override`,
    // `!<...>`, any `!name`) changes what Compose reads from what serde_yaml
    // gives: `!!binary` is decoded by Compose and then interpolated, `!reset`
    // drops the value. The role's template writes no '!', so any is refused.
    if let Some(l) = text.lines().find(|l| l.contains('!')) {
        return Err(format!(
            "it holds a '!', which starts a YAML tag Compose reads otherwise ({}); the role's template writes none",
            l.trim()
        ));
    }
    let d: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|e| format!("it is not YAML ({e})"))?;
    // A YAML escape (`\x24`, `\u0024`) gives a '$' the text does not show:
    // every parsed key and value is read for one too.
    fn dollar(v: &serde_yaml::Value) -> Option<String> {
        match v {
            serde_yaml::Value::String(s) if s.contains('$') => Some(s.clone()),
            serde_yaml::Value::Sequence(s) => s.iter().find_map(dollar),
            serde_yaml::Value::Mapping(m) => {
                m.iter().find_map(|(k, v)| dollar(k).or_else(|| dollar(v)))
            }
            serde_yaml::Value::Tagged(t) => dollar(&t.value),
            _ => None,
        }
    }
    if let Some(s) = dollar(&d) {
        return Err(format!(
            "it holds '{s}', whose '$' (written as a YAML escape) Compose interpolates"
        ));
    }
    // serde_yaml resolves anchors, aliases and merge keys silently, so the
    // text is read for them: an anchor or alias is '&' or '*' starting a
    // value, a merge key is '<<'.
    for l in text.lines() {
        let body = l.trim_start().trim_start_matches("- ");
        let value = body.split_once(": ").map_or(body, |(_, v)| v).trim_start();
        if body.starts_with("<<") {
            return Err(format!("it uses a YAML merge key ({})", l.trim()));
        }
        if !body.starts_with('#') && (value.starts_with('&') || value.starts_with('*')) {
            return Err(format!("it uses a YAML anchor or alias ({})", l.trim()));
        }
    }
    let m = d.as_mapping().ok_or("it is not a mapping")?;
    for k in m.keys() {
        let k = k.as_str().unwrap_or("?");
        if !COMPOSE_TOP_KEYS.contains(&k) {
            return Err(format!(
                "it sets the top-level key {k}, which the role's template does not write"
            ));
        }
    }
    let services = d
        .get("services")
        .and_then(|s| s.as_mapping())
        .ok_or("it names no services")?;
    let [(_, svc)] = services.iter().collect::<Vec<_>>()[..] else {
        return Err(format!("it names {} services, not one", services.len()));
    };
    let svc = svc.as_mapping().ok_or("its service is not a mapping")?;
    for k in svc.keys() {
        let k = k.as_str().unwrap_or("?");
        if !COMPOSE_SERVICE_KEYS.contains(&k) {
            return Err(format!(
                "its service sets {k}, which the role's template does not write"
            ));
        }
    }
    let get = |k: &str| svc.get(serde_yaml::Value::String(k.into()));
    let command: Option<Vec<&str>> = get("command")
        .and_then(|c| c.as_sequence())
        .and_then(|s| s.iter().map(|x| x.as_str()).collect());
    if command.as_deref() != Some(&COMPOSE_COMMAND[..]) {
        return Err(format!(
            "its command is not the template's {COMPOSE_COMMAND:?} ({})",
            serde_yaml::to_string(&get("command"))
                .unwrap_or_default()
                .trim()
        ));
    }
    let env = get("environment")
        .and_then(|e| e.as_mapping())
        .ok_or("its environment is not the template's mapping")?;
    let keys: Vec<&str> = env.keys().map(|k| k.as_str().unwrap_or("?")).collect();
    if keys != COMPOSE_ENVIRONMENT {
        return Err(format!(
            "its environment sets {keys:?}, not the template's {COMPOSE_ENVIRONMENT:?}"
        ));
    }
    for (k, v) in env {
        let v = v.as_str().ok_or_else(|| {
            format!(
                "its environment's {} is not a string",
                k.as_str().unwrap_or("?")
            )
        })?;
        if v.contains(['\n', '\r', '"', '\'']) {
            return Err(format!(
                "its environment's {} holds a quote or a line break",
                k.as_str().unwrap_or("?")
            ));
        }
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for v in get("volumes")
        .and_then(|v| v.as_sequence())
        .cloned()
        .unwrap_or_default()
    {
        let s = v.as_str().ok_or_else(|| {
            format!(
                "a volume is not written source:target ({})",
                serde_yaml::to_string(&v).unwrap_or_default().trim()
            )
        })?;
        let fields: Vec<&str> = s.split(':').collect();
        match fields[..] {
            [_, _] | [_, _, _] => {}
            _ => {
                return Err(format!(
                    "the volume '{s}' is not written source:target[:ro]"
                ))
            }
        }
        if let Some(mode) = fields.get(2) {
            if !COMPOSE_VOLUME_MODES.contains(mode) {
                return Err(format!(
                    "the volume '{s}' has the mode '{mode}', and the role's template writes only {COMPOSE_VOLUME_MODES:?}"
                ));
            }
        }
        let mut f = fields.iter().copied();
        match (f.next(), f.next()) {
            (Some(a), Some(b)) if a.starts_with('/') && b.starts_with('/') => {
                // Compose cleans a path before it mounts it, so only a path
                // already in clean form is compared as written.
                for p in [a, b] {
                    if !clean_path(p) {
                        return Err(format!(
                            "the volume '{s}' names {p}, which is not in clean form (a '.' or '..' segment, '//', or a trailing '/'); Compose cleans it before mounting"
                        ));
                    }
                }
                if out.iter().any(|(_, t)| t == b) {
                    return Err(format!("two volumes target {b}; Compose mounts the last"));
                }
                out.push((a.to_string(), b.to_string()))
            }
            (Some(_), Some(_)) => {
                return Err(format!(
                    "the volume '{s}' has a source or target that is not an absolute path"
                ))
            }
            _ => return Err(format!("the volume '{s}' is not written source:target")),
        }
    }
    // A mount inside another's target replaces what the router reads there
    // (a file over the TLS folder's CA bundle).
    for (_, t) in &out {
        if let Some((_, o)) = out.iter().find(|(_, o)| t.starts_with(&format!("{o}/"))) {
            return Err(format!(
                "the volume at {t} is inside the volume at {o}, and replaces what the router reads there"
            ));
        }
    }
    Ok(out)
}

/// Whether an absolute path is already in the form Compose cleans it to:
/// no '.' or '..' segment, no '//', and no trailing '/'.
fn clean_path(p: &str) -> bool {
    p.len() > 1
        && p.starts_with('/')
        && !p.ends_with('/')
        && p[1..]
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}

/// Whether the role's wait for the router passed in a run's output: after
/// the handler's banner, past any `FAILED - RETRYING:` lines its polling
/// prints and any `[WARNING]:` line, the result is `ok: [<host>]`.
pub fn wait_passed(out: &str, host: &str) -> Result<(), String> {
    let banner = format!("RUNNING HANDLER [goat-zenoh : {}]", RESTART_HANDLERS[1]);
    let lines: Vec<&str> = out.lines().collect();
    let i = lines
        .iter()
        .position(|l| l.starts_with(&banner))
        .ok_or_else(|| {
            format!(
                "the run did not reach the handler '{}'",
                RESTART_HANDLERS[1]
            )
        })?;
    let result = lines[i + 1..].iter().map(|l| l.trim()).find(|l| {
        !l.is_empty() && !l.starts_with("FAILED - RETRYING:") && !l.starts_with("[WARNING]:")
    });
    match result {
        Some(l) if *l == format!("ok: [{host}]") => Ok(()),
        Some(l) => Err(format!(
            "the handler '{}' ended '{l}', not 'ok: [{host}]'",
            RESTART_HANDLERS[1]
        )),
        None => Err(format!(
            "the handler '{}' printed no result",
            RESTART_HANDLERS[1]
        )),
    }
}

/// The tasks outside the render, the leaf and the restart that reported a
/// change in a run's output (the restart's own run re-renders for real).
pub fn restart_changes(out: &str) -> Result<(), String> {
    let mut task: Option<(&str, bool)> = None;
    let mut bad = Vec::new();
    for l in out.lines() {
        if let Some(rest) = l
            .strip_prefix("TASK [")
            .or_else(|| l.strip_prefix("RUNNING HANDLER ["))
        {
            let name = rest
                .split_once("] ")
                .map_or(rest, |(n, _)| n)
                .trim_end_matches(']');
            let handler = l.starts_with("RUNNING HANDLER");
            let allowed = name
                .split_once(" : ")
                .is_some_and(|(role, n)| change_allowed(role, n, handler));
            task = Some((name, allowed));
        } else if l.starts_with("changed: [") {
            if let Some((name, false)) = task {
                bad.push(name.to_string());
            }
        }
    }
    if bad.is_empty() {
        Ok(())
    } else {
        bad.dedup();
        Err(bad.join(", "))
    }
}

/// A container's (Id, StartedAt, Running) from `docker inspect` as the
/// ansible command module prints it (`<host> | CHANGED | rc=0 >>`, then
/// docker's output).
pub fn docker_state(out: &str) -> Result<(String, String, bool), String> {
    let body = out
        .split_once(">>\n")
        .filter(|(h, _)| h.contains("rc=0"))
        .map(|(_, b)| b)
        .ok_or_else(|| format!("docker inspect did not succeed: {}", out.trim()))?;
    let v: serde_json::Value = serde_json::from_str(body.trim())
        .map_err(|e| format!("docker inspect printed no JSON ({e})"))?;
    let c = v.get(0).ok_or("docker inspect printed no container")?;
    let s = |p: &[&str]| -> Option<serde_json::Value> {
        let mut n = c;
        for k in p {
            n = n.get(k)?;
        }
        Some(n.clone())
    };
    Ok((
        s(&["Id"])
            .and_then(|v| v.as_str().map(String::from))
            .ok_or("docker inspect printed no Id")?,
        s(&["State", "StartedAt"])
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default(),
        s(&["State", "Running"])
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    ))
}

/// The core router as the goat-zenoh role's declarations give it.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleCore {
    /// The inventory group the play targets.
    pub group: String,
    /// The inventory file that defines it, relative to `ops/ansible/`.
    pub inventory: String,
    /// The role's `site_id`.
    pub site_id: String,
    /// The play that runs the role, relative to `ops/ansible/`.
    pub play: String,
    /// How many machines the group holds.
    pub machines: usize,
}

/// Every top-level key the group's group_vars set: group_vars/<group>.yml,
/// .yaml, and each yml/yaml file in group_vars/<group>/.
fn group_keys(repo: &Path, group: &str) -> BTreeSet<String> {
    let gv = repo.join("ops/ansible/group_vars");
    let mut files = vec![
        gv.join(format!("{group}.yml")),
        gv.join(format!("{group}.yaml")),
    ];
    if let Ok(rd) = std::fs::read_dir(gv.join(group)) {
        files.extend(
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml")),
        );
    }
    let mut keys = BTreeSet::new();
    for f in files {
        let Some(doc) = std::fs::read_to_string(&f)
            .ok()
            .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
        else {
            continue;
        };
        if let Some(m) = doc.as_mapping() {
            keys.extend(m.keys().filter_map(|k| k.as_str().map(String::from)));
        }
    }
    keys
}

/// The variables the goat-zenoh role defines (its defaults).
fn role_vars(repo: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(repo.join("ops/ansible/roles/goat-zenoh/defaults/main.yml"))
        .ok()
        .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
        .and_then(|d| {
            d.as_mapping().map(|m| {
                m.keys()
                    .filter_map(|k| k.as_str().map(String::from))
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// The deploy play of the fleet pin whose `var` the group sets, as
/// `goatbuilder deploy` finds it (push::find_play).
fn play_for(repo: &Path, keys: &BTreeSet<String>) -> Option<String> {
    let text = std::fs::read_to_string(repo.join("ops/pins/fleet-pins.yaml")).ok()?;
    let pins: serde_yaml::Value = serde_yaml::from_str(&text).ok()?;
    let ansible = repo.join("ops/ansible");
    let s =
        |v: Option<&serde_yaml::Value>| v.and_then(|x| x.as_str()).unwrap_or_default().to_string();
    let mut found: Vec<PathBuf> = Vec::new();
    for (name, comp) in pins.get("components")?.as_mapping()? {
        let var = s(comp.get("var"));
        if var.is_empty() || !keys.contains(&var) {
            continue;
        }
        let name = name.as_str().unwrap_or_default();
        let ledger = Some(s(comp.get("ledger_component")))
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| name.to_string());
        if let crate::push::Play::Found(p) =
            crate::push::find_play(&ansible, &s(comp.get("deploy_playbook")), &ledger, name)
        {
            if !found.contains(&p) {
                found.push(p);
            }
        }
    }
    match found.as_slice() {
        [one] => one
            .strip_prefix(&ansible)
            .ok()
            .map(|p| p.display().to_string()),
        _ => None,
    }
}

/// The addresses of the hosts of `group` in the peering inventories
/// (`ops/ansible/inventory/peering-*.ini`): the peering's own core.
fn peering_core_addresses(repo: &Path, group: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(rd) = std::fs::read_dir(repo.join("ops/ansible/inventory")) else {
        return out;
    };
    for f in rd.filter_map(|e| e.ok().map(|e| e.path())) {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !(name.starts_with("peering-") && name.ends_with(".ini")) {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        for (g, ms) in super::site_hosts::groups(&text) {
            if g == group {
                out.extend(ms.into_iter().map(|m| m.addr));
            }
        }
    }
    out
}

fn refuse(why: String) -> String {
    format!("our core router's goat-zenoh role declarations do not resolve (GB-236): {why}")
}

/// The goat-zenoh role core of this peering, from the site inventories and
/// their group_vars. `Ok(None)`: no group configures the role, so the
/// deployment's own settings are asked for. `Err`: found but not resolvable,
/// with what was looked for and where (GB-236). `core_group` is the
/// peering's core group, whose address picks one role group among several.
pub fn find(repo: &Path, core_group: &str) -> Result<Option<RoleCore>, String> {
    let role = role_vars(repo);
    if role.is_empty() {
        return Ok(None);
    }
    let looked = "the groups of ops/ansible/inventory/*.ini (not peering-*.ini) whose group_vars set a variable of roles/goat-zenoh/defaults/main.yml";
    // (group, inventory file, its machines' addresses, its group_vars keys)
    let mut cands: Vec<(String, String, BTreeSet<String>, BTreeSet<String>)> = Vec::new();
    for (file, text) in super::site_hosts::site_inventories(repo) {
        for (g, ms) in super::site_hosts::groups(&text) {
            if ms.is_empty() || cands.iter().any(|(c, ..)| *c == g) {
                continue;
            }
            let keys = group_keys(repo, &g);
            if keys.iter().any(|k| role.contains(k)) {
                let rel = file.trim_start_matches("ops/ansible/").to_string();
                cands.push((g, rel, ms.into_iter().map(|m| m.addr).collect(), keys));
            }
        }
    }
    if cands.len() > 1 {
        let all = cands
            .iter()
            .map(|(g, f, ..)| format!("[{g}] in {f}"))
            .collect::<Vec<_>>()
            .join(", ");
        let ours = peering_core_addresses(repo, core_group);
        cands.retain(|(_, _, addrs, _)| addrs.iter().any(|a| ours.contains(a)));
        if cands.len() != 1 {
            return Err(refuse(format!(
                "{all} configure the goat-zenoh role, and the address of the peering's core [{core_group}] in ops/ansible/inventory/peering-*.ini picks {} of them. Looked in {looked}",
                if cands.is_empty() { "none".to_string() } else { cands.len().to_string() }
            )));
        }
    }
    let Some((group, inventory, addrs, keys)) = cands.pop() else {
        return Ok(None);
    };
    let site_id = super::preflight::group_var(repo, &group, "site_id")
        .or_else(|| group.strip_suffix("_hosts").map(String::from))
        .filter(|s| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        });
    let Some(site_id) = site_id else {
        return Err(refuse(format!(
            "[{group}] in {inventory} configures the role, but nothing gives its site_id: declare site_id in group_vars/{group}/ (the role's mandatory variable), or name the group <site>_hosts"
        )));
    };
    // A group's rendered pins.yml sets the image variable of every component
    // the goatnet runs, each with its own deploy play, so the core router's
    // play is first looked for among the variables the goat-zenoh role reads.
    let role_keys: BTreeSet<String> = keys.intersection(&role).cloned().collect();
    let Some(play) = play_for(repo, &role_keys).or_else(|| play_for(repo, &keys)) else {
        return Err(refuse(format!(
            "[{group}] in {inventory} configures the role, but no single fleet pin in ops/pins/fleet-pins.yaml whose var group_vars/{group}/ sets names a deploy play that exists (deploy_playbook:, else <ledger>-deploy.yml or <component>-deploy.yml)"
        )));
    };
    if play != ADMIT_PLAY {
        return Err(refuse(format!(
            "[{group}] in {inventory} configures the role, but the fleet pins deploy the core router with {play}, and admission's tagged subset is listed for {ADMIT_PLAY}"
        )));
    }
    Ok(Some(RoleCore {
        group,
        inventory,
        site_id,
        play,
        machines: addrs.len(),
    }))
}

/// A plain value of the goat-zenoh role's defaults.
fn role_default(repo: &Path, k: &str) -> Option<String> {
    let t = std::fs::read_to_string(repo.join("ops/ansible/roles/goat-zenoh/defaults/main.yml"))
        .ok()?;
    let d: serde_yaml::Value = serde_yaml::from_str(&t).ok()?;
    d.get(k)?.as_str().map(String::from)
}

#[cfg(test)]
type HostVars = Result<serde_json::Map<String, serde_json::Value>, String>;

#[cfg(test)]
thread_local! {
    static TEST_HOST_VARS: std::cell::RefCell<Option<HostVars>> = const { std::cell::RefCell::new(None) };
}

/// The machine variables [`RoleCore::host_vars`] gives on this test thread
/// (`None`: as if the inventory could not be read).
#[cfg(test)]
pub fn set_test_host_vars(v: Option<HostVars>) {
    TEST_HOST_VARS.with(|t| *t.borrow_mut() = v);
}

#[cfg(test)]
thread_local! {
    static TEST_INVENTORY_LIST: std::cell::RefCell<Option<serde_json::Value>> = const { std::cell::RefCell::new(None) };
}

/// The `ansible-inventory --list` output [`RoleCore::inventory_hosts`] reads
/// on this test thread (`None`: as if the inventory could not be read).
#[cfg(test)]
pub fn set_test_inventory_list(v: Option<serde_json::Value>) {
    TEST_INVENTORY_LIST.with(|t| *t.borrow_mut() = v);
}

/// The machines of `group` in an `ansible-inventory --list` output: its own
/// hosts and, through its children, theirs, each once.
pub fn listed_hosts(list: &serde_json::Value, group: &str) -> Vec<String> {
    fn walk(list: &serde_json::Value, g: &str, seen: &mut Vec<String>, out: &mut Vec<String>) {
        if seen.iter().any(|s| s == g) {
            return;
        }
        seen.push(g.to_string());
        let strs = |k: &str| -> Vec<String> {
            list.get(g)
                .and_then(|v| v.get(k))
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        };
        for h in strs("hosts") {
            if !out.contains(&h) {
                out.push(h);
            }
        }
        for c in strs("children") {
            walk(list, &c, seen, out);
        }
    }
    let mut out = Vec::new();
    walk(list, group, &mut Vec::new(), &mut out);
    out
}

impl RoleCore {
    /// The role's play on the core group, from `ops/ansible`, as admission's
    /// dry run (`check`) or restart.
    pub fn play_cmd(&self, repo: &Path, check: bool) -> String {
        self.play_cmd_with(repo, check, None, false)
    }

    /// Admission's restart on a slot-pool core: the role's [`ADMIT_TAG`]
    /// subset, which renders the configuration, delivers the leaf and
    /// restarts the router, and nothing else.
    pub fn admit_restart_cmd(&self, repo: &Path) -> String {
        self.play_cmd_with(repo, false, None, true).replacen(
            "--tags ",
            &format!("-e {ADMIT_RESTART_VAR}=true --tags "),
            1,
        )
    }

    /// `docker inspect <container>` on the group's machine, through the
    /// command module ([`docker_state`] reads it).
    pub fn inspect_cmd(&self, repo: &Path, container: &str) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.command",
            &format!("docker inspect {container}"),
        )
    }

    /// The role's dry run (`--check --diff`) with the variables in `vars`
    /// given as extra variables (`-e @<vars>`), which override what the
    /// group's own files set: what the play would render once they are placed.
    /// Ansible's diff size limit is raised ([`MAX_DIFF_SIZE`]).
    pub fn check_cmd_with_vars(&self, repo: &Path, vars: &Path) -> String {
        format!(
            "export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && {}",
            self.play_cmd_with(repo, true, Some(vars), true)
        )
    }

    /// The role's dry run with Ansible's diff size limit raised
    /// ([`MAX_DIFF_SIZE`]), so a large configuration's diff is printed.
    pub fn check_cmd_full_diff(&self, repo: &Path) -> String {
        format!(
            "export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && {}",
            self.play_cmd_with(repo, true, None, true)
        )
    }

    fn play_cmd_with(&self, repo: &Path, check: bool, vars: Option<&Path>, admit: bool) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        format!(
            "cd {} && {ANSIBLE_ENV} ../scripts/with-aws {} -- ../scripts/ansible-preflight.sh -i {} -e target={} -e site_id={} {}{}{}{}",
            q(&repo.join("ops/ansible").display().to_string()),
            q(&crate::settings::aws_profile(repo)),
            q(&self.inventory),
            q(&self.group),
            q(&self.site_id),
            vars.map(|v| format!("-e {} ", q(&format!("@{}", v.display()))))
                .unwrap_or_default(),
            if admit { format!("--tags {} ", q(ADMIT_TAG)) } else { String::new() },
            q(&self.play),
            if check { " --check --diff" } else { "" }
        )
    }

    /// Whether the role runs this core in per-uuid-slot-pool mode
    /// ([`Self::mode`]).
    pub fn slot_pool(&self, repo: &Path) -> bool {
        self.mode(repo).0
    }

    /// Whether the role runs this core in per-uuid-slot-pool mode: on any of
    /// the group's machines, `zenoh_identity_model` as that machine resolves
    /// it ([`Self::host_vars`], else the role's default). Such a core keeps no
    /// org fragment: the role renders its whole access control from
    /// config.json5.j2, each partner's rules from `zenoh_sovereign_peerings`.
    /// A value that does not resolve to a plain one is not taken to be this
    /// mode. When the inventory cannot be read for a machine, the group's own
    /// files decide for it, and the second value says why, for the run to
    /// show.
    pub fn mode(&self, repo: &Path) -> (bool, Option<String>) {
        let is = |v: Result<String, String>| {
            v.is_ok_and(|v| v.trim().trim_matches(['"', '\'']) == SLOT_POOL)
        };
        let (hosts, listed) = self.hosts_listed(repo);
        let mut note = listed.err();
        let mut any = false;
        for h in &hosts {
            match self.host_vars(repo, h) {
                Ok(vars) => any |= is(self.value_in(repo, &vars, "zenoh_identity_model")),
                Err(e) => {
                    any |= is(self.role_value(repo, "zenoh_identity_model"));
                    note.get_or_insert(e);
                }
            }
        }
        if hosts.is_empty() {
            any = is(self.role_value(repo, "zenoh_identity_model"));
            note = Some(format!(
                "[{}] in {} lists no machine for ansible-inventory --host",
                self.group, self.inventory
            ));
        }
        (any, note.map(|e| format!("the core machine's variables could not be read ({e}); the group's own files and the role's defaults decide")))
    }

    /// The group's machines, by their inventory names, as Ansible lists them
    /// ([`Self::inventory_hosts`]: host ranges expanded, child groups'
    /// machines counted); none when the inventory cannot be listed. A count of
    /// machines reads [`Self::inventory_hosts`] itself, and refuses when it
    /// fails: the inventory file's own lines are never counted instead.
    pub fn hosts(&self, repo: &Path) -> Vec<String> {
        self.hosts_listed(repo).0
    }

    /// [`Self::hosts`], and whether Ansible listed them (`Err`: why not).
    pub fn hosts_listed(&self, repo: &Path) -> (Vec<String>, Result<(), String>) {
        match self.inventory_hosts(repo) {
            Ok(h) => (h, Ok(())),
            Err(e) => (Vec::new(), Err(e)),
        }
    }

    /// `ansible-inventory -i <inventory> --playbook-dir . <args>` from
    /// `ops/ansible`, through the same wrapper and environment as every other
    /// ansible call admission makes ([`ANSIBLE_ENV`], `with-aws`): its
    /// output, or why it failed.
    #[cfg(not(test))]
    fn inventory(&self, repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        let cmd = format!(
            "cd {} && {ANSIBLE_ENV} ../scripts/with-aws {} -- ansible-inventory -i {} --playbook-dir . {}",
            q(&repo.join("ops/ansible").display().to_string()),
            q(&crate::settings::aws_profile(repo)),
            q(&self.inventory),
            args.iter().map(|a| q(a)).collect::<Vec<_>>().join(" ")
        );
        let what = format!("ansible-inventory {}", args.join(" "));
        let out = crate::federate::runenv::command("bash")
            .args(["-c", &cmd])
            .current_dir(repo)
            .stderr(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("{what} could not start: {e}"))?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(format!("{what} exited {}", out.status.code().unwrap_or(1)))
        }
    }

    /// The group's machines as `ansible-inventory -i <inventory>
    /// --playbook-dir . --list` lists them, from `ops/ansible`. Unit tests give
    /// the list through [`set_test_inventory_list`] instead.
    pub fn inventory_hosts(&self, repo: &Path) -> Result<Vec<String>, String> {
        #[cfg(test)]
        let list: serde_json::Value = {
            let _ = repo;
            TEST_INVENTORY_LIST
                .with(|t| t.borrow().clone())
                .ok_or_else(|| "no inventory in a unit test".to_string())?
        };
        #[cfg(not(test))]
        let list: serde_json::Value = {
            let out = self.inventory(repo, &["--list"])?;
            serde_json::from_slice(&out)
                .map_err(|_| "ansible-inventory --list printed no JSON".to_string())?
        };
        Ok(listed_hosts(&list, &self.group))
    }

    /// The group's one machine, by its inventory name.
    pub fn host(&self, repo: &Path) -> Option<String> {
        match self.hosts(repo).as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// A machine's variables as Ansible's inventory resolves them, from
    /// `ops/ansible`: `ansible-inventory -i <inventory> --playbook-dir .
    /// --host <machine>` (host_vars, the group_vars of every group it is in,
    /// `all`, and the inventory's own). Unit tests give them through
    /// [`set_test_host_vars`] instead.
    pub fn host_vars(
        &self,
        repo: &Path,
        host: &str,
    ) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        #[cfg(test)]
        {
            let _ = (repo, host);
            TEST_HOST_VARS
                .with(|t| t.borrow().clone())
                .unwrap_or_else(|| Err("no inventory in a unit test".into()))
        }
        #[cfg(not(test))]
        {
            let out = self.inventory(repo, &["--host", host])?;
            serde_json::from_slice::<serde_json::Value>(&out)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .ok_or_else(|| format!("ansible-inventory --host {host} printed no object"))
        }
    }

    /// A variable as the core machine resolves it: the inventory's value for
    /// it ([`Self::host_vars`]), else the role's default, with
    /// `{{ zenoh_stack }}` and `{{ site_id }}` put in (`site_id` is the one the
    /// play passes). Anything else templated is not guessed. When the group
    /// holds more than one machine, or the inventory cannot be read, the
    /// group's own files decide, as [`Self::role_value`] ([`Self::mode`] says
    /// so).
    pub fn resolved(&self, repo: &Path, key: &str) -> Result<String, String> {
        match self.host(repo).map(|h| self.host_vars(repo, &h)) {
            Some(Ok(vars)) => self.value_in(repo, &vars, key),
            _ => self.role_value(repo, key),
        }
    }

    /// [`Self::resolved`] from given machine variables.
    pub fn value_in(
        &self,
        repo: &Path,
        vars: &serde_json::Map<String, serde_json::Value>,
        key: &str,
    ) -> Result<String, String> {
        let get = |k: &str| -> Option<String> {
            match vars.get(k) {
                Some(serde_json::Value::String(s)) => Some(s.clone()),
                Some(serde_json::Value::Number(n)) => Some(n.to_string()),
                Some(serde_json::Value::Bool(b)) => Some(b.to_string()),
                Some(_) => Some("{{ not a plain value }}".into()),
                None => role_default(repo, k),
            }
        };
        let stack = get("zenoh_stack")
            .unwrap_or_default()
            .replace("{{ site_id }}", &self.site_id);
        let v = get(key)
            .unwrap_or_default()
            .replace("{{ zenoh_stack }}", &stack)
            .replace("{{ site_id }}", &self.site_id);
        if v.is_empty() || v.contains("{{") || v.contains('\'') {
            return Err(format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {key} for [{}] is not a plain value (the inventory's value for its machine, else roles/goat-zenoh/defaults/main.yml, with site_id {} and zenoh_stack put in): '{v}'",
                self.group, self.site_id
            ));
        }
        Ok(v)
    }

    /// A list variable as the core machine resolves it: the inventory's
    /// value for it ([`Self::host_vars`]), else the role's default; each
    /// element a plain string. A templated element, or a value that is not a
    /// list, is not guessed.
    pub fn resolved_list(&self, repo: &Path, key: &str) -> Result<Vec<String>, String> {
        let not = |why: String| {
            format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {key} for [{}] {why}",
                self.group
            )
        };
        let host = self.host(repo).ok_or_else(|| {
            not("cannot be read: the group does not hold exactly one machine".into())
        })?;
        let vars = self
            .host_vars(repo, &host)
            .map_err(|e| not(format!("cannot be read ({e})")))?;
        let v = match vars.get(key) {
            Some(v) => v.clone(),
            None => {
                let t = std::fs::read_to_string(
                    repo.join("ops/ansible/roles/goat-zenoh/defaults/main.yml"),
                )
                .unwrap_or_default();
                let d: serde_yaml::Value = serde_yaml::from_str(&t).unwrap_or_default();
                match d.get(key) {
                    None => serde_json::Value::Array(Vec::new()),
                    Some(y) => {
                        serde_json::to_value(y).map_err(|e| not(format!("is not a list ({e})")))?
                    }
                }
            }
        };
        let serde_json::Value::Array(items) = v else {
            return Err(not(format!("is not a list: {v}")));
        };
        items
            .iter()
            .map(|i| match i.as_str() {
                Some(s) if !s.is_empty() && !s.contains("{{") && !s.contains('\'') => {
                    Ok(s.to_string())
                }
                _ => Err(not(format!("holds {i}, which is not a plain path"))),
            })
            .collect()
    }

    /// Where the role reads a router leaf file on the core machine, as the
    /// inventory resolves it ([`Self::host_vars`]): its `var`
    /// (`zenoh_router_leaf_cert_path` or `_key_path`), else the role's
    /// default, `goat_leaf(<file>, goat_router_leaf_site, goat_controller_state_dir)`
    /// with the machine's values of those two (site_id for the site).
    pub fn leaf_path(&self, repo: &Path, var: &str, file: &str) -> Result<PathBuf, String> {
        let not = |why: String| {
            format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {var} for [{}] {why}",
                self.group
            )
        };
        let host = self.host(repo).ok_or_else(|| {
            not("cannot be read: the group does not hold exactly one machine".into())
        })?;
        let vars = self
            .host_vars(repo, &host)
            .map_err(|e| not(format!("cannot be read ({e})")))?;
        let plain = |k: &str| -> Result<Option<String>, String> {
            match vars.get(k) {
                None => Ok(None),
                Some(serde_json::Value::String(s)) => {
                    let s = s.replace("{{ site_id }}", &self.site_id);
                    if s.is_empty() || s.contains("{{") {
                        Err(not(format!(
                            "takes {k} = '{s}', which is not a plain value"
                        )))
                    } else {
                        Ok(Some(s))
                    }
                }
                Some(v) => Err(not(format!("takes {k} = {v}, which is not a plain value"))),
            }
        };
        if let Some(p) = plain(var)? {
            return Ok(PathBuf::from(p));
        }
        let site = plain("goat_router_leaf_site")?.unwrap_or_else(|| self.site_id.clone());
        let root = plain("goat_controller_state_dir")?;
        super::admit_leaf::goat_leaf(repo, file, &site, root.as_deref()).ok_or_else(|| {
            not(format!(
                "cannot be resolved: goat_leaf({file}, {site}) failed"
            ))
        })
    }

    /// A variable as the role resolves it for this group: the group's own
    /// plain value, else the role's default, with `{{ site_id }}` and
    /// `{{ zenoh_stack }}` put in. Anything else templated is not guessed.
    pub fn role_value(&self, repo: &Path, key: &str) -> Result<String, String> {
        let default = |k: &str| role_default(repo, k);
        // A value the group sets is its own, plain or not: a templated one is
        // not replaced by the role's default.
        let keys = group_keys(repo, &self.group);
        let own = |k: &str| match keys.contains(k) {
            true => Some(
                super::preflight::group_var(repo, &self.group, k)
                    .unwrap_or_else(|| "{{ templated }}".into()),
            ),
            false => default(k),
        };
        let stack = own("zenoh_stack")
            .unwrap_or_default()
            .replace("{{ site_id }}", &self.site_id);
        let v = own(key)
            .unwrap_or_default()
            .replace("{{ zenoh_stack }}", &stack)
            .replace("{{ site_id }}", &self.site_id);
        if v.is_empty() || v.contains("{{") || v.contains('\'') {
            return Err(format!(
                "our core router's goat-zenoh role declarations do not resolve (GB-236): {key} for [{}] is not a plain value (group_vars/{}/, else roles/goat-zenoh/defaults/main.yml, with site_id {} and zenoh_stack put in): '{v}'",
                self.group, self.group, self.site_id
            ));
        }
        Ok(v)
    }

    /// One Ansible module call on the group's machine, as the play reaches it.
    fn module_cmd(&self, repo: &Path, module: &str, args: &str) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        format!(
            "cd {} && {ANSIBLE_ENV} ../scripts/with-aws {} -- ansible {} -i {} -b -m {} -a {}",
            q(&repo.join("ops/ansible").display().to_string()),
            q(&crate::settings::aws_profile(repo)),
            q(&self.group),
            q(&self.inventory),
            module,
            q(args)
        )
    }

    /// Copy `remote` on the core router to `local` on this machine.
    pub fn fetch_cmd(&self, repo: &Path, remote: &str, local: &Path) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.fetch",
            &format!("src={remote} dest={} flat=yes", local.display()),
        )
    }

    /// Copy `local` from this machine to `remote` on the core router.
    pub fn place_cmd(&self, repo: &Path, local: &Path, remote: &str) -> String {
        self.module_cmd(
            repo,
            "ansible.builtin.copy",
            &format!("src={} dest={remote}", local.display()),
        )
    }

    pub fn route(&self) -> String {
        format!(
            "the goat-zenoh role's play {} on [{}] in {} (site_id {})",
            self.play, self.group, self.inventory, self.site_id
        )
    }
}

/// The CN the partner's edge presents, from the subjects of the agreement's
/// access-control fragment (`cert_common_names`). The fragment also names our
/// own outbound republisher (`fed.<us>.<them>.republisher.01`,
/// `compose::republisher_cn`), which is not the partner; it is left out. When
/// the agreement names the partner's edge leaf (`parties[].peering_cn` of the
/// partner, `agreed`), that is the CN, and the fragment must name it as its
/// one partner subject. Without it, the fragment's one partner subject is.
/// Refused when the fragment names no partner subject, or several.
pub fn fragment_cn(fragment: &str, agreed: Option<&str>) -> Result<String, String> {
    let re = regex::Regex::new(r#"cert_common_names\s*:\s*\[([^\]]*)\]"#).expect("regex");
    let q = regex::Regex::new(r#""([^"]+)""#).expect("regex");
    let mut cns: Vec<String> = Vec::new();
    for c in re.captures_iter(fragment) {
        for n in q.captures_iter(&c[1]) {
            if !cns.contains(&n[1].to_string()) {
                cns.push(n[1].to_string());
            }
        }
    }
    let partner: Vec<&String> = cns
        .iter()
        .filter(|c| !c.contains(".republisher."))
        .collect();
    match (partner.as_slice(), agreed) {
        (_, Some(a)) if partner.len() == 1 && partner[0] == a => Ok(a.to_string()),
        (_, Some(a)) if partner.iter().any(|c| c.as_str() == a) => Err(format!(
            "the fragment names several partner subject CNs: {}",
            partner.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ")
        )),
        (_, Some(a)) if !cns.is_empty() => Err(format!(
            "the fragment names no subject with the CN the agreement gives the partner's edge ({a}); it names {}",
            cns.join(", ")
        )),
        ([one], None) => Ok((*one).clone()),
        ([], _) => Err("the fragment names no partner subject CN (cert_common_names)".into()),
        (many, _) => Err(format!(
            "the fragment names several partner subject CNs: {}",
            many.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// The file admission writes the core's admission of the partner into, in
/// the goat-zenoh role's own declarations: `group_vars/<group>/peerings.yml`.
pub fn peerings_file(repo: &Path, group: &str) -> PathBuf {
    repo.join("ops/ansible/group_vars")
        .join(group)
        .join("peerings.yml")
}

/// Whether a value holds a Jinja marker (`{{`, `{%` or `{#`): Ansible would
/// render it, so its literal text is not what the role reads.
fn is_templated(v: &str) -> bool {
    ["{{", "{%", "{#"].iter().any(|m| v.contains(m))
}

/// `zenoh_sovereign_peerings` with this partner's entry (`sovereign`, `cn`)
/// merged into what `group_vars/<group>/peerings.yml` holds: another
/// partner's entry is kept as it is, and this partner's other keys are kept.
/// Refused (GB-237) when another of the group's files sets the variable,
/// because it would then have two owners, and when an entry's `sovereign` is
/// a template, which no literal id matches.
pub fn merge_peerings(repo: &Path, group: &str, them: &str, cn: &str) -> Result<String, String> {
    let file = peerings_file(repo, group);
    one_owner(repo, group, &file)?;
    // The text is kept: everything but the list's own block is written back as read.
    let original: Option<String> = std::fs::read_to_string(&file).ok();
    let doc: serde_yaml::Value = match &original {
        Some(t) => serde_yaml::from_str(t).map_err(|e| {
            format!(
                "{} is not YAML ({e}) (GB-237). Nothing was written",
                file.display()
            )
        })?,
        None => serde_yaml::Value::Null,
    };
    // A mapping of variables, or nothing yet.
    let top = match &doc {
        serde_yaml::Value::Null => serde_yaml::Mapping::new(),
        serde_yaml::Value::Mapping(m) => m.clone(),
        _ => {
            return Err(format!(
                "{} is not a mapping of variables (GB-237): it is the core router group's group_vars file, so write it as `variable: value` lines. Nothing was written",
                file.strip_prefix(repo).unwrap_or(&file).display()
            ))
        }
    };
    let shown = file
        .strip_prefix(repo)
        .unwrap_or(&file)
        .display()
        .to_string();
    // What the file holds is kept, so it must be read whole: a value that is
    // not a list (a template that renders one, a mapping, a scalar) would read
    // as empty, and the file written back would hold this partner alone.
    let mut list: Vec<serde_yaml::Value> = match doc.get("zenoh_sovereign_peerings") {
        None | Some(serde_yaml::Value::Null) => Vec::new(),
        Some(serde_yaml::Value::Sequence(l)) => l.clone(),
        Some(other) => {
            let what = match other {
                serde_yaml::Value::String(t) if is_templated(t) => format!("the template {t:?}"),
                serde_yaml::Value::Mapping(_) => "a mapping".to_string(),
                _ => "not a list".to_string(),
            };
            return Err(format!(
                "{shown} sets zenoh_sovereign_peerings to {what} (GB-237): admission keeps every other partner's entry and must read them, so write the variable as a literal list of entries (sovereign, cn). Nothing was written"
            ));
        }
    };
    // An entry is found by its literal `sovereign`. One that is not a mapping
    // with a literal sovereign id would never match, so this partner would be
    // appended a second time.
    for (i, e) in list.iter().enumerate() {
        let sovereign = e.get("sovereign").and_then(|v| v.as_str());
        let why = match (e.as_mapping(), sovereign) {
            (None, _) => Some("is not a mapping of sovereign and cn".to_string()),
            (Some(_), None) => Some("has no literal sovereign".to_string()),
            (Some(_), Some(t)) if is_templated(t) => {
                Some(format!("has the sovereign template {t:?}"))
            }
            _ => None,
        };
        if let Some(why) = why {
            return Err(format!(
                "{shown}: entry {} of zenoh_sovereign_peerings {why} (GB-237): admission finds a partner's entry by its literal sovereign id, so write that entry's sovereign as the partner's id. Nothing was written",
                i + 1
            ));
        }
    }
    let key = |k: &str| serde_yaml::Value::String(k.into());
    match list
        .iter_mut()
        .find(|e| e.get("sovereign").and_then(|v| v.as_str()) == Some(them))
    {
        Some(e) => {
            if let Some(m) = e.as_mapping_mut() {
                m.insert(key("cn"), key(cn));
            }
        }
        None => {
            let mut m = serde_yaml::Mapping::new();
            m.insert(key("sovereign"), key(them));
            m.insert(key("cn"), key(cn));
            list.push(serde_yaml::Value::Mapping(m));
        }
    }
    let mut block = serde_yaml::Mapping::new();
    block.insert(
        key("zenoh_sovereign_peerings"),
        serde_yaml::Value::Sequence(list.clone()),
    );
    let block =
        serde_yaml::to_string(&serde_yaml::Value::Mapping(block)).map_err(|e| e.to_string())?;
    let refuse = |why: String| format!("{shown}: {why} (GB-237). Nothing was written");
    let text = match &original {
        // A new file: admission's header, then the list.
        None => format!("{}{block}", PEERINGS_HEADER.join("")),
        Some(t) => replace_list_block(t, &block).map_err(refuse)?,
    };
    // The rewrite must read back as the file did, but for the list: every other
    // variable with its value, the list as merged. Anything else is refused.
    let back: serde_yaml::Value = serde_yaml::from_str(&text)
        .map_err(|e| refuse(format!("the rewritten file would not be YAML ({e})")))?;
    let back = back.as_mapping().cloned().unwrap_or_default();
    let mut want = top.clone();
    want.insert(
        key("zenoh_sovereign_peerings"),
        serde_yaml::Value::Sequence(list),
    );
    if back != want {
        return Err(refuse(
            "admission cannot rewrite the list here without changing another variable (an anchor or alias shared with the list, or a layout it cannot split); edit zenoh_sovereign_peerings into a plain block list".into(),
        ));
    }
    Ok(text)
}

/// Refused (GB-237) when a file of the group other than `file` sets
/// `zenoh_sovereign_peerings`: the variable would then have two owners.
fn one_owner(repo: &Path, group: &str, file: &Path) -> Result<(), String> {
    let gv = repo.join("ops/ansible/group_vars");
    let mut others: Vec<PathBuf> = vec![
        gv.join(format!("{group}.yml")),
        gv.join(format!("{group}.yaml")),
    ];
    if let Ok(rd) = std::fs::read_dir(gv.join(group)) {
        others.extend(rd.filter_map(|e| e.ok().map(|e| e.path())));
    }
    for f in others.iter().filter(|f| *f != file) {
        let set = std::fs::read_to_string(f)
            .ok()
            .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
            .is_some_and(|d| d.get("zenoh_sovereign_peerings").is_some());
        if set {
            return Err(format!(
                "zenoh_sovereign_peerings is set in {}, and admission writes it in {} (GB-237): move the entries into {} and remove the variable from the other file",
                f.strip_prefix(repo).unwrap_or(f).display(),
                file.strip_prefix(repo).unwrap_or(file).display(),
                file.strip_prefix(repo).unwrap_or(file).display()
            ));
        }
    }
    Ok(())
}

/// The file of the group's group_vars whose `zenoh_sovereign_peerings` lists
/// `them` (an entry whose `sovereign` is that id), if any: where the core
/// declares the partner, whoever wrote it.
pub fn declaring_file(repo: &Path, group: &str, them: &str) -> Option<PathBuf> {
    let gv = repo.join("ops/ansible/group_vars");
    let mut files: Vec<PathBuf> = vec![
        gv.join(format!("{group}.yml")),
        gv.join(format!("{group}.yaml")),
    ];
    if let Ok(rd) = std::fs::read_dir(gv.join(group)) {
        let mut more: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        more.sort();
        files.extend(more);
    }
    files.into_iter().find(|f| {
        std::fs::read_to_string(f)
            .ok()
            .and_then(|t| serde_yaml::from_str::<serde_yaml::Value>(&t).ok())
            .and_then(|d| d.get("zenoh_sovereign_peerings").cloned())
            .and_then(|l| l.as_sequence().cloned())
            .is_some_and(|l| {
                l.iter()
                    .any(|e| e.get("sovereign").and_then(|v| v.as_str()) == Some(them))
            })
    })
}

fn peering_list(text: &str) -> Vec<serde_yaml::Value> {
    serde_yaml::from_str::<serde_yaml::Value>(text)
        .ok()
        .and_then(|d| d.get("zenoh_sovereign_peerings").cloned())
        .and_then(|l| l.as_sequence().cloned())
        .unwrap_or_default()
}

/// `zenoh_sovereign_peerings` as `text` (a peerings.yml) holds it: each
/// entry's (sovereign, cn). Empty when the text sets none.
pub fn peerings_in(text: &str) -> Vec<(String, String)> {
    peering_list(text)
        .iter()
        .filter_map(|e| {
            Some((
                e.get("sovereign")?.as_str()?.to_string(),
                e.get("cn")
                    .and_then(|c| c.as_str())
                    .unwrap_or_default()
                    .to_string(),
            ))
        })
        .collect()
}

/// Every certificate CN `text`'s `zenoh_sovereign_peerings` gives a
/// sovereign (`cn` and `republisher_cn`), with that sovereign.
pub fn peering_cns(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for e in peering_list(text) {
        let Some(s) = e.get("sovereign").and_then(|v| v.as_str()) else {
            continue;
        };
        for k in ["cn", "republisher_cn"] {
            if let Some(cn) = e.get(k).and_then(|v| v.as_str()).filter(|c| !c.is_empty()) {
                out.push((cn.to_string(), s.to_string()));
            }
        }
    }
    out
}

/// Refused unless `them` and every entry of `text`'s
/// `zenoh_sovereign_peerings` hold a sovereign id of 2 to 16 of a-z, 0-9 and
/// '-', every `cn` and `republisher_cn` only A-Z, a-z, 0-9, '.' and '-', and
/// every key-expression list ([`super::acl_entries::KEY_EXPR_FIELDS`]) is a
/// list of key expressions without space, quote or backslash, which the
/// template renders raw between quotes:
/// the rules of a sovereign are found by its id and CN, so another shape
/// could not be told apart.
pub fn check_peerings(text: &str, them: &str) -> Result<(), String> {
    use super::acl_entries::{valid_cn, valid_key_expr, valid_sovereign, KEY_EXPR_FIELDS};
    if !valid_sovereign(them) {
        return Err(format!(
            "the partner id '{them}' is not 2 to 16 of a-z, 0-9 and '-'"
        ));
    }
    for e in peering_list(text) {
        let s = e.get("sovereign").and_then(|v| v.as_str()).unwrap_or("");
        if !valid_sovereign(s) {
            return Err(format!(
                "a zenoh_sovereign_peerings entry's sovereign '{s}' is not 2 to 16 of a-z, 0-9 and '-'"
            ));
        }
        for k in ["cn", "republisher_cn"] {
            if let Some(v) = e.get(k) {
                let cn = v.as_str().unwrap_or("");
                if !valid_cn(cn) {
                    return Err(format!(
                        "the {k} '{cn}' of sovereign {s} is not only A-Z, a-z, 0-9, '.' and '-'"
                    ));
                }
            }
        }
        for k in KEY_EXPR_FIELDS {
            let Some(v) = e.get(*k).filter(|v| !v.is_null()) else {
                continue;
            };
            let Some(list) = v.as_sequence() else {
                return Err(format!(
                    "the {k} of sovereign {s} is not a list of key expressions"
                ));
            };
            for x in list {
                let ke = x.as_str().unwrap_or("");
                if !valid_key_expr(ke) {
                    return Err(format!(
                        "the {k} of sovereign {s} holds {ke:?}, which is not a key expression of printable ASCII without space, quote or backslash"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// The CN the group's files declare for `them` in `zenoh_sovereign_peerings`.
pub fn declared_cn(repo: &Path, group: &str, them: &str) -> Option<String> {
    let f = declaring_file(repo, group, them)?;
    peerings_in(&std::fs::read_to_string(f).ok()?)
        .into_iter()
        .find(|(s, _)| s == them)
        .map(|(_, cn)| cn)
        .filter(|cn| !cn.is_empty())
}

/// `group_vars/<group>/peerings.yml` without this partner's entry, for the
/// back-out (ADR 1234): every other line is kept byte for byte, as admission
/// keeps them, and the last partner leaves `zenoh_sovereign_peerings: []`.
/// `Ok(None)` when the file does not list the partner. Refused (GB-237) on
/// what admission refuses: another file of the group setting the variable, a
/// list that is not literal, an entry without a literal sovereign id, or a
/// layout the rewrite would change.
pub fn remove_peering(repo: &Path, group: &str, them: &str) -> Result<Option<String>, String> {
    let file = peerings_file(repo, group);
    let shown = file
        .strip_prefix(repo)
        .unwrap_or(&file)
        .display()
        .to_string();
    let refuse = |why: String| format!("{shown}: {why} (GB-237). Nothing was written");
    let Ok(original) = std::fs::read_to_string(&file) else {
        return Ok(None);
    };
    one_owner(repo, group, &file)?;
    let doc: serde_yaml::Value =
        serde_yaml::from_str(&original).map_err(|e| refuse(format!("it is not YAML ({e})")))?;
    let Some(top) = doc.as_mapping() else {
        return Ok(None);
    };
    let list = match top.get("zenoh_sovereign_peerings") {
        None | Some(serde_yaml::Value::Null) => return Ok(None),
        Some(serde_yaml::Value::Sequence(l)) => l.clone(),
        Some(_) => {
            return Err(refuse(
                "zenoh_sovereign_peerings is not a literal list of entries".into(),
            ))
        }
    };
    for (i, e) in list.iter().enumerate() {
        match e.get("sovereign").and_then(|v| v.as_str()) {
            Some(t) if !is_templated(t) => {}
            _ => {
                return Err(refuse(format!(
                    "entry {} of zenoh_sovereign_peerings has no literal sovereign id, so the back-out cannot tell whether it is {them}'s",
                    i + 1
                )))
            }
        }
    }
    let kept: Vec<serde_yaml::Value> = list
        .iter()
        .filter(|e| e.get("sovereign").and_then(|v| v.as_str()) != Some(them))
        .cloned()
        .collect();
    if kept.len() == list.len() {
        return Ok(None);
    }
    let key = |k: &str| serde_yaml::Value::String(k.into());
    let mut block = serde_yaml::Mapping::new();
    block.insert(
        key("zenoh_sovereign_peerings"),
        serde_yaml::Value::Sequence(kept.clone()),
    );
    let block =
        serde_yaml::to_string(&serde_yaml::Value::Mapping(block)).map_err(|e| e.to_string())?;
    let text = replace_list_block(&original, &block).map_err(refuse)?;
    let back: serde_yaml::Value = serde_yaml::from_str(&text)
        .map_err(|e| refuse(format!("the rewritten file would not be YAML ({e})")))?;
    let mut want = top.clone();
    want.insert(
        key("zenoh_sovereign_peerings"),
        serde_yaml::Value::Sequence(kept),
    );
    if back.as_mapping() != Some(&want) {
        return Err(refuse(
            "the back-out cannot take the entry out here without changing another variable (an anchor or alias shared with the list, or a layout it cannot split)".into(),
        ));
    }
    Ok(Some(text))
}

/// The comment admission writes at the top of a new peerings.yml.
const PEERINGS_HEADER: [&str; 2] = [
    "# Each partner this core admits (the goat-zenoh role's zenoh_sovereign_peerings),\n",
    "# written by phase 10's admission from the agreement's access-control fragment.\n",
];

/// `text` with its top-level `zenoh_sovereign_peerings` block replaced by `block`
/// and every other line kept byte for byte. A block-style file's variables start
/// at column 0: a variable's block is its key line and the lines after it that
/// are indented or are sequence items (`-` at column 0), up to the next key line.
/// Comment and blank lines after the block's last item belong to what follows.
/// No such variable yet: `block` is added after the last line. Refused (the
/// reason, without the code): a flow-style top level, the variable twice, or a
/// comment inside the block, which the rewrite could not keep.
fn replace_list_block(text: &str, block: &str) -> Result<String, String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let is_content = |l: &str| !l.trim().is_empty() && !l.starts_with('#');
    let is_key = |l: &str| {
        is_content(l)
            && !l.starts_with([' ', '\t', '-'])
            && !l.starts_with("---")
            && !l.starts_with("...")
    };
    if let Some(first) = lines
        .iter()
        .find(|l| is_content(l) && !l.starts_with("---"))
    {
        if first.trim_start().starts_with(['{', '[']) {
            return Err("its top level is flow style ({ ... }), which admission cannot split into variables; write it as one `variable: value` block per line".into());
        }
    }
    let is_list_key = |l: &str| {
        let k = l
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches(['"', '\'']);
        is_key(l) && l.contains(':') && k == "zenoh_sovereign_peerings"
    };
    let starts: Vec<usize> = (0..lines.len())
        .filter(|&i| is_list_key(lines[i]))
        .collect();
    match starts.as_slice() {
        [] => {
            let sep = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            Ok(format!("{text}{sep}{block}"))
        }
        [i0] => {
            // The block ends at the next key line or at a document marker (`---`, `...`).
            let is_marker = |l: &str| l.starts_with("---") || l.starts_with("...");
            let next = (i0 + 1..lines.len())
                .find(|&i| is_key(lines[i]) || is_marker(lines[i]))
                .unwrap_or(lines.len());
            // The block ends at its last content line; trailing comments and blank
            // lines stay with what follows.
            let end = (*i0..next)
                .rev()
                .find(|&i| is_content(lines[i]))
                .unwrap_or(*i0);
            if let Some(i) = (*i0..=end).find(|&i| lines[i].contains('#')) {
                return Err(format!(
                    "line {} is inside zenoh_sovereign_peerings and holds a '#', and admission rewrites that list and cannot keep a comment in it; move the comment above the list or out of the file",
                    i + 1
                ));
            }
            Ok(format!(
                "{}{block}{}",
                lines[..*i0].concat(),
                lines[end + 1..].concat()
            ))
        }
        _ => Err("zenoh_sovereign_peerings is set more than once in it; keep one".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkout(files: &[(&str, &str)]) -> tempfile::TempDir {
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

    const INV: (&str, &str) = (
        "ops/ansible/inventory/core-router.ini",
        "[core_router]\nzagros-core ansible_host=192.0.2.10 ansible_user=goat\n",
    );
    const GV: (&str, &str) = (
        "ops/ansible/group_vars/core_router/zenoh.yml",
        "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: zagros\n",
    );

    #[test]
    fn the_back_out_takes_one_partner_out_and_keeps_every_other_line() {
        let f = "ops/ansible/group_vars/core_router/peerings.yml";
        let r = checkout(&[(
            f,
            "# kept\nzenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.zagros.01\n  extra: 1\n- sovereign: xac\n  cn: fed.xac.zagros.01\n\n# after\nzenoh_from_retention_days: 7\n",
        )]);
        assert_eq!(
            remove_peering(r.path(), "core_router", "xab").unwrap().unwrap(),
            "# kept\nzenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n\n# after\nzenoh_from_retention_days: 7\n"
        );
        assert_eq!(
            remove_peering(r.path(), "core_router", "xad").unwrap(),
            None,
            "a partner not listed"
        );
        let r = checkout(&[(
            f,
            "zenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.zagros.01\n",
        )]);
        assert_eq!(
            remove_peering(r.path(), "core_router", "xab")
                .unwrap()
                .unwrap(),
            "zenoh_sovereign_peerings: []\n"
        );
        assert_eq!(
            remove_peering(checkout(&[]).path(), "core_router", "xab").unwrap(),
            None,
            "no file"
        );
    }

    #[test]
    fn the_back_out_refuses_what_admission_refuses() {
        let f = "ops/ansible/group_vars/core_router/peerings.yml";
        for (files, why) in [
            (
                vec![
                    (f, "zenoh_sovereign_peerings:\n- sovereign: xab\n"),
                    (
                        "ops/ansible/group_vars/core_router/zenoh.yml",
                        "zenoh_sovereign_peerings: []\n",
                    ),
                ],
                "is set in",
            ),
            (
                vec![(f, "zenoh_sovereign_peerings: \"{{ others }}\"\n")],
                "not a literal list",
            ),
            (
                vec![(f, "zenoh_sovereign_peerings:\n- sovereign: \"{{ p }}\"\n")],
                "no literal sovereign",
            ),
        ] {
            let r = checkout(&files);
            let e = remove_peering(r.path(), "core_router", "xab").unwrap_err();
            assert!(e.contains(why) && e.contains("GB-237"), "{e}");
        }
    }

    #[test]
    fn the_role_core_comes_from_the_group_whose_vars_configure_the_role() {
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/inventory/zagros-site.ini",
                "[edge]\nzagros-edge ansible_host=192.0.2.20\n",
            ),
        ]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert_eq!(
            c,
            RoleCore {
                group: "core_router".into(),
                inventory: "inventory/core-router.ini".into(),
                site_id: "zagros".into(),
                play: "zenoh-deploy.yml".into(),
                machines: 1,
            }
        );
        let cmd = c.play_cmd(r.path(), true);
        assert!(cmd.contains("-i 'inventory/core-router.ini' -e target='core_router' -e site_id='zagros' 'zenoh-deploy.yml' --check --diff"), "{cmd}");
        assert!(!c.play_cmd(r.path(), false).contains("--check"));
    }

    /// A core whose fleet pins deploy the router with another play is
    /// refused: the admission subset is listed for zenoh-deploy.yml.
    #[test]
    fn a_core_deployed_by_another_play_is_refused() {
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/router-deploy.yml", "- hosts: \"{{ target | mandatory }}\"\n"),
            (
                "ops/pins/fleet-pins.yaml",
                "components:\n  zenoh-router:\n    var: zenoh_router_image\n    deploy_playbook: router-deploy.yml\n",
            ),
        ]);
        let e = find(r.path(), "xab_core").unwrap_err();
        assert!(
            e.contains("router-deploy.yml") && e.contains("zenoh-deploy.yml"),
            "{e}"
        );
    }

    #[test]
    fn the_org_fragment_path_is_the_roles_with_site_id_and_stack_put_in() {
        let role = ("ops/ansible/roles/goat-zenoh/defaults/main.yml", "zenoh_router_image: x\nzenoh_stack: \"{{ site_id }}-zenoh\"   # a comment\ngoat_zenoh_acl_org_path: \"/etc/{{ zenoh_stack }}/acl-org-fragment.json5\"\n");
        let r = checkout(&[INV, GV, role]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert_eq!(c.machines, 1);
        assert_eq!(
            c.role_value(r.path(), "goat_zenoh_acl_org_path").unwrap(),
            "/etc/zagros-zenoh/acl-org-fragment.json5"
        );
        let fetch = c.fetch_cmd(
            r.path(),
            "/etc/zagros-zenoh/acl-org-fragment.json5",
            Path::new("/w/fetched/org.json5"),
        );
        assert!(fetch.contains("ansible 'core_router' -i 'inventory/core-router.ini' -b -m ansible.builtin.fetch -a 'src=/etc/zagros-zenoh/acl-org-fragment.json5 dest=/w/fetched/org.json5 flat=yes'"), "{fetch}");
        let place = c.place_cmd(
            r.path(),
            Path::new("/w/staged/org.json5"),
            "/etc/zagros-zenoh/acl-org-fragment.json5",
        );
        assert!(place.contains("-m ansible.builtin.copy -a 'src=/w/staged/org.json5 dest=/etc/zagros-zenoh/acl-org-fragment.json5'"), "{place}");
        // The group's own value wins; a template the role does not resolve here is refused.
        let gv = ("ops/ansible/group_vars/core_router/zenoh.yml", "zenoh_router_image: x\nsite_id: zagros\ngoat_zenoh_acl_org_path: /srv/zenoh/org.json5\nzenoh_stack: \"{{ other }}\"\n");
        let r = checkout(&[INV, gv, role]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert_eq!(
            c.role_value(r.path(), "goat_zenoh_acl_org_path").unwrap(),
            "/srv/zenoh/org.json5"
        );
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: x\nsite_id: zagros\nzenoh_stack: \"{{ other }}\"\n",
            ),
            role,
        ]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert!(c
            .role_value(r.path(), "goat_zenoh_acl_org_path")
            .unwrap_err()
            .contains("(GB-236)"));
    }

    const FRAG: &str = "##ACL-ORG-REGION subjects\n      {\n        id: \"fed-xab\",\n        cert_common_names: [\"fed.xab.zagros.01\"],\n      },\n##ACL-ORG-REGION policies\n";

    /// The fragment apply renders names the partner's edge and our own
    /// outbound republisher. The CN admitted is the one the agreement gives
    /// the partner's edge, whatever the order of the subjects.
    #[test]
    fn the_partner_cn_is_the_agreed_one_beside_our_republisher() {
        let both = |first: &str, second: &str| {
            format!("##ACL-ORG-REGION subjects\n  {{ id: \"a\", cert_common_names: [\"{first}\"] }},\n  {{ id: \"b\", cert_common_names: [\"{second}\"] }},\n")
        };
        let (edge, ours) = ("fed.xab.xaa.01", "fed.xaa.xab.republisher.01");
        for f in [both(edge, ours), both(ours, edge)] {
            assert_eq!(fragment_cn(&f, Some(edge)).unwrap(), edge, "{f}");
            assert_eq!(fragment_cn(&f, None).unwrap(), edge, "{f}");
        }
        // Two partner candidates are still refused.
        let two = both(edge, "fed.xab.xaa.02");
        assert!(fragment_cn(&two, Some(edge))
            .unwrap_err()
            .contains("several partner"));
        assert!(fragment_cn(&two, None)
            .unwrap_err()
            .contains("several partner"));
        // A fragment without the agreed CN is refused, naming what it has.
        let other = both("fed.xac.xaa.01", ours);
        assert!(fragment_cn(&other, Some(edge))
            .unwrap_err()
            .contains("fed.xac.xaa.01"));
    }

    #[test]
    fn the_partner_entry_is_merged_from_the_fragments_subject() {
        assert_eq!(fragment_cn(FRAG, None).unwrap(), "fed.xab.zagros.01");
        assert_eq!(
            fragment_cn(FRAG, Some("fed.xab.zagros.01")).unwrap(),
            "fed.xab.zagros.01"
        );
        assert!(fragment_cn("no subjects", None).is_err());
        assert!(fragment_cn("cert_common_names: [\"a\", \"b\"]", None)
            .unwrap_err()
            .contains("several"));
        // A new file: this partner's entry alone.
        let r = checkout(&[INV, GV]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(v["zenoh_sovereign_peerings"][0]["sovereign"], "xab");
        assert_eq!(v["zenoh_sovereign_peerings"][0]["cn"], "fed.xab.zagros.01");
        // Another partner kept, this partner's other keys kept, its CN replaced.
        let r = checkout(&[INV, GV, ("ops/ansible/group_vars/core_router/peerings.yml",
            "zenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n- sovereign: xab\n  cn: old\n  release_key_exprs: [from/zagros/REL-ALL/**]\n")]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let l = v["zenoh_sovereign_peerings"].as_sequence().unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0]["sovereign"], "xac");
        assert_eq!(
            (l[1]["cn"].as_str(), l[1]["release_key_exprs"][0].as_str()),
            (Some("fed.xab.zagros.01"), Some("from/zagros/REL-ALL/**"))
        );
        assert_eq!(
            merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01")
                .unwrap()
                .matches("sovereign: xab")
                .count(),
            1
        );
        // Set in another of the group's files: two owners, refused.
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: x\nsite_id: zagros\nzenoh_sovereign_peerings: []\n",
            ),
        ]);
        assert!(merge_peerings(r.path(), "core_router", "xab", "c")
            .unwrap_err()
            .contains("(GB-237)"));
    }

    #[test]
    fn an_entry_whose_sovereign_is_templated_is_refused_not_appended_beside() {
        // The entry is found by its literal `sovereign`; a templated one would
        // never match, and a second entry for the same partner would be added.
        for templated in [
            "\"{{ partner_id }}\"",
            "\"{% if x %}xab{% endif %}\"",
            "\"xab{# the partner #}\"",
        ] {
            let r = checkout(&[
                INV,
                GV,
                (
                    "ops/ansible/group_vars/core_router/peerings.yml",
                    &format!("zenoh_sovereign_peerings:\n- sovereign: {templated}\n  cn: fed.xab.zagros.01\n"),
                ),
            ]);
            let e =
                merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap_err();
            assert!(
                e.contains("(GB-237)") && e.contains("literal sovereign id"),
                "{templated}: {e}"
            );
        }
        // The whole list as a template, a mapping or a scalar: refused, not
        // read as empty (which would write this partner alone, dropping the rest).
        for (value, said) in [
            ("\"{{ partners | to_entries }}\"", "the template"),
            ("{xac: {cn: fed.xac.zagros.01}}", "a mapping"),
            ("7", "not a list"),
        ] {
            let r = checkout(&[
                INV,
                GV,
                (
                    "ops/ansible/group_vars/core_router/peerings.yml",
                    &format!("zenoh_sovereign_peerings: {value}\n"),
                ),
            ]);
            let before = std::fs::read_to_string(
                r.path()
                    .join("ops/ansible/group_vars/core_router/peerings.yml"),
            )
            .unwrap();
            let e =
                merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap_err();
            assert!(
                e.contains("(GB-237)") && e.contains(said) && e.contains("Nothing was written"),
                "{value}: {e}"
            );
            assert_eq!(
                std::fs::read_to_string(
                    r.path()
                        .join("ops/ansible/group_vars/core_router/peerings.yml")
                )
                .unwrap(),
                before
            );
        }
        // Another partner's templated entry is named by its position, not as this partner.
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/group_vars/core_router/peerings.yml",
                "zenoh_sovereign_peerings:\n- sovereign: xac\n  cn: c\n- sovereign: \"{{ other }}\"\n  cn: d\n",
            ),
        ]);
        let e = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap_err();
        assert!(
            e.contains("entry 2") && !e.contains("sovereign: xab"),
            "{e}"
        );
        // A literal entry is matched, as before.
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/group_vars/core_router/peerings.yml",
                "zenoh_sovereign_peerings:\n- sovereign: xab\n  cn: old\n",
            ),
        ]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        assert_eq!(text.matches("sovereign: xab").count(), 1, "{text}");
    }

    #[test]
    fn no_group_configuring_the_role_finds_nothing() {
        let r = checkout(&[INV]);
        assert_eq!(find(r.path(), "xab_core").unwrap(), None);
    }

    #[test]
    fn site_id_from_a_site_hosts_group_name_else_refused() {
        let r = checkout(&[
            (
                "ops/ansible/inventory/mgmt.ini",
                "[zagros_hosts]\nh1 ansible_host=192.0.2.10\n",
            ),
            (
                "ops/ansible/group_vars/zagros_hosts/zenoh.yml",
                "zenoh_router_image: x\n",
            ),
        ]);
        assert_eq!(
            find(r.path(), "xab_core").unwrap().unwrap().site_id,
            "zagros"
        );
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: x\n",
            ),
        ]);
        let e = find(r.path(), "xab_core").unwrap_err();
        assert!(
            e.contains("(GB-236)") && e.contains("declare site_id in group_vars/core_router/"),
            "{e}"
        );
    }

    #[test]
    fn several_role_groups_are_narrowed_by_the_peerings_core_address_or_refused() {
        let two = ("ops/ansible/inventory/core-router.ini", "[core_router]\nzagros-core ansible_host=192.0.2.10\n[spare_router]\nspare ansible_host=192.0.2.11\n");
        let gv2 = (
            "ops/ansible/group_vars/spare_router.yml",
            "zenoh_router_image: y\nsite_id: spare\n",
        );
        let r = checkout(&[two, GV, gv2]);
        let e = find(r.path(), "xab_core").unwrap_err();
        assert!(
            e.contains("(GB-236)")
                && e.contains("[core_router] in inventory/core-router.ini")
                && e.contains("[spare_router]"),
            "{e}"
        );
        let r = checkout(&[
            two,
            GV,
            gv2,
            (
                "ops/ansible/inventory/peering-xab_edge.ini",
                "[xab_core]\nzagros-core-xab ansible_host=192.0.2.10\n",
            ),
        ]);
        assert_eq!(
            find(r.path(), "xab_core").unwrap().unwrap().group,
            "core_router"
        );
    }

    /// A goatlite's group_vars carry a rendered pins.yml that sets every
    /// component's image variable, each with a deploy play of its own. The
    /// core router's play is the one whose variable the goat-zenoh role reads.
    #[test]
    fn the_play_is_the_role_variables_when_pins_yml_sets_every_image() {
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/pins/fleet-pins.yaml",
                "components:\n  zenoh-router:\n    var: zenoh_router_image\n    ledger_component: zagros-zenoh\n    deploy_playbook: zenoh-deploy.yml\n  portal:\n    var: portal_image\n    deploy_playbook: portal-deploy.yml\n",
            ),
            ("ops/ansible/portal-deploy.yml", "- hosts: \"{{ target | mandatory }}\"\n"),
            (
                "ops/ansible/group_vars/core_router/pins.yml",
                "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nportal_image: \"ghcr.io/example-org/portal@sha256:00\"\n",
            ),
        ]);
        let c = find(r.path(), "xab_core").unwrap().unwrap();
        assert_eq!(c.play, "zenoh-deploy.yml");
    }

    #[test]
    fn no_deploy_play_for_the_groups_image_variable_is_refused() {
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_sovereign_peerings: []\nsite_id: zagros\n",
            ),
        ]);
        let e = find(r.path(), "xab_core").unwrap_err();
        assert!(e.contains("(GB-236)") && e.contains("fleet pin"), "{e}");
    }

    /// peerings.yml may hold more than the list. Admission changes only
    /// `zenoh_sovereign_peerings`; every other key and value stays as it was.
    #[test]
    fn admission_keeps_every_other_key_in_peerings_yml() {
        let body = "zenoh_peering_note: kept\nzenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\nzenoh_peering_limits:\n  xac: {rate: 100, size: 4096}\n  nested:\n    deep: [1, 2]\n";
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", body),
        ]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        let before: serde_yaml::Value = serde_yaml::from_str(body).unwrap();
        let after: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let (b, a) = (before.as_mapping().unwrap(), after.as_mapping().unwrap());
        assert_eq!(a.len(), b.len(), "no key added or dropped: {text}");
        for (k, v) in b {
            if k.as_str() == Some("zenoh_sovereign_peerings") {
                continue;
            }
            assert_eq!(a.get(k), Some(v), "{k:?} unchanged: {text}");
        }
        let l = after["zenoh_sovereign_peerings"].as_sequence().unwrap();
        assert_eq!(l.len(), 2, "{text}");
        assert_eq!(
            (l[0]["sovereign"].as_str(), l[1]["sovereign"].as_str()),
            (Some("xac"), Some("xab"))
        );
        // A second admission over admission's own output (its header comment included) works.
        let r2 = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", &text),
        ]);
        let again = merge_peerings(r2.path(), "core_router", "xad", "fed.xad.zagros.01").unwrap();
        let v: serde_yaml::Value = serde_yaml::from_str(&again).unwrap();
        assert_eq!(
            v["zenoh_peering_limits"], before["zenoh_peering_limits"],
            "{again}"
        );
        assert_eq!(
            v["zenoh_sovereign_peerings"].as_sequence().unwrap().len(),
            3,
            "{again}"
        );
    }

    /// Admission replaces only the `zenoh_sovereign_peerings` block and keeps
    /// every other line of the file byte for byte: comments anywhere outside the
    /// list (leading, between variables, after a value, after an apostrophe in a
    /// plain scalar), blank lines, `---`, and values whose meaning depends on their
    /// exact text (`0644`, which YAML 1.1 and so Ansible read as the int 420).
    #[test]
    fn every_line_outside_the_list_is_kept_byte_for_byte() {
        let head = "# who to call: the platform team\n#\n---\nzenoh_peering_note: it's agreed  # remove after the review\nzenoh_mode: 0644\n\n# the limits below are per partner\nzenoh_peering_limits:\n  xac: {rate: 100}  # agreed 2026-11-01\n";
        let list = "zenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n";
        let tail = "# end of the partners\nzenoh_peering_room: \"room #4\"\n";
        let body = format!("{head}{list}{tail}");
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", &body),
        ]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        assert!(
            text.starts_with(head),
            "everything before the list, byte for byte:\n{text}"
        );
        assert!(
            text.ends_with(tail),
            "everything after the list, byte for byte:\n{text}"
        );
        assert!(
            text.contains("zenoh_mode: 0644\n"),
            "0644 is not re-quoted: {text}"
        );
        let v: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        let l = v["zenoh_sovereign_peerings"].as_sequence().unwrap();
        assert_eq!(
            (l.len(), l[1]["sovereign"].as_str()),
            (2, Some("xab")),
            "{text}"
        );
        // A rerun with nothing new changes nothing.
        let r2 = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", &text),
        ]);
        assert_eq!(
            merge_peerings(r2.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap(),
            text
        );
        // No list yet: it is added after the file's last line, which stays as it was.
        let r3 = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/group_vars/core_router/peerings.yml",
                "zenoh_mode: 0644  # octal\n",
            ),
        ]);
        let t3 = merge_peerings(r3.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        assert!(
            t3.starts_with("zenoh_mode: 0644  # octal\n") && t3.contains("- sovereign: xab"),
            "{t3}"
        );
    }

    /// A YAML document marker after the list is a line outside it: `...` (the end
    /// of the document) is kept as it was. A `---` after the list starts a second
    /// document, which the YAML reader refuses, so the file is refused, not dropped.
    #[test]
    fn a_document_marker_after_the_list_is_kept_or_refused_never_dropped() {
        let body = "zenoh_a: 1\nzenoh_sovereign_peerings: []\n...\n";
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", body),
        ]);
        let text = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap();
        assert!(
            text.starts_with("zenoh_a: 1\n") && text.ends_with("\n...\n"),
            "`...` kept: {text}"
        );
        assert!(text.contains("- sovereign: xab"), "{text}");
        let body = "zenoh_a: 1\nzenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n---\n";
        let r = checkout(&[
            INV,
            GV,
            ("ops/ansible/group_vars/core_router/peerings.yml", body),
        ]);
        let file = r
            .path()
            .join("ops/ansible/group_vars/core_router/peerings.yml");
        let e = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01").unwrap_err();
        assert!(
            e.contains("(GB-237)") && e.contains("Nothing was written"),
            "{e}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), body, "unchanged");
    }

    /// What admission cannot keep is refused, and the file is left as it was: a
    /// comment inside the list it rewrites, a flow-style top level it cannot split
    /// into variables, the list written twice.
    #[test]
    fn what_admission_cannot_keep_is_refused_not_dropped() {
        for (why, body) in [
            ("a comment inside the list", "zenoh_sovereign_peerings:\n- sovereign: xac  # agreed\n  cn: fed.xac.zagros.01\n"),
            ("a comment line between entries", "zenoh_sovereign_peerings:\n- sovereign: xac\n  cn: fed.xac.zagros.01\n# next\n- sovereign: xad\n  cn: fed.xad.zagros.01\n"),
            ("a flow-style top level", "{zenoh_mode: 1, zenoh_sovereign_peerings: []}\n"),
            ("an anchor in the list that another variable aliases", "zenoh_sovereign_peerings:\n- &first\n  sovereign: xac\n  cn: fed.xac.zagros.01\nzenoh_first_partner: *first\n"),
            ("the list written twice", "zenoh_sovereign_peerings: []\nzenoh_mode: 1\nzenoh_sovereign_peerings: []\n"),
        ] {
            let r = checkout(&[INV, GV, ("ops/ansible/group_vars/core_router/peerings.yml", body)]);
            let file = r.path().join("ops/ansible/group_vars/core_router/peerings.yml");
            let e = merge_peerings(r.path(), "core_router", "xab", "fed.xab.zagros.01")
                .expect_err(&format!("{why} is refused"));
            assert!(e.contains("(GB-237)") && e.contains("Nothing was written"), "{why}: {e}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), body, "{why}: unchanged");
        }
    }

    #[test]
    fn a_slot_pool_core_is_read_from_the_groups_own_value_else_the_roles_default() {
        let core = |gv: &str| {
            let r = checkout(&[INV, ("ops/ansible/group_vars/core_router/zenoh.yml", gv)]);
            let c = find(r.path(), "zagros_core").unwrap().unwrap();
            c.slot_pool(r.path())
        };
        let base = "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: zagros\n";
        assert!(
            !core(base),
            "the role's default (none here) is not slot-pool"
        );
        assert!(core(&format!(
            "{base}zenoh_identity_model: per-uuid-slot-pool\n"
        )));
        assert!(core(&format!(
            "{base}zenoh_identity_model: \"per-uuid-slot-pool\"\n"
        )));
        assert!(!core(&format!("{base}zenoh_identity_model: per-vendor\n")));
        assert!(
            !core(&format!(
                "{base}zenoh_identity_model: \"{{{{ model }}}}\"\n"
            )),
            "a templated value is not guessed"
        );
        // The role's default decides when the group sets none.
        let r = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/roles/goat-zenoh/defaults/main.yml",
                "zenoh_router_image: \"x\"\nzenoh_identity_model: \"per-uuid-slot-pool\"\n",
            ),
        ]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        assert!(c.slot_pool(r.path()));
    }

    #[test]
    fn the_dry_run_vars_go_before_the_play_and_override_the_groups_files() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        let cmd = c.check_cmd_with_vars(r.path(), Path::new("/w/admission/run/vars.json"));
        assert!(
            cmd.ends_with(
                "-e site_id='zagros' -e '@/w/admission/run/vars.json' --tags 'zenoh-admit' 'zenoh-deploy.yml' --check --diff"
            ),
            "{cmd}"
        );
        assert_eq!(
            c.play_cmd(r.path(), true),
            cmd.replace("-e '@/w/admission/run/vars.json' --tags 'zenoh-admit' ", "")
                .replace(
                    &format!("export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && "),
                    ""
                )
        );
    }

    #[test]
    fn the_diff_of_one_file_is_taken_from_a_check_run_and_nothing_else() {
        let out = "PLAY [all] ****\n\nTASK [goat-zenoh : Deliver the goatnet's router leaf cert to host] ****\n--- before: /etc/xaa-zenoh/tls/router-cert.pem\n+++ after: /w/core.pem\n@@ -1 +1 @@\n-old\n+new\n\nchanged: [xaa-core]\n\nTASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/xaa-zenoh/config.json5\n+++ after: /repo/ops/ansible/roles/goat-zenoh/templates/config.json5.j2\n@@ -10,3 +10,4 @@\n   rules: [\n+    { id: \"sovereign-xab\" },\n   ],\n\nchanged: [xaa-core]\n\nRUNNING HANDLER [goat-zenoh : Restart zenoh router] ****\n";
        assert_eq!(
            file_diff(out, "/etc/xaa-zenoh/config.json5"),
            "--- before: /etc/xaa-zenoh/config.json5\n+++ after\n@@ -10,3 +10,4 @@\n   rules: [\n+    { id: \"sovereign-xab\" },\n   ],\n"
        );
        assert_eq!(
            file_diff(
                "TASK [x] ****\nok: [xaa-core]\n",
                "/etc/xaa-zenoh/config.json5"
            ),
            ""
        );
        assert_eq!(
            file_diff(out, "/etc/xaa-zenoh/config.json"),
            "",
            "the whole path, not a prefix"
        );
    }

    #[test]
    fn a_diff_block_ends_only_on_an_unindented_ansible_line() {
        let out = "TASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\n--- before: /etc/xaa-zenoh/config.json5\n+++ after: /tmp/x/config.json5.j2\n@@ -3,3 +3,4 @@\n   // changed: [kept, a comment in the file]\n TASK [ not a task ]\n+    { id: \"sovereign-xab\" },\n   ],\n\nchanged: [xaa-core]\n";
        assert_eq!(
            file_diff(out, "/etc/xaa-zenoh/config.json5"),
            "--- before: /etc/xaa-zenoh/config.json5\n+++ after\n@@ -3,3 +3,4 @@\n   // changed: [kept, a comment in the file]\n TASK [ not a task ]\n+    { id: \"sovereign-xab\" },\n   ],\n"
        );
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

    #[test]
    fn peering_ids_and_cns_are_checked_and_read() {
        let text = "zenoh_sovereign_peerings:\n- sovereign: xab\n  cn: fed.xab.xaa.01\n  republisher_cn: fed.xaa.xab.republisher.01\n- sovereign: xac\n  cn: fed.xac.xaa.01\n";
        assert!(check_peerings(text, "xab").is_ok());
        assert_eq!(
            peering_cns(text),
            vec![
                ("fed.xab.xaa.01".to_string(), "xab".to_string()),
                ("fed.xaa.xab.republisher.01".to_string(), "xab".to_string()),
                ("fed.xac.xaa.01".to_string(), "xac".to_string()),
            ]
        );
        assert!(check_peerings(text, "Xab").unwrap_err().contains("'Xab'"));
        assert!(
            check_peerings(&text.replace("sovereign: xac", "sovereign: Xac"), "xab")
                .unwrap_err()
                .contains("'Xac'")
        );
        assert!(check_peerings(
            &text.replace("cn: fed.xac.xaa.01", "cn: \"fed\\\\.xac\""),
            "xab"
        )
        .unwrap_err()
        .contains("cn"));
    }

    #[test]
    fn the_dry_runs_raise_ansibles_diff_size_limit() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        for cmd in [
            c.check_cmd_with_vars(r.path(), Path::new("/w/vars.json")),
            c.check_cmd_full_diff(r.path()),
        ] {
            assert!(
                cmd.starts_with(&format!(
                    "export ANSIBLE_MAX_DIFF_SIZE={MAX_DIFF_SIZE} && cd "
                )),
                "{cmd}"
            );
        }
    }

    #[test]
    fn the_mode_is_the_machines_as_the_inventory_resolves_it() {
        let vars = |pairs: &[(&str, &str)]| {
            Some(Ok(pairs
                .iter()
                .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.to_string())))
                .collect()))
        };
        // The group's files say per-vendor, the machine resolves slot-pool
        // (a host_vars file, a parent group): slot-pool.
        let r = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: zagros\nzenoh_identity_model: per-vendor\n",
            ),
        ]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        set_test_inventory_list(Some(
            serde_json::json!({"core_router": {"hosts": ["zagros-core"]}}),
        ));
        assert_eq!(
            c.host(r.path()).as_deref(),
            Some("zagros-core"),
            "the one machine asked about"
        );
        set_test_host_vars(vars(&[("zenoh_identity_model", SLOT_POOL)]));
        assert!(c.slot_pool(r.path()));
        // The group's files say slot-pool, the machine resolves per-vendor.
        let r2 = checkout(&[
            INV,
            (
                "ops/ansible/group_vars/core_router/zenoh.yml",
                "zenoh_router_image: \"ghcr.io/example-org/zenoh@sha256:00\"\nsite_id: zagros\nzenoh_identity_model: per-uuid-slot-pool\n",
            ),
        ]);
        let c2 = find(r2.path(), "zagros_core").unwrap().unwrap();
        set_test_host_vars(vars(&[("zenoh_identity_model", "per-vendor")]));
        assert!(!c2.slot_pool(r2.path()));
        // A templated value stays not slot-pool, whatever the default says.
        let r3 = checkout(&[
            INV,
            GV,
            (
                "ops/ansible/roles/goat-zenoh/defaults/main.yml",
                "zenoh_router_image: \"x\"\nzenoh_identity_model: \"per-uuid-slot-pool\"\ngoat_zenoh_config_path: \"/etc/{{ zenoh_stack }}/config.json5\"\nzenoh_stack: \"{{ site_id }}-zenoh\"\n",
            ),
        ]);
        let c3 = find(r3.path(), "zagros_core").unwrap().unwrap();
        set_test_host_vars(vars(&[("zenoh_identity_model", "{{ model }}")]));
        assert!(!c3.slot_pool(r3.path()));
        // Absent from the inventory: the role's default, with the stack put in.
        set_test_host_vars(vars(&[("site_id", "zagros")]));
        assert!(c3.slot_pool(r3.path()));
        assert_eq!(
            c3.resolved(r3.path(), "goat_zenoh_config_path").unwrap(),
            "/etc/zagros-zenoh/config.json5"
        );
        set_test_host_vars(vars(&[("zenoh_stack", "zagros-zfab")]));
        assert_eq!(
            c3.resolved(r3.path(), "goat_zenoh_config_path").unwrap(),
            "/etc/zagros-zfab/config.json5"
        );
        set_test_host_vars(None);
        set_test_inventory_list(None);
    }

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

    /// The core group's machines are the ones Ansible lists: host ranges
    /// expanded and child groups' machines counted; when the inventory
    /// cannot be read, the group's own lines, and the mode says so.
    #[test]
    fn the_core_groups_machines_are_the_ones_ansible_lists() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        set_test_inventory_list(Some(serde_json::json!({
            "core_router": {"hosts": ["zagros-core"], "children": ["extra"]},
            "extra": {"hosts": ["zagros-core2", "zagros-core"], "children": ["core_router"]},
        })));
        assert_eq!(c.hosts(r.path()), ["zagros-core", "zagros-core2"]);
        assert_eq!(c.host(r.path()), None, "two machines: no one machine");
        set_test_inventory_list(None);
        let (h, listed) = c.hosts_listed(r.path());
        assert!(h.is_empty(), "never the inventory file's own lines: {h:?}");
        assert!(listed.is_err());
        set_test_host_vars(None);
        assert!(c.mode(r.path()).1.unwrap().contains("could not be read"));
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

    /// Every task the play runs, as (role, task, the tags it carries with
    /// those it inherits): the play's tasks and its roles, the roles' meta
    /// dependencies, block/rescue/always children, imported task files and
    /// roles (which inherit the tags) and included ones (which do not).
    fn play_tasks() -> Vec<(String, serde_yaml::Value, BTreeSet<String>)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/ansible");
        play_tasks_in(&root, ADMIT_PLAY)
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

    /// Every task `play` (under `root`) runs, with its role and the tags it
    /// carries, directly or inherited: the play's own tasks, its roles', and
    /// each role's meta dependencies (Ansible runs a dependency's main.yml
    /// whatever `tasks_from` its entry names, and runs a role's dependencies
    /// whichever of its task files is included), blocks, and imported or
    /// included task files and roles.
    fn play_tasks_in(
        root: &Path,
        play: &str,
    ) -> Vec<(String, serde_yaml::Value, BTreeSet<String>)> {
        // A file the walk reads holds no YAML anchor, alias or merge key:
        // serde_yaml and Ansible's loader would not read them alike.
        let load = |p: &Path| -> serde_yaml::Value {
            let text =
                std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            for l in text.lines() {
                let body = l.trim_start().trim_start_matches("- ").trim_start();
                if body.starts_with('#') {
                    continue;
                }
                let value = body.split_once(": ").map_or(body, |(_, v)| v).trim_start();
                assert!(
                    !body.starts_with("<<") && !value.starts_with(['&', '*']),
                    "{}: a YAML anchor, alias or merge key ({})",
                    p.display(),
                    l.trim()
                );
            }
            serde_yaml::from_str(&text).unwrap()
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
        type Out = Vec<(String, serde_yaml::Value, BTreeSet<String>)>;
        struct W<'a> {
            root: &'a Path,
            load: &'a dyn Fn(&Path) -> serde_yaml::Value,
        }
        impl W<'_> {
            fn role(&self, name: &str, file: &str, inherited: &BTreeSet<String>, out: &mut Out) {
                let dir = self.root.join("roles").join(name);
                {
                    let meta = dir.join("meta/main.yml");
                    if meta.is_file() {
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
                            let mut tags = inherited.clone();
                            tags.extend(tags_of(&d));
                            self.role(&dn, "main", &tags, out);
                        }
                    }
                }
                let f = dir.join("tasks").join(format!("{file}.yml"));
                let tasks = (self.load)(&f);
                let base = dir.join("tasks");
                self.list(name, &base, &base, &tasks, inherited, out);
            }
            /// `base` is the role's tasks folder (the playbook's folder for
            /// a play's own tasks), `cur` the folder of the file listed: an
            /// import or include is looked for beside that file first.
            #[allow(clippy::too_many_arguments)]
            fn list(
                &self,
                role: &str,
                base: &Path,
                cur: &Path,
                tasks: &serde_yaml::Value,
                inherited: &BTreeSet<String>,
                out: &mut Out,
            ) {
                for t in tasks.as_sequence().cloned().unwrap_or_default() {
                    let mut tags = inherited.clone();
                    tags.extend(tags_of(&t));
                    let mut nested = false;
                    for k in ["block", "rescue", "always"] {
                        if let Some(c) = t.get(k) {
                            nested = true;
                            self.list(role, base, cur, c, &tags, out);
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
                    // a block), not the include's own.
                    for (m, inherit) in [("import_tasks", true), ("include_tasks", false)] {
                        if let Some(v) = module(&t, m) {
                            nested = true;
                            let f = v
                                .as_str()
                                .or_else(|| v.get("file").and_then(|f| f.as_str()))
                                .unwrap();
                            let p = if cur.join(f).is_file() {
                                cur.join(f)
                            } else {
                                base.join(f)
                            };
                            let c = (self.load)(&p);
                            let dir = p.parent().unwrap().to_path_buf();
                            self.list(
                                role,
                                base,
                                &dir,
                                &c,
                                if inherit { &tags } else { inherited },
                                out,
                            );
                        }
                    }
                    for (m, inherit) in [("import_role", true), ("include_role", false)] {
                        if let Some(v) = module(&t, m) {
                            nested = true;
                            let n = v.get("name").and_then(|n| n.as_str()).unwrap();
                            let f = v
                                .get("tasks_from")
                                .and_then(|n| n.as_str())
                                .unwrap_or("main");
                            self.role(
                                n,
                                f.trim_end_matches(".yml"),
                                if inherit { &tags } else { inherited },
                                out,
                            );
                        }
                    }
                    out.push((role.to_string(), t.clone(), tags));
                }
            }
        }
        let w = W { root, load: &load };
        let mut out = Vec::new();
        for play in load(&root.join(play)).as_sequence().unwrap() {
            let ptags = tags_of(play);
            for k in ["pre_tasks", "tasks", "post_tasks"] {
                if let Some(ts) = play.get(k) {
                    w.list("", root, root, ts, &ptags, &mut out);
                }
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
                w.role(&n, "main", &tags, &mut out);
            }
        }
        out
    }

    /// The walk reads tags and meta dependencies as Ansible does: a string
    /// of tags split at its commas; a meta dependency's main.yml, whatever
    /// `tasks_from` its entry names; and a role's meta dependencies when one
    /// of its other task files is included.
    #[test]
    fn the_tag_walk_reads_tags_and_meta_dependencies_as_ansible_does() {
        let d = tempfile::tempdir().unwrap();
        let files: &[(&str, &str)] = &[
            ("play.yml", "- hosts: all\n  roles: [a]\n"),
            ("roles/a/meta/main.yml", "dependencies:\n  - role: b\n    tasks_from: other\n"),
            ("roles/a/tasks/main.yml", "- name: A comma\n  tags: \"zenoh-admit, probe\"\n  ansible.builtin.debug: {}\n- name: A include\n  ansible.builtin.include_role:\n    name: c\n    tasks_from: sub\n"),
            ("roles/b/tasks/main.yml", "- name: B main\n  tags: [zenoh-admit]\n  ansible.builtin.debug: {}\n"),
            ("roles/b/tasks/other.yml", "- name: B other\n  ansible.builtin.debug: {}\n"),
            ("roles/c/meta/main.yml", "dependencies: [d]\n"),
            ("roles/c/tasks/main.yml", "- name: C main\n  ansible.builtin.debug: {}\n"),
            ("roles/c/tasks/sub.yml", "- name: C sub\n  ansible.builtin.debug: {}\n"),
            ("roles/d/tasks/main.yml", "- name: D main\n  tags: [zenoh-admit]\n  ansible.builtin.debug: {}\n"),
        ];
        for (rel, text) in files {
            let f = d.path().join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        let got: Vec<(String, String, BTreeSet<String>)> = play_tasks_in(d.path(), "play.yml")
            .into_iter()
            .map(|(r, t, tags)| {
                (
                    r,
                    t.get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string(),
                    tags,
                )
            })
            .collect();
        let names: Vec<&str> = got.iter().map(|(_, n, _)| n.as_str()).collect();
        let tags = |n: &str| {
            got.iter()
                .find(|(_, x, _)| x == n)
                .map(|(_, _, t)| t.clone())
        };
        assert_eq!(
            tags("A comma"),
            Some(["probe".to_string(), "zenoh-admit".to_string()].into()),
            "{got:?}"
        );
        assert!(
            names.contains(&"B main") && !names.contains(&"B other"),
            "{names:?}"
        );
        assert!(
            names.contains(&"C sub") && names.contains(&"D main"),
            "{names:?}"
        );
    }

    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (rel, text) in files {
            let f = d.path().join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        d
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

    /// Admission runs the role's `zenoh-admit` subset only, and every task in
    /// it is one [`ADMIT_TASKS`] names with its class: the tasks the play runs
    /// (its own, its roles', their meta dependencies, blocks and imported or
    /// included files) that carry the tag, directly or inherited, are exactly
    /// that list; each class's tasks use the modules the class allows; no task
    /// is tagged `always` (it would run under any tag); no tagged task touches
    /// the CA bundle or a trust root; and no include or block is tagged.
    #[test]
    fn the_admit_tag_holds_exactly_the_listed_tasks_and_no_trust_root() {
        let tasks = play_tasks();
        assert!(
            tasks.iter().any(|(r, _, _)| r == "rollback-ledger"),
            "the walk reaches the role's meta dependency"
        );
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

    /// The role's compose file as its template renders it (rendered by
    /// Ansible from `templates/docker-compose.yml.j2` for the synthetic site
    /// zagros, in check mode).
    const RENDERED_COMPOSE: &str = include_str!("testdata/goat-zenoh-docker-compose.yml");

    /// The template's own rendered output passes, and gives its mounts.
    #[test]
    fn the_templates_compose_file_passes_and_gives_its_mounts() {
        let m = compose_mounts(RENDERED_COMPOSE).unwrap();
        assert!(m.contains(&(
            "/etc/zagros-zenoh/config.json5".to_string(),
            "/etc/zenoh/config.json5".to_string()
        )));
        assert!(m.contains(&(
            "/etc/zagros-zenoh/tls".to_string(),
            "/etc/zagros-zenoh/tls".to_string()
        )));
    }

    /// The shape the compose check allows is the template's: its top-level
    /// keys, its one service's keys, its command and its environment keys,
    /// read from the template itself.
    #[test]
    fn the_allowed_compose_shape_is_the_templates() {
        let tpl = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../ops/ansible/roles/goat-zenoh/templates/docker-compose.yml.j2"),
        )
        .unwrap();
        let key = |l: &str, indent: usize| -> Option<String> {
            let s = l.strip_prefix(&" ".repeat(indent))?;
            if s.starts_with([' ', '#', '-', '{']) {
                return None;
            }
            s.split_once(':').map(|(k, _)| k.to_string())
        };
        let top: Vec<String> = tpl.lines().filter_map(|l| key(l, 0)).collect();
        assert_eq!(top, COMPOSE_TOP_KEYS);
        let svc: BTreeSet<String> = tpl.lines().filter_map(|l| key(l, 4)).collect();
        assert_eq!(
            svc,
            COMPOSE_SERVICE_KEYS.iter().map(|s| s.to_string()).collect()
        );
        let section = |name: &str| -> Vec<&str> {
            let mut it = tpl
                .lines()
                .skip_while(|l| *l != format!("    {name}:"))
                .skip(1);
            let mut out = Vec::new();
            for l in it.by_ref() {
                if !l.starts_with("      ")
                    && !l.trim().is_empty()
                    && !l.trim_start().starts_with('#')
                {
                    break;
                }
                out.push(l);
            }
            out
        };
        let command: Vec<&str> = section("command")
            .into_iter()
            .filter_map(|l| l.trim().strip_prefix("- "))
            .collect();
        assert_eq!(command, COMPOSE_COMMAND);
        let env: Vec<String> = section("environment")
            .into_iter()
            .filter_map(|l| key(l, 6))
            .collect();
        assert_eq!(env, COMPOSE_ENVIRONMENT);
    }

    /// Anything outside the template's shape is refused: a key the template
    /// does not write (an entrypoint, configs, secrets, env_file,
    /// volumes_from, extends, include), another command, another
    /// environment key or a value with a quote or a line break, a `$`
    /// (Compose interpolates it), a YAML anchor, alias or merge key, a
    /// relative volume source, a volume not written source:target, two
    /// volumes with one target (Compose keeps the last), and another top
    /// level or a second service.
    #[test]
    fn a_compose_file_outside_the_templates_shape_is_refused() {
        let c = RENDERED_COMPOSE;
        let svc = "    container_name: zagros-zenoh-router\n";
        let vol = "      - \"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"\n";
        let cases: Vec<(String, &str)> = vec![
            // (a) a value the template interpolates unescaped, breaking out
            // of its quotes into an entrypoint.
            (
                c.replace(
                    "      RUST_LOG: \"info\"\n",
                    "      RUST_LOG: \"info\"\n    entrypoint: [\"/zenohd\", \"--cfg=transport/link/tls/root_ca_certificate:/tmp/other.pem\"]\n    x-rest:\n",
                ),
                "entrypoint",
            ),
            // (b) a duplicate target: Compose keeps the last.
            (
                c.replace(vol, &format!("{vol}      - \"/tmp/other.json5:/etc/zenoh/config.json5:ro\"\n")),
                "/etc/zenoh/config.json5",
            ),
            // (c) configs targeting the configuration.
            (
                c.replace(svc, &format!("{svc}    configs:\n      - source: other\n        target: /etc/zenoh/config.json5\n")),
                "configs",
            ),
            (format!("{c}configs:\n  other:\n    file: /tmp/other.json5\n"), "configs"),
            (c.replace("RUST_LOG: \"info\"", "RUST_LOG: \"${LOG}\""), "$"),
            (c.replace("    restart: unless-stopped\n", "    restart: &r unless-stopped\n"), "anchor"),
            (c.replace(svc, &format!("{svc}    <<: {{privileged: true}}\n")), "merge"),
            (c.replace("      - /etc/zenoh/config.json5\n", "      - /tmp/other.json5\n"), "command"),
            (c.replace("      RUST_LOG: \"info\"\n", "      RUST_LOG: \"info\"\n      EXTRA: \"x\"\n"), "EXTRA"),
            (c.replace("RUST_LOG: \"info\"", "RUST_LOG: \"in'fo\""), "RUST_LOG"),
            (c.replace("RUST_LOG: \"info\"", "RUST_LOG: \"info\\nx\""), "RUST_LOG"),
            (c.replace(vol, "      - \"store:/var/lib/zagros-zenoh/store\"\n"), "store"),
            (c.replace(vol, "      - \"/var/lib/zagros-zenoh/store\"\n"), "source:target"),
            (c.replace(svc, &format!("{svc}    env_file: [/tmp/e]\n")), "env_file"),
            (c.replace(svc, &format!("{svc}    volumes_from: [other]\n")), "volumes_from"),
            (c.replace(svc, &format!("{svc}    extends: {{service: other}}\n")), "extends"),
            (format!("{c}include:\n  - /tmp/other.yml\n"), "include"),
            (format!("{c}  second:\n    image: x\n"), "services"),
        ];
        for (text, what) in cases {
            let e = compose_mounts(&text).expect_err(what);
            assert!(e.contains(what), "{what}: {e}");
        }
    }

    /// The handler's wait polls until the router answers: Ansible prints a
    /// `FAILED - RETRYING:` line per miss before the result, which must be
    /// `ok: [<the core machine>]`.
    #[test]
    fn the_routers_wait_passes_after_any_number_of_retries() {
        let banner = "RUNNING HANDLER [goat-zenoh : Wait for zenoh router after restart] ****";
        let retry = |n: usize| -> String {
            (0..n)
                .map(|i| format!("FAILED - RETRYING: [xaa-core]: Wait for zenoh router after restart ({} retries left).\n", 60 - i))
                .collect()
        };
        for n in [0, 1, 25] {
            let out = format!("{banner}\n{}ok: [xaa-core]\n\nPLAY RECAP ****\n", retry(n));
            assert_eq!(wait_passed(&out, "xaa-core"), Ok(()), "{n}");
        }
        let fatal = format!(
            "{banner}\n{}fatal: [xaa-core]: FAILED! => {{}}\n",
            retry(60)
        );
        assert!(wait_passed(&fatal, "xaa-core")
            .unwrap_err()
            .contains("fatal"));
        assert!(wait_passed(&format!("{banner}\n{}", retry(3)), "xaa-core").is_err());
        assert!(wait_passed("PLAY RECAP ****\n", "xaa-core").is_err());
        let other = format!("{banner}\nok: [other-core]\n");
        assert!(wait_passed(&other, "xaa-core").is_err());
    }

    /// The restart's own run re-renders: a change reported by any task but
    /// the render, the leaf and the restart (the compose file) is named.
    #[test]
    fn a_change_in_the_restarts_own_run_is_named() {
        let ok = "TASK [goat-zenoh : Render zenoh docker-compose.yml] ****\nok: [xaa-core]\n\nTASK [goat-zenoh : Render zenoh config.json5 directly (slot-pool mode)] ****\nchanged: [xaa-core]\n\nRUNNING HANDLER [goat-zenoh : Restart zenoh router] ****\nchanged: [xaa-core]\n";
        assert_eq!(restart_changes(ok), Ok(()));
        let bad = ok.replacen("ok: [xaa-core]", "changed: [xaa-core]", 1);
        assert!(restart_changes(&bad)
            .unwrap_err()
            .contains("goat-zenoh : Render zenoh docker-compose.yml"));
    }

    /// Compose cleans a mount path (`/./`, `//`, a trailing `/`) and keeps
    /// the last mount for a target: a source or target not already in clean
    /// form is refused, so two spellings of one target cannot both pass.
    #[test]
    fn a_compose_mount_path_not_in_clean_form_is_refused() {
        let c = RENDERED_COMPOSE;
        let vol = "      - \"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"\n";
        let add = |v: &str| c.replace(vol, &format!("{vol}      - \"{v}\"\n"));
        let cases = [
            add("/tmp/other.json5:/etc/zenoh/./config.json5:ro"),
            add("/tmp/other.json5:/etc/zenoh//config.json5:ro"),
            add("/tmp/evtls:/etc/zagros-zenoh/tls/:ro"),
            add("/tmp/x:/etc/zenoh/../zenoh/config.json5:ro"),
            c.replace(
                "\"/etc/zagros-zenoh/config.json5:/etc/zenoh/config.json5:ro\"",
                "\"/etc/zagros-zenoh/./config.json5:/etc/zenoh/config.json5:ro\"",
            ),
            c.replace(
                "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:ro\"",
                "\"/etc/zagros-zenoh/tls/:/etc/zagros-zenoh/tls:ro\"",
            ),
        ];
        for text in cases {
            let e = compose_mounts(&text).expect_err(&text);
            assert!(e.contains("clean"), "{e}");
        }
    }

    /// A mount whose target lies inside another mount's target (a file over
    /// the TLS folder's CA bundle) replaces what the router reads there:
    /// refused.
    #[test]
    fn a_mount_inside_another_mounts_target_is_refused() {
        let vol = "      - \"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"\n";
        let text = RENDERED_COMPOSE.replace(
            vol,
            &format!("{vol}      - \"/tmp/evil.pem:/etc/zagros-zenoh/tls/ca-root-cert.pem:ro\"\n"),
        );
        let e = compose_mounts(&text).unwrap_err();
        assert!(
            e.contains("/etc/zagros-zenoh/tls/ca-root-cert.pem") && e.contains("inside"),
            "{e}"
        );
    }

    /// A `$` written as a YAML escape is a `$` once parsed, which Compose
    /// interpolates at the restart: refused in any value or key.
    #[test]
    fn a_dollar_written_as_a_yaml_escape_is_refused() {
        let c = RENDERED_COMPOSE;
        for text in [
            c.replace(
                "image: example/zenoh:x",
                "image: \"example/zenoh:\\x24{TAG:-x}\"",
            ),
            c.replace(
                "ZENOH_RUNTIME: \"(rx: (worker_threads: 8))\"",
                "ZENOH_RUNTIME: \"\\u0024{R:-x}\"",
            ),
            c.replace(
                "    restart: unless-stopped\n",
                "    restart: \"\\x24{R:-no}\"\n",
            ),
        ] {
            assert!(!text.contains('$'));
            let e = compose_mounts(&text).expect_err(&text);
            assert!(e.contains('$'), "{e}");
        }
    }

    /// A YAML tag is refused wherever it is: Compose decodes `!!binary` and
    /// then interpolates it, and acts on `!reset` and `!override`.
    #[test]
    fn a_yaml_tag_in_the_compose_file_is_refused() {
        let c = RENDERED_COMPOSE;
        let vol = "      - \"/var/lib/zagros-zenoh/store:/var/lib/zagros-zenoh/store\"\n";
        for text in [
            c.replace(
                "image: example/zenoh:x",
                "image: !!binary ZXhhbXBsZS96ZW5vaDoke1RBRzoteH0=",
            ),
            c.replace(
                "ZENOH_RUNTIME: \"(rx: (worker_threads: 8))\"",
                "ZENOH_RUNTIME: !!binary JHtSOi14fQ==",
            ),
            c.replace("    command:\n", "    command: !reset\n"),
            c.replace(vol, &format!("{vol}      - !reset \"/tmp/evil:/opt/q\"\n")),
            c.replace("    volumes:\n", "    volumes: !override\n"),
            c.replace("restart: unless-stopped", "restart: !foo unless-stopped"),
            c.replace(
                "restart: unless-stopped",
                "restart: !<tag:yaml.org,2002:str> unless-stopped",
            ),
        ] {
            let e = compose_mounts(&text).expect_err(&text);
            assert!(e.contains("YAML tag"), "{e}");
        }
    }

    /// A volume's mode is the template's (`ro`) or none: an SELinux
    /// relabel, another mode, or a fourth field is refused.
    #[test]
    fn a_volume_mode_the_template_does_not_write_is_refused() {
        let vol = "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:ro\"";
        for v in [
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:Z\"",
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:z\"",
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:rw,z\"",
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:rw\"",
            "\"/etc/zagros-zenoh/tls:/etc/zagros-zenoh/tls:ro:/etc/zenoh/config.json5\"",
        ] {
            let text = RENDERED_COMPOSE.replace(vol, v);
            assert_ne!(text, RENDERED_COMPOSE);
            let e = compose_mounts(&text).expect_err(v);
            assert!(
                e.contains("mode") || e.contains("source:target[:ro]"),
                "{v}: {e}"
            );
        }
    }

    /// A warning Ansible prints between the wait's banner and its result is
    /// not the result.
    #[test]
    fn a_warning_before_the_waits_result_is_skipped() {
        let out = "RUNNING HANDLER [goat-zenoh : Wait for zenoh router after restart] ****\nFAILED - RETRYING: [xaa-core]: Wait for zenoh router after restart (60 retries left).\n[WARNING]: something\nok: [xaa-core]\n";
        assert_eq!(wait_passed(out, "xaa-core"), Ok(()));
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

    /// `docker inspect` as the ansible command module prints it.
    #[test]
    fn a_containers_state_is_read_from_docker_inspect() {
        let out = "xaa-core | CHANGED | rc=0 >>\n[{\"Id\": \"c2\", \"State\": {\"Running\": true, \"StartedAt\": \"2026-12-04T00:00:02Z\"}}]\n";
        assert_eq!(
            docker_state(out).unwrap(),
            ("c2".to_string(), "2026-12-04T00:00:02Z".to_string(), true)
        );
        assert!(docker_state("xaa-core | FAILED | rc=1 >>\nError: No such object\n").is_err());
    }

    /// The two dry runs and the restart run the subset; the role's whole play
    /// (the back-out's) does not.
    #[test]
    fn admission_runs_the_tagged_subset_only() {
        let r = checkout(&[INV, GV]);
        let c = find(r.path(), "zagros_core").unwrap().unwrap();
        for cmd in [
            c.check_cmd_with_vars(r.path(), Path::new("/w/vars.json")),
            c.check_cmd_full_diff(r.path()),
            c.admit_restart_cmd(r.path()),
        ] {
            assert!(cmd.contains(" --tags 'zenoh-admit'"), "{cmd}");
        }
        assert!(!c.admit_restart_cmd(r.path()).contains("--check"));
        assert!(!c.play_cmd(r.path(), false).contains("--tags"));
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
}
