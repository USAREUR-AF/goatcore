//! `goatbuilder bundle <env> --site <site>`: the binaries (docs/design/site-bundle.md
//! sections 2 and 3, build order step 2). Each download that
//! `ops/scripts/bundle-binaries.py --arch <arch>` lists with a URL and a declared
//! sha256 is fetched, checked against that digest and stored as `bin/<sha256>`,
//! one file per distinct digest, and named in manifest.json; a row with no URL
//! or no digest is listed as not in the bundle. A download that cannot be
//! fetched is refused (GB-541), and so are bytes whose digest is not the
//! declared one (GB-542), with nothing kept for that item.
//!
//! The checkout is a goatlite's; bundle-binaries.py is a stand-in printing rows
//! of the real one's shape, whose URLs a server in this test answers.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn hex(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}

/// An HTTP server on 127.0.0.1 answering each path with its bytes, and any
/// other path with 404. Returns its port.
fn serve(files: Vec<(&'static str, Vec<u8>)>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).is_err() {
                continue;
            }
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
            }
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
            let _ = match files.iter().find(|(p, _)| *p == path) {
                Some((_, b)) => write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).and_then(|_| s.write_all(b)),
                None => write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            };
        }
    });
    port
}

/// A goatlite checkout whose bundle-binaries.py prints `rows` for --arch amd64.
fn checkout(rows: &serde_json::Value) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    std::fs::write(d.join("goatlite.yaml"), "schema: goatbuilder/v1\npreset: lite\nlite:\n  name: pasture\n  host: 192.0.2.10\n  ssh_user: ubuntu\n  admin: admin@example.org\n").unwrap();
    for f in ["ops/scripts/standup-images.py", "ops/scripts/goatlite-render.py", "ops/pins/fleet-pins.yaml", "ops/pins/lite-pins.yaml", "ops/ansible/group_vars/all.yml"] {
        let to = d.join(f);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        if repo().join(f).is_file() {
            std::fs::copy(repo().join(f), &to).unwrap();
        }
    }
    copy_dir(&repo().join("ops/consistency"), &d.join("ops/consistency"));
    copy_dir(&repo().join("ops/scripts/lib"), &d.join("ops/scripts/lib"));
    std::fs::write(d.join("rows.json"), rows.to_string()).unwrap();
    std::fs::write(d.join("ops/scripts/bundle-binaries.py"), format!("import sys\nassert sys.argv[1:3] == ['--arch', 'amd64'], sys.argv\nprint(open({:?}).read())\n", d.join("rows.json").display().to_string())).unwrap();
    t
}

