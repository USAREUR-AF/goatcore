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
# One network interface name (Linux allows 15 characters): it is written into dnsmasq.conf.
IFACE_RE = re.compile(r"^[A-Za-z0-9_.:-]{1,15}$")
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
    if not isinstance(cfg.get("interface"), str) or not IFACE_RE.match(cfg.get("interface")):
        problems.append("interface must be one interface name (the site-LAN interface this host serves on),"
                        " at most 15 letters, digits or _ . : -")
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

def write_private(path, text):
    """Write a file only its owner reads (0600), whatever mode an earlier copy had."""
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    os.fchmod(fd, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as fh:
        fh.write(text)


def new_one_time_passphrase(state_dir, hostname):
    """A new one-time install passphrase for the box, for this install window only, kept
    in the state dir (mode 0600) for the first unlock. A value is never reused: a new
    window, or a refused request for the box, replaces it. After the first unlock
    change-install-passphrase.sh replaces it on the disk with the stored value."""
    os.makedirs(state_dir, mode=0o700, exist_ok=True)
    value = secrets.token_urlsafe(24)
    write_private(os.path.join(state_dir, f"{hostname}.install-pass"), value)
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
        passphrase = new_one_time_passphrase(state_dir, host)
        # The report path carries a token made for this window and written only into this
        # machine's answer file, so a path guessed from a MAC is not enough to report.
        token = secrets.token_urlsafe(18)
        write_private(os.path.join(seed, "user-data"),
                      answer_file(template_path, host, cfg["keys"], passphrase, console_hash,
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

def mac_of(arp_table, address):
    """The MAC the installer's neighbour table holds for an address on its LAN, or None.
    A TCP client on the LAN has an entry: the installer needed it to answer."""
    try:
        with open(arp_table, encoding="utf-8") as fh:
            for line in fh.readlines()[1:]:
                f = line.split()
                if len(f) >= 4 and f[0] == address and f[3] != "00:00:00:00:00:00":
                    return f[3].lower()
    except OSError:
        pass
    return None


class Handler(http.server.BaseHTTPRequestHandler):
    """Serves exactly the files in `routes` (URL path -> file) and nothing else. A machine's
    answer file and its host-key report are taken only from an address whose MAC, in the
    installer's neighbour table, is that machine's: the live installer may take a new
    lease after it fetched its answer file, but it keeps its MAC."""
    routes = {}
    machines = {}     # answer-file URL -> the machine's record (see configure_handler)
    reports = {}      # report URL -> answer-file URL
    arp_table = "/proc/net/arp"
    lock = threading.Lock()

    def do_GET(self):  # noqa: N802 (http.server's name)
        self._send(head_only=False)

    def do_HEAD(self):  # noqa: N802
        self._send(head_only=True)

    def _machine_for(self, url):
        for seed, m in self.machines.items():
            if url in (seed, m["meta"]):
                return m
        return None

    def _refuse(self, m, what):
        """Refuse a request from the wrong MAC. Before the machine's report is taken, its
        answer file and one-time passphrase may be exposed: withdraw it for this window."""
        client = self.client_address[0]
        mac = mac_of(self.arp_table, client) or "unknown"
        print(f"site-installer: REFUSED {what} for {m['hostname']} from {client} (MAC {mac}):"
              f" only {m['mac']} may ask. Another machine on this LAN is asking: stop and look.", flush=True)
        if not m["reported"] and not m["withdrawn"]:
            self.withdraw(m)
        self.send_error(403)

    @classmethod
    def retire(cls, m):
        """Stop serving the machine's answer file and remove it."""
        with cls.lock:
            for url in (m["seed"], m["meta"]):
                cls.routes.pop(url, None)
            for f in m["files"]:
                if os.path.exists(f):
                    os.remove(f)

    @classmethod
    def withdraw(cls, m):
        cls.retire(m)
        with cls.lock:
            m["withdrawn"] = True
            for r in [r for r, seed in cls.reports.items() if seed == m["seed"]]:
                cls.reports.pop(r)
            new_one_time_passphrase(m["state_dir"], m["hostname"])
        print(f"site-installer: WITHDRAWN {m['hostname']} for this window: its answer file is no longer"
              " served and its one-time passphrase is replaced; install it again in a new window", flush=True)

    def _send(self, head_only):
        url = self.path.split("?", 1)[0]
        with self.lock:
            path = self.routes.get(url)
        if not path:
            self.send_error(404)
            return
        m = self._machine_for(url)
        if m and mac_of(self.arp_table, self.client_address[0]) != m["mac"]:
            self._refuse(m, f"its answer file ({url})")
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
                print(f"site-installer http: {self.client_address[0]} closed the connection during {url}", flush=True)

    def do_POST(self):  # noqa: N802
        """A listed machine reports its host keys once, at the end of its install."""
        with self.lock:
            seed = self.reports.get(self.path)
            m = self.machines.get(seed) if seed else None
        if not m:
            print(f"site-installer: REFUSED a host-key report to an unknown path from {self.client_address[0]}", flush=True)
            self.send_error(404)
            return
        client = self.client_address[0]
        if mac_of(self.arp_table, client) != m["mac"]:
            self._refuse(m, "a host-key report")
            return
        try:
            length = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            length = -1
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
            fd = os.open(m["keys"], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644)
        except FileExistsError:
            print(f"site-installer: REFUSED a second host-key report for {m['hostname']} from {client};"
                  f" the first one stands in {m['keys']}", flush=True)
            self.send_error(409)
            return
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write("\n".join(" ".join(ln.split()[:3]) for ln in ok) + "\n")
        for ln in ok:
            kind, _typ, blob = ln.split()[:3]
            fp = base64.b64encode(hashlib.sha256(base64.b64decode(blob)).digest()).decode().rstrip("=")
            print(f"site-installer: host key from {client} for {m['hostname']}: {kind} SHA256:{fp}", flush=True)
        m["reported"] = True
        self.retire(m)
        print(f"site-installer: {m['hostname']} reported; its answer file is no longer served", flush=True)
        self.send_response(204)
        self.end_headers()

    def log_message(self, fmt, *args):
        line = re.sub(r"/host-keys/[A-Za-z0-9_-]+", "/host-keys/<token>", fmt % args)
        print(f"site-installer http: {self.client_address[0]} {line}", flush=True)


def configure_handler(served, out_dir, state_dir, routes, arp_table="/proc/net/arp"):
    """Set the HTTP server up for one install window: `routes` (the ISO) plus each
    machine's answer file, its report path, and what to do when it reports."""
    routes = dict(routes)
    machines, reports = {}, {}
    for b in served:
        d = mac_dashed(b["mac"])
        seed, meta = f"/boxes/{d}/user-data", f"/boxes/{d}/meta-data"
        files = [os.path.join(out_dir, "http", "boxes", d, f) for f in ("user-data", "meta-data")]
        routes[seed], routes[meta] = files
        machines[seed] = {"mac": b["mac"], "hostname": b["hostname"], "seed": seed, "meta": meta,
                          "files": files, "state_dir": state_dir,
                          "keys": os.path.join(state_dir, f"{b['hostname']}.host-keys"),
                          "reported": False, "withdrawn": False}
        reports[f"/boxes/{d}/host-keys/{b['token']}"] = seed
    Handler.routes, Handler.machines, Handler.reports, Handler.arp_table = routes, machines, reports, arp_table


def end_window(out_dir):
    """At the end of a window no answer file or GRUB entry is left behind."""
    for d in (os.path.join(out_dir, "http", "boxes"), os.path.join(out_dir, "tftp", "grub", "boxes")):
        shutil.rmtree(d, ignore_errors=True)


def serve(cfg, cache, out_dir, state_dir, template_path):
    rec = release_record(cache)
    boot = netboot_files(cache, rec)
    served = render(cfg, out_dir, state_dir, rec["iso"], template_path)
    tftp = os.path.join(out_dir, "tftp")
    for name, src in boot.items():
        shutil.copyfile(src, os.path.join(tftp, name))
    for b in served:  # a new install window: a report kept from an earlier one is set aside
        old = os.path.join(state_dir, f"{b['hostname']}.host-keys")
        if os.path.exists(old):
            os.replace(old, old + ".previous")
    configure_handler(served, out_dir, state_dir, {f"/iso/{rec['iso']}": os.path.join(cache, rec["iso"])})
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
    end_window(out_dir)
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
    try:
        write_private(os.path.join(work, "nocloud", "user-data"),
                      answer_file(template_path, hostname, cfg["keys"],
                                  new_one_time_passphrase(state_dir, hostname), locked_console_hash()))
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
        # The image holds the one-time passphrase: only its owner reads it.
        umask = os.umask(0o077)
        try:
            subprocess.run(["xorriso", "-indev", iso, "-outdev", output,
                            "-map", os.path.join(work, "nocloud"), "/nocloud",
                            "-map", grub_cfg, "/boot/grub/grub.cfg",
                            "-boot_image", "any", "replay"], check=True, capture_output=True)
        finally:
            os.umask(umask)
        os.chmod(output, 0o600)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    print(f"site-installer: wrote {output} for {hostname} ({box['mac']}); write it to a USB stick whole "
          "(dd or an image writer), then delete it: it holds the one-time passphrase", flush=True)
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
