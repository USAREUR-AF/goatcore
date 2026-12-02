# The site installer: one machine at a site installs the others over the LAN

| Field | Value |
|---|---|
| Status | **Built:** the installer (section 4), in `ops/bootstrap/site-installer/`, with its unit tests (section 8). The lab proof (section 8) is built and measured. `goatbuilder install` (section 6), phase 14's change (section 7) and the hardware proof are designed, not built |
| Decision | [ADR 1283](../adr/1283-every-site-has-one-site-installer-that-installs-its-other-machines-over-the-lan.md) (Proposed) |
| Procedure | [bare-metal-install.md](../operations/bare-metal-install.md) |
| Related | [goatbuilder-build-targets.md](goatbuilder-build-targets.md) §3.1 (platform families), [ADR 1114](../adr/1114-breakglass-node-class-and-two-path-reach.md) (break-glass), [ADR 1282](../adr/1282-machine-names-and-labels.md) (machine names and labels) |

## 1. What it is for

A new machine at a site is installed by the site's installer, a machine already at that site, over the site's own LAN. The person at the site racks, cables and powers the machine on and sets its boot order once; the operators do the rest from a distance, and the machine comes up with an encrypted disk, key-only SSH and the name it was given.

The examples use the synthetic goatnet `zagros`: site LAN `192.0.2.0/24`, the installer `breakglass-01-prod-north-karbon` at `192.0.2.10`, machines `core-a-prod-north-karbon` and `obs-a-prod-north-karbon` (names per [ADR 1282](../adr/1282-machine-names-and-labels.md)), MACs from the documentation range 00-00-5E-00-53-00 to 00-00-5E-00-53-FF (RFC 7042).

## 2. The two cases

| Case | Installer | How it reaches the operators |
|---|---|---|
| **A new site** (no goatnet machine there yet) | the site's break-glass node, installed and joined at our bench, labelled, shipped, cabled and powered on at the site | over the mesh where the goatnet's control plane already runs; at a new goatnet's first site, over its second path (ADR 1114 §3) |
| **A site with a goatnet machine** | that machine, declared as the site's installer | over the mesh |

