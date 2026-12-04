//! `goatbuilder bundle <env> --site <site>`: the site bundle (ADR 1277, ADR 1279;
//! docs/design/site-bundle.md, build order step 2). One directory per goatnet,
//! site and architecture, holding what a stand-up would otherwise download:
//!
//!   site-bundle-<env>-<site>-<arch>/
//!     manifest.json   every item: kind, name, digest, source; the checkout
//!                     commit, the digest of the pin table, the tools used
//!     images/         one OCI image layout holding every image the site's pins name
//!     packages.txt    with `--ubuntu`: the site's package set (ops/scripts/bundle-packages.py)
//!     apt/            with `--ubuntu`: a partial mirror of that Ubuntu release
//!     bin/<sha256>    each download the roles declare a digest for, named by it
//!
//! Built here: the images (copied by digest with `crane`, so a pinned digest is
//! the digest in the layout), the package mirror (resolved by
//! ops/scripts/bundle-apt.sh in the release's container, pinned by digest in
//! ops/goatbuilder/bundle-ubuntu.yaml), the binaries (each download
//! ops/scripts/bundle-binaries.py lists for the architecture with a URL and a
//! declared sha256, fetched and checked against that digest) and the manifest.
//! The manifest lists as not in the bundle each download with no URL or no
//! declared digest, and each package the release does not carry. `--dry-run`
//! prints what would be copied and writes nothing.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::json;

use crate::runner::Cmd;
use crate::{Check, Report, EXIT_OK, EXIT_REFUSED};

pub struct Options<'a> {
    pub env: &'a str,
    pub site: &'a str,
    pub arch: &'a str,
    pub out: Option<&'a Path>,
    /// The Ubuntu release whose packages the bundle mirrors (a key of
    /// ops/goatbuilder/bundle-ubuntu.yaml); none, and the bundle holds no packages.
    pub ubuntu: Option<&'a str>,
    pub dry_run: bool,
}

/// The release's codename and pinned container, from ops/goatbuilder/bundle-ubuntu.yaml.
fn ubuntu_container(repo: &Path, release: &str) -> std::result::Result<(String, String), String> {
    let file = repo.join("ops/goatbuilder/bundle-ubuntu.yaml");
    let v: serde_yaml::Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_yaml::from_str(&t).ok()).unwrap_or_default();
    let r = &v["releases"][release];
    match (r["codename"].as_str(), r["image"].as_str()) {
        (Some(c), Some(i)) if i.contains("@sha256:") => Ok((c.to_string(), i.to_string())),
        _ => Err(format!("GB-539: {} declares no container pinned by digest for Ubuntu {release}, so its packages cannot be resolved. Nothing was written.", file.display())),
    }
}

/// The package set, one per line (ops/scripts/bundle-packages.py).
fn package_set(repo: &Path) -> Result<String> {
    let script = repo.join("ops/scripts/bundle-packages.py");
    let o = Cmd::new("python3").arg(&script).arg("--repo").arg(repo).output().map_err(|e| goat_errors::coded("GB-320", format!("could not start python3 for {}: {e}", script.display())))?;
    if !o.status.success() {
        return Err(goat_errors::coded("GB-244", format!("{} failed: {}", script.display(), String::from_utf8_lossy(&o.stderr).trim())).into());
    }
    Ok(String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| format!("{l}\n")).collect())
}

/// Each suite's InRelease in the mirror, with the Date the archive signed it.
fn in_release_dates(apt: &Path) -> Vec<serde_json::Value> {
    let mut out: Vec<serde_json::Value> = std::fs::read_dir(apt.join("dists"))
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let t = std::fs::read_to_string(e.path().join("InRelease")).ok()?;
                    let date = t.lines().find_map(|l| l.strip_prefix("Date: ")).unwrap_or("").to_string();
                    Some(json!({"suite": e.file_name().to_string_lossy(), "date": date}))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a["suite"].as_str().cmp(&b["suite"].as_str()));
    out
}

