//! The join-node plan: every phase, in order, for one machine.

use super::*;

/// The account a node is reached as by the steps that reach it over SSH
/// directly (phases 1, 2, 3 and 14), as Ansible reaches it in the plays: its
/// `ansible_user` in host_vars, else on its line in the inventories the run
/// reads it from (a later file wins), else in its group's group_vars, else
/// under `[<group>:vars]`. None when none of them declares one.
pub(crate) fn node_declared_login(
    repo: &Path,
    target: &targets::TargetType,
    site: &str,
    node: &str,
) -> Option<String> {
    let var = |m: std::result::Result<serde_yaml::Mapping, String>| {
        m.ok().and_then(|m| {
            m.get("ansible_user")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(String::from)
        })
    };
    let group = target.group(site);
    let ansible = repo.join("ops/ansible");
    let inventories: Vec<std::path::PathBuf> =
        std::iter::once("inventory/mgmt-hosts.ini".to_string())
            .chain(target.inventory(site))
            .map(|i| ansible.join(i))
            .collect();
    var(crate::ansible_yaml::vars_by_file(repo, "host_vars", node)
        .map(|f| f.into_iter().flat_map(|(_, m)| m).collect()))
    .or_else(|| {
        inventories
            .iter()
            .rev()
            .find_map(|f| targets::ini_host_var(f, &group, node, "ansible_user"))
    })
    .or_else(|| var(crate::ansible_yaml::group_vars(repo, &group)))
    .or_else(|| {
        inventories
            .iter()
            .rev()
            .find_map(|f| targets::ini_group_var(f, &group, "ansible_user"))
    })
}

/// [`node_declared_login`], else the checkout's `deploy.ssh_user`.
pub(crate) fn node_login(
    repo: &Path,
    target: &targets::TargetType,
    site: &str,
    node: &str,
) -> Option<String> {
    node_declared_login(repo, target, site, node).or_else(|| crate::settings::ssh_user(repo))
}