The mechanism is the same in both; only the machine the site declares differs (`site_installer: <machine>` in the site's group_vars, defaulting to its break-glass node).

## 3. Order of a new site

1. **Bench.** The installer machine is installed (bare-metal-install.md sections 1 to 6), joined (`join-node --class breakglass` for a break-glass node), labelled ([ADR 1282](../adr/1282-machine-names-and-labels.md)) and checked (`doctor --target breakglass`). Each later machine's disk passphrase is put in the team store, and its name and label sheet are recorded in the site's declaration and inventory, with its cabled-port MAC where it is already known.
2. **Site.** The person at the site cables and powers on the installer. The operators reach it.
3. **Each machine.** The person racks, cables and powers it on and sets its firmware (section 5). A machine whose MAC is not yet recorded is not served: the installer's log shows its boot as `PXE(<interface>) <mac> proxy-ignored` (measured in the lab), and the operator matches that MAC to the machine's name and label ([ADR 1282](../adr/1282-machine-names-and-labels.md) §8) and records it. `goatbuilder install` installs it (section 6).
4. **Standup.** `goatbuilder standup <env> --site <site>` from phase 1, as today. Phase 14 reads the installer as built (ADR 1283 decision 3).

## 4. The installer

A container, one image for every site: every value about a site comes from a box file mounted at run time.

| Part | What it does | Status |
|---|---|---|
| Proxy-DHCP | dnsmasq with `dhcp-range=<network>,proxy`, `dhcp-host=<mac>,set:known` for each named machine and `dhcp-ignore=tag:!known`: it answers the UEFI x86-64 network boot of the named machines and of no other, and never offers an address. Bound to the box file's interface | built |
| TFTP | Ubuntu's signed shim and network GRUB (from the `shim-signed` and `grub-efi-amd64-signed` packages), the ISO's own kernel and initrd, and a GRUB entry per named MAC | built |
| HTTP | serves exactly the ISO and each named machine's answer file, nothing else; a machine's answer file only to an address whose MAC in the installer's neighbour table is that machine's, until the machine reports; bound to the installer's LAN address | built |
| Release | `fetch` takes the newest 24.04 live-server ISO from the Ubuntu release directory, checks the release's `SHA256SUMS` signature with the Ubuntu archive keyring and the ISO against it | built |
| Answer file | `user-data.yaml`'s LUKS-on-LVM layout with a one-time passphrase per machine and per install window, the machine's hostname, the operators' keys, dropbear in the initramfs on port 2222 with `ip=dhcp` and a key that may run `cryptroot-unlock` only, `grub: reorder_uefi: false` so the installed disk boots next, DHCP with the MAC as client id so the live installer keeps its boot address, packages from the Ubuntu archive with no offline fallback, and cloud-init told to keep the SSH host keys made at install (it replaces them at first boot otherwise, measured in the lab), so the reported keys stay valid. Two lab network installs fell back to the ISO alone and stopped at `tpm2-tools` while the live installer took a new lease; with the MAC as client id, every lab network install since has installed from the archive (measured) | built |
| Host-key report | at the end of its install the machine posts its sshd and initramfs ed25519 host keys to a path with a per-window token written only into its answer file; the installer serves the answer file and takes the report only from an address whose MAC in its neighbour table is that machine's (the live installer may take a new lease after the fetch, but keeps its MAC), keeps the first report, logs each fingerprint and refuses and logs anything else | built |
| USB image | `make-usb` writes one machine's answer file into a copy of the ISO for a stick | built |

**What stays open.** The answer file, the ISO, the kernel and the initrd travel unencrypted and unsigned on the site LAN, and no part of the installer can prove which machine is asking. Proxy-DHCP answers the listed MACs only and HTTP checks the requester's MAC in the installer's neighbour table, so a host on the LAN that takes a listed machine's MAC passes both; TFTP checks nothing and serves every listed machine's GRUB entry (its hostname and its answer file's address) to any host. While a machine's one-time passphrase is in use (until section 6, step 5):

- a host on the LAN that takes a listed machine's MAC and asks for its answer file gets its one-time passphrase and report token;
- a host that reads the exchange on the way (by ARP spoofing the installer or the machine, or on a mirrored switch port) reads the answer file after the real machine fetched it, and by taking the machine's MAC and address can post its own host keys before the real report, which is then refused;
- a host on the way can also change what it relays: the answer file, the ISO and the initrd are not checked by the machine, and the kernel only where Secure Boot is on, so such a host can install a machine of its own making, and nothing in the window detects that.

A host that asks without the machine's MAC is refused and logged, and the machine is withdrawn (below). Of the three cases above, only a host that posts its own keys leaves a trace: the real report is then refused (`REFUSED`), or no report arrives, and the operator stops at either. A host that only reads the answer file, under the machine's MAC or on the way, and a host that changes the exchange, are not detected: the site LAN is trusted against such hosts for the length of the window, and the one-time passphrase they could learn stops opening the disk at section 6, step 5.

**What limits it.** A one-time passphrase is made for each install window and kept in the installer's state directory (`<hostname>.install-pass`, mode 0600) until the operator replaces it with the stored value and deletes the file. A machine's answer file is served until its host-key report is taken and never after, and every rendered answer file is removed when the window ends. A `REFUSED` request for a machine whose report is not yet taken withdraws that machine for the window: its answer file is no longer served and its one-time passphrase is replaced by a new one that no served file holds, so the machine is installed again in a new window. A `REFUSED` request after the report is taken is logged and changes nothing, since the passphrase in use stops opening the disk at section 6, step 5.

## 5. The machine's firmware

Set once by the person at the site, in firmware setup (`Del` or `F2` at power-on on the host-class models): the UEFI network stack on, IPv4 PXE on, boot order the internal disk first and then UEFI PXE IPv4 on the cabled port; TPM on and restore on AC power loss set to Power On (bare-metal-install.md section 1). A blank disk has no boot entry, so the machine boots from the network; after the install its own disk boots first.

## 6. goatbuilder drives it

`goatbuilder install <env> --site <site> --machine <name>...` (designed):

| Step | What | How it is told it worked |
|---|---|---|
| 1. Plan | reads each named machine's MAC and name from the site's declaration and the site's installer; refuses a machine with no recorded MAC, a name outside [ADR 1282](../adr/1282-machine-names-and-labels.md) (the same rules as `ops/ci/check-machine-names.py`), or an installer the run cannot reach | the plan names each machine, its MAC and the installer |
| 2. Start | writes the box file with the named machines alone, starts the container on the installer over SSH, records its container id | the installer's log says it serves those machines |
| 3. Install | waits for each machine's network boot, answer-file fetch and host-key report in the installer's log | each machine's report is taken; any refusal stops the run |
| 4. Unlock | connects to the machine's initramfs on port 2222 with the reported key and sends the one-time passphrase | the machine's sshd answers with its reported key |
| 5. Replace the passphrase | `cryptsetup luksChangeKey` to the value from the team store, over SSH | the stored value opens the disk and the one-time value does not |
| 6. Stop | removes the container by its recorded id | the installer answers no network boot |

`join-node --install` runs these steps for its machine before its phase 1. `install --usb <file>` writes the USB image for one machine. Error codes are claimed from `ops/errors/catalog.yaml` at build time.

## 7. Standup phase 14

Phase 14, `rescue-and-cross-goatnet`, today first builds the break-glass node after the site's core. With the installer built first, phase 14 reads it as built: it runs `ops/ansible/breakglass-nodes.yml` on it again and its acceptance rows, then the network-jump host and the relay-health boxes as today. Its enrolment into the site's BREAKGLASS group happens at the bench join where the goatnet's control plane already runs, and stays in phase 14 at a goatnet's first site, where the control plane exists only from phase 5 and the mesh from phase 8 (ADR 1283 decision 3). Designed.

## 8. Proof

| Tier | What | Status |
|---|---|---|
| Unit | `tests/test_site_installer.py`: the box file and what the installer renders: proxy-only DHCP, named MACs only, the answer file's layout, the one-time passphrase per machine and per window, the MAC check, the host-key report's refusals, the withdrawal, the answer file retired after the report and at the end of the window, the passphrase change against stand-ins | built |
| Lab | `ops/bootstrap/site-installer/lab/run-proof.sh`: a blank UEFI VM (OVMF, an empty disk, no boot media) on a bridge with a stand-in site DHCP server boots from the installer, installs unattended, reboots, is unlocked over SSH with its reported host key, has its passphrase replaced (the one-time value then refused at boot, the stored value accepted), and is reached over SSH; the capture shows no packet from the installer offers an address; the same by a virtual USB stick | measured: on 2 December 2026, two network runs on separate lab LANs (192.0.2.0/24 and 203.0.113.0/24) at commit 826aea4b and one USB run at 9c82d1c0 passed every step: the installer's replies carried no Your-IP in the packet capture, while the stand-in site server's did; the report from another address was refused; the answer file was gone after the report; no file on the installed system held the one-time value |
| Hardware | one host-class machine at a site installed by its installer | designed |

## 9. Not covered

The small-computer family on `rpi5` and the Jetson families keep their own builders (build targets §3.1). A site whose machines sit on several VLANs needs one installer interface per VLAN; not designed.
