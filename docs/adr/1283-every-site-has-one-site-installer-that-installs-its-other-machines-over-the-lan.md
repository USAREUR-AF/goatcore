# ADR 1283 — Every site has one site installer that installs its other machines over the LAN

| Field | Value |
|---|---|
| Status | Proposed |
| Date | 2026-12-02 |
| Deciders | operator |
| Repo scope | goat core: `crates/goatbuilder` (the `install` verb and `join-node --install`, designed), `ops/bootstrap/site-installer/`, `ops/bootstrap/autoinstall/`, `ops/ansible/breakglass-nodes.yml`, a site's declaration (group_vars and inventory in its overlay) |
| Supersedes | — |
| Superseded by | — |
| Amends | [ADR 1114](1114-breakglass-node-class-and-two-path-reach.md) and [ADR 1183](1183-rescue-nodes-are-part-of-the-site-baseline.md) (the break-glass node is built first, before the site's core, where each places it in standup phase 14) |
| Related | [ADR 1257](1257-every-machine-kind-is-a-goatbuilder-build-target-type-declared-as-data.md) (build targets), [ADR 1141](1141-four-node-host-site-baseline.md) (the four-node site), [ADR 1282](1282-machine-names-and-labels.md) (machine names and labels); design [site-installer.md](../design/site-installer.md); procedure [bare-metal-install.md](../operations/bare-metal-install.md) |

## TL;DR (for a layperson)

Today every new server at a site is installed by someone at the site with a USB stick, a keyboard and a monitor. This decision makes one small machine at each site, its installer, do that job for every other machine there over the site's own network. The installer is normally the site's break-glass box, which is built and checked at our bench, shipped, and only cabled and powered on at the site. From then on, a person at the site racks, cables and powers on each new machine, and we install it from a distance with an encrypted disk. When a site already has one of our machines, that machine is the installer. A USB stick written by the installer stays as the fallback.

## Context

The operator, 2 December 2026, in these words: "we need a generalizable repeatable strategy going forward, like for example setting up th ebreakglass first and then using that to install the core-a,core-b, obs-a,obs-b or something, not an ad hoc hack every time", and "we just need a repeatable plan that can be used in cases that we dont' have another goat net host site already built out colocated."

A host-class machine (the `karbon-801` model of the host-class family, [goatbuilder-build-targets.md](../design/goatbuilder-build-targets.md) §3.1) is installed today from a USB stick holding the Ubuntu 24.04 live-server ISO and the answer file `ops/bootstrap/autoinstall/user-data.yaml`, which sets full-disk LUKS on LVM and key-only SSH ([bare-metal-install.md](../operations/bare-metal-install.md) sections 1 to 4). It stops at a passphrase prompt on the console at first boot. Each machine therefore needs a person at the site with a stick, a keyboard and a monitor, and the person sees the disk passphrase.

The break-glass node (ADR 1114) is built in standup phase 14, `rescue-and-cross-goatnet`, after the site's core (`ops/phases/catalog.yaml`, standup phase 14, which runs `ops/ansible/breakglass-nodes.yml`). It is the site's way in when the mesh or the control plane is down, reached on two paths: the mesh, and a separate overlay declared interim (ADR 1114 §3 and §4). It is the one machine of a site that is meant to be reachable before and without the rest.

A network install needs a server on the machine's LAN that answers its UEFI network boot. The site's own DHCP server keeps addressing: the installer only adds boot information (proxy-DHCP). `docs/design/fleet-management.md` recorded network boot as not needed while every machine was installed by stick at our bench; installing machines at a site from a distance is the need it did not cover.

## Decision

1. **Every site declares one site installer.** It is a machine of the site, named in the site's declaration (`site_installer: <machine>` in the site's group_vars; the field name is proposed and is set by the build). By default it is the site's break-glass node. A site with no break-glass node, or one whose break-glass node cannot serve its LAN, declares another of its machines, such as a goatnet host already at the site. The installer is the same software on whichever machine runs it.