pub(super) fn plan(repo: &Path, o: &Options) -> Result<Vec<Phase>> {
    let targets = targets::load(repo)?;
    let target = targets.require(o.class)?;
    let converged = targets.converged(target)?;
    let r = repo.display().to_string();
    let site = o.site;
    let site_us = site.replace('-', "_");
    let upper = site_us.to_uppercase();
    // The site's core group carries the site-level facts (founder or joiner,
    // the founder it joins); the node's own group is its class's group, and the
    // gates and plays of phases 3-12 run against that one. A class whose node
    // sits in another group would otherwise match no host (`-e target=` ∩ `-l`
    // is empty) and the play would pass having done nothing.
    let site_group = format!("{site_us}_hosts");
    let group = target.group(site);
    // The config preflight judges a site from its core group; an obs node's
    // facts are checked through `--obs <group>` (the mgmt-stack rows do not
    // apply to an obs host), and a rescue node's site is its core group's.
    // A phone node's site is judged with its class's declarations under its
    // own (`--class phone`, gate row H5). The type's file says which.
    let phone = on_phone(o.class);
    let usb = o.via == "usb";
    let node = o.node;
    let aws = crate::settings::aws_profile(repo);
    let declared_user = node_login(repo, target, site, o.node);
    let user = declared_user
        .clone()
        .unwrap_or_else(|| "<deploy.ssh_user>".to_string());
    // The declared SSH user as one shell word; the placeholder a plan prints
    // when none is declared stays as it reads.
    let user_w = declared_user
        .as_deref()
        .map(sh_word)
        .unwrap_or_else(|| user.clone());
    let pre = format!("OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/with-aws {} -- ../scripts/ansible-preflight.sh", sh_word(&aws));
    // Every play from phase 5 on names the node by the type's group, which
    // the type's own inventory may be the one to declare.
    let typed = converged.inventory_arg(repo, site);
    let inv = inventories(o.via, &typed);
    // A machine nothing may reach over the mesh (ADR 1131) is reached after
    // enrolment at the address its site declares in the type's inventory.
    let reach_declared = target.reach == targets::Reach::Declared;
    let declared_at = if reach_declared {
        Some(declared_reach(repo, target, o))
    } else {
        None
    };
    let inv_after = if reach_declared {
        declared_inventories(o.via, &typed)
    } else {
        inv.clone()
    };
    // A type reached at its declared address is reached there from phase 1 too
    // when --address is left out.
    let declared_ok = match &declared_at {
        Some(Ok(a)) => Some(a.as_str()),
        _ => None,
    };
    let addr = o.address.or(declared_ok).unwrap_or(NO_ADDRESS);
    // `--via usb`: until the node has a mesh address (phases 1 to 11) ssh uses
    // the configuration the run wrote, and the plays the inventory line that
    // names it, loaded after the goatnet's inventories. From phase 12 the
    // node is reached at its mesh address, as every other node.
    let base = usb_base(repo, site, node);
    let node_ssh = if usb {
        format!(
            "ssh -F {} {user_w}@{node}",
            sh_quote(&format!("{base}.ssh"))
        )
    } else {
        format!("ssh {user_w}@{addr}")
    };
    // The clock check (phase 3) connects as the other steps before phase 12 do.
    let clock_to = if usb {
        format!(
            "-F {} {} {user_w}@{node}",
            sh_quote(&format!("{base}.ssh")),
            sh_word(node)
        )
    } else {
        format!("{} {user_w}@{addr}", sh_word(node))
    };
    let inv_before = if usb {
        format!("{inv} -i {}", sh_quote(&format!("{base}.ini")))
    } else {
        inv.to_string()
    };
    let pass_var = o
        .pass_var
        .map(String::from)
        .unwrap_or_else(|| format!("{upper}_NODE_PASS"));
    let gv = repo
        .join("ops/ansible/group_vars")
        .join(&site_group)
        .join("vars.yml");
    let joiner = declares_joiner(&gv);
    let founder_site = gv_first(&gv, "join_founder_site");
    let founder_group = if founder_site.is_empty() {
        String::new()
    } else {
        format!("{}_hosts", founder_site.replace('-', "_"))
    };
    // A joining site's SPIRE trust domain is its own (ADR 1164 D1), refused
    // before any phase when it would equal the founder's (GB-464).
    if joiner && !founder_group.is_empty() && target.converges_as() == "core" {
        refuse_shared_spire_trust_domain(repo, site, &site_group, &founder_site, &founder_group)?;
    }
    if joiner && !founder_group.is_empty() {
        refuse_off_the_goatnet(repo, site, &site_group, &founder_group)?;
    }
    let values = Values::new(target, site, &founder_site);
    let preflight_target = target.preflight(&values);
    let converge = target.converges_as();
    let p = |n: u32, kind: &'static str, label: &str, cmd: String| Phase {
        n,
        kind,
        label: label.to_string(),
        cmd,
        writes: Vec::new(),
    };

    // A joiner enrols into the goatnet it joins: the founder's control plane.
    let enrol_at = if joiner && !founder_site.is_empty() {
        founder_site.as_str()
    } else {
        site
    };
    // The enrolment apex the preflight checks: the goatnet's, declared in the
    // site's core group (a joiner's names the goatnet it joins).
    let enrol_dns = {
        let d = gv_first(&gv, "site_enrollment_dns");
        if d.is_empty() {
            format!("<site_enrollment_dns of {site_group}>")
        } else {
            d
        }
    };
    // Phase 10 mints the setup key where the NetBird database is: a joiner
    // site has none yet, so the key is minted on the founder's first host.
    let mint_group = if joiner && !founder_group.is_empty() {
        founder_group.clone()
    } else {
        site_group.clone()
    };
    let mesh_ips = format!(
        "{}/join-node-{site}-{node}-mesh-ips.json",
        crate::settings::state_dir_abs(repo)
    );
    // The node's mesh address, into the checkout: the one edit a person made
    // between phases 10 and 12. A node of another class sets its mesh
    // inventory line and the mesh_ip_a/b its own group's vars.yml declares
    // (phase 12 refuses a TBD_ left there); the core pair's addresses are the
    // core node's.
    let record = {
        let group_arg = if converge == "core" {
            String::new()
        } else {
            format!(" --group {group}")
        };
        let mut writes = vec![
            format!("ops/ansible/group_vars/{group}/vars.yml"),
            "ops/ansible/inventory/mgmt-hosts-mesh.ini".to_string(),
        ];
        if converge == "core" {
            writes.push(format!("ops/enrollment/manifests/{site}-certs.yaml"));
        }
        let what = if converge == "core" {
            "group_vars, mesh inventory".to_string()
        } else {
            format!(
                "mesh inventory, and mesh_ip_a/b where group_vars/{group}/vars.yml declares them"
            )
        };
        // From phase 12 the node is reached at its mesh address (phase 14 reads
        // it from the mesh inventory), and phase 12 holds its mesh row owed
        // whichever way this machine reaches it: a node with no line there
        // gains one.
        Phase { n: 10, kind: "T", label: format!("record the node's mesh address in the checkout ({what}) for phase 12; the router certificate is left as it is"), cmd: format!("python3 '{r}/ops/scripts/standup-mesh-record.py' {site} --ips {}{group_arg} --add-missing --no-mint", sh_quote(&mesh_ips)), writes }
    };
    // Phase 1 checks the node answers before anything is done on it, and goes
    // on (gate row H1: one run from phase 1 to 15). It stops only when the node
    // does not answer, with the step for a person (GB-314). It cannot prove a
    // login: before phase 2 seeds this machine's key, a password-only node
    // refuses every batch login (ops/scripts/join-node-reach.sh).
    let reach = if usb {
        p(1, "GATE", "the phone answers over USB (`adb get-state`: device) — attached, USB debugging allowed from this machine, unlocked; ANDROID_SERIAL picks one of several", format!("'{r}/ops/scripts/join-node-reach.sh' usb"))
    } else {
        p(1, "GATE", "the node answers over SSH at --address (its SSH server is reached; the login is proven by phase 2, which seeds the key) — on the site LAN, not a USB bridge address", format!("'{r}/ops/scripts/join-node-reach.sh' ssh {user_w}@{addr} {node} '{r}/ops/ansible/inventory/mgmt-hosts.ini'", node = o.node))
    };
    // Phase 2 gives the plays key auth and NOPASSWD sudo. For a phone it
    // prepares the VM, which creates the deploy user with both, and refuses
    // unless the integrity checks pass (gate row H4).
    let prepare = format!(
        "'{r}/ops/scripts/phone-node-provision.sh' --node {node} --user {user_w} --base {}",
        sh_quote(&base)
    );
    let key = if phone {
        vec![
            p(2, "T", "prepare the phone's Linux VM: Debian's kernel with the boot settings, Docker Engine, the deploy user with key auth and NOPASSWD sudo — a VM already prepared goes straight to the checks", format!("{prepare} --prepare")),
            p(2, "GATE", "the VM's integrity checks: Debian's kernel booted, namespaces, the same bytes on every read, a write read back, installed packages verified, no I/O error in the kernel log, WireGuard, a container run — nothing is built on a VM that fails one (GB-300)", format!("{prepare} --check")),
        ]
    } else {
        vec![p(2, "T", "seed the SSH key (key auth + NOPASSWD sudo; password from the env var, never the command line) — skipped when key auth and NOPASSWD sudo already work", format!("if ssh -o BatchMode=yes -o ConnectTimeout=10 {user_w}@{addr} sudo -n true; then echo {}; else '{r}/ops/scripts/with-secrets' '{r}/ops/scripts/seed-ssh-key.sh' {user_w}@{addr} {pass_var}; fi", sh_quote(&format!(">> {user}@{addr}: key auth and NOPASSWD sudo already work — seed skipped"))))]
    };
    // Phase 0 reads, before anything changes, what a run would otherwise
    // stop on partway: the secrets its Spock and front-door plays look up
    // (every peer's replicator password too), the core pair's declarations,
    // the router leaf's mesh addresses, room and dead replication state on
    // every existing Spock site, and this machine's free disk. Read-only
    // (SELECTs over the run's own transport); GB-501 to GB-507.
    // A node of any class joining a joiner site has its setup key minted on
    // the founder's first host in phase 10, so a run that reaches phase 10
    // pings that host here, over the same transport, and stops before phase 1
    // when it does not answer (GB-518).
    let founder_mints = joiner && !founder_group.is_empty() && o.to >= 10;
    let (ready_label, mint_arg) = if founder_mints {
        (format!(", and the first host of {mint_group}, where phase 10 mints the node's setup key, answers (GB-518)"), format!(" --mint-group {}", sh_word(&mint_group)))
    } else {
        (String::new(), String::new())
    };
    let ready = p(0, "GATE", &format!("the goatnet is ready to take this node: the secrets the run looks up (every peer's replicator password too), the core pair's declarations, the router leaf, room and no dead replication state on every existing Spock site, free disk here{ready_label} — read-only, nothing changes (GB-501 to GB-507)"), format!(
        "cd '{r}/ops/ansible' && OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES python3 '{r}/ops/scripts/join-readiness.py' {} --node {} --converge {} --state-dir {}{mint_arg} --play {}",
        sh_word(site),
        sh_word(node),
        sh_word(converge),
        sh_quote(&crate::settings::state_dir_abs(repo)),
        sh_quote(&format!("../scripts/with-aws {} -- ../scripts/ansible-preflight.sh {inv} ", sh_word(&aws))),
    ));
    let mut ev = vec![ready];
    // A joining core reads every Spock peer its site replicates with in
    // phase 13 (the forward-origins check); a peer that does not answer is
    // left unread there and named as owed. Said here first, before anything
    // changes: a warning only (spock-peers-answer.yml never fails).
    if joiner && converge == "core" {
        ev.push(p(0, "GATE", "[joiner] the Spock peers this site replicates with answer over SSH (a warning only: each that does not is named; phase 13 goes on without reading it)", format!("cd '{r}/ops/ansible' && {pre} {inv} spock-peers-answer.yml -e target={site_group}")));
    }
    ev.push(reach);
    ev.extend(key);
    ev.extend([
        // Phases 3 and 7 run before enrolment: the mesh-address placeholder
        // phase 12 fills is a warning there (--before-enrolment), not a failure.
        p(3, "GATE", "repo work first: group, inventory, pins, exclusions — the config preflight passes (the mesh-address placeholder is allowed until phase 12)", format!("python3 '{r}/ops/scripts/standup-config-preflight.py' {preflight_target} --before-enrolment")),
        // Before phase 4 changes anything on the node: its clock, read-only
        // (ADR 1232). GB-297 refuses an unsynchronized node or one over budget.
        p(3, "GATE", "the node's clock, read-only, before anything on it changes: synchronized to an outside reference and within the offset budget (JOIN_NODE_CLOCK_BUDGET_MS, default 250 ms of the router's 500 ms limit)", format!("python3 '{r}/ops/scripts/join-node-clock-check.py' {clock_to}")),
    ]);
    // Gate rows I3 and C1: the node's disk encryption (#1823). A node that
    // declares LUKS entries is encrypted in phase 5, before the baseline
    // installs Docker, so Docker's data-root lands on the mounted encrypted LV.
    // A node of a family every model of which encrypts with LUKS, declaring no
    // entry and no exclusion, is refused at the run's first phase, before the
    // node changes (GB-481, below).
    let luks = node_luks(repo, &targets, target, site, node)?;
    // A joining site's core node (and a phone, which converges as one): its
    // secrets, before phase 4 changes the node. The values every site shares
    // are taken from the founder, the site's own are minted, and each shared
    // value is compared with the founder's; nothing is overwritten
    // (docs/design/join-node-site-secrets.md).
    if converge == "core" && joiner && !founder_site.is_empty() {
        let (label, cmd) = joiner_site_secrets_step(&r, site, &founder_site);
        ev.push(p(3, "T", &label, cmd));
    }
    // The node's key carries the groups the founder's own peer holds: the
    // site's INFRA group, the management hosts' tier. A core node takes them,
    // and so does a phone node, which runs the full core joiner set and
    // converges as core (docs/design/phone-node.md, "Its NetBird groups").
    // No other class may: a break-glass node reaches only INFRA and NETWORK on
    // 22, and INFRA on udp 5353 (ADR 1114), and a network-jump host is kept out of INFRA (ADR 1131).
    // An obs node joins INFRA only through its own type file's declaration
    // (ADR 1275), never with the founder peer's other groups. Until a class
    // declares its own groups, its enrolment is refused (GB-430), and so is
    // its run, at its first phase, before the node changes. A phone peer runs
    // no management service, so it is not given the founder peer's groups
    // either (docs/design/phone-peer-profile.md, "Its NetBird group").
    let groups_from_founder = matches!(o.class, "core" | "phone");
    // A type that declares its own groups (`mesh_groups:`) is enrolled with
    // exactly those, named under the taxonomy prefix of the account it enrols
    // into: break-glass's BREAKGLASS tier (ADR 1114), and obs's INFRA, which
    // only the obs type may declare (ADR 1275). A core or phone
    // type takes the founder peer's groups, so a declaration there is refused
    // rather than left unread.
    let (prefix, prefix_problem) = match taxonomy_prefix(repo, enrol_at) {
        Ok(p) => (p, None),
        Err(e) => (enrol_at.to_uppercase(), Some(e)),
    };
    let declared_groups: Vec<String> = target
        .mesh_groups
        .iter()
        .map(|g| format!("{prefix}-{g}"))
        .collect();
    let mut problems = declared_groups_problems(
        repo,
        enrol_at,
        o.class,
        target.overlay,
        groups_from_founder,
        &target.mesh_groups,
    );
    if let Some(e) =
        prefix_problem.filter(|e| !target.mesh_groups.is_empty() && !problems.contains(e))
    {
        problems.push(e);
    }
    let refused = !problems.is_empty() || (!groups_from_founder && declared_groups.is_empty());
    let refusal = if !problems.is_empty() {
        format!(
            "GB-431: --class {} declares the NetBird groups {}, and {}. Nothing was changed.",
            o.class,
            target.mesh_groups.join(", "),
            problems.join("; ")
        )
    } else {
        format!("GB-430: join-node enrols a --class {} node only once its class declares the NetBird groups its node joins (mesh_groups: in its type file); today only a core node and a phone node take the groups of the founder's own peer (the site's INFRA group), and that is not this class's to take. Nothing was changed.", o.class)
    };
    // A core or phone joiner replicates with the founder's management host over
    // the mesh, so the founder's applied ACL must let INFRA reach INFRA (ADR 1131:
    // a management host is INFRA; ADR 1114). A goatlite's first ACL has no such
    // rule, because it has one management host. Refused before the node enrols
    // (GB-442); a checkout that declares no matrix for the founder has nothing to judge.
    // A type whose declared groups are refused (GB-431) is refused for that
    // first: its reach is judged once its groups are usable.
    let reach = if joiner && groups_from_founder && problems.is_empty() {
        founder_infra_reach_missing(repo, &founder_site)
    } else {
        None
    };
    let enrol = if let Some(why) = &reach {
        p(
            10,
            "GATE",
            "enrol the node: refused, the founder's ACL does not let INFRA reach INFRA (GB-442)",
            format!("echo {} >&2; exit 1", sh_quote(why)),
        )
    } else if groups_from_founder && problems.is_empty() {
        p(10, "A", &format!("enrol the node: a single-use, one-hour setup key minted on the first host of {mint_group} (where the NetBird database is), with the groups that host's peer holds, handed to netbird up through a 0600 file on the node and removed; the key never reaches this machine"), format!("cd '{r}/ops/ansible' && {pre} {inv_before} mesh-enroll-host.yml -e target={group} -l {node} -e mesh_enroll_mint_group={} -e mesh_enroll_groups_from_peer=true -e mesh_ips_out={}", sh_word(&mint_group), sh_quote(&mesh_ips)))
    } else if !declared_groups.is_empty()
        && problems.is_empty()
        && target
            .mesh_groups
            .iter()
            .all(|g| PLACED_GROUPS.contains(&g.as_str()))
    {
        let names = serde_json::to_string(
            &serde_json::json!({ "mesh_enroll_placed_group_names": declared_groups }),
        )
        .unwrap_or_default();
        p(10, "A", &format!("enrol the node: a single-use, one-hour setup key minted on the first host of {mint_group} (where the NetBird database is), with no group, handed to netbird up through a 0600 file on the node and removed; the key never reaches this machine. Then wait until the membership declaration places it in {} and no other group (ADR 1219), or refuse (GB-456)", declared_groups.join(", ")), format!("cd '{r}/ops/ansible' && {pre} {inv_before} mesh-enroll-host.yml -e target={group} -l {node} -e mesh_enroll_mint_group={} -e {} -e mesh_ips_out={}", sh_word(&mint_group), sh_quote(&names), sh_quote(&mesh_ips)))
    } else if !declared_groups.is_empty() && problems.is_empty() {
        let names = serde_json::to_string(
            &serde_json::json!({ "mesh_enroll_group_names": declared_groups }),
        )
        .unwrap_or_default();
        p(10, "A", &format!("enrol the node: a single-use, one-hour setup key minted on the first host of {mint_group} (where the NetBird database is), with the groups its type declares ({}), handed to netbird up through a 0600 file on the node and removed; the key never reaches this machine", declared_groups.join(", ")), format!("cd '{r}/ops/ansible' && {pre} {inv_before} mesh-enroll-host.yml -e target={group} -l {node} -e mesh_enroll_mint_group={} -e {} -e mesh_ips_out={}", sh_word(&mint_group), sh_quote(&names), sh_quote(&mesh_ips)))
    } else {
        p(
            10,
            "GATE",
            &format!(
                "enrol the node: refused for --class {} ({})",
                o.class,
                &refusal[..6]
            ),
            format!("echo {} >&2; exit 1", sh_quote(&refusal)),
        )
    };
    // GB-481: at the run's first phase, so a run resumed after phase 3 is refused
    // too, before phase 5's baseline puts Docker on unencrypted storage. A run
    // that ends before phase 5 never reaches the encryption, and is not refused.
    let refused_luks = match &luks {
        NodeLuks::Missing(family) => Some(format!(
            "GB-481: {node} is {family}, every model of which encrypts its disk with LUKS, and {node} declares no LUKS entry: none of luks_installer_partitions, luks_encrypted_lvs or luks_volumes_mgmt_host resolves for it, and its site declares no exclusion (luks_volumes_mgmt_host: []). Declare its entries in host_vars/{node}.yml: the installer's partition under luks_installer_partitions and the docker-data LV under luks_encrypted_lvs, each entry's fields as ops/ansible/roles/luks-unlock/defaults/main.yml documents them; or declare the exclusion. Nothing on the node was changed"
        )),
        NodeLuks::NotAList { key, at, value } => Some(format!(
            "GB-481: {at} sets {key} to '{value}' for {node}, which is not a list and not a template, so the plan cannot tell whether {node} declares a LUKS entry. Declare {key} as a YAML list in host_vars/{node}.yml (each entry's fields as ops/ansible/roles/luks-unlock/defaults/main.yml documents them), or as a template the play resolves. Nothing on the node was changed"
        )),
        _ => None,
    };
    if let Some(why) = refused_luks {
        if o.from <= 5 && o.to >= 5 {
            let at = ev.iter().position(|ph| ph.n >= 1).unwrap_or(ev.len());
            ev.insert(at, p(o.from.max(1), "GATE", "the node's disk encryption is declared: a node of a family that encrypts with LUKS declares its entries, or its site the exclusion — refused before the node changes (GB-481)", format!("echo {} >&2; exit 1", sh_quote(&why))));
        }
    }
    // GB-460: a class with its own group resolves the site facts its enrolment
    // reads; GB-624: a core machine's site declares its NetBird client.
    if !refused {
        if let Some(why) = class_site_facts(repo, target, o)? {
            let at = ev.iter().position(|ph| ph.n >= 1).unwrap_or(ev.len());
            let label = if o.class == "core" {
                "--class core: the site declares the NetBird client its machines install (netbird_version): refused before the node changes (GB-624)".to_string()
            } else {
                format!("--class {} resolves the site facts its enrolment reads (netbird_version; its site, for the goatnet's root): refused before the node changes (GB-460)", o.class)
            };
            ev.insert(
                at,
                p(
                    o.from.max(1),
                    "GATE",
                    &label,
                    format!("echo {} >&2; exit 1", sh_quote(&why)),
                ),
            );
        }
    }
    // GB-589: a machine whose phase 13 runs the agent-only SPIRE node resolves its trust domain.
    if let Some(why) = spire_trust_domain_facts(repo, target, o)? {
        let at = ev.iter().position(|ph| ph.n >= 1).unwrap_or(ev.len());
        ev.insert(at, p(o.from.max(1), "GATE", &format!("--class {} resolves the SPIRE trust domain its phase 13 mints the join token for (spire_trust_domain, or site_id and site_dns_zone): refused before the node changes (GB-589)", o.class), format!("echo {} >&2; exit 1", sh_quote(&why))));
    }
    if let Some(Err(why)) = &declared_at {
        // At the run's first phase (after GB-430's, which is put before it), so a resume (--from 11) is refused before the node changes too.
        if o.from <= 14 && o.to >= 11 {
            let at = ev.iter().position(|ph| ph.n >= 1).unwrap_or(ev.len());
            ev.insert(at, p(o.from.max(1), "GATE", &format!("--class {} is reached after enrolment at the address its site declares, and that address is not usable: refused before the node changes (GB-432)", o.class), format!("echo {} >&2; exit 1", sh_quote(why))));
        }
    }
    // GB-606: before enrolment a `--via mesh` run reaches the node at its LAN
    // address only while the mesh inventory gives it no placeholder line.
    if o.via == "mesh" && o.from <= 10 && o.to >= 5 {
        if let Some(why) = mesh_placeholder(repo, node) {
            let at = ev.iter().position(|ph| ph.n >= 1).unwrap_or(ev.len());
            ev.insert(at, p(o.from.max(1), "GATE", "the mesh inventory gives the node no placeholder line that would shadow its LAN address before enrolment: refused before the node changes (GB-606)", format!("echo {} >&2; exit 1", sh_quote(&why))));
        }
    }
    if let Some(why) = &reach {
        if o.from <= 10 && o.to >= 10 {
            let at = ev.iter().position(|ph| ph.n >= 1).unwrap_or(ev.len());
            ev.insert(at, p(o.from.max(1), "GATE", "the founder's ACL lets INFRA reach INFRA, which this joiner's replication needs: refused before the node changes (GB-442)", format!("echo {} >&2; exit 1", sh_quote(why))));
        }
    }
    // A joiner of a LAN founder resolves the founder's enrolment name from the
    // founder's zone: phase 9's preflight and phase 10's enrolment reach it
    // before the machine uses that zone's name server.
    let names_founder = (joiner && !founder_group.is_empty()).then(|| founder_enrol_address(repo, &founder_site, &founder_group, &enrol_dns)).flatten().map(|addr| {
        let marker = format!("# join-node: the enrolment name of {founder_site}");
        let line = format!("{addr} {enrol_dns}  {marker}");
        p(9, "T", &format!("the node resolves {enrol_dns}, {founder_site}'s enrolment name, at {addr} (its zone, ops/dns/{founder_site}/): written into the node's /etc/hosts, replacing an earlier line of join-node's"), format!(
            "{node_ssh} {}",
            sh_quote(&format!(
                "set -e; t=$(mktemp); grep -vF {m} /etc/hosts > \"$t\" || true; printf '%s\\n' {l} >> \"$t\"; sudo cp \"$t\" /etc/hosts; rm -f \"$t\"; getent hosts {d} | grep -qw {a}",
                m = sh_quote(&marker), l = sh_quote(&line), d = sh_quote(&enrol_dns), a = sh_quote(&addr)
            ))
        ))
    });
    if refused && o.from <= 10 && o.to >= 10 {
        // At the run's first phase, so a resume (--from 4) is refused before the node changes too.
        let at = ev.iter().position(|ph| ph.n >= 1).unwrap_or(ev.len());
        ev.insert(at, p(o.from.max(1), "GATE", &format!("--class {}: its enrolment's NetBird groups are not declared, or not usable at this site: refused before the node changes ({})", o.class, &refusal[..6]), format!("echo {} >&2; exit 1", sh_quote(&refusal))));
    }
    ev.extend([
        p(4, "T", "quiet apt on the node (the baseline stalls on the dpkg lock otherwise; unmasked in phase 14)", format!("{node_ssh} 'sudo systemctl mask --now apt-daily.timer apt-daily-upgrade.timer'")),
        p(5, "A", "host baseline, narrowed to the node — run detached if the session may drop: it apt-upgrades and reboot-waves", format!("cd '{r}/ops/ansible' && {pre} {inv_before} mgmt-host-baseline.yml -e target={group} -e site_id={site} -l {node}")),
        p(6, "A", "WireGuard kernel modules, first pass — its wt0 check fails before enrolment (wt0 absent); expected, phase 11 re-runs it. Any other failure stops the run", format!("cd '{r}/ops/ansible' && log=$(mktemp) && if {pre} {inv_before} wireguard-kmod.yml -e target={group} -l {node} 2>&1 | tee \"$log\"; then rm -f \"$log\"; elif {WT0_ABSENT_ONLY} \"$log\" && grep -q 'wt0.*does not exist' \"$log\"; then rm -f \"$log\"; echo '>> wireguard-kmod: the wt0 check failed before enrolment (wt0 absent) — expected; phase 11 re-runs it for changed=0'; else echo \"!! wireguard-kmod failed on something other than the pre-enrolment wt0 check — output kept in $log\"; exit 1; fi")),
        p(7, "GATE", "the CA this site trusts is its own, not the shared dev root (silence puts a production node on the dev CA)", format!("python3 '{r}/ops/scripts/standup-config-preflight.py' {preflight_target} --before-enrolment && ! grep -rqE 'ca_id:[[:space:]]*\"?[a-z]+-goat-ca-' '{r}/ops/ansible/group_vars/{group}/' || {{ echo 'group_vars/{group} names the unnamed default CA (<mode>-goat-ca-<date>); a site node trusts its goatnet CA'; exit 1; }}")),
        p(8, "GATE", "the site declares where its nodes enrol (mesh_enrollment_url): phase 10 mints the setup key and enrols the node, and refuses before any key exists without it", format!("grep -rqsE '^mesh_enrollment_url:[[:space:]]*\\\"?https://' '{r}/ops/ansible/group_vars/{group}/' '{r}/ops/ansible/group_vars/{site_group}/' || {{ echo {}; exit 1; }}", sh_quote(&format!("set mesh_enrollment_url in group_vars/{site_group}/vars.yml: https://<the enrolment name of {enrol_at}>:443 (it resolves to the relays) or :8443 (it resolves to the host itself)")))),
        p(9, "GATE", "enrollment preflight on the node (clock skew, a stale wt0, an unreachable apex — each turns enrolment into a hang); no setup key is sent: phase 10 mints it where it is used", format!("{{ printf 'export NETBIRD_MANAGEMENT_URL=%q\\n' {}; {ca}cat '{r}/ops/preflight-enrollment.sh'; }} | {node_ssh} 'bash -s -- --key-at-enrolment'", sh_quote(&format!("https://{enrol_dns}")), ca = preflight_ca(repo, &gv, if founder_site.is_empty() { site } else { &founder_site }))),
        enrol,
        p(10, "GATE", "the node is on the kernel ACL plane, not only \"Connected\": netbird's interface is the kernel's, and `table ip netbird` is loaded", format!("{node_ssh} 'sudo netbird status | grep -q \"Interface type: Kernel\" && sudo nft list tables | grep -qx \"table ip netbird\"'")),
        record,
        p(11, "A", "WireGuard kernel modules again — changed=0 proves the kmod took, now that wt0 exists", format!("cd '{r}/ops/ansible' && {pre} {inv_before} wireguard-kmod.yml -e target={group} -l {node}")),
    ]);
    if let Some(ph) = names_founder {
        let at = ev
            .iter()
            .position(|e| e.cmd.contains("preflight-enrollment.sh"))
            .expect("phase 9 runs the preflight");
        ev.insert(at, ph);
    }
    let luks_row = match &luks {
        NodeLuks::Entries => p(5, "A", "the node's disk encryption, narrowed to the node, before the baseline installs Docker: the installer partition's unlock bound, the docker-data LV carved and mounted (mgmt-host-luks.yml)", format!("cd '{r}/ops/ansible' && {pre} {inv_before} mgmt-host-luks.yml -e target={group} -e site_id={site} -l {node}")),
        NodeLuks::Excluded(at) => p(5, "SKIP", "the node's disk encryption", format!("echo {}", sh_quote(&format!(">> {node} declares no LUKS entry: luks_volumes_mgmt_host: [] in {at} is the declared exclusion")))),
        NodeLuks::None | NodeLuks::Missing(_) | NodeLuks::NotAList { .. } => p(5, "SKIP", "the node's disk encryption", format!("echo {}", sh_quote(&format!(">> {node} declares no LUKS entry (luks_installer_partitions, luks_encrypted_lvs, luks_volumes_mgmt_host)")))),
    };
    let at = ev
        .iter()
        .position(|e| e.cmd.contains(" mgmt-host-baseline.yml "))
        .expect("phase 5 runs the baseline");
    // Before the LUKS role installs its packages, apt reaches the site cache:
    // the baseline's own site-cache-client role, as a play of its own, so a
    // site that reaches apt only through its cache does not fail there. A node
    // with no LUKS step leaves this to the baseline, as before.
    if matches!(luks, NodeLuks::Entries) {
        // LUKS runs again right after the baseline: the baseline reboots a node
        // whose upgrade asks for it, which locks a volume that does not unlock
        // at boot (passphrase or FIDO2, `noauto` in crypttab), and only the LUKS
        // play reopens and mounts it. On a volume still open it changes nothing.
        let again = p(5, "A", "the node's disk encryption again, after the baseline: reopens and mounts what the baseline's reboot locked (mgmt-host-luks.yml)", luks_row.cmd.clone());
        ev.insert(at + 1, again);
        ev.insert(at, p(5, "A", "apt points at the site cache before any package is installed (site-cache-client.yml: the baseline's own role; nothing changes where the site declares no cache)", format!("cd '{r}/ops/ansible' && {pre} {inv_before} site-cache-client.yml -e target={group} -l {node}")));
        ev.insert(at + 1, luks_row);
    } else {
        ev.insert(at, luks_row);
    }
    // --bundle: the bundle's package mirror is the node's first apt source from
    // before phase 5's first package (the site cache, LUKS, the baseline) until
    // the plan's last step removes it (docs/design/site-bundle.md section 5).
    if let Some(b) = o.bundle {
        let first = ev.iter().position(|e| e.n == 5).expect("phase 5");
        ev.insert(first, p(5, "A", "the site bundle's package mirror, the node's first apt source for the run (standup-bundle-sources.yml; an offline run reads only it)", format!("cd '{r}/ops/ansible' && {pre} {inv_before} standup-bundle-sources.yml -e target={group} -e standup_bundle={} -l {node}", sh_word(&b.display().to_string()))));
    }
    if reach_declared {
        ev.last_mut().expect("phase 11").cmd = format!("cd '{r}/ops/ansible' && {pre} {inv_after} wireguard-kmod.yml -e target={group} -l {node}");
        let typed_file = target.inventory(site).unwrap_or_default();
        let missing = sh_quote(&format!("GB-432: {typed_file} declares no address for {node} under [{group}], or declares the one the mesh inventory records for it"));
        // Over the mesh, the declared address is held apart from the one phase 10
        // recorded; through an env door, the mesh inventory is not this run's.
        let mesh_cmp = if o.via == "door" {
            " && [ -n \"$d\" ]".to_string()
        } else {
            format!(" && m=$(python3 ../scripts/inventory-hosts.py {group} --inventory inventory/mgmt-hosts-mesh.ini --ssh-target --user {user_w} --host {node}) && [ -n \"$d\" ] && [ \"$d\" != \"$m\" ]")
        };
        ev.push(p(12, "GATE", "preflight passes with no TBD_, and the node is still declared at its LAN or out-of-band address in the type's inventory, not at the mesh address phase 10 recorded (nothing may reach it over the mesh, ADR 1131)", format!("python3 '{r}/ops/scripts/standup-config-preflight.py' {preflight_target} && ! grep -rnE {TBD_VALUE} '{r}/ops/ansible/group_vars/{group}/' >&2 && cd '{r}/ops/ansible' && {{ d=$(python3 ../scripts/inventory-hosts.py {group} --inventory {typed_file} --ssh-target --user {user_w} --host {node}){mesh_cmp} || {{ echo {missing} >&2; exit 1; }}; }}")));
    } else {
        ev.push(p(12, "GATE", "mesh_ip + the mesh inventory filled in one change (mesh IPs are not stable across re-enrolment) — preflight passes with no TBD_", format!("python3 '{r}/ops/scripts/standup-config-preflight.py' {preflight_target} && ! grep -rnE {TBD_VALUE} '{r}/ops/ansible/group_vars/{group}/' >&2 && ! grep -n 'TBD_' '{r}/ops/ansible/inventory/mgmt-hosts-mesh.ini' | grep -qw {node}")));
    }
    // What the type converges as: its file's phases, in order.
    let cx = Converge {
        repo,
        r: &r,
        o,
        gv: &gv,
        site_group: &site_group,
        group: &group,
        upper: &upper,
        founder_site: &founder_site,
        founder_group: &founder_group,
        pre: &pre,
        inv: &inv_after,
    };
    let v13 = Values::new(converged, site, &founder_site).sourced(repo, converged);
    // The kids a Billie node's sensors name (a type that declares sensors): a
    // kid's entry runs only where one names it.
    let sensors = if converged
        .declares
        .iter()
        .any(|d| d == crate::sensors::DECLARES)
    {
        crate::sensors::declared(repo, node)?.0
    } else {
        Vec::new()
    };
    let mut unpinned_kids: Vec<String> = Vec::new();
    // A joining site's second core, its streaming standby, runs the type's
    // standby entries alone: the joiner entries build the site's primary.
    let standby =
        joiner && converge == "core" && standby_primary(repo, &site_group, node).is_some();
    for e in converged.phases.iter().filter(|e| {
        if standby {
            e.applies_to_standby()
        } else {
            e.applies(joiner)
        }
    }) {
        if let Some(k) = &e.sensor_kid {
            if !sensors.iter().any(|s| &s.kid == k) {
                let why = format!("no sensor of {node} names the kid {k} (billie_sensors in its host_vars): it is not installed, and no relay of it runs");
                ev.push(p(
                    13,
                    "SKIP",
                    &e.tagged(&converged.name, &v13),
                    format!("echo {}", sh_quote(&format!(">> {why}"))),
                ));
                continue;
            }
            if let (Some(c), crate::release_deploy::Pinned::No(why)) = (
                &e.component,
                crate::release_deploy::pinned(
                    repo,
                    e.component.as_deref().unwrap_or_default(),
                    o.env,
                    &group,
                )?,
            ) {
                unpinned_kids.push(format!("{k} (the release component {c}: {why})"));
                continue;
            }
        }
        if let Some(name) = &e.builtin {
            cx.builtin(name, &mut ev)?;
        } else if let Some(reason) = &e.skip {
            let label = e.tagged(&converged.name, &v13);
            let skip = |why: String| {
                p(
                    13,
                    "SKIP",
                    &label,
                    format!("echo {}", sh_quote(&format!(">> {why}"))),
                )
            };
            let Some(c) = &e.component else {
                ev.push(skip(v13.render(reason)));
                continue;
            };
            match crate::release_deploy::pinned(repo, c, o.env, &group)? {
                crate::release_deploy::Pinned::No(why) => {
                    ev.push(skip(format!("{}: {why}", v13.render(reason))))
                }
                crate::release_deploy::Pinned::Yes {
                    pin,
                    play,
                    target_flag,
                } => {
                    let gb = format!("\"${{GOATBUILDER_BIN:-goatbuilder}}\" -C {}", sh_quote(&r));
                    let fetch = format!("{gb} release-file vars {c} --pin {}", sh_quote(&pin));
                    // Before phase 4 changes the node, every check deploy makes
                    // before a host, by deploy itself: a dry run runs the fresh
                    // source, ladder, digest (GB-382), signed intent (GB-383),
                    // release (GB-381) and secrets checks, opens no door, and
                    // exits 1 on any refusal. What deploy would refuse leaves the
                    // node as it was; there is no install path with fewer checks.
                    let at = ev.iter().position(|x| x.n > 3).unwrap_or(ev.len());
                    ev.insert(at, p(3, "GATE", &format!("{c}'s release {pin} passes every check deploy makes before a host (fresh source, ladder, digest, signed intent, release, secrets), before anything on the node changes"), format!("{gb} deploy --env {} --component {c} --group {group} --dry-run", o.env)));
                    let play = play
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    ev.push(p(13, "A", &format!("{label}: {c} {pin}, the verified file of the node's architecture"), format!("vars=$({fetch}) && cd '{r}/ops/ansible' && {pre} {inv_after} {play} {target_flag}{group} -e @\"$vars\" -l {node}")));
                }
            }
        } else {
            // A play phase 5 of this run already ran on this node, with the
            // same values (the obs baseline leg repeats the site cache client,
            // the disk encryption and the baseline), is not run again: nothing
            // between phase 5 and here reboots the node or changes its values.
            // A run that starts after phase 5 runs every play, as before.
            let label = e.tagged(&converged.name, &v13);
            let in_phase5 = |pl: &targets::Play| {
                o.from <= 5 && !pl.is_from_source() && {
                    let tail = format!(" {} {} -l {node}", pl.play, v13.render(&pl.args));
                    ev.iter()
                        .any(|x| x.n == 5 && x.kind == "A" && x.cmd.ends_with(&tail))
                }
            };
            let (done, rest): (Vec<&targets::Play>, Vec<&targets::Play>) =
                e.plays.iter().partition(|pl| in_phase5(pl));
            let mut seen: Vec<&str> = Vec::new();
            for pl in &done {
                if !seen.contains(&pl.play.as_str()) {
                    seen.push(&pl.play);
                }
            }
            if done.is_empty() {
                ev.push(p(
                    13,
                    "A",
                    &label,
                    v13.command(&e.plays, &r, &pre, &inv_after, &format!(" -l {node}")),
                ));
            } else if rest.is_empty() {
                ev.push(p(
                    13,
                    "SKIP",
                    &label,
                    format!(
                        "echo {}",
                        sh_quote(&format!(
                            ">> phase 5 of this run already ran {} on {node}",
                            seen.join(", ")
                        ))
                    ),
                ));
            } else {
                let rest: Vec<targets::Play> = rest.into_iter().cloned().collect();
                ev.push(p(
                    13,
                    "A",
                    &format!(
                        "{label} — without {}, which phase 5 of this run already ran on the node",
                        seen.join(", ")
                    ),
                    v13.command(&rest, &r, &pre, &inv_after, &format!(" -l {node}")),
                ));
            }
        }
    }
    defer_front_door_console_dns(&mut ev, node);
    // A declared sensor whose kid has no pin is refused, never skipped: the node
    // would run none of the relays its declaration asks for.
    if !unpinned_kids.is_empty() && o.from <= 13 && o.to >= 13 {
        let why = format!("GB-471: {node} declares sensors whose kid has no release pin for {group}: {}. A declared sensor's kid is installed from a pinned, signed release, and none is here. Nothing was changed.", unpinned_kids.join("; "));
        let at = ev.iter().position(|ph| ph.n >= 1).unwrap_or(ev.len());
        ev.insert(at, p(o.from.max(1), "GATE", "a declared sensor's kid has no release pin: refused before the node changes (GB-471)", format!("echo {} >&2; exit 1", sh_quote(&why))));
        ev.push(p(
            13,
            "GATE",
            "a declared sensor's kid has no release pin (GB-471)",
            format!("echo {} >&2; exit 1", sh_quote(&why)),
        ));
    }
    // A core at the founder's site with no standby declared is refused at the
    // run's first phase too, so a run (or a resume) stops before the node changes.
    if o.from <= 13
        && o.to >= 13
        && ev
            .iter()
            .any(|ph| ph.n == 13 && (ph.cmd.contains("GB-440: ") || ph.cmd.contains("GB-645: ")))
    {
        let at = ev.iter().position(|ph| ph.n >= 1).unwrap_or(ev.len());
        ev.insert(at, p(o.from.max(1), "GATE", &format!("a core joined to {site} is its streaming standby, which the site does not declare: refused before the node changes ({})", if joiner { "GB-645" } else { "GB-440" }), format!("echo {} >&2; exit 1", sh_quote(&standby_refusal(site, &site_group, node, joiner)))));
    }
    // The services its type lists, through deploy itself, on this machine alone.
    for c in &target.services {
        let label = format!("[{}] service {c}", target.name);
        match crate::services::on(repo, &target.name, c, o.env, &group)? {
            crate::services::Service::Absent => ev.push(p(
                13,
                "SKIP",
                &label,
                format!(
                    "echo {}",
                    sh_quote(&format!(
                        ">> ops/pins/fleet-pins.yaml declares {c} absent on {group}"
                    ))
                ),
            )),
            crate::services::Service::Pinned(pin) => {
                let (cmd, unacked) = crate::services::deploy_command(
                    repo,
                    &r,
                    "join-node",
                    c,
                    &crate::services::Onto {
                        goatnet: o.env,
                        group: &group,
                        node: Some(node),
                    },
                    o.ack,
                );
                let note = if unacked.is_some() {
                    " (its rollout needs --ack: a run refuses before phase 1 without it)"
                } else {
                    ""
                };
                ev.push(p(
                    13,
                    "A",
                    &format!(
                        "{label}: {pin}, deployed to the node and read back from its ledger{note}"
                    ),
                    cmd,
                ));
            }
        }
    }
    // Unmasking alone leaves the timers stopped until the next boot, so the node
    // took no automatic updates until then: they are enabled and started too.
    let unmask = "'sudo systemctl unmask apt-daily.timer apt-daily-upgrade.timer && sudo systemctl enable --now apt-daily.timer apt-daily-upgrade.timer'";
    if let Some(Ok(at)) = &declared_at {
        // Nothing may reach the node over the mesh (ADR 1131): it is finished
        // at the address its site declares, the one --address names too.
        ev.push(p(14, "T", "unmask and start the apt timers now that the node is finished (at its declared LAN or out-of-band address, never over the mesh)", format!("ssh {user_w}@{} {unmask}", sh_word(at))));
    } else if o.via == "door" {
        // Through the env door, this machine is not on the goatnet's mesh, so
        // the node's mesh address is not one it can reach directly.
        ev.push(p(
            14,
            "T",
            "unmask and start the apt timers now that the node is finished",
            format!("ssh {user_w}@{addr} {unmask}"),
        ));
    } else {
        // From phase 12 the node is reached at its mesh address, as the plays
        // of phase 13 reach it: the one phase 10 recorded in the mesh
        // inventory. The LAN address (--address) is for phases 1 to 11.
        let missing = sh_quote(&format!("inventory/mgmt-hosts-mesh.ini gives {node} no mesh address under [{group}]; phase 10 records it"));
        ev.push(p(14, "T", "unmask and start the apt timers now that the node is finished (over the mesh: the node's address is the one phase 10 recorded)", format!("cd '{r}/ops/ansible' && t=$(python3 ../scripts/inventory-hosts.py {group} --inventory inventory/mgmt-hosts-mesh.ini --ssh-target --user {user_w} --host {node}) && [ -n \"$t\" ] || {{ echo {missing}; exit 1; }}; ssh \"$t\" {unmask}")));
    }
    // Phase 15's goat rows run on the site's first management machine when the
    // site declares assay_probe_enabled: the probe identity and the goat CLI go
    // there first, as standup's phase 12 installs them for a site it stands up.
    ev.push(p(14, "T", "the acceptance probe identity on the site's first management machine, where phase 15's goat rows run (only where the site declares assay_probe_enabled)", crate::standup::assay_probe_identity_cmd(&r, site, &site_group)));
    // Standup's acceptance line: the site's end-state model first, so a row
    // whose services the site declares absent reads N/A, not FAIL (ADR 1206).
    ev.push(p(15, "GATE", "done means proven: every applicable acceptance row PASS, never UNKNOWN (a joiner adds the replicating-both-ways evidence)", crate::assay::phase13(repo, site, &crate::settings::state_dir_abs(repo)).phase_line()));
    // --bundle: the site bundle's images loaded on the node first in phase 13,
    // through the stand-up's pre-pull play, so its plays pull only what the
    // bundle lacked (docs/design/site-bundle.md, build order step 5).
    if let Some(b) = o.bundle {
        let at = ev.iter().position(|x| x.n == 13).unwrap_or(ev.len());
        ev.insert(at, p(13, "A", "the site bundle's images loaded on the node, then every pinned image it lacks pulled", format!("cd '{r}/ops/ansible' && {pre} {inv_after} standup-image-pull.yml -e target={group} -e standup_bundle={} -l {node}", sh_word(&b.display().to_string()))));
    }
    if o.bundle.is_some() {
        let gate = ev.iter().rposition(|e| e.n == 15).unwrap_or(ev.len());
        ev.insert(gate, p(14, "A", "the site bundle's package source removed from the node (its own apt sources, as before the run)", format!("cd '{r}/ops/ansible' && {pre} {inv_after} standup-bundle-sources.yml -e target={group} -e standup_bundle_state=absent -l {node}")));
    }
    Ok(ev)
}

