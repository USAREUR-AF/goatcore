//! The goatnet hub, single-host observability and the read-only dashboard.

use super::*;

/// A single-host joining site's observability stack (gate row I3). A site
/// with no obs host of its own (no `has_obs_host: true`) runs Prometheus,
/// Alertmanager, the obs exporters and Grafana on its core node, from
/// `obs.yml`, the play for such a site. The play takes the site as one of its
/// own only when `obs_colocated_site_zones` in the site's group_vars maps it to
/// its zone; without that, the step is skipped and says what to declare.
///
/// Grafana's OAuth2 client is a Hydra client, a write only the goatnet's hub
/// makes (write inventory K15). So the client,
/// under the site's own id `grafana-<site_id>`, is written first at the hub's
/// Hydra (`grafana-oidc-client-at-hub.yml`, on the group whose Spock node name
/// is `goatnet_hub_site`), and `obs.yml` then runs with Grafana on and writes
/// no client of its own. Grafana's two credentials are required in phase 3
/// (GB-472). When the site turns Grafana off (`grafana_enabled: false`) it is
/// not built; when no group names a hub, Grafana is left off and the run
/// names it as not built. The hub is [`goatnet_hub`]'s: every site group
/// names the same hub, and join-node refuses an inventory that disagrees
/// (GB-513).
pub(super) fn single_host_obs(cx: &Converge, ev: &mut Vec<Phase>) -> Result<()> {
    let Converge {
        r,
        gv,
        site_group,
        upper,
        pre,
        inv,
        ..
    } = *cx;
    let (site, node) = (cx.o.site, cx.o.node);
    if gv_matches(gv, "has_obs_host", "true") {
        return Ok(());
    }
    let p = |kind: &'static str, label: String, cmd: String| Phase {
        n: 13,
        kind,
        label,
        cmd,
        writes: Vec::new(),
    };
    if !gv_matches(gv, "obs_colocated_site_zones", "") {
        let why = format!("[obs, single-host] not deployed: {site} has no obs host of its own, and group_vars/{site_group}/vars.yml declares no obs_colocated_site_zones (its site_id mapped to its DNS zone), which obs.yml needs; declare it and resume with --from 13");
        ev.push(p(
            "SKIP",
            why.clone(),
            format!("echo {}", sh_quote(&format!(">> {why}"))),
        ));
        return Ok(());
    }
    let obs =
        format!("cd '{r}/ops/ansible' && {pre} {inv} obs.yml -e target={site_group} -l {node}");
    let pg =
        format!("-e 'postgres_superuser_password={{{{ lookup(\"env\", \"{upper}_PG_PASS\") }}}}'");
    if gv_matches(gv, "grafana_enabled", "false") {
        ev.push(p("A", format!("[obs, single-host] Prometheus, Alertmanager and the obs exporters on the core node (obs.yml), limited to the node: {site} has no obs host of its own, and turns Grafana off (grafana_enabled: false). Needs {upper}_POSTGRES_EXPORTER_PASS"), format!("{obs} -e grafana_enabled=false {pg}")));
        return Ok(());
    }
    let Some((hub, hub_group)) = goatnet_hub(cx, "Grafana's OAuth2 client")? else {
        ev.push(p("A", format!("[obs, single-host] Prometheus, Alertmanager and the obs exporters on the core node (obs.yml), limited to the node: {site} has no obs host of its own. Grafana is left off: its OAuth2 client is written at the goatnet's hub, and the goatnet names no hub (goatnet_hub_site) that a group of the inventory is. Needs {upper}_POSTGRES_EXPORTER_PASS"), format!("{obs} -e grafana_enabled=false {pg}")));
        return Ok(());
    };
    let at = ev.iter().position(|x| x.n > 3).unwrap_or(ev.len());
    let what = format!("read by grafana at {site} (gate row I3)");
    // The lengths obs.yml and grafana-oidc-client-at-hub.yml require, checked
    // here so a short one stops the run before phase 4 changes the node.
    for (i, (env, min)) in [
        (format!("{upper}_GRAFANA_ADMIN_PASS"), 16),
        (format!("{upper}_GRAFANA_OIDC_CLIENT_SECRET"), 32),
    ]
    .iter()
    .enumerate()
    {
        let cmd = format!(
            "'{r}/ops/scripts/with-secrets' '{r}/ops/scripts/require-secret.sh' GB-472 {} {} {min}",
            sh_word(env),
            sh_quote(&what)
        );
        ev.insert(at + i, Phase { n: 3, kind: "GATE", label: format!("[obs, single-host] {env} resolves under the secrets posture, at least {min} characters, before the node changes: {what}"), cmd, writes: Vec::new() });
    }
    let id = "-e 'obs_grafana_oidc_client_id=grafana-{{ site_id }}'";
    // The site_id the joining group's own group_vars declare: the hub play
    // refuses a host of the group that resolves another.
    let joining_id = crate::federate::preflight::group_var(cx.repo, site_group, "site_id")
        .unwrap_or_else(|| site.to_string());
    ev.push(p("A", format!("[obs, single-host] {site}'s Grafana OAuth2 client, grafana-<site_id>, written at the goatnet's hub ({hub}, {hub_group}'s Hydra; grafana-oidc-client-at-hub.yml)"), format!("cd '{r}/ops/ansible' && {pre} {inv} grafana-oidc-client-at-hub.yml -e target={hub_group} -e joining_site_group={site_group} -e joining_site_id={} -e expected_goatnet_hub={}", sh_word(&joining_id), sh_word(&hub))));
    ev.push(p("A", format!("[obs, single-host] Prometheus, Alertmanager, the obs exporters and Grafana on the core node (obs.yml), limited to the node: {site} has no obs host of its own. Grafana logs in with the client the hub holds; the play writes none. Needs {upper}_POSTGRES_EXPORTER_PASS"), format!("{obs} -e obs_grafana_oidc_client_at_hub=true {id} {pg}")));
    Ok(())
}