fn copy_dir(from: &Path, to: &Path) {
    if !from.is_dir() {
        return;
    }
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// A stand-in crane, as in tests/bundle_images.rs: the layout's index names
/// each pinned digest.
fn fake_crane(dir: &Path) -> PathBuf {
    let bin = dir.join("tools");
    std::fs::create_dir_all(&bin).unwrap();
    let body = "#!/usr/bin/env python3\nimport json, os, sys\nif sys.argv[1] == 'version':\n    print('v0.20.2'); sys.exit(0)\nargs = [a for a in sys.argv[2:] if a not in ('--format', 'oci')]\nrefs, out = args[:-1], args[-1]\nos.makedirs(out, exist_ok=True)\njson.dump({'schemaVersion': 2, 'manifests': [{'digest': r.rsplit('@', 1)[1]} for r in refs]}, open(os.path.join(out, 'index.json'), 'w'))\n";
    std::fs::write(bin.join("crane"), body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("crane"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

fn run(t: &tempfile::TempDir) -> (i32, String) {
    let path = format!("{}:{}", fake_crane(t.path()).display(), std::env::var("PATH").unwrap_or_default());
    let o = Command::new(env!("CARGO_BIN_EXE_goatbuilder"))
        .args(["-o", "json", "bundle", "-C"])
        .arg(t.path())
        .args(["pasture", "--site", "pasture", "--arch", "amd64", "--out"])
        .arg(t.path().join("out"))
        .env("PATH", path)
        .env("HOME", t.path().join("home"))
        .output()
        .unwrap();
    (o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn manifest(t: &tempfile::TempDir) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(t.path().join("out/manifest.json")).unwrap()).unwrap()
}

fn row(file: &str, task: &str, item: Option<&str>, url: Option<String>, sha256: Option<&str>, check: &str) -> serde_json::Value {
    serde_json::json!({"file": file, "task": task, "item": item, "kind": "binary", "url": url, "sha256": sha256, "dest": "/usr/local/bin/tool", "check": check})
}

#[test]
fn a_download_whose_bytes_match_is_stored_under_its_digest_and_named() {
    let bytes = b"the tool's bytes".to_vec();
    let h = hex(&bytes);
    let port = serve(vec![("/tool-amd64", bytes.clone()), ("/tool-amd64-again", bytes.clone())]);
    let url = format!("http://127.0.0.1:{port}/tool-amd64");
    let again = format!("http://127.0.0.1:{port}/tool-amd64-again");
    let t = checkout(&serde_json::json!([
        row("roles/tool/tasks/main.yml", "tool | download", None, Some(url.clone()), Some(&h), "declared"),
        row("roles/other/tasks/main.yml", "other | download", Some("tool"), Some(again.clone()), Some(&h), "declared"),
    ]));
    let (code, out) = run(&t);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read(t.path().join("out/bin").join(&h)).unwrap(), bytes);
    // One file per distinct digest.
    assert_eq!(std::fs::read_dir(t.path().join("out/bin")).unwrap().count(), 1);
    let m = manifest(&t);
    let bins: Vec<&serde_json::Value> = m["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "binary").collect();
    assert_eq!(bins.len(), 2, "{m}");
    assert_eq!(bins[0]["name"], "roles/tool/tasks/main.yml:tool | download");
    assert_eq!(bins[0]["digest"], format!("sha256:{h}"));
    assert_eq!(bins[0]["source"], format!("bin/{h}"));
    assert_eq!(bins[0]["url"], url);
    assert_eq!(bins[0]["dest"], "/usr/local/bin/tool");
    assert_eq!(bins[1]["name"], "roles/other/tasks/main.yml:other | download:tool");
    assert_eq!(bins[1]["source"], format!("bin/{h}"));
    assert!(!m["not_in_bundle"].as_array().unwrap().iter().any(|x| x["kind"] == "binaries" || x["kind"] == "binary"), "{m}");
}

#[test]
fn bytes_whose_digest_differs_are_refused_and_not_kept() {
    let declared = hex(b"the declared bytes");
    let port = serve(vec![("/tool-amd64", b"other bytes".to_vec())]);
    let t = checkout(&serde_json::json!([row("roles/tool/tasks/main.yml", "tool | download", None, Some(format!("http://127.0.0.1:{port}/tool-amd64")), Some(&declared), "declared")]));
    let (code, out) = run(&t);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("GB-542"), "{out}");
    assert!(out.contains("tool | download"), "{out}");
    assert!(!t.path().join("out/bin").join(&declared).exists());
    assert!(!t.path().join("out/bin").exists() || std::fs::read_dir(t.path().join("out/bin")).unwrap().count() == 0, "nothing is kept for the item");
    assert!(!t.path().join("out/manifest.json").exists());
}

#[test]
fn a_download_that_cannot_be_fetched_is_refused() {
    let port = serve(vec![]);
    let t = checkout(&serde_json::json!([row("roles/tool/tasks/main.yml", "tool | download", None, Some(format!("http://127.0.0.1:{port}/gone")), Some(&hex(b"x")), "declared")]));
    let (code, out) = run(&t);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("GB-541"), "{out}");
    assert!(out.contains("/gone"), "{out}");
    assert!(!t.path().join("out/manifest.json").exists());
}

#[test]
fn a_row_with_no_url_or_no_digest_is_listed_as_not_in_the_bundle() {
    let t = checkout(&serde_json::json!([
        row("roles/tool/tasks/main.yml", "tool | download", None, None, Some(&hex(b"x")), "declared"),
        row("roles/goat-get/tasks/goatbuilder.yml", "goat-get | fetch", None, Some("https://example.org/goat-get.tar.gz".into()), None, "verified-after"),
    ]));
    let (code, out) = run(&t);
    assert_eq!(code, 0, "{out}");
    let m = manifest(&t);
    let missing: Vec<&serde_json::Value> = m["not_in_bundle"].as_array().unwrap().iter().filter(|x| x["kind"] == "binary").collect();
    assert_eq!(missing.len(), 2, "{m}");
    assert_eq!(missing[0]["name"], "roles/tool/tasks/main.yml:tool | download");
    assert!(missing[0]["why"].as_str().unwrap().starts_with("declared: "), "{m}");
    assert_eq!(missing[1]["name"], "roles/goat-get/tasks/goatbuilder.yml:goat-get | fetch");
    assert!(missing[1]["why"].as_str().unwrap().starts_with("verified-after: "), "{m}");
    assert!(!m["items"].as_array().unwrap().iter().any(|i| i["kind"] == "binary"), "{m}");
    assert!(!t.path().join("out/bin").exists() || std::fs::read_dir(t.path().join("out/bin")).unwrap().count() == 0);
}
