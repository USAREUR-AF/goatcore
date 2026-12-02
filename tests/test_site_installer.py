"""ops/bootstrap/site-installer/site-installer.py: the box file, and what render writes.

The lab proof (ops/bootstrap/site-installer/lab/run-proof.sh) boots a blank UEFI VM
from it; these tests hold the files that proof depends on.
"""

import importlib.util
import os
import shutil
import subprocess

import pytest
import yaml

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOOL = os.path.join(ROOT, "ops", "bootstrap", "site-installer", "site-installer.py")
TEMPLATE = os.path.join(ROOT, "ops", "bootstrap", "autoinstall", "user-data-netboot.yaml")
PLAIN = os.path.join(ROOT, "ops", "bootstrap", "autoinstall", "user-data.yaml")
EXAMPLE = os.path.join(ROOT, "ops", "bootstrap", "site-installer", "site-installer.example.yaml")
CATALOG = os.path.join(ROOT, "ops", "errors", "catalog.yaml")
PUBKEY = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBn0dOVz8pYVxS1OnhG2D8+fakefakefakefakefakeAAA zagros-operator"  # opsec-allow: a made-up key, not a real one

spec = importlib.util.spec_from_file_location("site_installer", TOOL)
si = importlib.util.module_from_spec(spec)
spec.loader.exec_module(si)

needs_openssl = pytest.mark.skipif(shutil.which("openssl") is None, reason="openssl not installed")


def box_file(tmp_path, **over):
    keys = tmp_path / "authorized_keys"
    keys.write_text(PUBKEY + "\n")
    with open(EXAMPLE, encoding="utf-8") as fh:
        cfg = yaml.safe_load(fh)
    cfg["authorized_keys_file"] = str(keys)
    cfg.update(over)
    path = tmp_path / "site-installer.yaml"
    path.write_text(yaml.safe_dump(cfg))
    return str(path)


def run(argv):
    return subprocess.run(["python3", TOOL] + argv, capture_output=True, text=True)


def test_missing_box_file_is_x_installer_001(tmp_path):
    res = run(["--box-file", str(tmp_path / "absent.yaml"), "render"])
    assert res.returncode == 2
    assert "X-INSTALLER-001" in res.stderr
    assert "no box file at" in res.stderr


def test_every_code_the_tool_prints_is_in_the_catalog():
    with open(TOOL, encoding="utf-8") as fh:
        src = fh.read()
    with open(CATALOG, encoding="utf-8") as fh:
        codes = {e["code"] for e in yaml.safe_load(fh)["entries"]}
    used = set(__import__("re").findall(r"X-INSTALLER-\d{3}", src))
    assert used and used <= codes


@pytest.mark.parametrize("over, words", [
    ({"boxes": []}, "boxes must list"),
    ({"boxes": [{"mac": "00:00:5e:00:53:01", "hostname": "a"}, {"mac": "00:00:5e:00:53:01", "hostname": "b"}]}, "listed twice"),  # opsec-allow: RFC 7042 documentation MAC
    ({"boxes": [{"mac": "not-a-mac", "hostname": "a"}]}, "is not a MAC address"),
    ({"address": "192.0.2.10"}, "with its prefix"),
    ({"schema": "other"}, "schema must be"),
    ({"interface": "enp1s0\ndhcp-range=192.0.2.100,192.0.2.150"}, "one interface name"),
    ({"interface": "a b"}, "one interface name"),
    ({"interface": "x" * 16}, "one interface name"),
    ({"interface": ""}, "one interface name"),
])
def test_bad_box_file_is_refused(tmp_path, over, words):
    with pytest.raises(si.InstallerError) as exc:
        si.load_box_file(box_file(tmp_path, **over))
    assert exc.value.code == "X-INSTALLER-001"
    assert words in str(exc.value)


def test_a_private_key_in_the_keys_file_is_refused(tmp_path):
    path = box_file(tmp_path)
    (tmp_path / "authorized_keys").write_text("-" * 5 + "BEGIN OPENSSH " + "PRIVATE" + " KEY" + "-" * 5 + "\n")
    with pytest.raises(si.InstallerError, match="public keys only"):
        si.load_box_file(path)


