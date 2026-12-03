//! Whether each vendor bridge a vendor gateway's goatnet configures is installed and
//! running, read on the machine: `doctor --target vendor-gateway --site <site> --live`,
//! for the type file's `checks: [vendor-bridges]` (docs/design/goatbuilder-build-
//! targets.md section 3.2). It reads again what `ops/ansible/vendor-bridge-deploy.yml`
//! made: for each bridge the machine's `vendor_bridges` names, the version `current`
//! names, the release it came from, the three configuration files root's and read by
//! the service's group, and the service running as its own user. One shell command
//! over Ansible reads, and changes nothing; the bridges are the machine's own
//! inventory value, as the play reads it. A fact that could not be read is unknown,
//! which is not a pass.

use std::path::Path;

use crate::push;
use crate::Check;

/// The name a type file lists in `checks:`.
pub(crate) const KEY: &str = "vendor-bridges";

/// Where each bridge's install.sh puts its versions (vendor-bridges' INSTALL.md).
const OPT: &str = "/opt/vendor-bridges";
/// Where the release-file role puts each bridge's verified archive, as the play sets it.
const RELEASES: &str = "/opt/goat/releases";
/// Where the play writes the goatnet's configuration.
const ETC: &str = "/etc/vendor-bridges";
/// The service's user and group, which install.sh creates.
const USER: &str = "vendor-bridges";
/// The owner and mode the play writes each configuration file with.
const FILE_RULE: &str = "root:vendor-bridges 640";

const CONNECT_SECONDS: u64 = 20;
const READ_SECONDS: u64 = 120;

/// What is read: one `GBVG <what> <value...>` line per fact. Ansible fills the bridge
/// names from the machine's inventory before the shell runs; the shell neither
/// globs nor runs them.
fn read_cmd() -> String {
    format!(
        "set -f; B={{{{ (vendor_bridges | default({{}})) | list | join(' ') | quote }}}}; \
echo \"GBVG declared $B\"; \
for b in $B; do \
echo \"GBVG $b current $(readlink -e \"{OPT}/$b/current\" 2>/dev/null)\"; \
echo \"GBVG $b release $(readlink -e \"{RELEASES}/vendor-bridge-$b/current\" 2>/dev/null)\"; \
for f in \"$b.yml\" fabric.json5 \"$b.env\"; do echo \"GBVG $b file $f $(stat -c '%U:%G %a' \"{ETC}/$f\" 2>/dev/null || echo missing)\"; done; \
echo \"GBVG $b unit $(systemctl show \"vendor-bridges-$b.service\" --property=LoadState,ActiveState,SubState,NRestarts,User 2>/dev/null | tr '\\n' ' ')\"; \
done"
    )
}

/// The facts one machine printed, or why there are none.
fn read(repo: &Path, inv: &[String], node: &str) -> Result<String, String> {
    let mut args = inv.to_vec();
    // BatchMode: an unknown host key or a password prompt fails at once; -T bounds
    // the connection.
    args.extend(["-T".into(), CONNECT_SECONDS.to_string(), "--ssh-extra-args=-o BatchMode=yes".into()]);
    args.extend([node.to_string(), "-b".into(), "-m".into(), "shell".into(), "-a".into(), read_cmd()]);
    let mut c = push::ansible_cmd(repo, "ansible", &args);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    let child = c.spawn().map_err(|e| format!("could not start ansible: {e}"))?;
    let out = crate::small_computer::with_deadline(child, std::time::Duration::from_secs(READ_SECONDS)).map_err(|e| format!("{e} (ansible did not answer within {READ_SECONDS} s)"))?;
    let text = String::from_utf8_lossy(&out).to_string();
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("ansible answered nothing").trim().to_string();
    if !first.contains("| CHANGED") && !first.contains("| SUCCESS") {
        return Err(first.chars().take(160).collect());
    }
    Ok(text)
}