/// The plan of a joining site's first core machine, printed as `join-node
/// --dry-run` prints its phases (`=== Phase <n> [<kind>] <label> ===`, then the
/// command): what the input scan behind `doctor --site` reads at a joining
/// site, whose machines are join-node's (standup refuses it, GB-611). `node` is
/// the first host of the site's core group in the inventory, and the
/// environment the one goatbuilder.yaml declares the site in. A refusal
/// join-node would make for that machine is returned as the error.
pub(crate) fn first_core_plan_text(repo: &Path, site: &str, node: &str) -> Result<String> {
    let cfg = config::load(&repo.join("ops/goatbuilder/goatbuilder.yaml"))?;
    let Some(env) = cfg
        .environments
        .iter()
        .find(|e| e.sites.iter().any(|s| s.name == site))
    else {
        return Err(goat_errors::coded("GB-247", format!("site '{site}' is not declared for any environment in ops/goatbuilder/goatbuilder.yaml, so join-node has no plan for it")).into());
    };
    let o = Options {
        ack: "",
        env: &env.name,
        site,
        node,
        class: "core",
        address: None,
        pass_var: None,
        via: "mesh",
        from: 0,
        to: 99,
        dry_run: true,
        parallel: false,
        graph: crate::standup::GraphView::Main,
        bundle: None,
    };
    Ok(plan(repo, &o)?
        .into_iter()
        .map(|p| {
            format!(
                "=== Phase {} [{}] {} ===\n    {}\n",
                p.n, p.kind, p.label, p.cmd
            )
        })
        .collect())
}

