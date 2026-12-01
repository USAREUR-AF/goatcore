//! first-bite on its machine, read: `doctor --target <type> --site <site> --live`
//! for a type whose file lists `checks: [first-bite]` (gate J20;
//! docs/design/goatbuilder-build-targets.md section 3.2). One shell command over
//! Ansible, as root since first-bite's settings file is root's, reads and changes
//! nothing; the judging is here. A fact that could not be read is unknown, which
//! is not a pass.

use std::path::Path;

use crate::push;
use crate::Check;

/// The name a type file lists in `checks:`.
pub(crate) const KEY: &str = "first-bite";

/// What is read: one `GBFB <what> <value...>` line per fact. The settings file
/// and the release directory are first-bite-deploy.yml's.
const READ: &str = concat!(
    "e=/etc/first-bite/first-bite.env; ",
    "echo \"GBFB unit $(systemctl is-active first-bite 2>/dev/null || true) $(systemctl show -p NRestarts --value first-bite 2>/dev/null || true)\"; ",
    "i=$(sed -n 's/^FIRST_BITE_INTERFACE=//p' \"$e\" 2>/dev/null | tail -n 1); echo \"GBFB iface $i\"; ",
    "if [ -n \"$i\" ] && ip -o link show dev \"$i\" >/dev/null 2>&1; then echo 'GBFB link present'; else echo 'GBFB link absent'; fi; ",
    "d=$(sed -n 's/^BITE_DICT_PATH=//p' \"$e\" 2>/dev/null | tail -n 1); ",
    "if [ -n \"$d\" ] && [ -s \"$d\" ]; then echo \"GBFB dict present $d\"; else echo \"GBFB dict absent $d\"; fi; ",
    "c=$(readlink -e /opt/goat/releases/first-bite/current 2>/dev/null || true); ",
    "echo \"GBFB ref $(if [ -n \"$c\" ]; then cat \"$(dirname \"$c\")/.ref\" 2>/dev/null; fi)\""
);