/// A bridge name as vendor-bridges names its bridges (the release component is
/// `vendor-bridge-<bridge>`): lower-case letters, digits and hyphens.
fn is_bridge_name(b: &str) -> bool {
    !b.is_empty() && !b.starts_with('-') && b.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// What one bridge on the machine is: its installed version and the service's
/// restarts, when it is as the play made it.
#[derive(Debug, PartialEq)]
pub(crate) struct Bridge {
    pub name: String,
    pub version: String,
    pub restarts: String,
}

/// What a machine's facts say: each bridge as installed, and what is off.
#[derive(Debug, PartialEq)]
pub(crate) struct Judged {
    pub bridges: Vec<Bridge>,
    pub off: Vec<String>,
}

/// Judge a machine's facts. `Err` when a fact was not read.
pub(crate) fn judge(facts: &str) -> Result<Judged, String> {
    let line = |what: &str| -> Option<String> {
        facts.lines().map(str::trim).find_map(|l| {
            let rest = l.strip_prefix("GBVG ")?;
            if rest == what {
                return Some(String::new());
            }
            rest.strip_prefix(&format!("{what} ")).map(|v| v.trim().to_string())
        })
    };
    let need = |what: &str| line(what).ok_or_else(|| format!("{what} was not read"));
    let declared = need("declared")?;
    let mut bridges = Vec::new();
    let mut off = Vec::new();
    if declared.is_empty() {
        off.push("the machine's vendor_bridges names no bridge, so none is configured (GB-469)".to_string());
    }
    for b in declared.split_whitespace() {
        if !is_bridge_name(b) {
            off.push(format!("vendor_bridges names {b:?}, which is not a bridge's name"));
            continue;
        }
        let current = need(&format!("{b} current"))?;
        let release = need(&format!("{b} release"))?;
        let unit = need(&format!("{b} unit"))?;
        let prop = |k: &str| unit.split_whitespace().find_map(|p| p.strip_prefix(&format!("{k}="))).unwrap_or("").to_string();
        if prop("LoadState").is_empty() || prop("ActiveState").is_empty() {
            return Err(format!("the state of vendor-bridges-{b}.service was not read"));
        }
        let before = off.len();
        if current.is_empty() {
            off.push(format!("no version of {b} is installed ({OPT}/{b}/current is absent): phase 13 installed none, or its last install failed"));
        }
        if release.is_empty() {
            off.push(format!("the release {b} is installed from is not in place ({RELEASES}/vendor-bridge-{b}/current is absent)"));
        }
        for f in [format!("{b}.yml"), "fabric.json5".to_string(), format!("{b}.env")] {
            let got = need(&format!("{b} file {f}"))?;
            if got != FILE_RULE {
                off.push(format!("{ETC}/{f} is {}, not {FILE_RULE}", if got.is_empty() { "unread" } else { &got }));
            }
        }
        let service = format!("vendor-bridges-{b}.service");
        if prop("LoadState") != "loaded" {
            off.push(format!("{service} is {}", prop("LoadState")));
        } else if prop("ActiveState") != "active" || prop("SubState") != "running" {
            off.push(format!("{service} is {}/{}, not active/running", prop("ActiveState"), prop("SubState")));
        } else if prop("User") != USER {
            let user = prop("User");
            off.push(format!("{service} runs as {}, not {USER}", if user.is_empty() { "root" } else { &user }));
        }
        if off.len() == before {
            bridges.push(Bridge { name: b.to_string(), version: current.rsplit('/').next().unwrap_or("").to_string(), restarts: prop("NRestarts") });
        }
    }
    Ok(Judged { bridges, off })
}

/// The `--live` row of one machine.
pub(crate) fn row(repo: &Path, inv: &[String], node: &str) -> Check {
    let name = format!("vendor-bridges {node}");
    let fix = Some("run join-node phase 13 for this machine again (it installs each pinned bridge and writes its configuration), or correct what the row names, then run this again".to_string());
    match read(repo, inv, node).and_then(|f| judge(&f)) {
        Ok(j) if j.off.is_empty() => {
            let each: Vec<String> = j.bridges.iter().map(|b| format!("{} {} (restarts since start: {})", b.name, b.version, b.restarts)).collect();
            Check {
                name,
                ok: true,
                detail: format!("installed and running: {}; each from its release in place, its configuration {FILE_RULE}, and its service running as {USER}", each.join(", ")),
                fix: None,
            }
        }
        Ok(j) => Check { name, ok: false, detail: format!("not as configured: {}", j.off.join("; ")), fix },
        Err(why) => Check { name, ok: false, detail: format!("UNKNOWN — not read: {why}"), fix: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "gateway-1 | CHANGED | rc=0 >>\n\
GBVG declared picogrid-ecn\n\
GBVG picogrid-ecn current /opt/vendor-bridges/picogrid-ecn/0.1.0\n\
GBVG picogrid-ecn release /opt/goat/releases/vendor-bridge-picogrid-ecn/0123abcd/vendor-bridges-picogrid-ecn_0.1.0_linux_amd64.tar.gz\n\
GBVG picogrid-ecn file picogrid-ecn.yml root:vendor-bridges 640\n\
GBVG picogrid-ecn file fabric.json5 root:vendor-bridges 640\n\
GBVG picogrid-ecn file picogrid-ecn.env root:vendor-bridges 640\n\
GBVG picogrid-ecn unit LoadState=loaded ActiveState=active SubState=running NRestarts=0 User=vendor-bridges \n";

    #[test]
    fn a_bridge_installed_and_running_as_configured_passes() {
        let j = judge(GOOD).unwrap();
        assert_eq!(j.off, Vec::<String>::new());
        assert_eq!(j.bridges, vec![Bridge { name: "picogrid-ecn".into(), version: "0.1.0".into(), restarts: "0".into() }]);
    }

    #[test]
    fn each_part_off_on_its_own_is_named() {
        for (from, to, says) in [
            ("current /opt/vendor-bridges/picogrid-ecn/0.1.0", "current", "no version of picogrid-ecn is installed"),
            ("release /opt/goat/releases/vendor-bridge-picogrid-ecn/0123abcd/vendor-bridges-picogrid-ecn_0.1.0_linux_amd64.tar.gz", "release", "the release picogrid-ecn is installed from is not in place"),
            ("file picogrid-ecn.yml root:vendor-bridges 640", "file picogrid-ecn.yml root:root 644", "/etc/vendor-bridges/picogrid-ecn.yml is root:root 644, not root:vendor-bridges 640"),
            ("file fabric.json5 root:vendor-bridges 640", "file fabric.json5 missing", "/etc/vendor-bridges/fabric.json5 is missing"),
            ("file picogrid-ecn.env root:vendor-bridges 640", "file picogrid-ecn.env root:vendor-bridges 644", "picogrid-ecn.env is root:vendor-bridges 644"),
            ("ActiveState=active SubState=running", "ActiveState=inactive SubState=dead", "vendor-bridges-picogrid-ecn.service is inactive/dead, not active/running"),
            ("ActiveState=active SubState=running", "ActiveState=activating SubState=auto-restart", "is activating/auto-restart"),
            ("LoadState=loaded ActiveState=active", "LoadState=not-found ActiveState=inactive", "vendor-bridges-picogrid-ecn.service is not-found"),
            ("User=vendor-bridges", "User=", "runs as root, not vendor-bridges"),
        ] {
            assert!(GOOD.contains(from), "{from}");
            let j = judge(&GOOD.replace(from, to)).unwrap();
            assert!(j.off.len() == 1 && j.off[0].contains(says), "{from} -> {to}: {:?}", j.off);
            assert!(j.bridges.is_empty(), "{from}");
        }
    }

    #[test]
    fn no_bridge_configured_fails_with_the_code_that_names_it() {
        let j = judge("gateway-1 | CHANGED | rc=0 >>\nGBVG declared\n").unwrap();
        assert!(j.off.len() == 1 && j.off[0].contains("names no bridge") && j.off[0].contains("GB-469"), "{:?}", j.off);
    }

    #[test]
    fn every_configured_bridge_is_judged() {
        let second = GOOD.lines().filter(|l| l.starts_with("GBVG picogrid-ecn ")).map(|l| l.replace("picogrid-ecn", "other-bridge").replace("ActiveState=active SubState=running", "ActiveState=failed SubState=failed")).collect::<Vec<_>>().join("\n");
        let facts = format!("{}\n{second}\n", GOOD.replace("declared picogrid-ecn", "declared picogrid-ecn other-bridge"));
        let j = judge(&facts).unwrap();
        assert_eq!(j.bridges.len(), 1);
        assert!(j.off.len() == 1 && j.off[0].contains("vendor-bridges-other-bridge.service is failed/failed"), "{:?}", j.off);
    }

    #[test]
    fn a_name_that_is_not_a_bridge_is_refused_and_not_read() {
        for bad in ["Pico", "-x", "a/b", "a.b"] {
            let j = judge(&format!("x | CHANGED | rc=0 >>\nGBVG declared {bad}\n")).unwrap();
            assert!(j.off.len() == 1 && j.off[0].contains("not a bridge's name"), "{bad}: {:?}", j.off);
        }
    }

    #[test]
    fn a_fact_that_was_not_read_is_unknown_and_never_a_pass() {
        for gone in [
            "GBVG declared",
            "GBVG picogrid-ecn current",
            "GBVG picogrid-ecn release",
            "GBVG picogrid-ecn file picogrid-ecn.yml",
            "GBVG picogrid-ecn file fabric.json5",
            "GBVG picogrid-ecn file picogrid-ecn.env",
            "GBVG picogrid-ecn unit",
        ] {
            let facts: String = GOOD.lines().filter(|l| !l.starts_with(gone)).map(|l| format!("{l}\n")).collect();
            assert!(judge(&facts).is_err(), "{gone}");
        }
        assert!(judge(&GOOD.replace("LoadState=loaded ActiveState=active SubState=running NRestarts=0 User=vendor-bridges ", "")).is_err());
    }

    #[test]
    fn the_read_takes_the_bridges_from_the_inventory_and_changes_nothing() {
        let cmd = read_cmd();
        // The names reach the shell quoted, never as shell text, and are not globbed.
        assert!(cmd.starts_with("set -f; B={{ (vendor_bridges | default({})) | list | join(' ') | quote }}; "), "{cmd}");
        assert_eq!(cmd.matches("{{").count(), 1, "nothing else is templated");
        for verb in ["rm ", "sed -i", "systemctl restart", "systemctl start", "systemctl stop", "tee ", " > /", "chmod", "chown"] {
            assert!(!cmd.contains(verb), "{verb}");
        }
    }
}