/// A joining site's read-only NetBird dashboard (gate rows I3, I1;
/// docs/design/mesh-change-control.md §2). A site whose group_vars set
/// `netbird_dashboard_read_only: true` runs the dashboard alone, reading
/// management through its read-only route, and the end-state model then marks
/// the dashboard present at the site with no gap. Its OAuth2 client is a
/// public Hydra client, a write only the goatnet's hub makes (write inventory
/// K15): written first at the hub's Hydra under the site's own id,
/// `netbird-dashboard-<site_id>`, with the site's management audience
/// (`dashboard-oidc-client-at-hub.yml`), then `dashboard-deploy.yml` runs on
/// the node, read-only, with the client at the hub. No secret is read: the
/// client is public. The run is refused before any phase (GB-476) when the
/// goatnet names no hub that a group of the inventory is, the site's own
/// group vars declare no `auth_audience`, its `auth_audience` is built from
/// `netbird_dashboard_oidc_client_id` and it declares no client id of its own
/// (`netbird-dashboard-<site_id>`), or the site is the hub: there the
/// hub play would refuse, or the dashboard would not be read-only. The switch
/// and the audience are read as Ansible reads the group vars. Phase 3 runs the
/// hub play's own checks, check only, so an audience or site_id another site's
/// host holds, a hub with no single admin writer, or a hub that does not
/// answer stops the run (GB-476) before the node changes.
pub(super) fn read_only_dashboard(cx: &Converge, ev: &mut Vec<Phase>) -> Result<()> {
    let Converge {
        repo,
        r,
        site_group,
        pre,
        inv,
        ..
    } = *cx;
    let (site, node) = (cx.o.site, cx.o.node);
    // The switch and the audience, read as Ansible reads the site's group vars:
    // group_vars/all, then the site's group (its file and every file under its
    // directory), a repeated key keeping its last value.
    let unreadable = |e: String| {
        goat_errors::coded("GB-476", format!("{e}, so whether {site} runs the read-only NetBird dashboard cannot be read. Nothing on the node was changed"))
    };
    let own = crate::ansible_yaml::group_vars(repo, site_group).map_err(unreadable)?;
    let all = crate::ansible_yaml::group_vars(repo, "all").map_err(unreadable)?;
    if !own
        .get("netbird_dashboard_read_only")
        .or_else(|| all.get("netbird_dashboard_read_only"))
        .is_some_and(ansible_bool)
    {
        return Ok(());
    }
    let Ok(services) = model_services(repo, site) else {
        return Ok(());
    };
    let on_node = |s: &serde_json::Value| {
        s.get("hosts")
            .and_then(|h| h.as_array())
            .is_none_or(|h| h.is_empty() || h.iter().any(|n| n.as_str() == Some(node)))
    };
    let declared = services.get("netbird-dashboard").is_some_and(|s| {
        s.get("present") == Some(&serde_json::Value::Bool(true))
            && s.get("gap").is_none_or(serde_json::Value::is_null)
            && on_node(s)
    });
    if !declared {
        return Ok(());
    }
    // The hub as the surfaces and Grafana take it: every site group names
    // the same one, and the joining site is not it (GB-513).
    let at_hub = goatnet_hub(cx, "the read-only NetBird dashboard's client")?;
    let mut missing = Vec::new();
    if at_hub.is_none() {
        missing
            .push("the goatnet's hub (goatnet_hub_site, in the goatnet's group_vars)".to_string());
    }
    // The audience is the site's own group's; one from group_vars/all is not.
    // Whether another site's host holds the same one is the hub play's to judge,
    // with every source of a variable resolved: phase 3 runs its checks below.
    let audience = own.get("auth_audience").is_some_and(|v| match v {
        serde_yaml::Value::String(a) => !a.trim().is_empty(),
        serde_yaml::Value::Null => false,
        _ => true,
    });
    if !audience {
        missing.push(format!("the site's management audience (auth_audience, in group_vars/{site_group}/; a value from group_vars/all is not the site's own), which the dashboard's client is written with"));
    }
    // A vars.yml copied from the founder (tutorial 2) carries its audience as
    // a template of the dashboard's client id; with no client id of the site's
    // own, it resolves to the founder's audience, which the hub play refuses.
    let own_str = |k: &str| own.get(k).and_then(|v| v.as_str()).map(str::trim);
    let own_client = [
        format!("netbird-dashboard-{site}"),
        "netbird-dashboard-{{ site_id }}".to_string(),
    ];
    if own_str("auth_audience").is_some_and(|a| a.contains("netbird_dashboard_oidc_client_id"))
        && !own_str("netbird_dashboard_oidc_client_id")
            .is_some_and(|c| own_client.iter().any(|w| w == c))
    {
        missing.push(format!("a dashboard client id of its own: its auth_audience is built from netbird_dashboard_oidc_client_id, and without the site's own it is the founder's audience, which the hub refuses. Add netbird_dashboard_oidc_client_id: \"netbird-dashboard-{site}\" to group_vars/{site_group}/vars.yml before the site's first run"));
    }
    if !missing.is_empty() {
        return Err(goat_errors::coded("GB-476", format!("group_vars/{site_group}/ sets netbird_dashboard_read_only, and the read-only dashboard's client is written at the goatnet's hub: {node} lacks {}. Declare {}, or turn netbird_dashboard_read_only off at {site}. Nothing on the node was changed", missing.join("; "), if missing.len() == 1 { "it" } else { "them" })).into());
    }
    let Some((hub, hub_group)) = at_hub else {
        return Ok(());
    };
    let hub_word = sh_word(&hub);
    // The hub play's own checks, read-only, before the node changes: the hub
    // answers, has one admin writer, and holds no other site's audience or
    // site_id. The play ends after them, before any Hydra call; only this
    // invocation sets the switch, and phase 13 passes it false.
    let at = ev.iter().position(|x| x.n > 3).unwrap_or(ev.len());
    ev.insert(at, Phase {
        n: 3,
        kind: "GATE",
        label: format!("[read-only dashboard] the hub's checks for {site}'s dashboard client, read-only, before the node changes (dashboard-oidc-client-at-hub.yml, check only): the hub ({hub}, {hub_group}) answers and has one admin writer, and no other site's host declares {site}'s site_id or management audience. Nothing is written"),
        cmd: format!("cd '{r}/ops/ansible' && {{ {pre} {inv} dashboard-oidc-client-at-hub.yml -e target={hub_group} -e joining_site_group={site_group} -e expected_goatnet_hub={hub_word} -e dashboard_oidc_client_check_only=true || {{ echo 'GB-476: the hub refused the checks for the read-only dashboard client of {site} (above), or did not answer. Nothing on the node was changed'; exit 1; }}; }}"),
        writes: Vec::new(),
    });
    let p = |label: String, cmd: String| Phase {
        n: 13,
        kind: "A",
        label,
        cmd,
        writes: Vec::new(),
    };
    ev.push(p(
        format!("[read-only dashboard] {site}'s NetBird dashboard client, netbird-dashboard-<site_id>, a public client with {site}'s management audience, written at the goatnet's hub ({hub}, {hub_group}'s Hydra; dashboard-oidc-client-at-hub.yml)"),
        format!("cd '{r}/ops/ansible' && {pre} {inv} dashboard-oidc-client-at-hub.yml -e target={hub_group} -e joining_site_group={site_group} -e expected_goatnet_hub={hub_word} -e dashboard_oidc_client_check_only=false"),
    ));
    ev.push(p(
        "[read-only dashboard] the NetBird dashboard on the core node (dashboard-deploy.yml), limited to the node, read-only: it reaches management only through the read-only route, and signs in with the client the hub holds; the play writes none and reads no secret".to_string(),
        format!("cd '{r}/ops/ansible' && {pre} {inv} dashboard-deploy.yml -e target={site_group} -l {node} -e netbird_dashboard_read_only=true -e netbird_dashboard_oidc_client_at_hub=true -e 'netbird_dashboard_oidc_client_id=netbird-dashboard-{{{{ site_id }}}}' -e 'netbird_dashboard_oidc_audience={{{{ auth_audience }}}}'"),
    ));
    Ok(())
}

/// A site's Spock node name as spock-mesh-peering derives it from the site's
/// vars.yml: its `spock_node_name` when set, else `id` (its `site_id` with `-`
/// as `_`) plus `_a` when it declares `intra_site_pair: true`.
pub(crate) fn spock_node_name(vars: &Path, id: &str) -> String {
    let declared = gv_first(vars, "spock_node_name");
    if !declared.is_empty() && !declared.contains("{{") {
        return declared;
    }
    format!(
        "{id}{}",
        if gv_matches(vars, "intra_site_pair", "true") {
            "_a"
        } else {
            ""
        }
    )
}

/// The inventory group of the goatnet's hub: the site group
/// (`<site_id>_hosts`) whose site's Spock node name, derived as
/// spock-mesh-peering derives it ([`spock_node_name`]), is `hub`. None when
/// no group is.
pub(crate) fn hub_group(repo: &Path, hub: &str) -> Option<String> {
    let mut found: Vec<String> = std::fs::read_dir(repo.join("ops/ansible/group_vars"))
        .ok()?
        .flatten()
        .filter_map(|e| {
            let group = e.file_name().to_string_lossy().into_owned();
            let vars = e.path().join("vars.yml");
            let id = gv_first(&vars, "site_id").replace('-', "_");
            let name = spock_node_name(&vars, &id);
            (!id.is_empty() && group == format!("{id}_hosts") && name == hub).then_some(group)
        })
        .collect();
    found.sort();
    (found.len() == 1).then(|| found.remove(0))
}

