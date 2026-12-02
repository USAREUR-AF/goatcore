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
It needs UDP 67, 69 and 4011 and TCP `http_port` (8080) on that interface.

Each start of `serve` is one install window. It makes a new one-time passphrase for each
listed machine, in the state directory as `<hostname>.install-pass` (mode 0600), and never
reuses one: a machine installed in an earlier window keeps the value it was given only if
that window's file was kept, so finish step 7 of the procedure for a machine before a new
window lists it. Delete `<hostname>.install-pass` at step 7.

`render` (which writes the files without serving them) also makes a new one-time passphrase for
every listed machine in the state directory it is given. Never run it against the state
directory of a window in progress: a machine installed in that window is left with a disk
that no stored file opens, and is installed again. Give `render` its own `--state` directory.

At the end of its install each machine posts its sshd and initramfs (dropbear) ed25519 host
keys to the installer, once, to a path that carries a token made for this install window
and written only into that machine's answer file. The installer serves a machine's answer
file, and takes its report, only from an address whose MAC in the installer's neighbour
table is that machine's: the live installer may take a new lease after it fetched its
answer file (measured), but it keeps its MAC. It keeps the first report as
`<hostname>.host-keys` in the state directory and logs each key's SHA256 fingerprint. Check
every connection to the machine against that file (procedure step 5a); never accept a new
host key at the unlock.

Once a machine's report is taken, its answer file is no longer served and is removed; when
the window ends (`docker rm -f`, or the container stops), every answer file and GRUB entry
is removed. Every other request for a machine is refused and logged with its address and
MAC (`REFUSED ...`). A refused request before the machine's report withdraws the machine for
the window (`WITHDRAWN ...`): its answer file is no longer served and its one-time
passphrase is replaced, so it is installed again in a new window. A refused request after
the report is logged and changes nothing.

What this leaves open, while a machine's one-time passphrase is in use:

- The answer file, the ISO and the initrd travel unencrypted and unsigned on the site LAN.
  TFTP serves every listed machine's GRUB entry (its hostname and its answer file's
  address) to any host, and the HTTP check is only as good as the neighbour table: a host
  on the LAN that takes a listed machine's MAC passes it.
- A host that reads the exchange on the way (ARP spoofing, a mirrored switch port) reads
  the answer file, with the passphrase and the report token, and with the machine's MAC and
  address can post its own host keys first; the real report is then refused.
- A host on the way can change the answer file, the ISO or the initrd as it relays them.
  Nothing in the window detects that: the site LAN is trusted against hosts on the path
  while the installer runs.

The operator stops at any `REFUSED` or `WITHDRAWN` line and at a missing report, and the
one-time passphrase stops opening the disk at step 7.

The USB image (`make-usb`) holds the one-time passphrase: it is written mode 0600. Delete it
once the stick is written.

## Errors

| Code | Means |
|---|---|
| X-INSTALLER-001 | the box file is missing, or a field in it is wrong (each is named) |
| X-INSTALLER-002 | no fetched release in the cache: run `fetch` |
| X-INSTALLER-003 | the release's signature or checksum did not verify |