2. **The installer is built first.** For a new site, the installer machine is installed and joined at our bench (bare-metal-install.md sections 1 to 6; `join-node --class breakglass` where it is the break-glass node), labelled by the standard of [ADR 1282](1282-machine-names-and-labels.md), shipped, and cabled and powered on by the person at the site. It reaches the operators over the mesh where the goatnet's control plane already runs (a joining site), or over its second path (ADR 1114 §3) at a new goatnet's first site, whose control plane does not run yet. Every other machine of the site is installed by it.

3. **Standup phase 14 changes.** The break-glass node is no longer first built in phase 14. Phase 14 reads the installer machine as already built: it runs `ops/ansible/breakglass-nodes.yml` on it again (a converged machine is unchanged) and its acceptance rows, then the network-jump host and the relay-health boxes as today. What phase 14 needed from the core becomes:
   - **mesh enrolment into the site's BREAKGLASS group:** at a joining site the goatnet's control plane is up before the site's core, so the bench join enrols the machine; at a goatnet's first site the control plane exists only from phase 5 and the mesh from phase 8, so the enrolment stays in phase 14 for that case;
   - **acceptance rows that read the site's services** (its mesh DNS, the site's acceptance in phase 13): they run in phase 14 as today;
   - **the install of the site's machines:** before phase 1. Standup's preflight (phase 1) refuses a site whose declared machines are not reachable, as today; the installer is how they become reachable.

4. **What the installer serves.** A container ([site-installer.md](../design/site-installer.md)) on the installer machine, bound to the site-LAN interface only, running only for an install window:
   - proxy-DHCP and TFTP for the UEFI x86-64 network boot of the machines the run names, and of no other machine: it never offers an address;
   - per machine, the Ubuntu 24.04 live-server installer and an answer file with that machine's hostname, the same full-disk LUKS on LVM, a one-time disk passphrase, and SSH into the initramfs for the first unlock (dropbear, `ip=dhcp`, a key that may run `cryptroot-unlock` only);
   - a report of the machine's SSH host keys at the end of its install, taken only from the machine's MAC as the installer's neighbour table holds it, so every later connection checks them; the answer file is served to that MAC only, and only until that report.
   The disk passphrase each machine keeps is put in the team store before its install (bare-metal-install.md section 5). After the first unlock the one-time passphrase is replaced by the stored one (`cryptsetup luksChangeKey`), and the change is checked: the one-time value no longer opens the disk.

5. **Which machines.** Every target type whose platform family installs Ubuntu 24.04 from the live-server ISO on UEFI x86-64 (host-class: core, obs and the other types on it). A family with its own builder (small-computer on `rpi5`, the Jetson families) keeps that builder; serving it from the installer is not part of this decision.

6. **goatbuilder drives it** (proposed shape; set by the build):
   - `goatbuilder install <env> --site <site> --machine <name> [--machine <name>]...` reads each machine's cabled-port MAC and name from the site's declaration, writes the installer's box file with those machines alone, starts the installer on the site installer over SSH and records its container id, watches its log for each machine's network boot and host-key report, performs the SSH unlock and the passphrase change with the stored value, checks the reported host keys at each connection, and stops the installer by its container id. The machine is then where `join-node` and `standup` begin.
   - `join-node --install` runs `install` for its one machine first, then its own phases.
   - `install --usb <file>` writes the same answer file into a copy of the ISO for one machine, for a USB stick.
   - Errors come from `ops/errors/catalog.yaml` with codes claimed at build time.

7. **The USB stick is the declared fallback.** Where a machine cannot boot from the network (a firmware without UEFI network boot, a switch port that blocks it), the installer writes the stick and the person at the site boots the machine from it. The unlock and the passphrase change are the same; with no installer to report to, the machine's host keys are taken on first use on the site LAN.

8. **Names and labels** follow [ADR 1282](1282-machine-names-and-labels.md): a machine's name is `<role>-<slot>-<env>-<site>-<hw>`, so a prod site's installer is, for example, `breakglass-01-prod-north-karbon`, and the MAC the installer serves is the one on the machine's label, of its persistent wired port (Karbon: case port 1, `enp5s0`). The installer serves a machine only by the MAC and name recorded for it in the site's declaration. A machine powered on before its MAC is recorded is not served: the installer's log shows its network boot as ignored, with its MAC, which is the boot log ADR 1282 §8 matches the MAC to the name from. Once the MAC is recorded, the next install window serves the machine.