@needs_openssl
def test_render_is_proxy_only_and_answers_listed_macs_only(tmp_path):
    cfg = si.load_box_file(box_file(tmp_path))
    out, state = tmp_path / "out", tmp_path / "state"
    si.render(cfg, str(out), str(state), "ubuntu-24.04.5-live-server-amd64.iso", TEMPLATE)
    conf = (out / "dnsmasq.conf").read_text().splitlines()
    assert "dhcp-range=192.0.2.0,proxy,255.255.255.0" in conf
    # No address range, no lease, no router or other option: proxy replies only.
    assert [ln for ln in conf if ln.startswith("dhcp-range=")] == ["dhcp-range=192.0.2.0,proxy,255.255.255.0"]
    assert not [ln for ln in conf if ln.startswith(("dhcp-option", "dhcp-boot", "dhcp-authoritative"))]
    assert "interface=enp1s0" in conf and "bind-interfaces" in conf and "port=0" in conf
    assert "dhcp-ignore=tag:!known" in conf
    assert sorted(ln for ln in conf if ln.startswith("dhcp-host=")) == [
        "dhcp-host=00:00:5e:00:53:01,set:known", "dhcp-host=00:00:5e:00:53:02,set:known"]  # opsec-allow: RFC 7042 documentation MAC
    assert [ln for ln in conf if ln.startswith("pxe-service=")] == [
        'pxe-service=tag:known,x86-64_EFI,"site installer",bootx64.efi']
    entry = (out / "tftp" / "grub" / "boxes" / "00:00:5e:00:53:01.cfg").read_text()  # opsec-allow: RFC 7042 documentation MAC
    assert "as core-a-prod-north-karbon" in entry
    assert "url=http://192.0.2.10:8080/iso/ubuntu-24.04.5-live-server-amd64.iso" in entry
    assert "'ds=nocloud-net;s=http://192.0.2.10:8080/boxes/00-00-5e-00-53-01/'" in entry
    assert "cloud-config-url=/dev/null" in entry
    assert sorted(os.listdir(out / "http" / "boxes")) == ["00-00-5e-00-53-01", "00-00-5e-00-53-02"]


@needs_openssl
def test_answer_file_keeps_the_luks_layout_and_adds_ssh_unlock(tmp_path):
    cfg = si.load_box_file(box_file(tmp_path))
    out, state = tmp_path / "out", tmp_path / "state"
    si.render(cfg, str(out), str(state), "x.iso", TEMPLATE)
    doc = yaml.safe_load((out / "http" / "boxes" / "00-00-5e-00-53-02" / "user-data").read_text())["autoinstall"]
    with open(PLAIN, encoding="utf-8") as fh:
        plain = yaml.safe_load(fh)["autoinstall"]
    assert doc["storage"]["layout"]["name"] == plain["storage"]["layout"]["name"] == "lvm"
    assert doc["storage"]["swap"] == plain["storage"]["swap"]
    assert doc["identity"]["hostname"] == "obs-a-prod-north-karbon"
    assert doc["identity"]["password"].startswith("$6$")
    assert doc["ssh"] == {"install-server": True, "allow-pw": False, "authorized-keys": [PUBKEY]}
    assert doc["grub"] == {"reorder_uefi": False}
    assert doc["network"]["ethernets"]["any-nic"]["dhcp-identifier"] == "mac"
    assert doc["apt"]["fallback"] == "abort" and doc["apt"]["geoip"] is False
    assert "dropbear-initramfs" in doc["packages"]
    late = "\n".join(doc["late-commands"])
    assert 'command="/usr/bin/cryptroot-unlock"' in late
    assert "-p 2222" in late and "ip=dhcp" in late and "update-initramfs -u" in late
    assert "<WRITE_DROPBEAR_AUTHORIZED_KEYS>" not in late


@needs_openssl
def test_one_time_passphrase_is_per_box_private_and_new_each_window(tmp_path):
    cfg = si.load_box_file(box_file(tmp_path))
    out, state = tmp_path / "out", tmp_path / "state"
    si.render(cfg, str(out), str(state), "x.iso", TEMPLATE)
    a = (state / "core-a-prod-north-karbon.install-pass").read_text()
    b = (state / "obs-a-prod-north-karbon.install-pass").read_text()
    assert len(a) >= 24 and a != b
    assert oct((state / "core-a-prod-north-karbon.install-pass").stat().st_mode & 0o777) == "0o600"
    seed = out / "http" / "boxes" / "00-00-5e-00-53-01" / "user-data"
    assert yaml.safe_load(seed.read_text())["autoinstall"]["storage"]["layout"]["password"] == a
    assert oct(seed.stat().st_mode & 0o777) == "0o600"   # the answer file holds the passphrase
    si.render(cfg, str(out), str(state), "x.iso", TEMPLATE)
    again = (state / "core-a-prod-north-karbon.install-pass").read_text()
    assert len(again) >= 24 and again != a                 # a new window never reuses a value


