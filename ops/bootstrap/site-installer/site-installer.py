#!/usr/bin/env python3
"""site-installer: install Ubuntu 24.04 on a site's new machines over the site LAN.

Runs in a container on the site installer host (docs/design/site-installer.md).
It answers UEFI network boot requests from the machines listed in the box file
and from no other machine, as a proxy-DHCP server: it never hands out an
address; the site's own DHCP server keeps addressing. Each listed machine gets
the Ubuntu 24.04 live-server installer and its own autoinstall answer file
(hostname, full-disk LUKS on LVM with a one-time passphrase, SSH unlock at
first boot).

Subcommands:
  fetch     download the newest 24.04 live-server ISO into the cache, verify it
            against the release's signed SHA256SUMS, and take its kernel and initrd
  render    write the dnsmasq, GRUB and per-machine answer files (no network)
  serve     render, then run dnsmasq (proxy-DHCP + TFTP) and the HTTP server
  make-usb  write one machine's answer file into a copy of the ISO, for a USB stick

Every value about a site comes from the box file mounted at run time; see
site-installer.example.yaml. Errors name their code in ops/errors/catalog.yaml.
"""

import argparse
import base64
import hashlib
import http.server
import ipaddress
import json
import os
import re
import secrets
import shutil
import signal
import subprocess
import sys
import threading
import urllib.request

import yaml

HERE = os.path.dirname(os.path.abspath(__file__))
SCHEMA = "site-installer/v1"
MAC_RE = re.compile(r"^[0-9a-f]{2}(:[0-9a-f]{2}){5}$")
HOST_RE = re.compile(r"^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$")
DROPBEAR_PORT = 2222


class InstallerError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def fail(code, message):
    raise InstallerError(code, message)


# ------------------------------------------------------------------ box file

def load_box_file(path):
    """Read and check the box file. Every problem is X-INSTALLER-001."""
    if not path or not os.path.isfile(path):
        fail("X-INSTALLER-001", f"no box file at {path or '(none given)'}: "
             "mount the site's box file (site-installer.example.yaml shows its fields)")
    try:
        with open(path, encoding="utf-8") as fh:
            cfg = yaml.safe_load(fh)
    except yaml.YAMLError as exc:
        fail("X-INSTALLER-001", f"box file {path} is not YAML: {exc}")
    problems = []
    if not isinstance(cfg, dict):
        fail("X-INSTALLER-001", f"box file {path} is not a mapping")
    if cfg.get("schema") != SCHEMA:
        problems.append(f"schema must be {SCHEMA}")
    if not isinstance(cfg.get("interface"), str) or not cfg.get("interface"):
        problems.append("interface (the site-LAN interface this host serves on) is missing")
    try:
        iface = ipaddress.ip_interface(str(cfg.get("address", "")))
        if iface.version != 4 or iface.network.prefixlen == 32:
            raise ValueError
    except ValueError:
        problems.append("address must be this host's IPv4 address on that LAN with its prefix, e.g. 192.0.2.10/24")
        iface = None
    port = cfg.get("http_port", 8080)
    if not isinstance(port, int) or not 1 <= port <= 65535:
        problems.append("http_port must be a port number")
    kargs = cfg.get("kernel_args", "")
    if not isinstance(kargs, str) or re.search(r"[;'\"\\{}$`\n]", kargs):
        problems.append("kernel_args must be one line of plain kernel arguments")
    keys_file = cfg.get("authorized_keys_file")
    keys = []
    if not keys_file or not os.path.isfile(str(keys_file)):
        problems.append(f"authorized_keys_file {keys_file!r} is not a readable file")
    else:
        with open(keys_file, encoding="utf-8") as fh:
            keys = [ln.strip() for ln in fh if ln.strip() and not ln.startswith("#")]
        if not keys:
            problems.append(f"authorized_keys_file {keys_file} holds no key")
        for k in keys:
            if "PRIVATE KEY" in k or "'" in k or not re.match(r"^(ssh-ed25519|ssh-rsa|ecdsa-sha2-\S+|sk-\S+) \S+", k):
                problems.append("authorized_keys_file must hold public keys only, one per line, with no single quote")
                break
    boxes = cfg.get("boxes")
    if not isinstance(boxes, list) or not boxes:
        problems.append("boxes must list at least one machine (mac, hostname)")
        boxes = []
    seen_mac, seen_host = set(), set()
    for i, box in enumerate(boxes):
        if not isinstance(box, dict):
            problems.append(f"boxes[{i}] is not a mapping")
            continue
        mac = str(box.get("mac", "")).lower()
        host = str(box.get("hostname", ""))
        if not MAC_RE.match(mac):
            problems.append(f"boxes[{i}].mac {box.get('mac')!r} is not a MAC address (six hex pairs joined by colons)")
        elif mac in seen_mac:
            problems.append(f"boxes[{i}].mac {mac} is listed twice")
        if not HOST_RE.match(host):
            problems.append(f"boxes[{i}].hostname {host!r} is not a hostname")
        elif host in seen_host:
            problems.append(f"boxes[{i}].hostname {host} is listed twice")
        seen_mac.add(mac)
        seen_host.add(host)
        box["mac"] = mac
    if problems:
        fail("X-INSTALLER-001", f"box file {path}: " + "; ".join(problems))
    return {
        "interface": cfg["interface"],
        "address": iface,
        "http_port": port,
        "kernel_args": kargs.strip() if isinstance(kargs, str) else "",
        "keys": keys,
        "boxes": boxes,
    }