/// The goatnet's hub, for a joining site's clients written at the hub (its
/// OIDC-gated surfaces and Grafana): every site group names the same hub;
/// join-node refuses an inventory that disagrees (GB-513, naming each file
/// and its value). `Ok(None)` when nothing names a hub; the caller says what
/// that leaves undone. `Some((hub, hub's group))` otherwise.
pub(super) fn goatnet_hub(cx: &Converge, what: &str) -> Result<Option<(String, String)>> {
    let Converge {
        repo,
        site_group,
        founder_group,
        ..
    } = *cx;
    let (site, node) = (cx.o.site, cx.o.node);
    let key = "goatnet_hub_site";
    let refuse = |why: String| -> anyhow::Error {
        goat_errors::coded("GB-513", format!("join-node writes {what} for {site} at the goatnet's hub, and every site group names the same hub; join-node refuses an inventory that disagrees: {why}. Correct {key} in the files named here. Nothing on the node was changed")).into()
    };
    let at = |g: &str| {
        if g == "all" {
            "group_vars/all".to_string()
        } else {
            format!("group_vars/{g}/")
        }
    };
    // A value as written: (its text, whether it is a plain literal). A tagged
    // value (`!vault`) or a list or mapping is not a literal.
    let shown = |v: &serde_yaml::Value| -> Option<(String, bool)> {
        match v {
            serde_yaml::Value::String(v) => Some((v.trim().to_string(), true)),
            serde_yaml::Value::Bool(b) => Some((b.to_string(), true)),
            serde_yaml::Value::Number(n) => Some((n.to_string(), true)),
            serde_yaml::Value::Null => None,
            serde_yaml::Value::Tagged(t) => Some((
                format!("a !{} value", t.tag.to_string().trim_start_matches('!')),
                false,
            )),
            _ => Some(("a list or mapping".to_string(), false)),
        }
        .filter(|(v, _)| !v.is_empty())
    };
    // A group's value; a file of its group_vars join-node cannot read refuses.
    let unread = |e: String| {
        if e.ends_with(crate::ansible_yaml::VAULT_ENCRYPTED) {
            refuse(format!(
                "{e}; join-node reads {key} only as a literal in an unencrypted file"
            ))
        } else {
            refuse(format!("{e}, so whether it names a hub cannot be read"))
        }
    };
    let raw = |g: &str| -> Result<Option<(String, bool)>> {
        let m = crate::ansible_yaml::group_vars(repo, g).map_err(unread)?;
        Ok(m.get(key).and_then(shown))
    };
    let exists = |g: &str| {
        let base = repo.join("ops/ansible/group_vars");
        ["", ".yml", ".yaml", ".json"]
            .iter()
            .any(|ext| base.join(format!("{g}{ext}")).exists())
    };
    let founder_says_joiner = || {
        crate::ansible_yaml::group_vars(repo, founder_group)
            .ok()
            .and_then(|m| m.get("goatnet_founder").cloned())
            .is_some_and(|v| !ansible_bool(&v))
    };
    let founder_fault = if founder_group.is_empty() {
        Some(format!("group_vars/{site_group}/ names no join_founder_site, so the founder's group is not known"))
    } else if founder_group == site_group {
        Some(format!(
            "the founder's group (join_founder_site) is {site}'s own group, {site_group}"
        ))
    } else if !exists(founder_group) {
        Some(format!(
            "the founder's group {founder_group} (join_founder_site) has no group_vars"
        ))
    } else if founder_says_joiner() {
        Some(format!("the founder's group {founder_group} (join_founder_site) declares goatnet_founder: false"))
    } else {
        None
    };
    // Who names a hub: group_vars/all and the founder's group (the hub's
    // source), the joining site, and every other site group.
    #[derive(PartialEq, Clone, Copy)]
    enum Who {
        Source,
        Joiner,
        Other,
    }
    let founder_ok = founder_fault.is_none();
    let who = |g: &str| {
        if g == "all" || (founder_ok && g == founder_group) {
            Some(Who::Source)
        } else if g == site_group {
            Some(Who::Joiner)
        } else if g != founder_group {
            Some(Who::Other)
        } else {
            None
        }
    };
    // The inventory files the run passes (`-i`), in its order.
    let files: Vec<String> = {
        let words: Vec<&str> = cx.inv.split_whitespace().collect();
        words
            .windows(2)
            .filter(|w| w[0] == "-i")
            .map(|w| w[1].trim_matches(['\'', '"']).to_string())
            .collect()
    };
    // Every group the run's inventory defines, with group_vars counted for
    // those only (a group_vars entry no inventory group has, such as
    // `_examples`, is not read by Ansible).
    let texts = targets::ini_texts(repo, &files)
        .map_err(|e| refuse(format!("{e}, so whether it names a hub cannot be read")))?;
    let mut groups = targets::ini_groups(&texts);
    groups.insert("all".to_string());
    groups.insert("ungrouped".to_string());
    let mut order: Vec<String> = vec![
        "all".to_string(),
        founder_group.to_string(),
        site_group.to_string(),
    ];
    order.extend(
        groups
            .iter()
            .filter(|g| *g != "all" && *g != founder_group && *g != site_group)
            .cloned(),
    );
    let mut said: Vec<(Who, String, String, bool)> = Vec::new();
    for g in order
        .iter()
        .filter(|g| !g.is_empty() && groups.contains(*g))
    {
        if let (Some(w), Some((v, lit))) = (who(g), raw(g)?) {
            said.push((w, at(g), v, lit));
        }
    }
    // Only group_vars/all and the founder's group_vars beside the playbook
    // are the hub's source; an inventory's own variables, and the group_vars
    // beside an inventory, must agree with it.
    let not_source = |w: Who| if w == Who::Source { Who::Other } else { w };
    for (g, v, file) in targets::ini_group_values(&texts, key) {
        if let Some(w) = who(&g).filter(|_| !v.is_empty()) {
            said.push((not_source(w), format!("{file} [{g}:vars]"), v, true));
        }
    }
    let shown_rel = |rel: &str| rel.strip_prefix("ops/ansible/").unwrap_or(rel).to_string();
    let last_set = |files: Vec<(String, serde_yaml::Mapping)>| {
        files.into_iter().rev().find_map(|(rel, m)| {
            m.get(key)
                .and_then(shown)
                .map(|(v, lit)| (shown_rel(&rel), v, lit))
        })
    };
    let mut beside: Vec<String> = Vec::new();
    for f in &files {
        let d = std::path::Path::new(f)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        if !d.is_empty() && !beside.contains(&d) {
            beside.push(d);
        }
    }
    for d in &beside {
        for g in order
            .iter()
            .filter(|g| !g.is_empty() && groups.contains(*g))
        {
            let Some(w) = who(g) else { continue };
            if let Some((file, v, lit)) = last_set(
                crate::ansible_yaml::vars_by_file(repo, &format!("{d}/group_vars"), g)
                    .map_err(unread)?,
            ) {
                said.push((not_source(w), file, v, lit));
            }
        }
        if let Some((file, v, lit)) = last_set(
            crate::ansible_yaml::vars_by_file(repo, &format!("{d}/host_vars"), node)
                .map_err(unread)?,
        ) {
            said.push((Who::Joiner, file, v, lit));
        }
    }
    // The node's own values: its host_vars, and its line in each inventory.
    for (rel, m) in crate::ansible_yaml::vars_by_file(repo, "host_vars", node).map_err(unread)? {
        if let Some((v, lit)) = m.get(key).and_then(shown) {
            said.push((
                Who::Joiner,
                rel.strip_prefix("ops/ansible/").unwrap_or(&rel).to_string(),
                v,
                lit,
            ));
        }
    }
    for (v, file) in targets::ini_host_values(&texts, node, key) {
        if !v.is_empty() {
            said.push((Who::Joiner, file, v, true));
        }
    }
    if let Some((_, file, v, _)) = said
        .iter()
        .find(|(_, _, v, lit)| !lit || v.contains("{{") || v.contains("{%"))
    {
        return Err(refuse(format!(
            "{file} sets {key} to {v}, which is not a plain value; it must be a literal site name"
        )));
    }
    let says = |v: &[&(Who, String, String, bool)]| {
        v.iter()
            .map(|(_, w, h, _)| format!("{w} says {h}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let source: Vec<&(Who, String, String, bool)> =
        said.iter().filter(|(w, ..)| *w == Who::Source).collect();
    let rest: Vec<&(Who, String, String, bool)> =
        said.iter().filter(|(w, ..)| *w != Who::Source).collect();
    let Some(hub) = source.first().map(|(_, _, h, _)| h.clone()) else {
        if said.is_empty() {
            return Ok(None);
        }
        let fault = founder_fault.map(|f| format!(" ({f})")).unwrap_or_default();
        let at_founder = if founder_group.is_empty() {
            "the founder's group".to_string()
        } else {
            at(founder_group)
        };
        return Err(refuse(format!(
            "the hub is named by {} or {at_founder}{fault}, and neither names one; {}",
            at("all"),
            says(&rest)
        )));
    };
    if source.iter().any(|(_, _, h, _)| *h != hub) {
        return Err(refuse(says(&source)));
    }
    if let Some(f) = founder_fault {
        return Err(refuse(format!("{}, and {f}", says(&source))));
    }
    let wrong: Vec<&(Who, String, String, bool)> =
        rest.into_iter().filter(|(_, _, h, _)| *h != hub).collect();
    if !wrong.is_empty() {
        return Err(refuse(format!("{}, and {}", says(&source), says(&wrong))));
    }
    let Some(hub_at) = hub_group(repo, &hub) else {
        return Err(refuse(format!(
            "{} names {hub}, and no <site_id>_hosts group of the inventory is that Spock node",
            says(&source)
        )));
    };
    if hub_at == site_group {
        return Err(refuse(format!(
            "{key} names {hub}, which is {site}'s own group ({site_group})"
        )));
    }
    Ok(Some((hub, hub_at)))
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    /// An obs node's phase 13 baseline leg runs only what phase 5 of the same
    /// run did not: phase 5 has already run the site cache client, the disk
    /// encryption, the baseline and the encryption again on this node, with
    /// the same values, and nothing between them reboots it. The rest (the
    /// tang server) still runs; a run that starts after phase 5 runs the whole
    /// leg, as before.
    #[test]
    fn an_obs_nodes_baseline_leg_runs_only_what_phase_5_did_not() {
        let t = joiner_checkout();
        let acl = t.path().join("ops/ansible");
        std::fs::write(acl.join("netbird_acl_taxonomy.yml"), "netbird_acl_taxonomy:\n  zagros:\n    site_prefix: ZG\n    groups:\n    - suffix: INFRA\n    - suffix: PLATFORM-ADMIN\n").unwrap();
        std::fs::write(acl.join("netbird_acl_matrix.yml"), "netbird_acl_matrix:\n  zagros:\n    site_prefix: ZG\n    rules:\n    - {name: in, sources: [PLATFORM-ADMIN], destinations: [INFRA], protocol: all, action: accept, bidirectional: false}\n").unwrap();
        std::fs::write(acl.join("utility-host-bootstrap.yml"), "---\n").unwrap();
        fn leg(ph: &[Phase]) -> &Phase {
            ph.iter()
                .find(|p| p.n == 13 && p.label.contains("baseline + LUKS"))
                .expect("the obs baseline leg")
        }
        let plays = |cmd: &str| -> Vec<String> {
            cmd.split_whitespace()
                .filter(|w| w.ends_with(".yml"))
                .map(String::from)
                .collect()
        };
        let o = opts("zagros", "obs", "zagros");
        let ph = plan(t.path(), &o).unwrap();
        let ran5: Vec<String> = ph
            .iter()
            .filter(|p| p.n == 5 && p.kind == "A")
            .flat_map(|p| plays(&p.cmd))
            .collect();
        assert!(
            ran5.iter().any(|p| p == "mgmt-host-baseline.yml"),
            "{ran5:?}"
        );
        let from6 = plan(t.path(), &Options { from: 6, ..o }).unwrap();
        let full = leg(&from6);
        let whole = plays(&full.cmd);
        assert!(
            whole.iter().any(|p| p == "mgmt-host-baseline.yml")
                && whole.iter().any(|p| p == "tang-server.yml"),
            "from 6, the whole leg: {}",
            full.cmd
        );
        let once = leg(&ph);
        let left = plays(&once.cmd);
        assert!(
            left.iter().any(|p| p == "tang-server.yml"),
            "what phase 5 did not run still runs: {}",
            once.cmd
        );
        for p in &ran5 {
            assert!(
                !left.contains(p),
                "{p} ran in phase 5 of this run and runs again: {}",
                once.cmd
            );
        }
        assert_eq!(
            left.len() + whole.iter().filter(|p| ran5.contains(p)).count(),
            whole.len(),
            "only phase 5's plays are dropped: {} / {}",
            once.cmd,
            full.cmd
        );
        assert!(
            once.label.contains("phase 5"),
            "the row says why: {}",
            once.label
        );
    }

    /// Gate row I3, a single-host joiner's obs stack: with no `has_obs_host:
    /// true`, the core run's last phase-13 step runs `obs.yml` on the node,
    /// once `obs_colocated_site_zones` is declared. With no hub the goatnet
    /// names, Grafana is off: Prometheus, Alertmanager and the exporters count
    /// as built, and Grafana is named with gate row I3. Without the declaration
    /// the step is a SKIP that names it, and the four are named. A site with
    /// its own obs host gets no such step.
    #[test]
    fn a_single_host_joiner_runs_its_obs_stack_with_grafana_off() {
        let t = joiner_checkout();
        let gv = t
            .path()
            .join("ops/ansible/group_vars/zagros_b_hosts/vars.yml");
        let text = std::fs::read_to_string(&gv).unwrap();
        fake_model(
            t.path(),
            r#"{
                "prometheus": {"present": true, "class": "obs", "hosts": ["node-x"]},
                "alertmanager": {"present": true, "class": "obs", "hosts": ["node-x"]},
                "grafana": {"present": true, "class": "obs", "hosts": ["node-x"]},
                "obs-exporters": {"present": true, "class": "obs", "hosts": ["node-x"]}
            }"#,
        );
        let o = opts("zagros-b", "core", "zagros");
        let i3 = |svc: &str| {
            format!("{svc} \u{2014} declared at node-x, and no join-node step builds it yet (gate row I3)")
        };

        // Not declared: a SKIP that names the declaration, and all four named.
        let ph = plan(t.path(), &o).unwrap();
        let skip = ph
            .iter()
            .find(|p| p.label.starts_with("[obs, single-host]"))
            .unwrap();
        assert_eq!(skip.kind, "SKIP");
        assert!(
            skip.label.contains("obs_colocated_site_zones") && skip.label.contains("--from 13"),
            "{}",
            skip.label
        );
        assert!(
            !ph.iter()
                .any(|p| p.kind == "A" && p.cmd.contains(" obs.yml ")),
            "no obs.yml step without the declaration"
        );
        assert_eq!(
            not_run_rows(t.path(), &o),
            ["prometheus", "alertmanager", "grafana", "obs-exporters"]
                .map(i3)
                .to_vec()
        );

        // Declared: the step runs obs.yml on the node, Grafana off, last in phase 13.
        std::fs::write(
            &gv,
            format!("{text}obs_colocated_site_zones:\n  zagros-b: zagros.example.org\n"),
        )
        .unwrap();
        let ph = plan(t.path(), &o).unwrap();
        let last13 = ph.iter().rfind(|p| p.n == 13).unwrap();
        assert_eq!(last13.kind, "A");
        assert!(
            last13.label.starts_with("[obs, single-host]")
                && last13.label.contains("ZAGROS_B_POSTGRES_EXPORTER_PASS"),
            "{}",
            last13.label
        );
        assert!(
            last13
                .cmd
                .contains("obs.yml -e target=zagros_b_hosts -l node-x -e grafana_enabled=false"),
            "{}",
            last13.cmd
        );
        assert!(
            last13.cmd.contains("lookup(\"env\", \"ZAGROS_B_PG_PASS\")"),
            "{}",
            last13.cmd
        );
        assert_eq!(not_run_rows(t.path(), &o), vec![i3("grafana")]);

        // A site with its own obs host: no obs.yml step on the core node.
        std::fs::write(&gv, format!("{text}has_obs_host: true\nobs_colocated_site_zones:\n  zagros-b: zagros.example.org\n")).unwrap();
        let ph = plan(t.path(), &o).unwrap();
        assert!(
            !ph.iter().any(|p| p.label.starts_with("[obs, single-host]")),
            "a site with an obs host gets no single-host obs step"
        );
    }

    /// Gate row I3, Grafana at a single-host joiner: its OAuth2 client is a
    /// Hydra client, which only the goatnet's hub writes (write inventory
    /// K15). Once the goatnet names its hub and a group of the inventory is
    /// that hub, the core run writes the site's client, `grafana-<site_id>`,
    /// at the hub's Hydra, then runs `obs.yml` with Grafana on and no client
    /// write of its own; Grafana counts as built, and its two credentials are
    /// required in phase 3 (GB-472). Every site group names the same hub;
    /// join-node refuses an inventory that disagrees (GB-513): a hub no group
    /// is, the joining site as the hub, or a joining site whose hub differs
    /// from group_vars/all's. No group naming a hub leaves Grafana off and
    /// named; a site that turns Grafana off gets no client and names nothing.
    #[test]
    fn a_single_host_joiners_grafana_takes_its_client_from_the_hub() {
        let t = joiner_checkout();
        let gvd = t.path().join("ops/ansible/group_vars");
        let gv = gvd.join("zagros_b_hosts/vars.yml");
        let text = format!(
            "{}obs_colocated_site_zones:\n  zagros-b: zagros.example.org\nsite_id: zagros-b\n",
            std::fs::read_to_string(&gv).unwrap()
        );
        std::fs::create_dir_all(gvd.join("zagros_hosts")).unwrap();
        // No zone for the founder: its SPIRE trust domain is not read, so the
        // two sites' federation (D2, its own test) is not judged here.
        std::fs::write(gvd.join("zagros_hosts/vars.yml"), "site_id: zagros\n").unwrap();
        fake_model(
            t.path(),
            r#"{
                "prometheus": {"present": true, "class": "obs", "hosts": ["node-x"]},
                "alertmanager": {"present": true, "class": "obs", "hosts": ["node-x"]},
                "grafana": {"present": true, "class": "obs", "hosts": ["node-x"]},
                "obs-exporters": {"present": true, "class": "obs", "hosts": ["node-x"]}
            }"#,
        );
        let o = opts("zagros-b", "core", "zagros");
        let i3 = |svc: &str| {
            format!("{svc} \u{2014} declared at node-x, and no join-node step builds it yet (gate row I3)")
        };
        fn obs_steps(ph: &[Phase]) -> Vec<&Phase> {
            ph.iter()
                .filter(|p| p.n == 13 && p.label.starts_with("[obs, single-host]"))
                .collect()
        }

        // The hub is zagros, named in group_vars/all: the client at its
        // Hydra, then obs.yml with Grafana on.
        let all = gvd.join("all.yml");
        std::fs::write(&gv, &text).unwrap();
        std::fs::write(&all, "goatnet_hub_site: zagros\n").unwrap();
        let ph = plan(t.path(), &o).unwrap();
        let steps = obs_steps(&ph);
        assert_eq!(
            steps.len(),
            2,
            "{:#?}",
            steps.iter().map(|p| &p.label).collect::<Vec<_>>()
        );
        assert!(steps[0].cmd.ends_with("grafana-oidc-client-at-hub.yml -e target=zagros_hosts -e joining_site_group=zagros_b_hosts -e joining_site_id=zagros-b -e expected_goatnet_hub=zagros"), "{}", steps[0].cmd);
        assert!(steps[0].label.contains("hub (zagros"), "{}", steps[0].label);
        assert!(steps[1].cmd.contains("obs.yml -e target=zagros_b_hosts -l node-x -e obs_grafana_oidc_client_at_hub=true -e 'obs_grafana_oidc_client_id=grafana-{{ site_id }}'"), "{}", steps[1].cmd);
        assert!(
            !steps[1].cmd.contains("grafana_enabled=false"),
            "{}",
            steps[1].cmd
        );
        assert_eq!(
            ph.iter().rfind(|p| p.n == 13).unwrap().cmd,
            steps[1].cmd,
            "obs.yml is phase 13's last step"
        );
        // Each with the length obs.yml and the hub play require, so a short
        // one stops the run in phase 3, before the node changes.
        for (env, min) in [
            ("ZAGROS_B_GRAFANA_ADMIN_PASS", 16),
            ("ZAGROS_B_GRAFANA_OIDC_CLIENT_SECRET", 32),
        ] {
            let g = ph
                .iter()
                .find(|p| p.kind == "GATE" && p.label.contains(env))
                .unwrap_or_else(|| panic!("no gate for {env}"));
            assert_eq!(g.n, 3, "{}", g.label);
            assert!(
                g.cmd.contains(&format!("require-secret.sh' GB-472 {env} ")),
                "{}",
                g.cmd
            );
            assert!(g.cmd.ends_with(&format!("' {min}")), "{}", g.cmd);
            assert!(
                g.label.contains(&format!("at least {min} characters")),
                "{}",
                g.label
            );
        }
        assert!(
            not_run_rows(t.path(), &o)
                .iter()
                .all(|d| !d.starts_with("grafana ")),
            "{:#?}",
            not_run_rows(t.path(), &o)
        );

        let refused = |why: &str| {
            let Err(e) = plan(t.path(), &o) else {
                panic!("{why}: the plan is refused")
            };
            assert_eq!(
                e.downcast_ref::<goat_errors::Coded>()
                    .map(|c| c.code.as_str()),
                Some("GB-513"),
                "{why}: {e}"
            );
            let e = e.to_string();
            assert!(e.contains("every site group names the same hub; join-node refuses an inventory that disagrees"), "{why}: {e}");
            e
        };
        // A hub no group of the inventory is: refused.
        std::fs::write(&all, "goatnet_hub_site: elsewhere\n").unwrap();
        refused("no group is the hub");

        // An intra-site pair hub is named <site>_a; a plain site of that id is not it.
        std::fs::write(
            gvd.join("zagros_hosts/vars.yml"),
            "site_id: zagros\nintra_site_pair: true\n",
        )
        .unwrap();
        std::fs::write(&all, "goatnet_hub_site: zagros_a\n").unwrap();
        assert!(obs_steps(&plan(t.path(), &o).unwrap())[0]
            .cmd
            .contains("target=zagros_hosts"));
        std::fs::write(&all, "goatnet_hub_site: zagros\n").unwrap();
        refused("zagros is not the pair's node name");
        // A pair that declares its node's name keeps it (GB-644): zagros, not zagros_a.
        std::fs::write(
            gvd.join("zagros_hosts/vars.yml"),
            "site_id: zagros\nintra_site_pair: true\nspock_node_name: zagros\n",
        )
        .unwrap();
        assert!(obs_steps(&plan(t.path(), &o).unwrap())[0]
            .cmd
            .contains("target=zagros_hosts"));
        std::fs::write(&all, "goatnet_hub_site: zagros_a\n").unwrap();
        refused("zagros_a is not the declared node name");
        std::fs::write(gvd.join("zagros_hosts/vars.yml"), "site_id: zagros\n").unwrap();

        // group_vars/all names the joining site, or the joining site names
        // itself alone: refused.
        std::fs::write(&all, "goatnet_hub_site: zagros_b\n").unwrap();
        assert!(refused("all names the joiner").contains("zagros-b's own group (zagros_b_hosts)"));
        std::fs::remove_file(&all).unwrap();
        std::fs::write(&gv, format!("{text}goatnet_hub_site: zagros_b\n")).unwrap();
        assert!(
            refused("the joiner names itself").contains("group_vars/zagros_b_hosts/ says zagros_b")
        );
        // The joining site names another hub than group_vars/all: refused.
        std::fs::write(&all, "goatnet_hub_site: zagros\n").unwrap();
        assert!(refused("the joiner disagrees")
            .contains("group_vars/all says zagros, and group_vars/zagros_b_hosts/ says zagros_b"));
        // The founder's group alone names the hub, and the joiner agrees.
        std::fs::remove_file(&all).unwrap();
        std::fs::write(
            gvd.join("zagros_hosts/hub.yml"),
            "goatnet_hub_site: zagros\n",
        )
        .unwrap();
        std::fs::write(&gv, format!("{text}goatnet_hub_site: zagros\n")).unwrap();
        assert_eq!(obs_steps(&plan(t.path(), &o).unwrap()).len(), 2);
        std::fs::remove_file(gvd.join("zagros_hosts/hub.yml")).unwrap();
        std::fs::write(&gv, &text).unwrap();
        // No group names a hub: Grafana off and named, no client, no gate.
        let ph = plan(t.path(), &o).unwrap();
        let steps = obs_steps(&ph);
        assert_eq!(
            steps.len(),
            1,
            "{:#?}",
            steps.iter().map(|p| &p.label).collect::<Vec<_>>()
        );
        assert!(
            steps[0].cmd.contains(" obs.yml ") && steps[0].cmd.contains("-e grafana_enabled=false"),
            "{}",
            steps[0].cmd
        );
        assert!(
            steps[0].label.contains("names no hub (goatnet_hub_site)"),
            "{}",
            steps[0].label
        );
        assert!(!ph
            .iter()
            .any(|p| p.label.contains("GRAFANA_OIDC_CLIENT_SECRET")));
        assert_eq!(not_run_rows(t.path(), &o), vec![i3("grafana")]);

        // Grafana turned off at the site: no client, no gate.
        std::fs::write(&all, "goatnet_hub_site: zagros\n").unwrap();
        std::fs::write(&gv, format!("{text}grafana_enabled: false\n")).unwrap();
        let ph = plan(t.path(), &o).unwrap();
        let steps = obs_steps(&ph);
        assert_eq!(
            steps.len(),
            1,
            "{:#?}",
            steps.iter().map(|p| &p.label).collect::<Vec<_>>()
        );
        assert!(
            steps[0].cmd.contains("-e grafana_enabled=false")
                && !ph
                    .iter()
                    .any(|p| p.cmd.contains("grafana-oidc-client-at-hub.yml")),
            "{}",
            steps[0].cmd
        );
        assert!(!ph
            .iter()
            .any(|p| p.label.contains("GRAFANA_OIDC_CLIENT_SECRET")));
    }

    /// Gate rows I3 and I1: a joining site that runs the read-only NetBird
    /// dashboard (`netbird_dashboard_read_only`; mesh-change-control.md §2).
    /// The end-state model then marks the dashboard present with no gap, and
    /// the core run writes the site's public client, `netbird-dashboard-<site_id>`,
    /// at the hub's Hydra (a Hydra client is a hub-only write, write inventory
    /// K15), then runs `dashboard-deploy.yml` on the node, read-only, with the
    /// client at the hub and the site's management audience. It reads no
    /// secret. The run is refused before any phase (GB-476) when the goatnet
    /// names no hub a group of the inventory is, the site declares no
    /// `auth_audience`, or the site is the hub.
    #[test]
    fn a_read_only_joiner_takes_its_dashboard_client_from_the_hub() {
        let t = joiner_checkout();
        let gvd = t.path().join("ops/ansible/group_vars");
        let gv = gvd.join("zagros_b_hosts/vars.yml");
        let base = format!(
            "{}site_id: zagros-b\n",
            std::fs::read_to_string(&gv).unwrap()
        );
        std::fs::create_dir_all(gvd.join("zagros_hosts")).unwrap();
        // No zone for the founder: its SPIRE trust domain is not read, so SPIRE
        // federation (D2, judged elsewhere) is not judged here.
        std::fs::write(gvd.join("zagros_hosts/vars.yml"), "site_id: zagros\n").unwrap();
        // The hub, as the founder's group names it.
        std::fs::write(
            gvd.join("zagros_hosts/hub.yml"),
            "goatnet_hub_site: zagros\n",
        )
        .unwrap();
        fake_model(
            t.path(),
            r#"{"netbird-dashboard": {"present": true, "class": "mgmt", "hosts": ["node-x"], "gap": null}}"#,
        );
        let o = opts("zagros-b", "core", "zagros");
        fn steps(ph: &[Phase]) -> Vec<&Phase> {
            ph.iter()
                .filter(|p| p.n == 13 && p.label.starts_with("[read-only dashboard]"))
                .collect()
        }
        let ro = format!("{base}netbird_dashboard_read_only: true\nauth_audience: zagros-b-mgmt\n");

        // The hub is zagros: the client at its Hydra, then the dashboard, read-only.
        std::fs::write(&gv, format!("{ro}goatnet_hub_site: zagros\n")).unwrap();
        let ph = plan(t.path(), &o).unwrap();
        let st = steps(&ph);
        assert_eq!(
            st.len(),
            2,
            "{:#?}",
            st.iter().map(|p| &p.label).collect::<Vec<_>>()
        );
        assert!(st[0].cmd.ends_with("dashboard-oidc-client-at-hub.yml -e target=zagros_hosts -e joining_site_group=zagros_b_hosts -e expected_goatnet_hub=zagros -e dashboard_oidc_client_check_only=false"), "{}", st[0].cmd);
        assert!(
            st[0].label.contains("hub (zagros")
                && st[0].label.contains("netbird-dashboard-<site_id>"),
            "{}",
            st[0].label
        );
        assert!(
            st[1].cmd.contains("dashboard-deploy.yml -e target=zagros_b_hosts -l node-x -e netbird_dashboard_read_only=true -e netbird_dashboard_oidc_client_at_hub=true -e 'netbird_dashboard_oidc_client_id=netbird-dashboard-{{ site_id }}' -e 'netbird_dashboard_oidc_audience={{ auth_audience }}'"),
            "{}",
            st[1].cmd
        );
        assert!(
            !ph.iter()
                .any(|p| p.cmd.contains("DASHBOARD_OIDC_CLIENT_SECRET")
                    || p.label.contains("DASHBOARD_OIDC_CLIENT_SECRET")),
            "a public client reads no secret"
        );
        assert!(
            not_run_rows(t.path(), &o)
                .iter()
                .all(|d| !d.starts_with("netbird-dashboard ")),
            "{:#?}",
            not_run_rows(t.path(), &o)
        );

        // Phase 3 runs the hub play's checks alone, before the node changes;
        // phase 13 passes the switch false, whatever group_vars say.
        let check = ph
            .iter()
            .find(|p| p.n == 3 && p.label.starts_with("[read-only dashboard]"))
            .expect("phase 3 runs the hub's checks");
        assert_eq!(check.kind, "GATE");
        assert!(check.cmd.contains("dashboard-oidc-client-at-hub.yml -e target=zagros_hosts -e joining_site_group=zagros_b_hosts -e expected_goatnet_hub=zagros -e dashboard_oidc_client_check_only=true ||"), "{}", check.cmd);
        assert!(check.cmd.contains("echo 'GB-476: "), "{}", check.cmd);
        assert_eq!(
            ph.iter()
                .filter(|p| p.cmd.contains("dashboard_oidc_client_check_only=true"))
                .count(),
            1
        );

        // The switch is read as Ansible's bool reads it (ansible-core 2.20).
        for (flag, on) in [
            ("True", true),
            ("yes", true),
            ("\"true\"", true),
            ("on", true),
            ("1", true),
            ("1.0", true),
            ("TRUE", true),
            ("false", false),
            ("no", false),
            ("0", false),
            ("off", false),
            ("''", false),
            ("y", false),
            ("t", false),
            ("\"  true  \"", false),
        ] {
            std::fs::write(&gv, format!("{base}netbird_dashboard_read_only: {flag}\nauth_audience: zagros-b-mgmt\ngoatnet_hub_site: zagros\n")).unwrap();
            assert_eq!(
                steps(&plan(t.path(), &o).unwrap()).len(),
                if on { 2 } else { 0 },
                "netbird_dashboard_read_only: {flag}"
            );
        }
        // As Ansible reads the group's vars: a second file of the group, a key the
        // file repeats (the last wins), and group_vars/all.yml under the group.
        // A repeated key keeps its last value.
        let all_yml = gvd.join("all.yml");
        let second = gvd.join("zagros_b_hosts/dashboard.yml");
        for (vars, second_file, all_file, want) in [
            (format!("{base}auth_audience: zagros-b-mgmt\ngoatnet_hub_site: zagros\n"), "netbird_dashboard_read_only: true\n", "", Some(2)),
            (format!("{base}netbird_dashboard_read_only: false\nauth_audience: zagros-b-mgmt\ngoatnet_hub_site: zagros\nnetbird_dashboard_read_only: true\n"), "", "", Some(2)),
            (format!("{base}netbird_dashboard_read_only: true\nauth_audience: zagros-b-mgmt\ngoatnet_hub_site: zagros\nnetbird_dashboard_read_only: false\n"), "", "", Some(0)),
            (format!("{base}auth_audience: zagros-b-mgmt\ngoatnet_hub_site: zagros\n"), "", "netbird_dashboard_read_only: true\n", Some(2)),
            (format!("{base}netbird_dashboard_read_only: false\nauth_audience: zagros-b-mgmt\ngoatnet_hub_site: zagros\n"), "", "netbird_dashboard_read_only: true\n", Some(0)),
        ] {
            std::fs::write(&gv, &vars).unwrap();
            std::fs::write(&second, second_file).unwrap();
            std::fs::write(&all_yml, all_file).unwrap();
            let what = format!("{vars}\n--- dashboard.yml\n{second_file}--- all.yml\n{all_file}");
            match (plan(t.path(), &o), want) {
                (Ok(ph), Some(n)) => assert_eq!(steps(&ph).len(), n, "{what}"),
                (Err(e), None) => assert!(e.to_string().contains("duplicate entry"), "{what}: {e}"),
                (r, w) => panic!("{what}: {:?} for {w:?}", r.map(|ph| steps(&ph).len())),
            }
        }
        std::fs::remove_file(&second).unwrap();
        std::fs::write(&all_yml, "").unwrap();

        // Refused before any phase: no hub a group is, no audience, the site is the hub,
        // an audience only group_vars/all declares (not the site's own). An audience
        // another group declares too is the hub's phase-3 check's to refuse.
        let all = gvd.join("all");
        std::fs::create_dir_all(&all).unwrap();
        for (vars, all_vars, hub_vars, what, code) in [
            (
                format!("{ro}goatnet_hub_site: elsewhere\n"),
                "",
                "",
                "goatnet_hub_site",
                "GB-513",
            ),
            (
                format!("{base}netbird_dashboard_read_only: true\ngoatnet_hub_site: zagros\n"),
                "",
                "",
                "auth_audience",
                "GB-476",
            ),
            (
                format!("{ro}goatnet_hub_site: zagros_b\n"),
                "",
                "",
                "group_vars/zagros_b_hosts/ says zagros_b",
                "GB-513",
            ),
            (
                format!("{base}netbird_dashboard_read_only: true\ngoatnet_hub_site: zagros\n"),
                "auth_audience: zagros-b-mgmt\n",
                "",
                "auth_audience",
                "GB-476",
            ),
        ] {
            std::fs::write(&gv, &vars).unwrap();
            std::fs::write(all.join("zz-audience.yml"), all_vars).unwrap();
            std::fs::write(
                gvd.join("zagros_hosts/vars.yml"),
                format!("site_id: zagros\n{hub_vars}"),
            )
            .unwrap();
            let Err(err) = plan(t.path(), &o) else {
                panic!("{what}: the plan was made")
            };
            assert_eq!(
                err.downcast_ref::<goat_errors::Coded>()
                    .map(|c| c.code.as_str()),
                Some(code),
                "{what}: {err}"
            );
            let err = err.to_string();
            assert!(
                err.contains(what) && err.contains("Nothing on the node was changed"),
                "{what}: {err}"
            );
        }

        std::fs::write(all.join("zz-audience.yml"), "").unwrap();
        std::fs::write(gvd.join("zagros_hosts/vars.yml"), "site_id: zagros\n").unwrap();

        // Without the flag: no step; the model's gap names it.
        std::fs::write(
            &gv,
            format!("{base}auth_audience: zagros-b-mgmt\ngoatnet_hub_site: zagros\n"),
        )
        .unwrap();
        assert!(steps(&plan(t.path(), &o).unwrap()).is_empty());
    }

    /// The read-only dashboard's client takes its hub as the OIDC surfaces and
    /// Grafana do: every site group names the same hub, the joining site
    /// never names itself, and each run of the hub play is told that hub.
    /// A joiner whose vars.yml is a copy of the founder's (tutorial 2, item 1)
    /// carries the founder's audience template, auth_audience: "{{
    /// netbird_dashboard_oidc_client_id | default('netbird-dashboard') }}": with
    /// no client id of its own it resolves to the founder's audience, and the
    /// hub play refuses it. The run is refused before any phase (GB-476),
    /// naming the line to add; with the site's own client id it plans.
    #[test]
    fn a_read_only_joiner_with_the_founders_audience_template_names_its_own_client_id() {
        let t = joiner_checkout();
        let gvd = t.path().join("ops/ansible/group_vars");
        let gv = gvd.join("zagros_b_hosts/vars.yml");
        let base = format!(
            "{}site_id: zagros-b\n",
            std::fs::read_to_string(&gv).unwrap()
        );
        std::fs::create_dir_all(gvd.join("zagros_hosts")).unwrap();
        std::fs::write(gvd.join("zagros_hosts/vars.yml"), "site_id: zagros\n").unwrap();
        std::fs::write(
            gvd.join("zagros_hosts/hub.yml"),
            "goatnet_hub_site: zagros\n",
        )
        .unwrap();
        fake_model(
            t.path(),
            r#"{"netbird-dashboard": {"present": true, "class": "mgmt", "hosts": ["node-x"], "gap": null}}"#,
        );
        let o = opts("zagros-b", "core", "zagros");
        let copied = format!("{base}netbird_dashboard_read_only: true\ngoatnet_hub_site: zagros\nauth_audience: \"{{{{ netbird_dashboard_oidc_client_id | default('netbird-dashboard') }}}}\"\n");
        std::fs::write(&gv, &copied).unwrap();
        let Err(e) = plan(t.path(), &o) else {
            panic!("the founder's audience is refused")
        };
        assert_eq!(
            e.downcast_ref::<goat_errors::Coded>()
                .map(|c| c.code.as_str()),
            Some("GB-476"),
            "{e}"
        );
        let e = e.to_string();
        assert!(
            e.contains("netbird_dashboard_oidc_client_id: \"netbird-dashboard-zagros-b\""),
            "{e}"
        );
        for own in [
            "netbird-dashboard-zagros-b",
            "netbird-dashboard-{{ site_id }}",
        ] {
            std::fs::write(
                &gv,
                format!("{copied}netbird_dashboard_oidc_client_id: \"{own}\"\n"),
            )
            .unwrap();
            assert!(plan(t.path(), &o).is_ok(), "{own}");
        }
        // Another site's client id is not the site's own.
        std::fs::write(
            &gv,
            format!("{copied}netbird_dashboard_oidc_client_id: netbird-dashboard\n"),
        )
        .unwrap();
        assert!(plan(t.path(), &o).is_err());
    }

    #[test]
    fn a_read_only_dashboard_takes_the_hub_every_site_group_names() {
        let t = joiner_checkout();
        let gvd = t.path().join("ops/ansible/group_vars");
        let gv = gvd.join("zagros_b_hosts/vars.yml");
        let ro = format!("{}site_id: zagros-b\nnetbird_dashboard_read_only: true\nauth_audience: zagros-b-mgmt\n", std::fs::read_to_string(&gv).unwrap());
        std::fs::write(gvd.join("zagros_hosts/vars.yml"), "site_id: zagros\n").unwrap();
        fake_model(
            t.path(),
            r#"{"netbird-dashboard": {"present": true, "class": "mgmt", "hosts": ["node-x"], "gap": null}}"#,
        );
        let o = opts("zagros-b", "core", "zagros");
        let refused = |why: &str, words: &[&str]| {
            let Err(e) = plan(t.path(), &o) else {
                panic!("{why}: the plan was made")
            };
            assert_eq!(
                e.downcast_ref::<goat_errors::Coded>()
                    .map(|c| c.code.as_str()),
                Some("GB-513"),
                "{why}: {e}"
            );
            let e = e.to_string();
            assert!(e.contains("every site group names the same hub; join-node refuses an inventory that disagrees"), "{why}: {e}");
            for w in words {
                assert!(e.contains(w), "{why}: {w} not in {e}");
            }
        };
        // Consistent: the founder's group and the joining site name zagros.
        std::fs::write(
            gvd.join("zagros_hosts/hub.yml"),
            "goatnet_hub_site: zagros\n",
        )
        .unwrap();
        std::fs::write(&gv, format!("{ro}goatnet_hub_site: zagros\n")).unwrap();
        let ph = plan(t.path(), &o).unwrap();
        let runs: Vec<&Phase> = ph
            .iter()
            .filter(|p| p.cmd.contains("dashboard-oidc-client-at-hub.yml"))
            .collect();
        let cmds: Vec<&String> = runs.iter().map(|p| &p.cmd).collect();
        assert_eq!(cmds.len(), 2, "{cmds:#?}");
        assert!(
            cmds.iter()
                .all(|c| c.contains("-e expected_goatnet_hub=zagros")),
            "{cmds:#?}"
        );
        // The joining site names itself the hub.
        std::fs::write(&gv, format!("{ro}goatnet_hub_site: zagros_b\n")).unwrap();
        refused(
            "the joiner names itself",
            &["group_vars/zagros_b_hosts/ says zagros_b"],
        );
        // Another site group disagrees.
        std::fs::write(&gv, format!("{ro}goatnet_hub_site: zagros\n")).unwrap();
        std::fs::write(
            t.path().join("ops/ansible/inventory/mgmt-hosts.ini"),
            "[zagros_b_hosts]\ncore-b\n[zagros_hosts]\ncore-a\n[zagros_c_hosts]\ncore-c\n",
        )
        .unwrap();
        std::fs::create_dir_all(gvd.join("zagros_c_hosts")).unwrap();
        std::fs::write(
            gvd.join("zagros_c_hosts/hub.yml"),
            "goatnet_hub_site: zagros_c\n",
        )
        .unwrap();
        refused(
            "another site group disagrees",
            &["group_vars/zagros_c_hosts/ says zagros_c"],
        );
    }

    /// At a joiner site an obs node skips the utility leg (the state of record
    /// stays with the founder) and says why; a founder site's obs node runs it.
    #[test]
    fn a_joiner_obs_node_skips_the_state_of_record_leg() {
        let t = joiner_checkout();
        let ph = plan(t.path(), &opts("zagros-b", "obs", "zagros")).unwrap();
        assert!(
            ph.iter().all(|p| !p.cmd.contains("ansible-preflight.sh")
                || !p.cmd.contains("utility-host-bootstrap.yml")),
            "a joiner never runs the utility play"
        );
        let skip = ph
            .iter()
            .find(|p| p.kind == "SKIP" && p.n != 5)
            .expect("a SKIP line for the utility leg");
        assert!(
            skip.label
                .contains("state of record stays with the founder zagros"),
            "{}",
            skip.label
        );
        assert!(ph.iter().any(|p| p
            .cmd
            .contains("obs-host-bootstrap.yml -e target=zagros_b_obs_hosts")));

        let gv = t.path().join("ops/ansible/group_vars/zagros_hosts");
        std::fs::create_dir_all(&gv).unwrap();
        std::fs::write(gv.join("vars.yml"), "goatnet_founder: true\n").unwrap();
        std::fs::write(
            t.path().join("ops/ansible/utility-host-bootstrap.yml"),
            "---\n",
        )
        .unwrap();
        let ph = plan(t.path(), &opts("zagros", "obs", "zagros")).unwrap();
        assert!(
            ph.iter().all(|p| p.kind != "SKIP" || p.n == 5),
            "only phase 5's disk-encryption line may skip"
        );
        assert!(ph.iter().any(|p| p
            .cmd
            .contains("utility-host-bootstrap.yml -e target=zagros_obs_hosts")));
    }
}