fn row(name: &str, detail: String) -> Check {
    Check { name: name.into(), ok: true, detail, fix: None }
}

/// The member groups whose images the site runs: the site's hosts, and its
/// observability hosts when it declares any.
fn members(repo: &Path, site: &str) -> Vec<String> {
    let us = site.replace('-', "_");
    let mut m = vec![format!("{us}_hosts")];
    if repo.join("ops/ansible/group_vars").join(format!("{us}_obs_hosts")).is_dir() {
        m.push(format!("{us}_obs_hosts"));
    }
    m
}

/// A goatlite's checkout: its images are the lite preset's, before anything is rendered.
fn is_lite(repo: &Path) -> bool {
    std::fs::read_to_string(repo.join("goatlite.yaml")).is_ok_and(|t| t.lines().any(|l| l.trim() == "preset: lite"))
}

/// Every image the site's pins name, by digest, in the order the pre-pull reads
/// them (ops/scripts/standup-images.py), each once.
pub(crate) fn images(repo: &Path, site: &str) -> Result<Vec<String>> {
    let script = repo.join("ops/scripts/standup-images.py");
    let mut out: Vec<String> = Vec::new();
    let runs: Vec<Vec<String>> = if is_lite(repo) { vec![vec!["--preset".into(), "lite".into()]] } else { members(repo, site).into_iter().map(|g| vec!["--member".into(), g]).collect() };
    for args in runs {
        let o = Cmd::new("python3").arg(&script).args(&args).current_dir(repo).output().map_err(|e| goat_errors::coded("GB-320", format!("could not start python3 for {}: {e}", script.display())))?;
        if !o.status.success() {
            return Err(goat_errors::coded("GB-244", format!("{} {} failed: {}", script.display(), args.join(" "), String::from_utf8_lossy(&o.stderr).trim())).into());
        }
        for l in String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|l| !l.is_empty()) {
            if !out.iter().any(|x| x == l) {
                out.push(l.to_string());
            }
        }
    }
    Ok(out)
}

/// A download's name in the manifest: `<file>:<task>`, and `:<item>` for a looped task.
fn binary_name(r: &serde_json::Value) -> String {
    let base = format!("{}:{}", r["file"].as_str().unwrap_or("?"), r["task"].as_str().unwrap_or("?"));
    match &r["item"] {
        serde_json::Value::Null => base,
        serde_json::Value::String(i) => format!("{base}:{i}"),
        i => format!("{base}:{i}"),
    }
}

/// Why a download bundle-binaries.py lists is not in the bundle: it has no URL
/// or no declared digest. Starts with its `check` value.
fn binary_left_out(r: &serde_json::Value) -> String {
    let check = r["check"].as_str().unwrap_or("?");
    if check == "unselected" {
        format!("{check}: the site's variables select none of this download's files")
    } else if r["sha256"].is_null() {
        format!("{check}: the repository declares no digest for it, so the bundle cannot check it and a stand-up fetches it")
    } else {
        format!("{check}: the role learns its URL at run time, so the bundle cannot fetch it and a stand-up does")
    }
}

/// A download that could not be stored: GB-541 (not fetched), GB-542 (its
/// bytes do not have the declared digest) or GB-254 (not written).
struct Fetch {
    code: &'static str,
    why: String,
}