# ------------------------------------------------------------- answer files

def one_time_passphrase(state_dir, hostname):
    """The box's one-time install passphrase, kept in the state dir (mode 0600)
    so a restart serves the same one. It opens the disk until the first unlock,
    when change-install-passphrase.sh replaces it with the stored value."""
    os.makedirs(state_dir, mode=0o700, exist_ok=True)
    path = os.path.join(state_dir, f"{hostname}.install-pass")
    if os.path.exists(path):
        with open(path, encoding="utf-8") as fh:
            value = fh.read().strip()
        if len(value) >= 24:
            return value
    value = secrets.token_urlsafe(24)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as fh:
        fh.write(value)
    return value


def locked_console_hash():
    """A SHA-512 crypt of a random value nobody holds: the console login is
    closed; access is by key over SSH only."""
    out = subprocess.run(["openssl", "passwd", "-6", "-stdin"], input=secrets.token_urlsafe(32),
                         capture_output=True, text=True, check=True)
    return out.stdout.strip()


def answer_file(template_path, hostname, keys, passphrase, console_hash, report_url=None):
    with open(template_path, encoding="utf-8") as fh:
        doc = yaml.safe_load(fh)
    ai = doc["autoinstall"]
    if report_url:
        # The installed machine reports its SSH and initramfs host keys to the installer,
        # so the operator checks them at the first connection instead of trusting it.
        ai["late-commands"].append(
            "sh -c '{ sed \"s/^/sshd /\" /target/etc/ssh/ssh_host_ed25519_key.pub;"
            " chroot /target dropbearkey -y -f /etc/dropbear/initramfs/dropbear_ed25519_host_key"
            " | grep ^ssh- | sed \"s/^/initramfs /\"; }"
            f" | curl -fsS -m 30 --data-binary @- {report_url} || true'")
    ai["identity"]["hostname"] = hostname
    ai["identity"]["password"] = console_hash
    ai["ssh"]["authorized-keys"] = list(keys)
    ai["storage"]["layout"]["password"] = passphrase
    restricted = "\n".join(
        'command="/usr/bin/cryptroot-unlock",no-port-forwarding,no-agent-forwarding,no-X11-forwarding ' + k
        for k in keys)
    write_keys = ("printf '%s\\n' '" + restricted.replace("\n", "' '")
                  + "' > /target/etc/dropbear/initramfs/authorized_keys")
    late = ai["late-commands"]
    if late.count("<WRITE_DROPBEAR_AUTHORIZED_KEYS>") != 1:
        fail("X-INSTALLER-002", f"{template_path} has no single <WRITE_DROPBEAR_AUTHORIZED_KEYS> late-command")
    late[late.index("<WRITE_DROPBEAR_AUTHORIZED_KEYS>")] = write_keys
    return "#cloud-config\n" + yaml.safe_dump(doc, sort_keys=False, default_flow_style=False)


def mac_dashed(mac):
    return mac.replace(":", "-")