def test_http_serves_only_its_routes(tmp_path):
    f = tmp_path / "user-data"
    f.write_text("x")
    si.Handler.routes = {"/boxes/00-00-5e-00-53-01/user-data": str(f)}
    import http.server
    import threading
    import urllib.error
    import urllib.request
    httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), si.Handler)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{httpd.server_address[1]}"
    try:
        assert urllib.request.urlopen(base + "/boxes/00-00-5e-00-53-01/user-data").read() == b"x"
        for path in ("/", "/boxes/", "/boxes/00-00-5e-00-53-02/user-data", "/../etc/passwd"):
            with pytest.raises(urllib.error.HTTPError) as exc:
                urllib.request.urlopen(base + path)
            assert exc.value.code == 404
    finally:
        httpd.shutdown()


@needs_openssl
def test_kernel_args_reach_the_boot_entry_and_unsafe_ones_are_refused(tmp_path):
    cfg = si.load_box_file(box_file(tmp_path, kernel_args="console=ttyS0,115200"))
    out = tmp_path / "out"
    si.render(cfg, str(out), str(tmp_path / "state"), "x.iso", TEMPLATE)
    assert "/' console=ttyS0,115200 ---" in (out / "tftp" / "grub" / "boxes" / "00:00:5e:00:53:01.cfg").read_text()  # opsec-allow: RFC 7042 documentation MAC
    with pytest.raises(si.InstallerError, match="kernel_args"):
        si.load_box_file(box_file(tmp_path, kernel_args="x'; reboot"))


ARP_HEADER = "IP address       HW type     Flags       HW address            Mask     Device\n"
MAC1 = "00:00:5e:00:53:01"  # opsec-allow: RFC 7042 documentation MAC
OTHER = "00:00:5e:00:53:99"  # opsec-allow: RFC 7042 documentation MAC
BLOB = "AAAAC3NzaC1lZDI1NTE5AAAAI" + "A" * 43
GOOD = f"sshd ssh-ed25519 {BLOB} root@x\ninitramfs ssh-ed25519 {BLOB}\n".encode()
SEED = "/boxes/00-00-5e-00-53-01/user-data"
META = "/boxes/00-00-5e-00-53-01/meta-data"


class Window:
    """One install window over render's real output, with a neighbour table in which
    127.0.0.1 and 127.0.0.3 are the listed machine (two leases, one MAC) and 127.0.0.2
    is another host."""

    def __init__(self, tmp_path):
        import http.server
        import threading
        cfg = si.load_box_file(box_file(tmp_path))
        self.out, self.state = tmp_path / "out", tmp_path / "state"
        served = si.render(cfg, str(self.out), str(self.state), "x.iso", TEMPLATE)
        arp = tmp_path / "arp"
        arp.write_text(ARP_HEADER + f"127.0.0.1 0x1 0x2 {MAC1} * lo\n"
                       f"127.0.0.3 0x1 0x2 {MAC1} * lo\n127.0.0.2 0x1 0x2 {OTHER} * lo\n")
        si.configure_handler(served, str(self.out), str(self.state), {}, str(arp))
        token = [b["token"] for b in served if b["mac"] == MAC1][0]
        self.report = f"/boxes/00-00-5e-00-53-01/host-keys/{token}"
        self.passfile = self.state / "core-a-prod-north-karbon.install-pass"
        self.keys = self.state / "core-a-prod-north-karbon.host-keys"
        self.seedfile = self.out / "http" / "boxes" / "00-00-5e-00-53-01" / "user-data"
        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), si.Handler)
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def call(self, method, path, data=None, source="127.0.0.1", headers=None):
        import http.client
        conn = http.client.HTTPConnection("127.0.0.1", self.httpd.server_address[1],
                                          source_address=(source, 0), timeout=5)
        conn.request(method, path, body=data, headers=headers or {})
        status = conn.getresponse().status
        conn.close()
        return status