/// Fetch `url` into `bin/<want>`: the body is written to a part file while it
/// is hashed, and kept only when its sha256 is `want`.
fn fetch_binary(agent: &ureq::Agent, url: &str, want: &str, bin: &Path) -> std::result::Result<(), Fetch> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    let fail = |code, why| Fetch { code, why };
    let resp = agent.get(url).call().map_err(|e| {
        fail(
            "GB-541",
            match e {
                ureq::Error::Status(code, _) => format!("{url} answered HTTP {code}"),
                ureq::Error::Transport(t) => format!("{url}: {t}"),
            },
        )
    })?;
    let part = bin.join(format!(".{want}.part"));
    let drop_part = |f: Fetch| {
        let _ = std::fs::remove_file(&part);
        f
    };
    let mut file = std::fs::File::create(&part).map_err(|e| fail("GB-254", format!("{}: {e}", part.display())))?;
    let mut body = resp.into_reader();
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = body.read(&mut buf).map_err(|e| drop_part(fail("GB-541", format!("{url}: the body was cut off: {e}"))))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| drop_part(fail("GB-254", format!("{}: {e}", part.display()))))?;
    }
    drop(file);
    let got = format!("{:x}", hash.finalize());
    if got != want {
        return Err(drop_part(fail("GB-542", format!("{url} gave bytes whose sha256 is {got}, and the checkout declares {want}"))));
    }
    std::fs::rename(&part, bin.join(want)).map_err(|e| drop_part(fail("GB-254", format!("{}: {e}", bin.join(want).display()))))
}

fn on_path(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()))
}

fn sha256_file(p: &Path) -> String {
    use sha2::{Digest, Sha256};
    std::fs::read(p).map(|b| format!("{:x}", Sha256::digest(b))).unwrap_or_default()
}