def render(cfg, out_dir, state_dir, iso_name, template_path):
    """Write every served file under out_dir: dnsmasq.conf, tftp/grub/..., http/boxes/..."""
    addr = cfg["address"]
    net = addr.network
    server = str(addr.ip)
    base = f"http://{server}:{cfg['http_port']}"
    tftp_grub = os.path.join(out_dir, "tftp", "grub", "boxes")
    os.makedirs(tftp_grub, exist_ok=True)
    os.makedirs(os.path.join(out_dir, "http", "boxes"), exist_ok=True)

    lines = [
        "# rendered by site-installer.py; proxy-DHCP only: no address is ever offered",
        "port=0",
        f"interface={cfg['interface']}",
        "bind-interfaces",
        f"dhcp-range={net.network_address},proxy,{net.netmask}",
        "leasefile-ro",
    ]
    lines += [f"dhcp-host={b['mac']},set:known" for b in cfg["boxes"]]
    lines += [
        "dhcp-ignore=tag:!known",
        'pxe-service=tag:known,x86-64_EFI,"site installer",bootx64.efi',
        "enable-tftp",
        f"tftp-root={os.path.join(out_dir, 'tftp')}",
        "log-dhcp",
        "log-facility=-",
    ]
    with open(os.path.join(out_dir, "dnsmasq.conf"), "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines) + "\n")

    with open(os.path.join(out_dir, "tftp", "grub", "grub.cfg"), "w", encoding="utf-8") as fh:
        fh.write(
            "# rendered by site-installer.py: a listed machine gets its own entry\n"
            "set timeout=5\nset default=0\n"
            "source $prefix/boxes/${net_default_mac}.cfg\n"
            'menuentry "Not listed on this installer: boot the next device" { exit 1 }\n')

    console_hash = locked_console_hash()
    extra = f" {cfg['kernel_args']}" if cfg["kernel_args"] else ""
    served = []
    for box in cfg["boxes"]:
        mac, host = box["mac"], box["hostname"]
        seed = os.path.join(out_dir, "http", "boxes", mac_dashed(mac))
        os.makedirs(seed, exist_ok=True)
        passphrase = one_time_passphrase(state_dir, host)
        # The report path carries a token made for this window and written only into this
        # machine's answer file, so a path guessed from a MAC is not enough to report.
        token = secrets.token_urlsafe(18)
        with open(os.path.join(seed, "user-data"), "w", encoding="utf-8") as fh:
            fh.write(answer_file(template_path, host, cfg["keys"], passphrase, console_hash,
                                 f"{base}/boxes/{mac_dashed(mac)}/host-keys/{token}"))
        with open(os.path.join(seed, "meta-data"), "w", encoding="utf-8") as fh:
            fh.write(f"instance-id: {host}\nlocal-hostname: {host}\n")
        with open(os.path.join(tftp_grub, f"{mac}.cfg"), "w", encoding="utf-8") as fh:
            fh.write(
                f'menuentry "Install Ubuntu 24.04 (autoinstall) as {host}" {{\n'
                "  set gfxpayload=keep\n"
                f"  linux /linux ip=dhcp url={base}/iso/{iso_name} cloud-config-url=/dev/null"
                f" autoinstall 'ds=nocloud-net;s={base}/boxes/{mac_dashed(mac)}/'{extra} ---\n"
                "  initrd /initrd\n}\n")
        served.append({"mac": mac, "hostname": host, "token": token})
    return served


# ------------------------------------------------------------- the release

def release_record(cache):
    path = os.path.join(cache, "release.json")
    if not os.path.isfile(path):
        fail("X-INSTALLER-002", f"no fetched release in {cache}: run `site-installer fetch` with the cache mounted first")
    with open(path, encoding="utf-8") as fh:
        rec = json.load(fh)
    for key in ("iso", "netboot_dir"):
        if not os.path.exists(os.path.join(cache, rec.get(key, ""))):
            fail("X-INSTALLER-002", f"{cache}/release.json names {rec.get(key)!r}, which is not in the cache: fetch again")
    return rec


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def download(url, dest):
    tmp = dest + ".part"
    with urllib.request.urlopen(url, timeout=60) as resp, open(tmp, "wb") as fh:
        shutil.copyfileobj(resp, fh, 1 << 20)
    os.replace(tmp, dest)


def fetch(cache, base_url, keyring):
    os.makedirs(cache, exist_ok=True)
    base_url = base_url.rstrip("/") + "/"
    sums, sig = os.path.join(cache, "SHA256SUMS"), os.path.join(cache, "SHA256SUMS.gpg")
    download(base_url + "SHA256SUMS", sums)
    download(base_url + "SHA256SUMS.gpg", sig)
    res = subprocess.run(["gpgv", "--keyring", keyring, sig, sums], capture_output=True, text=True)
    if res.returncode != 0:
        fail("X-INSTALLER-003", f"SHA256SUMS from {base_url} does not verify against {keyring}: {res.stderr.strip()}")
    want = {}
    with open(sums, encoding="utf-8") as fh:
        for line in fh:
            digest, name = line.split(None, 1)
            want[name.strip().lstrip("*")] = digest
    def version(name):
        return tuple(int(x) for x in re.match(r"ubuntu-(24\.04(?:\.\d+)*)-", name).group(1).split("."))

    servers = [n for n in want if re.match(r"ubuntu-24\.04(\.\d+)*-live-server-amd64\.iso$", n)]
    if not servers:
        fail("X-INSTALLER-003", f"{base_url}SHA256SUMS lists no 24.04 amd64 live-server ISO")
    iso = max(servers, key=version)
    dest = os.path.join(cache, iso)
    if not (os.path.isfile(dest) and sha256_file(dest) == want[iso]):
        print(f"site-installer: downloading {iso}", flush=True)
        download(base_url + iso, dest)
    if sha256_file(dest) != want[iso]:
        fail("X-INSTALLER-003", f"{iso} does not match its signed SHA256SUMS line")
    # The kernel and initrd for the network boot are the ISO's own, so they match it.
    nb_dir = os.path.join(cache, "netboot")
    shutil.rmtree(nb_dir, ignore_errors=True)
    os.makedirs(nb_dir)
    for src, name in (("/casper/vmlinuz", "linux"), ("/casper/initrd", "initrd")):
        subprocess.run(["xorriso", "-osirrox", "on", "-indev", dest, "-extract", src, os.path.join(nb_dir, name)],
                       check=True, capture_output=True)
        os.chmod(os.path.join(nb_dir, name), 0o644)
    rec = {"base_url": base_url, "iso": iso, "iso_sha256": want[iso], "netboot_dir": "netboot",
           "verified_with": keyring}
    with open(os.path.join(cache, "release.json"), "w", encoding="utf-8") as fh:
        json.dump(rec, fh, indent=2)
    print(f"site-installer: fetched and verified {iso} {want[iso]}", flush=True)
    return rec


SHIM = "/usr/lib/shim/shimx64.efi.signed.latest"
GRUBNET = "/usr/lib/grub/x86_64-efi-signed/grubnetx64.efi.signed"


def netboot_files(cache, rec):
    """What the TFTP root serves: Ubuntu's signed shim and network GRUB from the image's
    packages (apt verified them), and the ISO's own kernel and initrd."""
    root = os.path.join(cache, rec["netboot_dir"])
    files = {"bootx64.efi": SHIM, "grubx64.efi": GRUBNET,
             "linux": os.path.join(root, "linux"), "initrd": os.path.join(root, "initrd")}
    missing = [src for src in files.values() if not os.path.isfile(src)]
    if missing:
        fail("X-INSTALLER-002", "the boot files are missing: " + ", ".join(missing))
    return files


# ------------------------------------------------------------------ serving

class Handler(http.server.BaseHTTPRequestHandler):
    """Serves exactly the files in `routes` (URL path -> file) and nothing else."""
    routes = {}
    reports = {}      # report path -> (answer-file path, host-keys file)
    fetched_by = {}   # answer-file path -> the address that fetched it first
    lock = threading.Lock()

    def do_GET(self):  # noqa: N802 (http.server's name)
        self._send(head_only=False)

    def do_HEAD(self):  # noqa: N802
        self._send(head_only=True)

    def _send(self, head_only):
        url = self.path.split("?", 1)[0]
        path = self.routes.get(url)
        if not path:
            self.send_error(404)
            return
        if url.endswith("/user-data"):
            # The first address to fetch a machine's answer file is the only one that may
            # fetch it again, and the only one whose host-key report is taken.
            client = self.client_address[0]
            with self.lock:
                first = self.fetched_by.setdefault(url, client)
            if first != client:
                print(f"site-installer: REFUSED {url} to {client}: it was fetched first by {first}."
                      " Another machine on this LAN is asking for this answer file: stop and look.", flush=True)
                self.send_error(403)
                return
        size = os.path.getsize(path)
        self.send_response(200)
        self.send_header("Content-Length", str(size))
        self.send_header("Content-Type", "application/octet-stream")
        self.end_headers()
        if not head_only:
            try:
                with open(path, "rb") as fh:
                    shutil.copyfileobj(fh, self.wfile, 1 << 20)
            except (BrokenPipeError, ConnectionResetError):
                print(f"site-installer http: {self.client_address[0]} closed the connection during {self.path}", flush=True)

    def do_POST(self):  # noqa: N802
        """A listed machine reports its host keys once, at the end of its install."""
        entry = self.reports.get(self.path)
        length = int(self.headers.get("Content-Length") or 0)
        if not entry:
            print(f"site-installer: REFUSED a host-key report to an unknown path from {self.client_address[0]}", flush=True)
            self.send_error(404)
            return
        seed_url, target = entry
        client = self.client_address[0]
        with self.lock:
            fetcher = self.fetched_by.get(seed_url)
        if fetcher != client:
            print(f"site-installer: REFUSED a host-key report for {seed_url.rsplit('/', 2)[0]} from {client}:"
                  f" its answer file was fetched by {fetcher or 'no one'}", flush=True)
            self.send_error(403)
            return
        if not 0 < length <= 8192:
            self.send_error(400)
            return
        body = self.rfile.read(length).decode("utf-8", "replace")
        lines = [ln.strip() for ln in body.splitlines() if ln.strip()]
        ok = [ln for ln in lines if re.match(r"^(sshd|initramfs) ssh-ed25519 [A-Za-z0-9+/=]{60,80}( .*)?$", ln)]
        if not ok or len(ok) != len(lines):
            self.send_error(400)
            return
        try:
            fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644)
        except FileExistsError:
            print(f"site-installer: REFUSED a second host-key report for {seed_url} from {client};"
                  f" the first one stands in {target}", flush=True)
            self.send_error(409)
            return
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write("\n".join(" ".join(ln.split()[:3]) for ln in ok) + "\n")
        for ln in ok:
            kind, _typ, blob = ln.split()[:3]
            fp = base64.b64encode(hashlib.sha256(base64.b64decode(blob)).digest()).decode().rstrip("=")
            print(f"site-installer: host key from {client} for {seed_url}: {kind} SHA256:{fp}", flush=True)
        self.send_response(204)
        self.end_headers()

    def log_message(self, fmt, *args):
        print(f"site-installer http: {self.client_address[0]} {fmt % args}", flush=True)