@needs_openssl
def test_answer_file_and_report_are_for_the_listed_mac_and_retired_after_the_report(tmp_path, capsys):
    w = Window(tmp_path)
    try:
        value = w.passfile.read_text()
        assert w.call("GET", SEED) == 200
        assert w.call("GET", META, source="127.0.0.3") == 200    # same MAC, a new lease
        assert w.call("POST", "/boxes/00-00-5e-00-53-01/host-keys", GOOD) == 404  # no token
        assert w.call("POST", w.report + "x", GOOD) == 404     # wrong token
        assert w.call("POST", w.report, b"sshd ssh-rsa xyz\n") == 400
        assert w.call("POST", w.report, b"x" * 9000) == 400   # too long
        assert w.call("POST", w.report, GOOD, headers={"Content-Length": "x"}) == 400
        assert not w.keys.exists()
        assert w.call("POST", w.report, GOOD, source="127.0.0.3") == 204  # the live installer's lease
        assert w.keys.read_text() == f"sshd ssh-ed25519 {BLOB}\ninitramfs ssh-ed25519 {BLOB}\n"
        # Once the report is taken the answer file is no longer served, or kept.
        assert w.call("GET", SEED) == 404 and w.call("GET", META) == 404
        assert not w.seedfile.exists()
        assert w.call("POST", w.report, GOOD) == 409             # the first report stands
        assert w.call("POST", w.report, GOOD, source="127.0.0.2") == 403
        assert w.passfile.read_text() == value                 # after the report: logged only
        log = capsys.readouterr().out
        assert "REFUSED a host-key report" in log and "127.0.0.2" in log
        assert w.report.rsplit("/", 1)[1] not in log            # the token is not logged
    finally:
        w.httpd.shutdown()


@needs_openssl
@pytest.mark.parametrize("method, path_of", [("GET", lambda w: SEED), ("POST", lambda w: w.report)])
def test_a_refused_request_before_the_report_withdraws_the_machine(tmp_path, capsys, method, path_of):
    w = Window(tmp_path)
    try:
        value = w.passfile.read_text()
        assert w.call("GET", SEED) == 200
        assert w.call(method, path_of(w), GOOD if method == "POST" else None, source="127.0.0.2") == 403
        new = w.passfile.read_text()
        assert len(new) >= 24 and new != value                 # the exposed value is gone
        assert oct(w.passfile.stat().st_mode & 0o777) == "0o600"
        assert not w.seedfile.exists()
        assert w.call("GET", SEED) == 404                      # not served again this window
        assert w.call("POST", w.report, GOOD) == 404
        assert not w.keys.exists()
        log = capsys.readouterr().out
        assert "REFUSED" in log and "127.0.0.2" in log and "WITHDRAWN core-a-prod-north-karbon" in log
    finally:
        w.httpd.shutdown()


@needs_openssl
@pytest.mark.parametrize("table", [
    "empty",
    "absent",
    "incomplete",
    "listed MAC under another address",
])
@pytest.mark.parametrize("method", ["GET", "POST"])
def test_the_mac_check_refuses_when_it_cannot_find_the_listed_mac(tmp_path, capsys, table, method):
    w = Window(tmp_path)
    arp = tmp_path / "arp"
    if table == "absent":
        arp.unlink()
    else:
        arp.write_text(ARP_HEADER + {
            "empty": "",
            "incomplete": "127.0.0.1 0x1 0x0 00:00:00:00:00:00 * lo\n",
            "listed MAC under another address": f"127.0.0.9 0x1 0x2 {MAC1} * lo\n",
        }[table])
    try:
        value = w.passfile.read_text()
        if method == "GET":
            assert w.call("GET", SEED) == 403
        else:
            assert w.call("POST", w.report, GOOD) == 403
        new = w.passfile.read_text()
        assert len(new) >= 24 and new != value
        assert "WITHDRAWN core-a-prod-north-karbon" in capsys.readouterr().out
    finally:
        w.httpd.shutdown()


@needs_openssl
def test_the_end_of_the_window_removes_every_answer_file(tmp_path):
    w = Window(tmp_path)
    w.httpd.shutdown()
    si.end_window(str(w.out))
    assert not (w.out / "http" / "boxes").exists()
    assert not (w.out / "tftp" / "grub" / "boxes").exists()


@pytest.mark.skipif(shutil.which("xorriso") is None, reason="xorriso not installed")
@needs_openssl
def test_make_usb_leaves_no_answer_file_when_it_fails(tmp_path):
    cfg = si.load_box_file(box_file(tmp_path))
    cache, out = tmp_path / "cache", tmp_path / "out"
    (cache / "netboot").mkdir(parents=True)
    (cache / "x.iso").write_bytes(b"not an ISO")
    (cache / "release.json").write_text('{"iso": "x.iso", "netboot_dir": "netboot"}')
    with pytest.raises(Exception):
        si.make_usb(cfg, str(cache), str(out), str(tmp_path / "state"), TEMPLATE,
                    "core-a-prod-north-karbon", str(tmp_path / "stick.img"))
    assert not (out / "usb" / "core-a-prod-north-karbon").exists()