/// Every command the plan runs, in order: the door when `--via door`, then
/// each phase that is not a manual step (whose text is for a person). What
/// `goatbuilder inputs join-node` must give a source for.
#[cfg(test)]
pub(crate) fn plan_commands(repo: &Path, o: &Options) -> Result<Vec<String>> {
    let mut v: Vec<String> = Vec::new();
    if o.via == "door" {
        v.push(door_open_cmd(repo, o.env));
    }
    if o.via == "usb" {
        v.push(usb_setup_cmd(repo, o));
    }
    v.extend(
        plan(repo, o)?
            .into_iter()
            .filter(|p| p.kind != "MANUAL")
            .map(|p| p.cmd),
    );
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;
    use std::process::Command;

    /// A project that declares no SSH user plans with a placeholder and cannot run.
    #[test]
    fn the_ssh_user_comes_from_the_checkout() {
        if !crate::config::checkout_declares_a_deployment() {
            return; // a public clone of goatcore ships no deployment
        }
        let plan_text = |o: &Options, r: &Path| {
            plan(r, o)
                .unwrap()
                .iter()
                .map(|p| p.cmd.clone())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let o = Options {
            address: Some("192.0.2.9"),
            ..opts("alpha", "core", "alpha")
        };
        assert!(plan_text(&o, &repo()).contains(&format!(
            "{}@192.0.2.9",
            crate::settings::ssh_user(&repo()).unwrap()
        )));
        let t = tempfile::tempdir().unwrap();
        let text = plan_text(&o, t.path());
        assert!(text.contains("<deploy.ssh_user>@192.0.2.9"), "{text}");
    }

    /// Phases 3 and 7 run before the node enrols, so they pass the config
    /// preflight `--before-enrolment` (the mesh-address placeholder is a
    /// warning); phase 12, after enrolment, runs it without, so the
    /// placeholder fails there.
    #[test]
    fn only_the_gates_before_enrolment_allow_the_mesh_placeholder() {
        let t = joiner_checkout();
        for class in ["core", "obs"] {
            let ph = plan(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
            let gate = |n: u32| ph.iter().find(|p| p.n == n).unwrap().cmd.clone();
            for n in [3, 7] {
                assert!(
                    gate(n).contains("standup-config-preflight.py' ")
                        && gate(n).contains(" --before-enrolment"),
                    "{class} phase {n}: {}",
                    gate(n)
                );
            }
            assert!(
                gate(12).contains("standup-config-preflight.py' ")
                    && !gate(12).contains("--before-enrolment"),
                "{class} phase 12: {}",
                gate(12)
            );
        }
    }

    /// Phase 9's preflight verifies the management against the goatnet's root
    /// where the site serves the goatnet's own certificates: the root reaches
    /// the preflight alone, as an exported PEM; an ACME site, or a checkout
    /// with no root, sends none.
    #[test]
    fn phase_9_gives_the_preflight_the_goatnets_root_on_a_lan_site() {
        let t = joiner_checkout();
        let p9 = |t: &tempfile::TempDir| {
            plan(t.path(), &opts("zagros-b", "core", "zagros"))
                .unwrap()
                .into_iter()
                .find(|p| p.n == 9 && p.cmd.contains("preflight-enrollment.sh"))
                .unwrap()
                .cmd
        };
        assert!(
            !p9(&t).contains("NETBIRD_MANAGEMENT_CA_PEM"),
            "no root in the checkout: none sent"
        );
        let ca = t.path().join("ops/enrollment/ca/zagros");
        std::fs::create_dir_all(&ca).unwrap();
        std::fs::write(ca.join("root-cert.pem"), "-----BEGIN CERTIFICATE-----\n").unwrap();
        let cmd = p9(&t);
        assert!(
            cmd.contains("printf 'export NETBIRD_MANAGEMENT_CA_PEM=%q\\n' \"$(cat '")
                && cmd.contains("/ops/enrollment/ca/zagros/root-cert.pem')\"; cat '"),
            "{cmd}"
        );
        let vars = t
            .path()
            .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml");
        let text = std::fs::read_to_string(&vars).unwrap();
        std::fs::write(&vars, format!("{text}dashboard_cert_delivery_mode: acme\n")).unwrap();
        assert!(
            !p9(&t).contains("NETBIRD_MANAGEMENT_CA_PEM"),
            "an ACME site sends none"
        );
    }

    /// A joiner of a LAN founder enrols at the founder's name (netbird.<zone>),
    /// which the founder's LAN zone answers and the joiner's machine does not
    /// yet ask: phase 9's preflight found the name unreachable (000). Phase 9
    /// writes it into the node's hosts file from the founder's zone file, before
    /// the preflight. A founder with no LAN zone in the checkout gets no step.
    #[test]
    fn phase_9_writes_a_lan_founders_enrolment_name_before_the_preflight() {
        let t = joiner_checkout();
        let ph =
            |t: &tempfile::TempDir| plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let hosts_step = |phases: &[Phase]| {
            phases
                .iter()
                .position(|p| p.n == 9 && p.cmd.contains("/etc/hosts"))
        };
        assert_eq!(
            hosts_step(&ph(&t)),
            None,
            "no LAN zone of the founder: no step"
        );
        std::fs::write(
            t.path()
                .join("ops/ansible/group_vars/zagros_hosts/vars.yml"),
            "lan_dns_zone: example.net\n",
        )
        .unwrap();
        let dns = t.path().join("ops/dns/zagros");
        std::fs::create_dir_all(&dns).unwrap();
        std::fs::write(dns.join("example.net.hosts"), "# the zone\n192.0.2.10    mgmt-zagros-01.example.net\n192.0.2.10    netbird.example.net\n").unwrap();
        let phases = ph(&t);
        let at = hosts_step(&phases).expect("a hosts step at phase 9");
        let pre = phases
            .iter()
            .position(|p| p.n == 9 && p.cmd.contains("preflight-enrollment.sh"))
            .unwrap();
        assert!(at < pre, "before the preflight");
        let cmd = &phases[at].cmd;
        assert_eq!(phases[at].kind, "T");
        assert!(
            cmd.contains(
                "192.0.2.10 netbird.example.net  # join-node: the enrolment name of zagros"
            ),
            "{cmd}"
        );
        assert!(
            cmd.contains("sudo cp") && cmd.contains("getent hosts"),
            "{cmd}"
        );
        // The name the step writes is the one the preflight checks.
        assert!(
            phases[pre].cmd.contains("https://netbird.example.net"),
            "{}",
            phases[pre].cmd
        );
    }

    /// Gate row H2: only phase 1 is a person's step. Phase 9 sends no setup
    /// key; phase 10 mints it where the NetBird database is (the founder's
    /// first host for a joiner, the site's own for a founder), enrols the node,
    /// proves the kernel ACL plane, and records the mesh address, the core
    /// pair's for a core node and only the mesh inventory line for another class.
    /// Phase 0 comes before phase 1 in every plan: a read-only GATE that
    /// runs join-readiness.py for the site and node, over the run's own
    /// transport, and names no site but the one given (its secrets come from
    /// the site's configuration); a joining core's phase 0 then warns about
    /// Spock peers that do not answer. Phases 1 to 15 keep their numbers.
    #[test]
    fn phase_0_reads_the_goatnet_before_phase_1_and_keeps_the_numbering() {
        let t = joiner_checkout();
        for (class, via) in [("core", "mesh"), ("core", "door"), ("obs", "mesh")] {
            let ph = plan(
                t.path(),
                &Options {
                    via,
                    ..opts("zagros-b", class, "zagros")
                },
            )
            .unwrap();
            let first = &ph[0];
            assert_eq!(
                (first.n, first.kind),
                (0, "GATE"),
                "{class}/{via}: {}",
                first.label
            );
            assert!(
                first
                    .cmd
                    .contains("/ops/scripts/join-readiness.py' zagros-b --node node-x --converge "),
                "{}",
                first.cmd
            );
            assert!(
                first
                    .cmd
                    .contains("ansible-preflight.sh -i inventory/mgmt-hosts.ini"),
                "{}",
                first.cmd
            );
            let over = if via == "door" {
                "inventory/doors-groupvars.ini"
            } else {
                "inventory/mgmt-hosts-mesh.ini"
            };
            assert!(first.cmd.contains(over), "{via}: {}", first.cmd);
            assert!(
                first.writes.is_empty(),
                "phase 0 writes nothing in the checkout"
            );
            // A joining core also hears which Spock peers do not answer, in phase 0.
            let zero = if class == "core" { 2 } else { 1 };
            assert_eq!(
                ph.iter().filter(|p| p.n == 0).count(),
                zero,
                "{class}/{via}"
            );
            assert!(ph[zero].n >= 1);
            assert_eq!(ph.iter().map(|p| p.n).max(), Some(15));
        }
    }

    /// GBI-48: phase 10 mints a joiner node's setup key on the founder's
    /// first host, whatever the node's class, so phase 0 pings that host over
    /// the run's own transport and stops before phase 1 when it does not
    /// answer (GB-518). A run that ends before phase 10 does not need it, and
    /// a founder's own node mints at home.
    #[test]
    fn phase_0_checks_the_founders_mint_host_for_every_joiner_class() {
        let t = joiner_checkout();
        for (class, via) in [
            ("core", "mesh"),
            ("core", "door"),
            ("obs", "mesh"),
            ("obs", "door"),
        ] {
            let ph = plan(
                t.path(),
                &Options {
                    via,
                    ..opts("zagros-b", class, "zagros")
                },
            )
            .unwrap();
            assert!(
                ph[0].cmd.contains(" --mint-group zagros_hosts --play "),
                "{class}/{via}: {}",
                ph[0].cmd
            );
            assert!(
                ph[0].label.contains("first host of zagros_hosts")
                    && ph[0].label.contains("GB-518"),
                "{}",
                ph[0].label
            );
            let short = plan(
                t.path(),
                &Options {
                    via,
                    to: 9,
                    ..opts("zagros-b", class, "zagros")
                },
            )
            .unwrap();
            assert!(
                !short[0].cmd.contains("--mint-group"),
                "a run that stops before phase 10 mints nothing: {}",
                short[0].cmd
            );
        }
        let gvf = t.path().join("ops/ansible/group_vars/zagros_hosts");
        std::fs::create_dir_all(&gvf).unwrap();
        std::fs::write(gvf.join("vars.yml"), "goatnet_founder: true\n").unwrap();
        let ph = plan(t.path(), &opts("zagros", "core", "zagros")).unwrap();
        assert!(!ph[0].cmd.contains("--mint-group"), "{}", ph[0].cmd);
    }

    /// A value a site's vars.yml or the project's goatbuilder.yaml declares
    /// reaches the phases as written, never as shell: every planned command
    /// runs through bash, with a hostile founder site, enrolment name, SSH user
    /// and AWS profile and stand-ins for every program it starts, and nothing
    /// the values hold is executed. The stand-ins record what they were given,
    /// and the founder reaches the signal-federation gate as written.
    #[test]
    fn declared_values_reach_join_node_phases_without_shell_interpolation() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let marker = root.join("pwned");
        let m = marker.display().to_string();
        assert!(!m.contains(char::is_whitespace), "{m}");
        let founder = format!("za$(touch${{IFS}}{m})b`touch${{IFS}}{m}`");
        let repo = root.join("repo");
        let gv = repo.join("ops/ansible/group_vars/zagros_b_hosts");
        std::fs::create_dir_all(&gv).unwrap();
        std::fs::write(
            gv.join("vars.yml"),
            format!("goatnet_founder: false\njoin_founder_site: {founder}\nsite_enrollment_dns: e$(touch${{IFS}}{m})x\nsite_dns_zone: zagros.example.org\ngrant_keyd_standby: true\n"),
        )
        .unwrap();
        // The founder's management name, hostile too (GB-497).
        let fgv = repo
            .join("ops/ansible/group_vars")
            .join(format!("{}_hosts", founder.replace('-', "_")));
        std::fs::create_dir_all(&fgv).unwrap();
        std::fs::write(
            fgv.join("mgmt.yml"),
            format!("public_mgmt_fqdn: \"n$(touch${{IFS}}{m})x\"\n"),
        )
        .unwrap();
        std::fs::create_dir_all(repo.join("ops/goatbuilder")).unwrap();
        let state = root.join("state");
        std::fs::create_dir(&state).unwrap();
        let state_yaml = state.display().to_string().replace('\'', "''");
        std::fs::write(
            repo.join("ops/goatbuilder/goatbuilder.yaml"),
            format!(
                "deploy:\n  ssh_user: \"u$(touch${{IFS}}{m})\"\n  aws_profile: \"p$(touch${{IFS}}{m})\"\n  state_dir: '{state_yaml}'\n"
            ),
        )
        .unwrap();
        // Stand-ins for every program the phases start, each recording its argv.
        let log = root.join("argv.log");
        let stub = format!("#!/bin/sh\nfor a; do printf '%s\\n' \"$a\"; done >> '{}'\nprintf -- '--\\n' >> '{}'\nexit 0\n", log.display(), log.display());
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = |p: &Path| crate::test_support::executable(p, &stub);
        for b in [
            "python3",
            "ansible-playbook",
            "ansible",
            "go",
            "netbird",
            "sudo",
        ] {
            exe(&bin.join(b));
        }
        // ssh runs what it is piped (`... | ssh <node> 'bash -s'`) as the node would.
        let ssh = bin.join("ssh");
        crate::test_support::executable(&ssh, &format!("#!/bin/sh\nfor a; do printf '%s\\n' \"$a\"; done >> '{}'\nfor a; do [ \"$a\" = 'bash -s' ] && exec bash -s; done\nexit 0\n", log.display()));
        for s in [
            "ops/scripts/with-aws",
            "ops/scripts/ansible-preflight.sh",
            "ops/scripts/seed-ssh-key.sh",
            "ops/scripts/door-open.sh",
            "ops/scripts/phone-node-provision.sh",
            "ops/scripts/phone-node-ssh.sh",
            "ops/scripts/join-node-reach.sh",
        ] {
            exe(&repo.join(s));
        }
        std::fs::write(repo.join("ops/preflight-enrollment.sh"), "true\n").unwrap();
        // The site's leaf-cert manifest, which the certificate steps read.
        std::fs::create_dir_all(repo.join("ops/enrollment/manifests")).unwrap();
        std::fs::write(repo.join("ops/enrollment/manifests/zagros-b-certs.yaml"), "site_id: zagros-b\nleaves:\n  - name: router\n    cn: goat-zenoh-router\n  - name: fabric-health\n    cn: fabric-health-trial-peer\n").unwrap();
        exe(&repo.join("ops/scripts/mint-site-certs.sh"));
        // The goatnet's mesh zone, which the joiner's mesh DNS step serves.
        std::fs::create_dir_all(repo.join("ops/dns/zagros")).unwrap();
        std::fs::write(
            repo.join("ops/dns/zagros/mesh-hosts"),
            "100.127.0.1 isitup.zagros.zagros.example.org\n",
        )
        .unwrap();
        std::fs::create_dir_all(repo.join("ops/ansible/inventory")).unwrap();
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let mut ran = 0;
        for (class, vias) in [
            ("core", &["mesh", "door"][..]),
            ("obs", &["mesh", "door"]),
            ("phone", &["usb"]),
            ("phone-peer", &["usb"]),
        ] {
            for via in vias.iter().copied() {
                let o = Options {
                    ack: "",
                    env: "zagros",
                    site: "zagros-b",
                    node: "node-x",
                    class,
                    address: (via != "usb").then_some("192.0.2.30"),
                    pass_var: None,
                    via,
                    from: 1,
                    to: 15,
                    dry_run: true,
                    parallel: false,
                    graph: crate::standup::GraphView::Main,
                    bundle: None,
                };
                for ph in plan(&repo, &o)
                    .unwrap()
                    .into_iter()
                    .filter(|p| p.kind != "MANUAL")
                {
                    let out = Command::new("bash")
                        .args(["-c", &ph.cmd])
                        .current_dir(&repo)
                        .env("PATH", &path)
                        .env("HOME", root)
                        .output()
                        .unwrap();
                    let _ = out;
                    ran += 1;
                    assert!(
                        !marker.exists(),
                        "phase {} ({}) ran a declared value as shell: {}",
                        ph.n,
                        ph.label,
                        ph.cmd
                    );
                }
            }
        }
        assert!(ran > 20, "{ran} commands");
        assert!(state.join("endstate-zagros-b.json").is_file());
        let argv = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            argv.lines().any(|l| l == founder),
            "the founder reaches the gate as written:\n{argv}"
        );
    }

    /// In island mode (`inter_site_spock_topology: explicit`) a joiner's own
    /// Spock wiring checks a reverse subscription on every peer
    /// its `inter_site_spock_peers` names, but phase 13 mirrored only on the
    /// founder, so the wiring failed at the first other peer. Each other peer
    /// it names now gets the same mirror, after the founder's and before the
    /// joiner's wiring runs again; a joiner that names no other peer gets none.
    #[test]
    fn in_island_mode_every_peer_a_joiner_names_gets_the_mirror() {
        let t = joiner_checkout();
        let vars = t
            .path()
            .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml");
        let base = std::fs::read_to_string(&vars).unwrap();
        std::fs::write(&vars, format!("{base}inter_site_spock_topology: explicit\ninter_site_spock_peers:\n  - zagros\n  - zagros-b\n  - gamma-c\n")).unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let at = |needle: &str| {
            ph.iter()
                .position(|p| p.n == 13 && p.label.contains(needle))
        };
        let founder = at("the founder-side mirror on zagros_hosts").expect("the founder's mirror");
        let peer = at("the peer-side mirror on gamma_c_hosts").expect("the other peer's mirror");
        let again = at("the joiner's Spock wiring again").expect("the joiner's wiring");
        assert!(
            founder < peer && peer < again,
            "both mirrors come before the joiner's wiring asserts them"
        );
        // A peer besides the founder that does not answer ends its mirror and its
        // drift-watch as owed; the founder's must run.
        assert!(ph[peer].cmd.contains("spock-mesh-wire.yml --limit gamma_c_hosts -e '{\"inter_site_spock_peers\":[\"zagros-b\"],\"ory_spock_reconcile_history\":false,\"spock_peer_owed_if_down\":true}'"), "{}", ph[peer].cmd);
        assert!(
            !ph[founder].cmd.contains("spock_peer_owed_if_down"),
            "{}",
            ph[founder].cmd
        );
        let watch = |g: &str| {
            ph.iter()
                .find(|p| {
                    p.cmd
                        .contains(&format!("spock-drift-watch.yml --limit {g}"))
                })
                .map(|p| p.cmd.clone())
                .unwrap()
        };
        assert!(
            watch("gamma_c_hosts").ends_with(
                "spock-drift-watch.yml --limit gamma_c_hosts -e spock_peer_owed_if_down=true"
            ),
            "{}",
            watch("gamma_c_hosts")
        );
        assert!(
            watch("zagros_hosts").ends_with("spock-drift-watch.yml --limit zagros_hosts"),
            "{}",
            watch("zagros_hosts")
        );
        assert_eq!(
            ph.iter()
                .filter(|p| p.label.contains("peer-side mirror"))
                .count(),
            1,
            "the founder and the joiner itself are not mirrored again"
        );

        std::fs::write(&vars, &base).unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        assert!(
            !ph.iter().any(|p| p.label.contains("peer-side mirror")),
            "no explicit topology: the founder's mirror alone"
        );
    }

    /// A Spock peer that is down is named before anything changes: a joining
    /// core's phase 0 runs spock-peers-answer.yml on its site's group, after
    /// the readiness gate and before phase 1, as a warning. A node of another
    /// class replicates nothing and runs none.
    #[test]
    fn a_joining_core_hears_in_phase_0_which_spock_peers_do_not_answer() {
        let t = joiner_checkout();
        let ph = plan(
            t.path(),
            &Options {
                address: Some("192.0.2.9"),
                ..opts("zagros-b", "core", "zagros")
            },
        )
        .unwrap();
        let warn = ph
            .iter()
            .position(|p| p.cmd.contains("spock-peers-answer.yml"))
            .expect("a joining core is warned about unread peers");
        assert_eq!((ph[warn].n, ph[warn].kind), (0, "GATE"));
        assert!(
            ph[warn]
                .cmd
                .ends_with("spock-peers-answer.yml -e target=zagros_b_hosts"),
            "{}",
            ph[warn].cmd
        );
        let ready = ph
            .iter()
            .position(|p| p.cmd.contains("join-readiness.py"))
            .unwrap();
        let first = ph.iter().position(|p| p.n == 1).unwrap();
        assert!(
            ready < warn && warn < first,
            "after the readiness gate, before phase 1"
        );
        let obs = plan(
            t.path(),
            &Options {
                address: Some("192.0.2.9"),
                ..opts("zagros-b", "obs", "zagros")
            },
        );
        if let Ok(obs) = obs {
            assert!(
                !obs.iter().any(|p| p.cmd.contains("spock-peers-answer.yml")),
                "a node that replicates nothing runs none"
            );
        }
    }

    /// A machine installed with its own login account is reached as that
    /// account by every direct SSH step (phases 1, 2, 3 and 14), not as the
    /// checkout's one `deploy.ssh_user`: the node's `ansible_user` on its
    /// inventory line, else its group's `[<group>:vars]`, else its group_vars,
    /// as the Ansible phases already reach it. With none declared, the
    /// checkout's account, as before.
    #[test]
    fn every_direct_ssh_step_logs_in_as_the_account_the_inventory_declares_for_the_node() {
        let direct = |ph: &[Phase]| {
            ph.iter()
                .filter(|p| [1, 2, 3, 14].contains(&p.n) && !p.cmd.contains("inventory-hosts.py"))
                .map(|p| p.cmd.clone())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let o = Options {
            address: Some("192.0.2.9"),
            ..opts("zagros-b", "core", "zagros")
        };
        let inv = |t: &tempfile::TempDir, text: &str| {
            std::fs::write(t.path().join("ops/ansible/inventory/mgmt-hosts.ini"), text).unwrap()
        };
        let cases: [(&str, Option<&str>, &str); 4] = [
            ("[zagros_b_hosts]\ncore-b\nnode-x ansible_host=192.0.2.9 ansible_user=goat\n", None, "goat"),
            ("[zagros_b_hosts]\ncore-b\nnode-x ansible_host=192.0.2.9\n[zagros_b_hosts:vars]\nansible_user=goat\n", None, "goat"),
            ("[zagros_b_hosts]\ncore-b\nnode-x ansible_host=192.0.2.9\n", Some("ansible_user: goat\n"), "goat"),
            ("[zagros_b_hosts]\ncore-b\nnode-x ansible_host=192.0.2.9\n", None, "operator"),
        ];
        for (ini, gv, want) in cases {
            let t = joiner_checkout();
            std::fs::create_dir_all(t.path().join("ops/goatbuilder")).unwrap();
            std::fs::write(
                t.path().join("ops/goatbuilder/goatbuilder.yaml"),
                "deploy:\n  ssh_user: operator\n",
            )
            .unwrap();
            inv(&t, ini);
            if let Some(g) = gv {
                std::fs::write(
                    t.path()
                        .join("ops/ansible/group_vars/zagros_b_hosts/ssh.yml"),
                    g,
                )
                .unwrap();
            }
            let text = direct(&plan(t.path(), &o).unwrap());
            for n in [1, 2, 3] {
                assert!(
                    plan(t.path(), &o)
                        .unwrap()
                        .iter()
                        .any(|p| p.n == n && p.cmd.contains(&format!("{want}@192.0.2.9"))),
                    "phase {n} reaches {want}@192.0.2.9 for\n{ini}\n{text}"
                );
            }
            let other = if want == "goat" { "operator@" } else { "goat@" };
            assert!(
                !text.contains(other),
                "no direct step logs in as {other} for\n{ini}\n{text}"
            );
        }
    }

    /// A network-jump machine gets an agent-only SPIRE node that attests to
    /// its own site's server (ADR 1164). The site declares the path the
    /// attestation port is reached on: a LAN address by default, or the
    /// server's mesh address by switch; with neither, the plan is refused
    /// (GB-490). Before the agent attests, the live NetBird policy is checked:
    /// on the mesh path, the one site-scoped rule; on the LAN path, no such
    /// rule left (GB-491).
    /// A server that is no mesh peer by its declared configuration, its
    /// mesh_ip_a outside 100.64.0.0/10 and no mesh address recorded for it in
    /// inventory/mgmt-hosts-mesh.ini, cannot be reached by a mesh rule: the
    /// plan drops the live-policy gate for the LAN path and checks at run time
    /// that still no mesh address is recorded for it. Any recorded address, a
    /// NetBird-range or unset mesh_ip_a, or the mesh path keeps the gate.
    #[test]
    fn the_lan_path_gate_is_dropped_only_for_a_server_that_is_no_mesh_peer() {
        let t = joiner_checkout();
        let inv = t.path().join("ops/ansible/inventory");
        std::fs::write(
            inv.join("mgmt-hosts.ini"),
            "[zagros_b_hosts]\ncore-b router_role=A\n",
        )
        .unwrap();
        let mesh = inv.join("mgmt-hosts-mesh.ini");
        let hv = t.path().join("ops/ansible/host_vars/core-b.yml");
        std::fs::create_dir_all(hv.parent().unwrap()).unwrap();
        let nj = || plan(t.path(), &opts("zagros-b", "network-jump", "zagros")).expect("planned");
        let rule_gate = |ph: &[Phase]| {
            ph.iter()
                .find(|p| p.kind == "GATE" && p.cmd.contains("spire-mesh-rule-check.py"))
                .map(|p| p.cmd.clone())
        };
        let peer_gate = |ph: &[Phase]| {
            ph.iter()
                .find(|p| {
                    p.kind == "GATE" && p.label.contains("no mesh peer, no mesh rule can reach it")
                })
                .map(|p| (p.label.clone(), p.cmd.clone()))
        };
        // Both hold: no rule gate; a run-time check that no address is recorded.
        std::fs::write(
            &hv,
            "spire_server_bind_address: 192.0.2.2\nmesh_ip_a: 192.0.2.2\n",
        )
        .unwrap();
        std::fs::write(
            &mesh,
            "[zagros_b_hosts]\nnode-x ansible_host=100.127.0.21\n",
        )
        .unwrap();
        let ph = nj();
        assert!(rule_gate(&ph).is_none(), "{:?}", rule_gate(&ph));
        let (label, cmd) = peer_gate(&ph).expect("the no-mesh-peer gate");
        assert!(
            label.contains("core-b")
                && label.contains("192.0.2.2")
                && label.contains("100.64.0.0/10"),
            "{label}"
        );
        let at = |ph: &[Phase], what: &str| {
            ph.iter()
                .position(|p| p.cmd.contains(what))
                .unwrap_or_else(|| panic!("{what}"))
        };
        assert!(
            ph.iter().position(|p| p.label == label).unwrap() < at(&ph, " spire-agent-deploy.yml ")
        );
        // The run-time check passes while no address is recorded, and stops
        // the run (exit 2, GB-491) once one is, or when the file is missing.
        let run = || {
            std::process::Command::new("bash")
                .arg("-c")
                .arg(&cmd)
                .output()
                .unwrap()
        };
        assert!(
            run().status.success(),
            "{}",
            String::from_utf8_lossy(&run().stderr)
        );
        std::fs::write(&mesh, "[zagros_hosts]\ncore-b ansible_host=100.127.0.4\n").unwrap();
        let o = run();
        assert_eq!(o.status.code(), Some(2));
        assert!(
            String::from_utf8_lossy(&o.stderr).contains("GB-491"),
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
        std::fs::remove_file(&mesh).unwrap();
        assert!(
            !run().status.success(),
            "a missing mesh inventory is not read as no address"
        );
        // Any recorded address for the server, under any group, keeps the gate.
        for recorded in [
            "[zagros_b_hosts]\ncore-b ansible_host=100.127.0.4\n",
            "[zagros_hosts]\ncore-b ansible_host=100.127.0.4\n",
            "[mesh]\ncore-b\n",
        ] {
            std::fs::write(&mesh, recorded).unwrap();
            let ph = nj();
            assert!(
                rule_gate(&ph).is_some_and(|g| g.contains(" --absent")) && peer_gate(&ph).is_none(),
                "{recorded}"
            );
        }
        // A NetBird-range or unset mesh_ip_a keeps the gate (the first needs
        // the switch to bind there, so bind on the LAN beside it).
        std::fs::write(
            &mesh,
            "[zagros_b_hosts]\nnode-x ansible_host=100.127.0.21\n",
        )
        .unwrap();
        for vars in [
            "spire_server_bind_address: 192.0.2.2\nmesh_ip_a: 100.127.0.4\n",
            "spire_server_bind_address: 192.0.2.2\n",
        ] {
            std::fs::write(&hv, vars).unwrap();
            let ph = nj();
            assert!(
                rule_gate(&ph).is_some_and(|g| g.contains(" --absent")) && peer_gate(&ph).is_none(),
                "{vars}"
            );
        }
        // The mesh path always keeps its gate.
        std::fs::write(&hv, "spire_server_bind_address: \"{{ mesh_ip_a }}\"\nspire_server_bind_on_mesh: true\nmesh_ip_a: 192.0.2.2\n").unwrap();
        let ph = nj();
        assert!(
            rule_gate(&ph).is_some_and(|g| !g.contains(" --absent")) && peer_gate(&ph).is_none()
        );
    }

    /// A server whose mesh_ip_a is not a NetBird address (a goatlite's is its
    /// LAN address) has no mesh address apart from its LAN one: a bind there
    /// without the switch is the LAN path. In 100.64.0.0/10 the switch is still
    /// required (GB-490).
    #[test]
    fn a_server_with_no_distinct_mesh_address_binds_its_lan_address_without_the_switch() {
        let t = joiner_checkout();
        let inv = t.path().join("ops/ansible/inventory");
        std::fs::write(
            inv.join("mgmt-hosts.ini"),
            "[zagros_b_hosts]\ncore-b router_role=A\n",
        )
        .unwrap();
        // The server is a mesh peer here, so the LAN path keeps its gate.
        std::fs::write(
            inv.join("mgmt-hosts-mesh.ini"),
            "[zagros_b_hosts]\ncore-b ansible_host=100.127.0.4\n",
        )
        .unwrap();
        let hv = t.path().join("ops/ansible/host_vars/core-b.yml");
        std::fs::create_dir_all(hv.parent().unwrap()).unwrap();
        let nj = || plan(t.path(), &opts("zagros-b", "network-jump", "zagros"));
        for (addr, ok) in [
            ("192.0.2.2", true),
            ("100.128.0.1", true),
            ("100.63.255.255", true),
            ("100.64.0.1", false),
            ("100.127.255.254", false),
            ("100.100.0.9", false),
        ] {
            std::fs::write(
                &hv,
                format!("spire_server_bind_address: {addr}\nmesh_ip_a: {addr}\n"),
            )
            .unwrap();
            match nj() {
                Ok(ph) => {
                    assert!(ok, "{addr} needs the switch");
                    let g = ph
                        .iter()
                        .find(|p| p.kind == "GATE" && p.cmd.contains("spire-mesh-rule-check.py"))
                        .expect("the rule gate");
                    assert!(
                        g.cmd.contains(" --absent"),
                        "{addr} is the LAN path: {}",
                        g.cmd
                    );
                }
                Err(e) => {
                    let c = e
                        .downcast_ref::<goat_errors::Coded>()
                        .map(|c| c.code.clone());
                    assert!(!ok && c.as_deref() == Some("GB-490"), "{addr}: {c:?} {e}");
                }
            }
        }
    }

    #[test]
    fn a_network_jump_machine_attests_to_its_sites_server_on_a_declared_path() {
        let t = joiner_checkout();
        let inv = t.path().join("ops/ansible/inventory");
        std::fs::write(
            inv.join("mgmt-hosts.ini"),
            "[zagros_b_hosts]\ncore-b router_role=A ansible_host=192.0.2.20\n",
        )
        .unwrap();
        let spire = t
            .path()
            .join("ops/ansible/group_vars/zagros_b_hosts/spire.yml");
        let hv = t.path().join("ops/ansible/host_vars/core-b.yml");
        std::fs::create_dir_all(hv.parent().unwrap()).unwrap();
        let nj = || plan(t.path(), &opts("zagros-b", "network-jump", "zagros"));
        let refused = || {
            nj().err()
                .and_then(|e| {
                    e.downcast_ref::<goat_errors::Coded>()
                        .map(|c| (c.code.clone(), c.to_string()))
                })
                .expect("refused")
        };
        let gate = |ph: &[Phase]| {
            ph.iter()
                .find(|p| p.kind == "GATE" && p.cmd.contains("spire-mesh-rule-check.py"))
                .expect("the rule gate")
                .cmd
                .clone()
        };
        // Neither path declared, or only what server-bind.yml refuses or
        // keeps on loopback: refused when the plan is made.
        for body in [
            None,
            Some("spire_server_bind_address: 127.0.0.1\n"),
            Some("spire_server_bind_address: 0.0.0.0\n"),
            Some("spire_server_bind_on_mesh: false\n"),
            Some("spire_server_bind_address: \"::\"\n"),
            Some("spire_server_bind_address: core-b.zagros.example.org\n"),
            Some("spire_server_bind_address: \"{{ mesh_ip_a }}\"\n"),
            Some("spire_server_bind_on_mesh: true\n"),
            Some("spire_server_bind_address: 192.0.2.20\nspire_server_bind_on_mesh: true\n"),
            Some("spire_server_bind_address: \"{{ lan_ip }}\"\n"),
        ] {
            match body {
                Some(b) => std::fs::write(&spire, b).unwrap(),
                None => {
                    let _ = std::fs::remove_file(&spire);
                }
            }
            let (c, m) = refused();
            assert_eq!(c, "GB-490", "{body:?}: {m}");
            assert!(
                m.contains("spire_server_bind_address")
                    && m.contains("spire_server_bind_on_mesh")
                    && m.contains("core-b"),
                "{m}"
            );
        }
        // The LAN path: the gate checks that no mesh rule is left for any of
        // the site's network-jump machines, then the agent attests to the
        // site's A host, before the type's own play.
        std::fs::write(&spire, "spire_server_bind_address: 192.0.2.20\n").unwrap();
        let ph = nj().unwrap();
        let g = gate(&ph);
        assert!(
            g.contains("with-secrets")
                && g.contains("--token-env ZAGROS_NB_API_TOKEN")
                && g.contains("--url https://netbird.zagros.example.org ")
                && g.contains(" --absent"),
            "{g}"
        );
        assert!(g.contains("--ca-site zagros ") && g.contains("--jump-group zagros_b_network_jump_hosts --server-host core-b --inventory-dir inventory --inventory inventory/mgmt-hosts.ini --inventory inventory/mgmt-hosts-mesh.ini"), "{g}");
        let at = |ph: &[Phase], what: &str| {
            ph.iter()
                .position(|p| p.cmd.contains(what))
                .unwrap_or_else(|| panic!("{what}"))
        };
        let agent = &ph[at(&ph, " spire-agent-deploy.yml ")];
        assert_eq!((agent.n, agent.kind), (13, "A"));
        let a = &agent.cmd;
        assert!(
            a.contains("-l node-x")
                && a.contains("-e spire_agent_ca_holder=core-b")
                && a.contains(r#"-e '{"spire_agent_site_id":"zagros-b"}'"#),
            "{a}"
        );
        assert!(
            !a.contains(" -e site_id="),
            "an extra site_id would make the holder's site match any: {a}"
        );
        assert!(
            a.contains(
                "spire_agent_server_address={{ hostvars[\"core-b\"].spire_server_bind_address }}"
            ) && a.contains("-e spire_agent_server_port=8081"),
            "{a}"
        );
        assert!(
            at(&ph, "spire-mesh-rule-check.py") < at(&ph, " spire-agent-deploy.yml ")
                && at(&ph, " spire-agent-deploy.yml ") < at(&ph, "herd-connector-deploy.yml")
        );
        // The values Ansible gives the server: its host_vars and its
        // inventory line win over the group's, and group_vars/all counts.
        std::fs::write(
            &hv,
            "spire_server_bind_address: \"{{ mesh_ip_a }}\"\nspire_server_bind_on_mesh: true\n",
        )
        .unwrap();
        assert!(
            !gate(&nj().unwrap()).contains("--absent"),
            "host_vars put the server on the mesh path"
        );
        std::fs::remove_file(&spire).unwrap();
        assert!(
            !gate(&nj().unwrap()).contains("--absent"),
            "host_vars alone declare it"
        );
        std::fs::remove_file(&hv).unwrap();
        std::fs::write(
            inv.join("mgmt-hosts.ini"),
            "[zagros_b_hosts]\ncore-b router_role=A spire_server_bind_address=192.0.2.20\n",
        )
        .unwrap();
        assert!(
            gate(&nj().unwrap()).contains("--absent"),
            "the inventory line declares it"
        );
        std::fs::write(
            inv.join("mgmt-hosts.ini"),
            "[zagros_b_hosts]\ncore-b router_role=A\n",
        )
        .unwrap();
        std::fs::write(
            t.path().join("ops/ansible/group_vars/all.yml"),
            "spire_server_bind_address: 192.0.2.20\n",
        )
        .unwrap();
        assert!(
            gate(&nj().unwrap()).contains("--absent"),
            "group_vars/all declares it"
        );
        // A port join-node cannot read is refused, not taken as 8081.
        std::fs::write(&spire, "spire_server_host_port: \"{{ spire_port }}\"\n").unwrap();
        assert_eq!(refused().0, "GB-490");
        std::fs::write(&spire, "spire_server_host_port: 8083\n").unwrap();
        let ph = nj().unwrap();
        assert!(
            gate(&ph).contains("--port 8083")
                && ph
                    .iter()
                    .any(|p| p.cmd.contains("-e spire_agent_server_port=8083"))
        );
        std::fs::remove_file(t.path().join("ops/ansible/group_vars/all.yml")).unwrap();
        std::fs::write(&spire, "spire_server_bind_address: 192.0.2.20\n").unwrap();
        // The founder's API is the one its own configuration names; a joining
        // site's zone is never taken for it.
        std::fs::remove_file(
            t.path()
                .join("ops/ansible/group_vars/zagros_hosts/mgmt.yml"),
        )
        .unwrap();
        let (c, m) = refused();
        assert!(
            c == "GB-491" && m.contains("group_vars/zagros_hosts"),
            "{c}: {m}"
        );
        std::fs::write(
            t.path()
                .join("ops/ansible/group_vars/zagros_hosts/mgmt.yml"),
            "site_dns_zone: zagros.example.org\n",
        )
        .unwrap();
        assert!(gate(&nj().unwrap()).contains("--url https://zagros.example.org "));
        // The site's server is its one router_role A host, or its one host
        // when none sets router_role; anything else is refused (GB-483).
        std::fs::write(
            inv.join("mgmt-hosts.ini"),
            "[zagros_b_hosts]\ncore-b ansible_host=192.0.2.20\n",
        )
        .unwrap();
        assert!(nj()
            .unwrap()
            .iter()
            .any(|p| p.cmd.contains("-e spire_agent_ca_holder=core-b")));
        std::fs::write(
            inv.join("mgmt-hosts.ini"),
            "[zagros_b_hosts]\ncore-b ansible_host=192.0.2.20\ncore-c ansible_host=192.0.2.21\n",
        )
        .unwrap();
        assert_eq!(refused().0, "GB-483");
        std::fs::write(
            inv.join("mgmt-hosts.ini"),
            "[zagros_b_hosts]\ncore-b router_role=A\ncore-c router_role=A\n",
        )
        .unwrap();
        assert_eq!(refused().0, "GB-483");
    }

    /// Gate row C1: with a site bundle, its package mirror is the node's first
    /// apt source, ahead of every phase-5 step that installs a package (the site
    /// cache, LUKS, the baseline), and it is removed before the closing gate
    /// (docs/design/site-bundle.md section 5). With no bundle, neither step.
    #[test]
    fn a_bundles_package_mirror_is_the_nodes_first_source_and_is_removed_before_the_gate() {
        let t = joiner_checkout();
        host_vars(&t, LUKS_NODE);
        let b = Path::new("/bundles/site-bundle-zagros-b");
        for class in ["core", "obs"] {
            let group = if class == "core" {
                "zagros_b_hosts"
            } else {
                "zagros_b_obs_hosts"
            };
            let ph = plan(
                t.path(),
                &Options {
                    bundle: Some(b),
                    ..opts("zagros-b", class, "zagros")
                },
            )
            .unwrap();
            let src = ph.iter().position(|p| p.cmd.contains(&format!("standup-bundle-sources.yml -e target={group} -e standup_bundle=/bundles/site-bundle-zagros-b -l node-x"))).unwrap_or_else(|| panic!("{class}: no bundle source"));
            assert_eq!((ph[src].n, ph[src].kind), (5, "A"), "{class}");
            for play in [
                " site-cache-client.yml ",
                " mgmt-host-luks.yml ",
                " mgmt-host-baseline.yml ",
            ] {
                let at = ph
                    .iter()
                    .position(|p| p.cmd.contains(play))
                    .unwrap_or_else(|| panic!("{class}: no{play}"));
                assert!(src < at, "{class}: {play} runs before the bundle source");
            }
            let gone = ph.iter().position(|p| p.cmd.contains(&format!("standup-bundle-sources.yml -e target={group} -e standup_bundle_state=absent -l node-x"))).unwrap_or_else(|| panic!("{class}: no removal"));
            assert!(
                ph[gone + 1..].iter().all(|p| p.kind == "GATE"),
                "{class}: a step after the removal changes the node: {:?}",
                ph[gone + 1..].iter().map(|p| &p.label).collect::<Vec<_>>()
            );
            let none = plan(t.path(), &opts("zagros-b", class, "zagros")).unwrap();
            assert!(
                !none
                    .iter()
                    .any(|p| p.cmd.contains("standup-bundle-sources.yml")),
                "{class}: a run with no bundle lists its source"
            );
        }
    }

    /// Gate row I3, a joining site's secrets: phase 3 of a joiner's core node
    /// runs join-site-secrets.py with the site and its founder, after the
    /// read-only checks and before phase 4 changes the node. An obs node and a
    /// founder site run no such step.
    #[test]
    fn a_joiners_core_node_takes_its_shared_secrets_from_the_founder_in_phase_3() {
        let t = joiner_checkout();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let at = ph
            .iter()
            .position(|p| p.cmd.contains("join-site-secrets.py"))
            .expect("a secrets step");
        assert_eq!((ph[at].n, ph[at].kind), (3, "T"));
        assert!(
            ph[at]
                .cmd
                .ends_with("/ops/scripts/join-site-secrets.py' zagros-b --founder zagros"),
            "{}",
            ph[at].cmd
        );
        assert!(
            ph[at].label.contains("taken from zagros's") && ph[at].label.contains("GB-353"),
            "{}",
            ph[at].label
        );
        assert!(
            ph[..at].iter().all(|p| p.n <= 3) && ph[at + 1].n == 4,
            "the last step of phase 3"
        );
        assert!(plan(t.path(), &opts("zagros-b", "obs", "zagros"))
            .unwrap()
            .iter()
            .all(|p| !p.cmd.contains("join-site-secrets.py")));
        std::fs::write(t.path().join("ops/ansible/group_vars/zagros_b_hosts/vars.yml"), "goatnet_founder: true\nsite_enrollment_dns: netbird.example.net\nsite_dns_zone: zagros.example.org\n").unwrap();
        assert!(
            plan(t.path(), &opts("zagros-b", "core", "zagros"))
                .unwrap()
                .iter()
                .all(|p| !p.cmd.contains("join-site-secrets.py")),
            "a founder's come from standup"
        );
    }

    /// GBI-16: site-bootstrap.yml asserts the site's required_env_vars (else its
    /// profile's list) before any task, and phase 13 runs it. join-node checks
    /// the same list in phase 3, with the code standup's phase 1 uses, after the
    /// joiner's secrets step and before phase 4, so an unset name stops the run
    /// before the node changes. A founder site's standby is checked the same way;
    /// a site that declares neither key has no list.
    #[test]
    fn site_bootstraps_required_env_vars_are_checked_in_phase_3() {
        let t = joiner_checkout();
        let gate = |ph: &[Phase]| {
            ph.iter().position(|p| {
                p.kind == "GATE" && p.cmd.contains("/ops/scripts/standup-required-inputs.py' ")
            })
        };
        assert!(
            gate(&plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap()).is_none(),
            "no required_env_vars, no profile: no list"
        );
        let vars = t
            .path()
            .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml");
        let joiner = std::fs::read_to_string(&vars).unwrap();
        std::fs::write(&vars, format!("{joiner}mgmt_stack_profile: full\n")).unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let at = gate(&ph).expect("phase 3 checks site-bootstrap's required env vars");
        assert_eq!(ph[at].n, 3);
        assert!(
            ph[at]
                .cmd
                .ends_with("/ops/scripts/standup-required-inputs.py' zagros-b --env-gate")
                && ph[at].cmd.contains("/ops/scripts/with-secrets' python3 "),
            "{}",
            ph[at].cmd
        );
        let secrets = ph
            .iter()
            .position(|p| p.cmd.contains("join-site-secrets.py"))
            .expect("a secrets step");
        assert!(
            secrets < at && at < ph.iter().position(|p| p.n == 4).unwrap(),
            "after the secrets step, before phase 4"
        );
        assert!(
            ph.iter()
                .any(|p| p.n == 13 && p.cmd.contains("--skip-tags after-ory")),
            "phase 13 still runs site-bootstrap"
        );
        std::fs::write(
            &vars,
            format!("{joiner}required_env_vars:\n  - ZAGROS_B_PG_PASS\n"),
        )
        .unwrap();
        assert!(
            gate(&plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap()).is_some(),
            "an explicit list alone is checked"
        );
        let gvf = t.path().join("ops/ansible/group_vars/zagros_hosts");
        std::fs::create_dir_all(&gvf).unwrap();
        std::fs::write(
            gvf.join("vars.yml"),
            "goatnet_founder: true\nintra_site_pair: true\nmgmt_stack_profile: full\n",
        )
        .unwrap();
        let ph = plan(t.path(), &opts("zagros", "core", "zagros")).unwrap();
        let at = gate(&ph).expect("a founder site's standby is checked too");
        assert!(
            ph[at].n == 3 && ph[at].cmd.ends_with("' zagros --env-gate"),
            "{}",
            ph[at].cmd
        );
    }

    /// `goatnet_founder` is read as site-bootstrap reads it
    /// (`goatnet_founder | default(true) | bool`): only the top-level key, and
    /// Ansible's booleans, so `False`, `"false"`, `no` and `off` declare a
    /// joiner, and a nested or commented-out key, or none, a founder.
    #[test]
    fn goatnet_founder_is_read_as_ansible_reads_it() {
        for (line, joiner) in [
            ("goatnet_founder: false", true),
            ("goatnet_founder: False", true),
            ("goatnet_founder: \"false\"", true),
            ("goatnet_founder: no", true),
            ("goatnet_founder: 'no'", true),
            ("goatnet_founder: off", true),
            ("goatnet_founder: true", false),
            ("goatnet_founder: yes", false),
            ("goatnet_founder: \"True\"", false),
            ("", false),
            ("site:\n  goatnet_founder: false", false),
            ("# goatnet_founder: false", false),
        ] {
            let t = joiner_checkout();
            let vars = t
                .path()
                .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml");
            let text = std::fs::read_to_string(&vars).unwrap().replacen(
                "goatnet_founder: false\n",
                &format!("{line}\n"),
                1,
            );
            std::fs::write(&vars, text).unwrap();
            let ph = plan(t.path(), &opts("zagros-b", "core", "zagros"))
                .unwrap_or_else(|e| panic!("{line:?}: {e:#}"));
            let is_joiner = ph.iter().any(|p| p.label.contains("[core, joiner]"));
            assert_eq!(is_joiner, joiner, "{line:?}");
        }
    }

    /// A joiner that declares federation off with a reason gets the gate (the
    /// two sides must agree) and a SKIP, and no federation play runs.
    #[test]
    fn a_joiner_that_declares_federation_off_gets_the_gate_and_a_skip() {
        let t = joiner_checkout();
        let gv = t
            .path()
            .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml");
        let mut text = std::fs::read_to_string(&gv).unwrap();
        text.push_str("signal_federation_absent_reason: one node holds every peer\n");
        std::fs::write(&gv, text).unwrap();
        let ph = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let fed: Vec<&Phase> = ph
            .iter()
            .filter(|p| p.label.starts_with("[signal federation]"))
            .collect();
        assert_eq!(
            fed.iter().map(|p| p.kind).collect::<Vec<_>>(),
            vec!["GATE", "SKIP"]
        );
        assert!(ph
            .iter()
            .all(|p| !p.cmd.contains("signal-federation-transport.yml")
                && !p.cmd.contains("relay-ingress-add-site.yml")));
        // A founder site's core node has no federation phase of its own.
        let gvf = t.path().join("ops/ansible/group_vars/zagros_hosts");
        std::fs::create_dir_all(&gvf).unwrap();
        std::fs::write(gvf.join("vars.yml"), "goatnet_founder: true\n").unwrap();
        assert!(plan(t.path(), &opts("zagros", "core", "zagros"))
            .unwrap()
            .iter()
            .all(|p| !p.label.starts_with("[signal federation]")));
    }

    /// Phase 12's TBD_ gate reads values, not comments: the scaffold's header
    /// ("# Every TBD_ below is a decision this scaffold refused to guess"),
    /// which tutorial 2's joiner copies with the founder's vars.yml, failed the
    /// gate at every tutorial joiner. A TBD_ value still refuses, with a comment after it too.
    #[test]
    fn phase_12_refuses_a_tbd_value_not_a_comment_naming_tbd() {
        let t = joiner_checkout();
        let phases = plan(t.path(), &opts("zagros-b", "core", "zagros")).unwrap();
        let p12 = &phases
            .iter()
            .find(|p| p.n == 12 && p.cmd.contains("TBD_"))
            .expect("phase 12's TBD_ gate")
            .cmd;
        let start = p12.find("! grep -rnE").expect("the gate's grep");
        let gate = &p12[start..start + p12[start..].find(" && ").unwrap()];
        let g = t.path().join("ops/ansible/group_vars/zagros_b_hosts");
        let passes = || {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(gate)
                .status()
                .unwrap()
                .success()
        };
        std::fs::write(g.join("spire.yml"), "# SCAFFOLDED from group_vars/zagros_hosts/spire.yml for zagros_b_hosts.\n# Every TBD_ below is a decision this scaffold refused to guess: a secret,\nspire_server_bind_address: 192.0.2.20\n").unwrap();
        assert!(passes(), "a comment naming TBD_ passes: {gate}");
        std::fs::write(
            g.join("spire.yml"),
            "spire_server_bind_address: TBD_SPIRE_BIND   # was: 192.0.2.10\n",
        )
        .unwrap();
        assert!(!passes(), "a TBD_ value refuses: {gate}");
        std::fs::write(g.join("spire.yml"), "  mesh_ip_a: TBD_ZAGROS_B_MESH_IP_A\n").unwrap();
        assert!(!passes(), "an indented TBD_ value refuses: {gate}");
        // The refusal names the file, the line and the key it found.
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(gate)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("zagros_b_hosts/")
                && err.contains("spire.yml:1:")
                && err.contains("mesh_ip_a: TBD_ZAGROS_B_MESH_IP_A"),
            "{err}"
        );
    }

    /// Phase 14 leaves the node taking its updates again: it unmasks the apt
    /// timers phase 4 masked and starts them, which unmasking alone does not do
    /// until the next boot. Over the mesh and through a door alike.
    #[test]
    fn phase_14_unmasks_the_apt_timers_and_starts_them() {
        let t = joiner_checkout();
        for via in ["mesh", "door"] {
            let o = Options {
                via,
                ..opts("zagros-b", "core", "zagros")
            };
            let ph = plan(t.path(), &o).unwrap();
            let p4 = ph.iter().find(|p| p.n == 4).unwrap();
            assert!(
                p4.cmd
                    .contains("systemctl mask --now apt-daily.timer apt-daily-upgrade.timer"),
                "{via}: {}",
                p4.cmd
            );
            let p14 = ph.iter().find(|p| p.n == 14).unwrap();
            assert!(
                p14.cmd.contains("'sudo systemctl unmask apt-daily.timer apt-daily-upgrade.timer && sudo systemctl enable --now apt-daily.timer apt-daily-upgrade.timer'"),
                "{via}: {}",
                p14.cmd
            );
            assert!(
                p14.label.starts_with("unmask and start the apt timers"),
                "{via}: {}",
                p14.label
            );
        }
    }

    /// Phase 15's goat rows run `goat` on the site's first management machine
    /// when the site declares assay_probe_enabled (probe_via,
    /// ops/validation/generate-values.py), so phase 14 installs the probe
    /// identity there, and with it the goat CLI, as standup's phase 12 does
    /// for a site it stands up: the same step, for this site and its group.
    #[test]
    fn phase_14_installs_the_acceptance_probe_identity_before_phase_15() {
        let t = joiner_checkout();
        for via in ["mesh", "door"] {
            let o = Options {
                via,
                ..opts("zagros-b", "core", "zagros")
            };
            let ph = plan(t.path(), &o).unwrap();
            let at = ph
                .iter()
                .position(|p| p.label.starts_with("the acceptance probe identity"))
                .unwrap_or_else(|| panic!("{via}: no probe step"));
            let probe = &ph[at];
            assert_eq!(probe.n, 14, "{via}: {}", probe.label);
            assert_eq!(ph[at + 1].n, 15, "{via}: the acceptance line follows it");
            assert_eq!(
                probe.cmd,
                crate::standup::assay_probe_identity_cmd(
                    &t.path().display().to_string(),
                    "zagros-b",
                    "zagros_b_hosts"
                ),
                "{via}"
            );
            assert!(
                probe
                    .cmd
                    .contains("/ops/ansible/group_vars/zagros_b_hosts/vars.yml'"),
                "{via}: {}",
                probe.cmd
            );
            assert!(
                probe.cmd.contains(
                    "/ops/scripts/create-assay-probe-identity.sh' zagros-b --from-config"
                ),
                "{via}: {}",
                probe.cmd
            );
        }
    }

    /// Phase 6 lets through only the pre-enrolment wt0 check: a clean run and a
    /// run whose sole failure is that check pass; any other failure stops.
    #[test]
    fn phase_six_masks_only_the_wt0_absent_check() {
        let t = joiner_checkout();
        std::fs::create_dir_all(t.path().join("ops/scripts")).unwrap();
        // Stands in for with-aws + ansible: prints FAKE_LOG, exits FAKE_RC.
        let stub = t.path().join("ops/scripts/with-aws");
        crate::test_support::executable(
            &stub,
            "#!/bin/bash\nprintf '%s\\n' \"$FAKE_LOG\"\nexit \"$FAKE_RC\"\n",
        );
        let p6 = plan(t.path(), &opts("zagros-b", "core", "zagros"))
            .unwrap()
            .into_iter()
            .find(|p| p.n == 6)
            .unwrap();
        // A failing run keeps its log (mktemp); TMPDIR puts it in the fixture,
        // so the test leaves nothing in the system temp directory.
        let run = |log: &str, rc: &str| {
            Command::new("bash")
                .args(["-euo", "pipefail", "-c", &p6.cmd])
                .env("FAKE_LOG", log)
                .env("FAKE_RC", rc)
                .env("TMPDIR", t.path())
                .output()
                .unwrap()
        };
        let wt0 = "TASK [wireguard-kmod : check current wt0 driver] ***\nok: [node-x]\nTASK [wireguard-kmod : verify wt0 is kernelspace wireguard] ***\nFAILED - RETRYING: [node-x]: verify wt0 is kernelspace wireguard (12 retries left).\nfatal: [node-x]: FAILED! => {\"attempts\": 12, \"cmd\": \"ip -d link show wt0\", \"stderr\": \"Device \\\"wt0\\\" does not exist.\"}";
        let other = "TASK [wireguard-kmod : install the module] ***\nfatal: [node-x]: FAILED! => {\"msg\": \"modprobe: FATAL: Module wireguard not found\"}";
        let unreachable = "TASK [Gathering Facts] ***\nfatal: [node-x]: UNREACHABLE! => {\"msg\": \"ssh: connect to host timed out\"}";
        assert!(run("PLAY RECAP ok=9 failed=0", "0").status.success());
        let o = run(wt0, "2");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        assert!(String::from_utf8_lossy(&o.stdout).contains("expected; phase 11 re-runs it"));
        for log in [other, unreachable, &format!("{wt0}\n{other}")] {
            let o = run(log, "2");
            assert!(!o.status.success(), "must surface: {log}");
            assert!(String::from_utf8_lossy(&o.stdout)
                .contains("something other than the pre-enrolment wt0 check"));
        }
    }
}