def serve(cfg, cache, out_dir, state_dir, template_path):
    rec = release_record(cache)
    boot = netboot_files(cache, rec)
    served = render(cfg, out_dir, state_dir, rec["iso"], template_path)
    tftp = os.path.join(out_dir, "tftp")
    for name, src in boot.items():
        shutil.copyfile(src, os.path.join(tftp, name))
    routes = {f"/iso/{rec['iso']}": os.path.join(cache, rec["iso"])}
    for box in served:
        for f in ("user-data", "meta-data"):
            routes[f"/boxes/{mac_dashed(box['mac'])}/{f}"] = os.path.join(out_dir, "http", "boxes", mac_dashed(box["mac"]), f)
    Handler.routes = routes
    for b in served:  # a new install window: a report kept from an earlier one is set aside
        old = os.path.join(state_dir, f"{b['hostname']}.host-keys")
        if os.path.exists(old):
            os.replace(old, old + ".previous")
    Handler.reports = {f"/boxes/{mac_dashed(b['mac'])}/host-keys/{b['token']}":
                       (f"/boxes/{mac_dashed(b['mac'])}/user-data", os.path.join(state_dir, f"{b['hostname']}.host-keys"))
                       for b in served}
    Handler.fetched_by = {}
    httpd = http.server.ThreadingHTTPServer((str(cfg["address"].ip), cfg["http_port"]), Handler)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    print(f"site-installer: serving {rec['iso']} on {cfg['interface']} {cfg['address']} for "
          + ", ".join(f"{b['hostname']} ({b['mac']})" for b in served), flush=True)
    dns = subprocess.Popen(["dnsmasq", "--keep-in-foreground", f"--conf-file={os.path.join(out_dir, 'dnsmasq.conf')}"])

    def stop(_sig, _frm):
        dns.terminate()

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    rc = dns.wait()
    httpd.shutdown()
    print(f"site-installer: stopped (dnsmasq exit {rc})", flush=True)
    return 0 if rc in (0, -signal.SIGTERM) else 1