/// The digests an OCI layout's index.json names (its manifests, and the
/// annotations crane records with each image's reference).
fn layout_digests(dir: &Path) -> Vec<String> {
    let Ok(t) = std::fs::read_to_string(dir.join("index.json")) else { return Vec::new() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) else { return Vec::new() };
    v["manifests"].as_array().map(|a| a.iter().filter_map(|m| m["digest"].as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Name each manifest of the layout's index.json by its pin, `<repo>@<digest>`,
/// in the annotation the containerd image store reads on `docker load`.
fn name_images(dir: &Path, refs: &[String]) -> std::io::Result<()> {
    let path = dir.join("index.json");
    let Ok(text) = std::fs::read_to_string(&path) else { return Ok(()) };
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) else { return Ok(()) };
    if let Some(ms) = v["manifests"].as_array_mut() {
        for m in ms {
            let Some(d) = m["digest"].as_str().map(String::from) else { continue };
            if let Some(r) = refs.iter().find(|r| r.ends_with(&format!("@{d}"))) {
                let (name, _) = r.rsplit_once('@').unwrap_or((r.as_str(), ""));
                let name = name.rsplit_once(':').filter(|(_, t)| !t.contains('/')).map(|(n, _)| n).unwrap_or(name);
                m["annotations"]["io.containerd.image.name"] = serde_json::json!(format!("{name}@{d}"));
            }
        }
    }
    std::fs::write(&path, serde_json::to_string(&v).unwrap_or(text))
}

pub fn bundle(repo: &Path, o: &Options) -> Result<Report> {
    let out: PathBuf = o.out.map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(crate::settings::state_dir_abs(repo)).join(format!("site-bundle-{}-{}-{}", o.env, o.site, o.arch)));
    let refs = images(repo, o.site)?;
    let mut checks = vec![row("banner", format!("bundle: env={}  site={}  arch={}  out={}{}", o.env, o.site, o.arch, out.display(), if o.dry_run { "  (DRY RUN — nothing is copied)" } else { "" }))];
    if refs.is_empty() {
        checks.push(row("note", format!("the pin table names no image for {}: the bundle holds none", o.site)));
    }
    let pull = |dst: &Path| -> Vec<String> {
        let mut a = vec!["pull".to_string(), "--format".into(), "oci".into()];
        a.extend(refs.iter().cloned());
        a.push(dst.display().to_string());
        a
    };
    checks.push(row("cmd", format!("crane {}", pull(&out.join("images")).join(" "))));
    for r in &refs {
        checks.push(row("image", r.clone()));
    }
    let ubuntu = match o.ubuntu.map(|r| ubuntu_container(repo, r).map(|c| (r, c))).transpose() {
        Ok(u) => u,
        Err(why) => {
            checks.push(Check { name: "failed".into(), ok: false, detail: why, fix: Some("name a release ops/goatbuilder/bundle-ubuntu.yaml declares, or declare the release's official image there by digest".into()) });
            return Ok(Report::new("bundle", checks, EXIT_REFUSED));
        }
    };
    let apt_script = repo.join("ops/scripts/bundle-apt.sh");
    let docker_args = |image: &str, dst: &Path| -> Vec<String> {
        vec!["run".into(), "--rm".into(), "--platform".into(), format!("linux/{}", o.arch), "-v".into(), format!("{}:/out", dst.display()), "-v".into(), format!("{}:/bundle-apt.sh:ro", apt_script.display()), image.to_string(), "bash".into(), "/bundle-apt.sh".into(), "/out".into()]
    };
    match &ubuntu {
        Some((release, (_, image))) => {
            checks.push(row("cmd", format!("docker {}", docker_args(image, &out).join(" "))));
            checks.push(row("note", format!("the package mirror (apt/): the site's package set and every dependency, from Ubuntu {release}'s archive")));
        }
        None => checks.push(row("note", "no --ubuntu release named: the bundle holds no packages, and a stand-up fetches them".into())),
    }
    // The binaries: each download the roles declare, for this architecture
    // (ops/scripts/bundle-binaries.py). One with a URL and a declared digest is
    // fetched into bin/<sha256>; any other is listed as not in the bundle.
    let downloads = crate::bundle_coverage::binaries(repo, o.arch)?;
    let (fetched, left_out): (Vec<&serde_json::Value>, Vec<&serde_json::Value>) = downloads.iter().partition(|r| r["url"].is_string() && r["sha256"].is_string());
    for r in &fetched {
        checks.push(row("binary", format!("{} -> bin/{}", r["url"].as_str().unwrap_or(""), r["sha256"].as_str().unwrap_or(""))));
    }
    if !left_out.is_empty() {
        checks.push(row("note", format!("{} download(s) have no URL or no declared digest: the bundle cannot carry them, and a stand-up fetches them", left_out.len())));
    }
    if o.dry_run {
        return Ok(Report::new("bundle", checks, EXIT_REFUSED));
    }
    if !on_path("crane") {
        checks.push(Check { name: "failed".into(), ok: false, detail: "GB-455: goatbuilder bundle copies each image by its digest with crane, and crane is not on PATH. Nothing was written.".into(), fix: Some("install crane (go-containerregistry), then run again".into()) });
        return Ok(Report::new("bundle", checks, EXIT_REFUSED));
    }
    if ubuntu.is_some() && !on_path("docker") {
        checks.push(Check { name: "failed".into(), ok: false, detail: "GB-540: goatbuilder bundle --ubuntu resolves the site's packages in the release's container, with docker, and docker is not on PATH. Nothing was written.".into(), fix: Some("install docker, or run without --ubuntu for a bundle that holds no packages".into()) });
        return Ok(Report::new("bundle", checks, EXIT_REFUSED));
    }
    std::fs::create_dir_all(out.join("images")).map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", out.join("images").display())))?;
    if !refs.is_empty() {
        let status = Cmd::new("crane").args(pull(&out.join("images"))).status().map_err(|e| goat_errors::coded("GB-320", format!("could not start crane: {e}")))?;
        if !status.success() {
            checks.push(Check { name: "failed".into(), ok: false, detail: format!("crane pull exited {}: the images were not all copied", status.code().unwrap_or(1)), fix: Some("read crane's message above (a registry that refused, a digest it no longer holds), then run again".into()) });
            return Ok(Report::new("bundle", checks, EXIT_REFUSED));
        }
    }
    // Each image named in the layout by its pin (io.containerd.image.name), so
    // a host's `docker load` registers it under the pinned digest the pre-pull
    // looks for, and pulls none of them again.
    name_images(&out.join("images"), &refs).map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", out.join("images/index.json").display())))?;
    // Every pinned digest is in the layout, or the bundle is not written.
    let held = layout_digests(&out.join("images"));
    let missing: Vec<&String> = refs.iter().filter(|r| r.rsplit_once('@').is_none_or(|(_, d)| !held.iter().any(|h| h == d))).collect();
    if !missing.is_empty() {
        checks.push(Check { name: "failed".into(), ok: false, detail: format!("the image layout does not hold the pinned digest of: {}", missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")), fix: Some("each pin names an image by digest; a copy that changes the digest is not the pinned image".into()) });
        return Ok(Report::new("bundle", checks, EXIT_REFUSED));
    }
    // Each binary, fetched once per distinct digest and kept only when its
    // bytes have the digest the checkout declares (ADR 1279).
    let mut items: Vec<serde_json::Value> = refs.iter().map(|r| {
        let (name, digest) = r.rsplit_once('@').unwrap_or((r.as_str(), ""));
        json!({"kind": "image", "name": name, "digest": digest, "source": r})
    }).collect();
    let mut not_in_bundle: Vec<serde_json::Value> = left_out.iter().map(|r| json!({"kind": "binary", "name": binary_name(r), "why": binary_left_out(r)})).collect();
    if !fetched.is_empty() {
        let bin = out.join("bin");
        std::fs::create_dir_all(&bin).map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", bin.display())))?;
        let agent = ureq::AgentBuilder::new().timeout_connect(std::time::Duration::from_secs(15)).timeout_read(std::time::Duration::from_secs(60)).build();
        let mut stored: Vec<&str> = Vec::new();
        for r in &fetched {
            let (url, hex) = (r["url"].as_str().unwrap_or(""), r["sha256"].as_str().unwrap_or(""));
            let name = binary_name(r);
            if !stored.contains(&hex) {
                match fetch_binary(&agent, url, hex, &bin) {
                    Ok(()) => stored.push(hex),
                    Err(Fetch { code: "GB-254", why }) => return Err(goat_errors::coded("GB-254", why).into()),
                    Err(Fetch { code: "GB-542", why }) => {
                        checks.push(Check { name: "failed".into(), ok: false, detail: format!("GB-542: {name}: {why}. Nothing was kept for it, and manifest.json was not written."), fix: Some("the file at the URL is not the one the checkout pins (a changed upstream release, or a mirror or proxy serving other bytes): find out which before changing the declared digest".into()) });
                        return Ok(Report::new("bundle", checks, EXIT_REFUSED));
                    }
                    Err(Fetch { code, why }) => {
                        checks.push(Check { name: "failed".into(), ok: false, detail: format!("{code}: {name}: {why}. The download could not be fetched, and manifest.json was not written."), fix: Some("check that this machine reaches the URL (a proxy, a firewall, a release that was withdrawn), then run again".into()) });
                        return Ok(Report::new("bundle", checks, EXIT_REFUSED));
                    }
                }
            }
            items.push(json!({"kind": "binary", "name": name, "digest": format!("sha256:{hex}"), "source": format!("bin/{hex}"), "url": url, "dest": r["dest"]}));
        }
    }
    // With --ubuntu, the package mirror: the set, then the release's container
    // resolves and copies it (ops/scripts/bundle-apt.sh).
    let wrote = |p: &Path, e: std::io::Error| goat_errors::coded("GB-254", format!("{}: {e}", p.display()));
    let mut ubuntu_record = serde_json::Value::Null;
    match &ubuntu {
        Some((release, (codename, image))) => {
            std::fs::write(out.join("packages.txt"), package_set(repo)?).map_err(|e| wrote(&out.join("packages.txt"), e))?;
            let abs = out.canonicalize().map_err(|e| wrote(&out, e))?;
            let status = Cmd::new("docker").args(docker_args(image, &abs)).status().map_err(|e| goat_errors::coded("GB-320", format!("could not start docker: {e}")))?;
            if !status.success() {
                checks.push(Check { name: "failed".into(), ok: false, detail: format!("bundle-apt.sh in {image} exited {}: the package mirror was not written", status.code().unwrap_or(1)), fix: Some("read its message above (an archive that could not be reached, an index whose digest did not match), then run again".into()) });
                return Ok(Report::new("bundle", checks, EXIT_REFUSED));
            }
            let tsv = std::fs::read_to_string(abs.join("apt/packages.tsv")).map_err(|e| wrote(&abs.join("apt/packages.tsv"), e))?;
            for l in tsv.lines() {
                if let [name, version, arch, sha, path] = l.split('\t').collect::<Vec<_>>()[..] {
                    items.push(json!({"kind": "package", "name": name, "version": version, "arch": arch, "digest": format!("sha256:{sha}"), "source": format!("apt/{path}")}));
                }
            }
            for p in std::fs::read_to_string(abs.join("apt/not-in-archive.txt")).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()) {
                not_in_bundle.push(json!({"kind": "package", "name": p.trim(), "why": format!("Ubuntu {release}'s archive does not carry it: it comes from another apt source")}));
            }
            ubuntu_record = json!({"release": release, "codename": codename, "image": image, "in_release": in_release_dates(&abs.join("apt"))});
        }
        None => not_in_bundle.push(json!({"kind": "packages", "why": "no --ubuntu release was named"})),
    }
    let commit = Cmd::new("git").args(["rev-parse", "HEAD"]).current_dir(repo).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let crane = Cmd::new("crane").arg("version").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let manifest = json!({
        "schema": "goatbuilder.site-bundle/v1",
        "env": o.env,
        "site": o.site,
        "arch": o.arch,
        "commit": commit,
        "pin_table_sha256": sha256_file(&repo.join("ops/pins/fleet-pins.yaml")),
        "built_at": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        "tools": [{"name": "crane", "version": crane}],
        "ubuntu": ubuntu_record,
        "items": items,
        "not_in_bundle": not_in_bundle,
    });
    std::fs::write(out.join("manifest.json"), serde_json::to_string_pretty(&manifest).unwrap_or_default() + "\n").map_err(|e| goat_errors::coded("GB-254", format!("{}: {e}", out.join("manifest.json").display())))?;
    let packages = items.iter().filter(|i| i["kind"] == "package").count();
    let binaries = items.iter().filter(|i| i["kind"] == "binary").count();
    checks.push(row("written", format!("{} ({} images, {packages} packages, {binaries} binaries)", out.join("manifest.json").display(), refs.len())));
    let mut r = Report::new("bundle", checks, EXIT_REFUSED);
    r.exit = EXIT_OK;
    Ok(r)
}

/// A run's `--bundle DIR` is this run's site bundle, or the run is refused before
/// phase 1 (GB-458): its manifest is read, it is a site bundle, and it is for
/// this goatnet and site.
pub(crate) fn check_for(dir: &Path, env: &str, site: &str) -> Result<()> {
    let refuse = |why: String| -> anyhow::Error { goat_errors::coded("GB-458", format!("GB-458: --bundle {}: {why}. Nothing was changed.", dir.display())).into() };
    let text = std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| refuse(format!("its manifest.json cannot be read ({e})")))?;
    let m: serde_json::Value = serde_json::from_str(&text).map_err(|_| refuse("its manifest.json is not JSON".into()))?;
    if m["schema"] != "goatbuilder.site-bundle/v1" {
        return Err(refuse("it is not a site bundle (manifest schema goatbuilder.site-bundle/v1)".into()));
    }
    if m["env"] != env || m["site"] != site {
        return Err(refuse(format!("it was built for {}/{}, and this run is {env}/{site}", m["env"].as_str().unwrap_or("?"), m["site"].as_str().unwrap_or("?"))));
    }
    if !dir.join("images/index.json").is_file() {
        return Err(refuse("it holds no image layout (images/index.json)".into()));
    }
    Ok(())
}