@needs_openssl
def test_served_answer_file_reports_host_keys_and_the_usb_one_does_not(tmp_path):
    cfg = si.load_box_file(box_file(tmp_path))
    out = tmp_path / "out"
    si.render(cfg, str(out), str(tmp_path / "state"), "x.iso", TEMPLATE)
    doc = yaml.safe_load((out / "http" / "boxes" / "00-00-5e-00-53-01" / "user-data").read_text())
    last = doc["autoinstall"]["late-commands"][-1]
    assert "http://192.0.2.10:8080/boxes/00-00-5e-00-53-01/host-keys/" in last
    other = yaml.safe_load((out / "http" / "boxes" / "00-00-5e-00-53-02" / "user-data").read_text())
    token = last.split("/host-keys/")[1].split()[0]
    assert len(token) >= 24 and token not in other["autoinstall"]["late-commands"][-1]
    assert "dropbear_ed25519_host_key" in last and "ssh_host_ed25519_key.pub" in last
    usb = yaml.safe_load(si.answer_file(TEMPLATE, "core-a-prod-north-karbon", [PUBKEY], "x" * 32, "$6$x"))
    assert not any("host-keys" in c for c in usb["autoinstall"]["late-commands"])


def test_the_dropbear_keys_and_grub_commands_do_what_they_say(tmp_path):
    second = PUBKEY.replace("zagros-operator", "zagros-operator-2")
    doc = yaml.safe_load(si.answer_file(TEMPLATE, "core-a-prod-north-karbon", [PUBKEY, second], "x" * 32, "$6$x"))
    late = doc["autoinstall"]["late-commands"]
    target = tmp_path / "target"
    (target / "etc" / "default").mkdir(parents=True)
    (target / "etc" / "default" / "grub").write_text('GRUB_DEFAULT=0\nGRUB_CMDLINE_LINUX=""\n')
    for cmd in late:
        if "dropbear/initramfs" in cmd or "etc/default/grub" in cmd or "cloud.cfg.d" in cmd:
            subprocess.run(["sh", "-c", cmd.replace("/target", str(target))], check=True)
    keys = (target / "etc" / "dropbear" / "initramfs" / "authorized_keys").read_text().splitlines()
    prefix = 'command="/usr/bin/cryptroot-unlock",no-port-forwarding,no-agent-forwarding,no-X11-forwarding '
    assert keys == [prefix + PUBKEY, prefix + second]
    assert 'GRUB_CMDLINE_LINUX=" ip=dhcp"' in (target / "etc" / "default" / "grub").read_text()
    keep = yaml.safe_load((target / "etc" / "cloud" / "cloud.cfg.d" / "99-keep-install-ssh-keys.cfg").read_text())
    assert keep == {"ssh_deletekeys": False, "ssh_genkeytypes": []}


CHANGE = os.path.join(ROOT, "ops", "bootstrap", "site-installer", "change-install-passphrase.sh")


def test_change_install_passphrase_runs_as_the_login_user_and_proves_the_change(tmp_path):
    """The script against stand-ins for ssh, sudo, lsblk and cryptsetup, run as an
    ordinary user (as goat@ is): the disk's key changes and the old value is refused."""
    stubs = tmp_path / "bin"
    stubs.mkdir()
    disk = tmp_path / "disk-key"
    disk.write_text("one-time-value-0123456789")
    (stubs / "ssh").write_text('#!/bin/sh\nwhile [ "${1#-}" != "$1" ]; do shift 2; done\nshift\nexec sh -c "$*"\n')
    (stubs / "sudo").write_text('#!/bin/sh\n[ "$1" = -n ] && shift\nexec "$@"\n')
    (stubs / "lsblk").write_text("#!/bin/sh\necho '/dev/vda3 crypto_LUKS'\n")
    (stubs / "cryptsetup").write_text(f"""#!/bin/sh
case "$1" in
  open) cmp -s "$4" {disk} ;;
  luksChangeKey) cmp -s "$3" {disk} && cp "$5" {disk} ;;
  *) exit 9 ;;
esac
""")
    for f in stubs.iterdir():
        f.chmod(0o755)
    old, new = tmp_path / "old", tmp_path / "new"
    old.write_text("one-time-value-0123456789")
    new.write_text("stored-value-abcdefghijkl")
    env = dict(os.environ, PATH=f"{stubs}:{os.environ['PATH']}")
    res = subprocess.run(["bash", CHANGE, "goat@192.0.2.20", str(old), str(new)],
                         capture_output=True, text=True, env=env)
    assert res.returncode == 0, res.stderr
    assert "stored passphrase opens /dev/vda3: yes" in res.stdout
    assert "one-time passphrase opens /dev/vda3: no" in res.stdout
    assert disk.read_text() == "stored-value-abcdefghijkl"