def make_usb(cfg, cache, out_dir, state_dir, template_path, hostname, output):
    rec = release_record(cache)
    box = next((b for b in cfg["boxes"] if b["hostname"] == hostname), None)
    if box is None:
        fail("X-INSTALLER-001", f"box file lists no machine named {hostname}")
    work = os.path.join(out_dir, "usb", hostname)
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(os.path.join(work, "nocloud"))
    with open(os.path.join(work, "nocloud", "user-data"), "w", encoding="utf-8") as fh:
        fh.write(answer_file(template_path, hostname, cfg["keys"],
                             one_time_passphrase(state_dir, hostname), locked_console_hash()))
    with open(os.path.join(work, "nocloud", "meta-data"), "w", encoding="utf-8") as fh:
        fh.write(f"instance-id: {hostname}\nlocal-hostname: {hostname}\n")
    iso = os.path.join(cache, rec["iso"])
    grub_cfg = os.path.join(work, "grub.cfg")
    subprocess.run(["xorriso", "-osirrox", "on", "-indev", iso, "-extract", "/boot/grub/grub.cfg", grub_cfg],
                   check=True, capture_output=True)
    os.chmod(grub_cfg, 0o644)
    with open(grub_cfg, encoding="utf-8") as fh:
        text = fh.read()
    text, n = re.subn(r"(linux\s+/casper/vmlinuz)\s+", r"\1 autoinstall 'ds=nocloud;s=/cdrom/nocloud/' " + (cfg["kernel_args"] + " " if cfg["kernel_args"] else ""), text, count=1)
    if n != 1:
        fail("X-INSTALLER-002", f"{rec['iso']}'s /boot/grub/grub.cfg has no /casper/vmlinuz entry to add the answer file to")
    text = re.sub(r"set timeout=\d+", "set timeout=3", text, count=1)
    with open(grub_cfg, "w", encoding="utf-8") as fh:
        fh.write(text)
    if os.path.exists(output):
        os.remove(output)
    subprocess.run(["xorriso", "-indev", iso, "-outdev", output,
                    "-map", os.path.join(work, "nocloud"), "/nocloud",
                    "-map", grub_cfg, "/boot/grub/grub.cfg",
                    "-boot_image", "any", "replay"], check=True, capture_output=True)
    shutil.rmtree(work, ignore_errors=True)
    print(f"site-installer: wrote {output} for {hostname} ({box['mac']}); write it to a USB stick whole "
          "(dd or an image writer)", flush=True)
    return 0