/// The facts one machine printed, or why there are none.
fn read(repo: &Path, inv: &[String], node: &str) -> Result<String, String> {
    let mut args = inv.to_vec();
    args.extend([node.to_string(), "-b".into(), "-m".into(), "shell".into(), "-a".into(), READ.into()]);
    let out = push::ansible_cmd(repo, "ansible", &args).output().map_err(|e| format!("could not start ansible: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("ansible answered nothing").trim().to_string();
    if !first.contains("| CHANGED") && !first.contains("| SUCCESS") {
        return Err(first.chars().take(160).collect());
    }
    Ok(text)
}

/// What the machine is held to: the interface it declares (`first_bite_interface`)
/// and the release the pins name for its group, each when there is one.
#[derive(Debug, Default)]
pub(crate) struct Want {
    pub(crate) interface: Option<String>,
    pub(crate) pin: Option<String>,
}

/// What a machine's facts show: the lines that do not hold, and a summary of the
/// state when every one does. `Err` when a fact was not read.
pub(crate) fn judge(facts: &str, want: &Want) -> Result<(Vec<String>, String), String> {
    let line = |what: &str| {
        facts.lines().map(str::trim).find_map(|l| {
            let rest = l.strip_prefix("GBFB ")?;
            let rest = rest.strip_prefix(what)?;
            (rest.is_empty() || rest.starts_with(' ')).then(|| rest.trim().to_string())
        })
    };
    let mut off = Vec::new();
    let unit = line("unit").ok_or("the service's state was not read")?;
    let mut w = unit.split_whitespace();
    let active = w.next().unwrap_or("");
    let restarts = w.next().unwrap_or("");
    if active != "active" {
        off.push(format!("the first-bite service is {}", if active.is_empty() { "not found" } else { active }));
    }
    match restarts.parse::<u64>() {
        Ok(0) => {}
        Ok(n) => off.push(format!("systemd restarted first-bite {n} time{}", if n == 1 { "" } else { "s" })),
        Err(_) if active != "active" => {}
        Err(_) => return Err("the service's restart count was not read".into()),
    }
    let iface = line("iface").ok_or("the capture interface in /etc/first-bite/first-bite.env was not read")?;
    if iface.is_empty() {
        off.push("/etc/first-bite/first-bite.env names no capture interface (FIRST_BITE_INTERFACE)".into());
    } else {
        if let Some(w) = want.interface.as_deref().filter(|w| *w != iface) {
            off.push(format!("it captures on {iface}, and the machine declares first_bite_interface: {w}"));
        }
        match line("link").as_deref() {
            Some("present") => {}
            Some(_) => off.push(format!("the capture interface {iface} is not on the machine")),
            None => return Err("whether the capture interface exists was not read".into()),
        }
    }
    let dict = line("dict").ok_or("the dictionary in /etc/first-bite/first-bite.env was not read")?;
    let (dict_state, dict_path) = dict.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((dict.as_str(), ""));
    if dict_state != "present" {
        off.push(if dict_path.is_empty() {
            "/etc/first-bite/first-bite.env names no dictionary (BITE_DICT_PATH)".to_string()
        } else {
            format!("the dictionary {dict_path} is not on the machine, or is empty")
        });
    }
    let r = line("ref").ok_or("the current release was not read")?;
    if r.is_empty() {
        off.push("no first-bite release is current (/opt/goat/releases/first-bite/current)".into());
    } else if let Some(p) = want.pin.as_deref().filter(|p| *p != r) {
        off.push(format!("it runs {r}, and the pins name {p}"));
    }
    let summary = format!("decoding: the service is active and systemd has not restarted it; it captures on {iface}{}; its dictionary is {dict_path}; the current release is {r}{}",
        if want.interface.is_some() { ", as the machine declares" } else { "" },
        if want.pin.is_some() { ", the pinned one" } else { "" });
    Ok((off, summary))
}

/// The `--live` row of one machine.
pub(crate) fn row(repo: &Path, inv: &[String], node: &str, want: &Want) -> Check {
    let name = format!("first-bite {node}");
    let fix = Some("join-node <goatnet> --site <site> --node <node> --class first-bite --from 13 --to 13 runs its play again, which installs the pinned release and checks its settings; or put the settings file right by hand".to_string());
    match read(repo, inv, node).and_then(|f| judge(&f, want)) {
        Ok((off, summary)) if off.is_empty() => Check { name, ok: true, detail: summary, fix: None },
        Ok((off, _)) => Check { name, ok: false, detail: format!("not as declared: {}", off.join("; ")), fix },
        Err(why) => Check { name, ok: false, detail: format!("UNKNOWN — not read: {why}"), fix: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIN: &str = "USAREUR-AF/first-bite@v1.1.0@sha256:b8776f12584ae4bf283ca647b87c86d21b5e0835ff3ae153c4d8e7d89f4bc499";

    fn good() -> String {
        format!("vm-node-1 | CHANGED | rc=0 >>\nGBFB unit active 0\nGBFB iface tap0\nGBFB link present\nGBFB dict present /etc/first-bite/dictionary\nGBFB ref {PIN}\n")
    }

    fn want() -> Want {
        Want { interface: Some("tap0".into()), pin: Some(PIN.into()) }
    }

    #[test]
    fn a_machine_decoding_as_declared_passes() {
        let (off, summary) = judge(&good(), &want()).unwrap();
        assert_eq!(off, Vec::<String>::new());
        assert!(summary.contains("captures on tap0, as the machine declares") && summary.contains("the pinned one"), "{summary}");
    }

    #[test]
    fn each_part_wrong_on_its_own_is_named() {
        for (from, to, says) in [
            ("unit active 0", "unit failed 0", "the first-bite service is failed"),
            ("unit active 0", "unit active 3", "systemd restarted first-bite 3 times"),
            ("iface tap0", "iface eth9", "it captures on eth9, and the machine declares first_bite_interface: tap0"),
            ("iface tap0", "iface ", "names no capture interface"),
            ("link present", "link absent", "the capture interface tap0 is not on the machine"),
            ("dict present /etc/first-bite/dictionary", "dict absent /etc/first-bite/dictionary", "the dictionary /etc/first-bite/dictionary is not on the machine"),
            ("dict present /etc/first-bite/dictionary", "dict absent ", "names no dictionary"),
            ("v1.1.0@sha256:b8776f", "v1.2.0-rc.2@sha256:2259c1", "and the pins name"),
        ] {
            let (off, _) = judge(&good().replace(from, to), &want()).unwrap();
            assert!(off.len() == 1 && off[0].contains(says), "{from} -> {to}: {off:?}");
        }
        let (off, _) = judge(&good().replace(&format!("ref {PIN}"), "ref "), &want()).unwrap();
        assert!(off.len() == 1 && off[0].contains("no first-bite release is current"), "{off:?}");
    }

    #[test]
    fn with_nothing_declared_the_machine_is_held_only_to_what_it_runs() {
        let (off, summary) = judge(&good().replace("iface tap0", "iface eth1"), &Want::default()).unwrap();
        assert_eq!(off, Vec::<String>::new());
        assert!(!summary.contains("as the machine declares") && !summary.contains("pinned"), "{summary}");
    }

    #[test]
    fn a_fact_that_was_not_read_is_unknown_and_never_a_pass() {
        for gone in ["GBFB unit", "GBFB iface", "GBFB link", "GBFB dict", "GBFB ref"] {
            let facts: String = good().lines().filter(|l| !l.starts_with(gone)).map(|l| format!("{l}\n")).collect();
            assert!(judge(&facts, &want()).is_err(), "{gone}");
        }
        assert!(judge(&good().replace("unit active 0", "unit active "), &want()).is_err(), "restart count");
    }
}