## Alternatives considered

- **A person installs each machine by USB at the site.** Today's path, and kept as the fallback. Needs a keyboard, monitor and stick per machine, and the person types or sees the disk passphrase.
- **Ship every machine pre-installed from our bench.** Works for small sites; for a site of several machines it means every machine passes through our bench and travels installed, and a machine replaced at the site still needs an install there.
- **A full DHCP server on the installer.** Simpler to configure, but two DHCP servers on one LAN hand out conflicting addresses; the site owns addressing.
- **A pre-baked disk image written to each machine** (`ops/bootstrap/build-image-karbon.sh`, a skeleton). Still needs a person to write the disk at the site, or a network boot to write it; the network install reaches the same encrypted end state with Ubuntu's own installer.
- **A hosted provisioning service reached over the internet.** A site's LAN often cannot reach it, and it puts a third party in the path of every machine's first boot.

## Consequences

**Positive.** A site's machines are installed without a person handling a stick, keyboard, monitor or passphrase; the person racks, cables, powers on and sets the boot order once. Every install is the same answer file, so machines come out alike. The disk passphrase a machine keeps never travels the site LAN. The break-glass node is in place before anything else at the site, which is when a way in is most needed.

**Negative.** The installer answers network boot on the site LAN while it runs: the window must be short and the machines named. The answer file travels unencrypted on the site LAN with the one-time passphrase in it, and the installer checks a requester's MAC (proxy-DHCP and HTTP), which a host on the LAN can take; TFTP checks nothing. A host on that LAN that takes a machine's MAC and fetches its answer file, or reads the exchange on the way (ARP spoofing, a mirrored switch port), learns that value until it is replaced, and with the machine's MAC can post its own host keys first; the installer refuses and logs the other request, and the operator stops. A host on the way can also change the answer file, the ISO or the initrd as it relays them, which nothing in the window detects: the site LAN is trusted against hosts on the path while the installer runs. The break-glass node's build moves earlier, so its bench build must not depend on the site's core, and the founder-site case keeps its mesh enrolment in phase 14. A second way of installing x86 machines has to be kept working beside the USB path.

## Assessor view (SCA-R)

Configuration management (CM-2, CM-3): every machine is installed from one reviewed answer file, from a verified Ubuntu release (the release's signed SHA256SUMS checked against the Ubuntu archive keyring). Protection at rest (SC-28): full-disk LUKS from the first boot; the one-time passphrase is replaced by a stored value that never crosses the LAN, and the replacement is verified (IA-5, authenticator management). Remote access (AC-17): key-only SSH, a key restricted to the unlock in the initramfs, host keys taken from the install and checked. Boundary (SC-7): the proxy-DHCP server answers only the named MACs and offers no addresses; HTTP serves a machine's answer file only to its MAC in the installer's neighbour table, a check a host on the LAN can pass by taking that MAC; TFTP checks no MAC. Residual risk: the answer file, the ISO and the initrd are unencrypted and unsigned on the site LAN during the window (SC-8), open to a host that takes a machine's MAC or reads or changes the exchange on the way; the compensating controls are the short window, a one-time passphrase per window, the answer file withdrawn once the machine reports, the refusal and log of any other requester, and the replacement of the one-time passphrase. Changing the exchange on the way is not detected: the site LAN is trusted against hosts on the path during the window.

## Trigger conditions for revisit

- A family other than host-class needs installing at sites (a Pi fleet at a site, a Jetson at a site): extend the installer or keep the family's builder.
- A site LAN where the installer cannot reach the machines (separate VLANs per role): the installer's interface becomes a list, or one installer per VLAN.
- Ubuntu changes its installer so that the live-server ISO no longer installs from a URL with an autoinstall data source.
- A machine family gets a firmware that offers UEFI HTTP boot with TLS: serve over HTTPS and close the plain-HTTP exposure.
