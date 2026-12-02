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
    assert "dropbear-initramfs" in doc["packages"]
    late = "\n".join(doc["late-commands"])
    assert 'command="/usr/bin/cryptroot-unlock"' in late
    assert "-p 2222" in late and "ip=dhcp" in late and "update-initramfs -u" in late
    assert "<WRITE_DROPBEAR_AUTHORIZED_KEYS>" not in late


@needs_openssl
def test_one_time_passphrase_is_per_box_private_and_stable(tmp_path):
    cfg = si.load_box_file(box_file(tmp_path))
    out, state = tmp_path / "out", tmp_path / "state"
    si.render(cfg, str(out), str(state), "x.iso", TEMPLATE)
    a = (state / "core-a-prod-north-karbon.install-pass").read_text()
    b = (state / "obs-a-prod-north-karbon.install-pass").read_text()
    assert len(a) >= 24 and a != b
    assert oct((state / "core-a-prod-north-karbon.install-pass").stat().st_mode & 0o777) == "0o600"
    seed = yaml.safe_load((out / "http" / "boxes" / "00-00-5e-00-53-01" / "user-data").read_text())
    assert seed["autoinstall"]["storage"]["layout"]["password"] == a
    si.render(cfg, str(out), str(state), "x.iso", TEMPLATE)
    assert (state / "core-a-prod-north-karbon.install-pass").read_text() == a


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


def test_host_key_report_is_taken_once_and_only_from_the_machine_that_fetched_its_answer_file(tmp_path):
    import http.client
    import http.server
    import threading
    seed = tmp_path / "user-data"
    seed.write_text("x")
    target = tmp_path / "core-a-prod-north-karbon.host-keys"
    seed_url = "/boxes/00-00-5e-00-53-01/user-data"
    report = "/boxes/00-00-5e-00-53-01/host-keys/t0ken"
    si.Handler.routes = {seed_url: str(seed)}
    si.Handler.reports = {report: (seed_url, str(target))}
    si.Handler.fetched_by = {}
    httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), si.Handler)
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    port = httpd.server_address[1]
    blob = "AAAAC3NzaC1lZDI1NTE5AAAAI" + "A" * 43
    good = f"sshd ssh-ed25519 {blob} root@x\ninitramfs ssh-ed25519 {blob}\n".encode()

    def call(method, path, data=None, source="127.0.0.1"):
        conn = http.client.HTTPConnection("127.0.0.1", port, source_address=(source, 0), timeout=5)
        conn.request(method, path, body=data)
        status = conn.getresponse().status
        conn.close()
        return status

    try:
        assert call("POST", report, good) == 403             # nobody fetched the answer file yet
        assert call("GET", seed_url) == 200                  # the machine fetches it
        assert call("GET", seed_url) == 200                  # and may again
        assert call("GET", seed_url, source="127.0.0.2") == 403  # another address may not
        assert call("POST", report, good, source="127.0.0.2") == 403
        assert call("POST", "/boxes/00-00-5e-00-53-01/host-keys", good) == 404  # no token
        assert call("POST", report + "x", good) == 404       # wrong token
        assert call("POST", report, b"sshd ssh-rsa xyz\n") == 400
        assert not target.exists()
        assert call("POST", report, good) == 204
        assert target.read_text() == f"sshd ssh-ed25519 {blob}\ninitramfs ssh-ed25519 {blob}\n"
        assert call("POST", report, good) == 409             # first report stands
    finally:
        httpd.shutdown()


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
        if "dropbear/initramfs" in cmd or "etc/default/grub" in cmd:
            subprocess.run(["sh", "-c", cmd.replace("/target", str(target))], check=True)
    keys = (target / "etc" / "dropbear" / "initramfs" / "authorized_keys").read_text().splitlines()
    prefix = 'command="/usr/bin/cryptroot-unlock",no-port-forwarding,no-agent-forwarding,no-X11-forwarding '
    assert keys == [prefix + PUBKEY, prefix + second]
    assert 'GRUB_CMDLINE_LINUX=" ip=dhcp"' in (target / "etc" / "default" / "grub").read_text()