def main(argv=None):
    p = argparse.ArgumentParser(prog="site-installer", description=__doc__.split("\n\n")[0])
    p.add_argument("--box-file", default=os.environ.get("SITE_INSTALLER_BOX_FILE", "/config/site-installer.yaml"))
    p.add_argument("--cache", default="/cache", help="where fetch keeps the ISO, its kernel and initrd")
    p.add_argument("--out", default="/srv/site-installer", help="rendered files")
    p.add_argument("--state", default="/state", help="one-time passphrases (mode 0700)")
    p.add_argument("--template", default=os.path.join(HERE, "user-data-netboot.yaml"))
    sub = p.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("fetch")
    f.add_argument("--base-url", default="https://releases.ubuntu.com/24.04/")
    f.add_argument("--keyring", default="/usr/share/keyrings/ubuntu-archive-keyring.gpg")
    sub.add_parser("render")
    sub.add_parser("serve")
    u = sub.add_parser("make-usb")
    u.add_argument("--hostname", required=True)
    u.add_argument("--output", required=True)
    a = p.parse_args(argv)
    try:
        if a.cmd == "fetch":
            fetch(a.cache, a.base_url, a.keyring)
            return 0
        cfg = load_box_file(a.box_file)
        if a.cmd == "render":
            served = render(cfg, a.out, a.state, "ISO", a.template)
            print(f"site-installer: rendered {len(served)} machine(s) into {a.out}")
            return 0
        if a.cmd == "serve":
            return serve(cfg, a.cache, a.out, a.state, a.template)
        return make_usb(cfg, a.cache, a.out, a.state, a.template, a.hostname, a.output)
    except InstallerError as exc:
        print(f"site-installer: {exc.code}: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
