# site-installer

Installs Ubuntu 24.04 on a site's new machines over the site LAN, from one host already at
the site. It runs in a container and answers UEFI network boot requests from the machines
listed in its box file, and from no other machine, as a proxy-DHCP server: it never hands
out an address, and the site's DHCP server keeps addressing. Each listed machine gets the
Ubuntu 24.04 live-server installer and its own answer file: its hostname, full-disk LUKS on
LVM with a one-time passphrase, and dropbear in the initramfs so the first-boot unlock is
done over SSH. The same answer file can be written into a copy of the ISO for a USB stick.

A machine not in the box file is logged with its MAC (`PXE(<interface>) <mac> proxy-ignored`)
and gets no answer: that line is how a new machine's MAC is matched to its name and label
([ADR 1282](../../../docs/adr/1282-machine-names-and-labels.md) §8) before it is added.

Status: built; the lab proof (`lab/run-proof.sh`) is the measurement. The procedure is
[bare-metal-install.md, "Network install from a site installer"](../../../docs/operations/bare-metal-install.md#network-install-from-a-site-installer).

| File | What |
|---|---|
| `site-installer.py` | `fetch`, `render`, `serve`, `make-usb` |
| `Dockerfile` | the image: dnsmasq, Python, xorriso, Ubuntu's signed shim and network GRUB |
| `site-installer.example.yaml` | the box file's fields, with synthetic values |
| `change-install-passphrase.sh` | after the first unlock, replaces the one-time passphrase with the stored value and proves the old one no longer opens the disk |
| `../autoinstall/user-data-netboot.yaml` | the answer-file template |
| `lab/run-proof.sh` | the lab proof: a blank UEFI VM installs from it, by network or virtual USB stick |

## Run

```bash
docker build -f ops/bootstrap/site-installer/Dockerfile -t site-installer .
docker run --rm -v /var/lib/site-installer/cache:/cache site-installer fetch
docker run -d --name site-installer --network host --cap-add NET_ADMIN \
  -v /etc/site-installer/site-installer.yaml:/config/site-installer.yaml:ro \
  -v /etc/site-installer/authorized_keys:/config/authorized_keys:ro \
  -v /var/lib/site-installer/cache:/cache:ro -v /var/lib/site-installer/state:/state \
  site-installer serve
docker rm -f site-installer     # when the listed machines are installed
```

A machine installed over the network holds the whole ISO in memory while it installs: it
needs 16 GB of RAM (8 GB was measured too little for the 24.04.5 ISO). A machine with less
installs from the USB image.

`--network host` puts the proxy on the site LAN; it binds the box file's `interface` only.
It needs UDP 67, 69 and 4011 and TCP `http_port` (8080) on that interface. The one-time
passphrases are in the state directory, one file per hostname, mode 0600.

At the end of its install each machine posts its sshd and initramfs (dropbear) ed25519 host
keys to the installer, once, to a path that carries a token made for this install window
and written only into that machine's answer file. The installer takes the report only from
the address that fetched that machine's answer file, and the answer file only by the first
address that fetched it; every other request is refused and logged with its address
(`REFUSED ...`). It keeps the first report as `<hostname>.host-keys` in the state directory
and logs each key's SHA256 fingerprint. Check every connection to the machine against that
file (procedure step 5a); never accept a new host key at the unlock.

What this leaves open: the answer file travels over plain HTTP on the site LAN, so a
machine on that LAN that fetches a listed machine's answer file before the machine does
gets its one-time passphrase and its report token, and the real machine is then refused.
The install window is short, the answer files are served only while the installer runs,
the one-time passphrase stops opening the disk at step 7, and the operator stops at any
`REFUSED` line in the log.

## Errors

| Code | Means |
|---|---|
| X-INSTALLER-001 | the box file is missing, or a field in it is wrong (each is named) |
| X-INSTALLER-002 | no fetched release in the cache: run `fetch` |
| X-INSTALLER-003 | the release's signature or checksum did not verify |
