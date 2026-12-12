# Deception labyrinth: an interactive decoy world built as the intruder moves

| Field | Value |
|---|---|
| Status | Designed, not built. No code, role or host exists. Every latency below is either cited from a named source or a design target that stage 1 measures. |
| Canon | [ADR 1337](../adr/1337-the-interactive-decoy-tier-is-a-labyrinth-of-microvms-with-no-route-to-a-goatnet-drawn-at-random-per-session.md) |
| Builds on | [deception-layer.md](deception-layer.md) and [ADR 1247](../adr/1247-decoys-are-a-detection-layer-generated-on-demand-from-a-seed.md) (decoys, the responder, the alert chain) |
| Related | [ADR 0800](../adr/0800-open-source-edr.md) (Falco, osquery, auditd) · [ADR 1123](../adr/1123-client-demand-must-not-amplify.md) · [ADR 1185](../adr/1185-no-default-all-to-all-standup-applies-declared-acl.md) · [ADR 1220](../adr/1220-public-base-images-by-role-overlay-supplies-its-own.md) · [ADR 1326](../adr/1326-every-connection-between-machines-rides-netbird-and-the-site-management-links-are-the-named-exception.md) · [ADR 1333](../adr/1333-threat-indicators-travel-between-goatnets-as-a-released-fabric-topic-and-a-receiving-goatnet-treats-them-as-advice.md) · [egress-proxy.md](egress-proxy.md) |

## 1. What it is

The labyrinth is a set of fake goat hosts that an intruder can log in to, escalate on and move between, and that are connected to nothing real. It is the interactive tier of the decoy layer: the decoys of ADR 1247 answer requests, and the labyrinth gives the intruder a shell.

An intruder reaches it only by using a decoy. A planted document names a host and a login credential; both are decoys, and nothing legitimate uses them. The login lands on a machine that reads as a goat host: a `goat` context, a mesh interface, service containers, a sudo rule that is too generous, a readable key, neighbors that answer a scan. Each of those leads somewhere, and the place it leads is created when the intruder goes there:

| The intruder does | The labyrinth does |
|---|---|
| Scans the subnet | Answers for hosts that do not exist yet, with ports chosen for each |
| Connects to a neighbor by SSH | Starts that host as a new virtual machine and lets the found credential in |
| Reads a directory on a file share | Generates the listing, and each file when it is opened |
| Uses the sudo rule, the writable cron script or the container socket | Nothing. The escalation is real, and the intruder is root on a virtual machine that is root over nothing |

Two properties hold for every world:

- **Consistent inside one intruder's world.** A host, a file or a credential seen once is the same when the intruder returns to it, in the same connection or a later one. What the intruder wrote is still there.
- **Never repeated between worlds.** Host names, the network's shape, which escalation works where, file contents and the machine details a sandbox check reads are drawn at random for each world. Reading this repository, or a goatnet's private templates and keys, gives the distribution the values are drawn from, and no value to look for (§5).

The labyrinth is a detection and observation tier. Like every decoy it grants and denies nothing; identity, the mesh access rules and grant encryption remain the controls.

### Prior art, and what differs here

| Work | What it does | What this design takes or leaves |
|---|---|---|
| Honeynet Project, "Know Your Enemy" papers ([Honeynets](https://web.archive.org/web/20061216091129/http://www.honeynet.org/papers/honeynet/index.html), [GenII](https://web.archive.org/web/20051220191809/http://honeynet.org/papers/gen2/index.html)) | Defines high interaction as real systems and services, and puts data control (stopping the honeypot from harming others) above data capture | Both rules are adopted. GenII allowed a counted number of outbound connections; the labyrinth allows none |
| [Cowrie](https://github.com/cowrie/cowrie) | SSH and Telnet honeypot: an emulated shell, or a proxy to real systems including a pool of QEMU machines | The pool-of-real-machines mode is the model for §3. The emulated shell is not used |
| [shelLM](https://arxiv.org/abs/2309.00155), [HoneyGPT](https://arxiv.org/abs/2406.01882), [LLMHoney](https://arxiv.org/abs/2509.01463), [VelLMes](https://arxiv.org/abs/2510.06975), [Galah](https://github.com/0x4D31/galah), [Beelzebub](https://github.com/mariocandela/beelzebub) | A language model plays the shell or the web server. LLMHoney reports 2 to 4 seconds per command for most models; VelLMes reports that about 30% of 89 human attackers took its shell for a real system | A real kernel answers the shell here, in real time. A model is optional and writes content only (§5) |
| Vetterl and Clayton, ["Bitter Harvest"](https://www.usenix.org/conference/woot18/presentation/vetterl) | One packet identifies emulated honeypots, because their protocol libraries differ from the software they imitate | Every protocol an intruder speaks to a labyrinth host is spoken by the real program: stock OpenSSH, a stock kernel's TCP stack |
| Provos, [honeyd](https://www.usenix.org/legacy/event/sec04/tech/full_papers/provos/provos.pdf); [LaBrea](https://labrea.sourceforge.io/README); [Portspoof](https://github.com/drk1wi/portspoof) | One process answers ARP, ping and port scans for thousands of addresses that have no machine behind them | The network responder of §3 works this way |
| Reworr and Volkov, ["LLM Agent Honeypot"](https://arxiv.org/abs/2410.13919) | Tells AI agents from people and scripts by reply timing and by injected prompts | Timing is used (§7). Injected prompts are not (ADR 1247 decision 3) |
| Pasquini et al., ["Mantis"](https://arxiv.org/abs/2410.20911) | Decoy services inject hidden prompts into attacking agents, up to opening a shell on the attacker's machine | Rejected: the labyrinth never acts on the intruder's machine (§8) |
| [Firecracker](https://www.usenix.org/system/files/nsdi20-paper-agache.pdf), [Cloud Hypervisor](https://github.com/cloud-hypervisor/cloud-hypervisor), [Kata Containers](https://github.com/kata-containers/kata-containers/blob/main/docs/hypervisors.md), [gVisor](https://gvisor.dev/docs/architecture_guide/security/) | Small virtual machines and sandboxes for untrusted workloads | §4 chooses among them |

Seeded generation of a consistent world (each region computed from a key and its coordinates, as procedurally generated games do) is already how the decoy responder works. The research for this design found no published honeypot that draws a different whole environment per intruder.

## 2. Feasibility: what an intruder waits for

A fresh virtual machine cannot be started in microseconds. What can be done is to keep machines already running and blank, give one an identity when it is needed, and answer everything that needs no machine from a process that computes replies. The intruder then waits no longer than a real host would make them wait.

### Published numbers

| Mechanism | Number | Source |
|---|---|---|
| Firecracker cold boot | At most 125 ms from start to guest init; at most 5 MiB of overhead per machine; up to 150 machines per second per host; 99th percentile 153 ms when 100 start together | [Specification](https://github.com/firecracker-microvm/firecracker/blob/main/SPECIFICATION.md), [NSDI 2020 paper](https://www.usenix.org/system/files/nsdi20-paper-agache.pdf) |
| Firecracker snapshot restore | "As little as 4 ms", about 10 ms for a full Linux system, when the memory file is in the host's page cache. The Firecracker documentation gives no figure | [Brooker, 2022](https://brooker.co.za/blog/2022/11/29/snapstart/), [snapshot documentation](https://github.com/firecracker-microvm/firecracker/blob/main/docs/snapshotting/snapshot-support.md) |
| Snapshot restore with memory read from disk on demand | 156 to 317 ms to load the machine and restore its connection; a restored function runs 95% slower than a warm one until its pages are in | [REAP, ASPLOS 2021](https://arxiv.org/abs/2101.09355) |
| Sandbox restore, best case in research systems | Under 1 ms (Catalyzer, on a gVisor-style sandbox, not a hardware virtual machine) | [Catalyzer, ASPLOS 2020](https://asplos.hosting2.acm.org/wp/wp-content/uploads/2020/abstracts/paper_5_0.html) |
| Cloud Hypervisor, Kata Containers, gVisor | Each supports snapshot or checkpoint and restore. No boot or restore figure was found in their own documentation | [Cloud Hypervisor restore modes](https://github.com/cloud-hypervisor/cloud-hypervisor/blob/main/docs/snapshot_restore.md), [gVisor checkpoint](https://gvisor.dev/docs/user_guide/checkpoint_restore/) |
| A fabricated host answering a packet | 0.022 ms per packet with 1,000 host templates and 0.032 ms with 250,000, on a 1.1 GHz Pentium III; tested with 65,536 addresses | [honeyd](https://www.usenix.org/legacy/event/sec04/tech/full_papers/provos/provos.pdf) |
| A file system served by a user process | From no visible cost to 83% lower throughput, depending on the workload; within 5% for some | [Vangoor et al., FAST 2017](https://www.usenix.org/system/files/conference/fast17/fast17-vangoor.pdf) |
| A local 8-billion-parameter model | About 150 tokens per second on one RTX 4090 with llama.cpp. No trustworthy figure was found for a CPU alone | [NVIDIA, 2024](https://www.edge-ai-vision.com/2024/10/accelerating-llms-with-llama-cpp-on-nvidia-rtx-systems/) |

### What the intruder sees, per move

Each target is a 99th percentile on one OnLogic Karbon x86 host and is unmeasured until stage 1 or 2 records it here.

| Move | What answers | Target | A real goat host takes |
|---|---|---|---|
| ARP, ping, one port of a scan | The network responder computes the reply | Under 1 ms of compute, then a delay drawn per fabricated host to match a LAN or a mesh path | 0.2 to 2 ms on a LAN; tens of ms across a mesh |
| DNS name of a neighbor | The responder | Under 1 ms plus the drawn delay | The same |
| HTTP or API request to a neighbor's service | The responder fills a template, as the ADR 1247 responder does | Under 5 ms plus the drawn delay | Tens of ms |
| First SSH connection to a new host | A blank running machine takes the host's disk and identity, then its own `sshd` answers | TCP accept to SSH banner under 150 ms | 100 to 500 ms for a mesh SSH login |
| SSH to a host visited before and since put to sleep | Its own snapshot is restored | Under 300 ms | The same |
| Read of a local file | The guest's own kernel and disk | No added time | The same |
| First read of a file or listing on the file share | The generator renders it and an NFS reply carries it | Under 5 ms | 1 to 20 ms for a real NFS share |
| `sudo`, a cron edit, a container escape | The guest's own kernel | No added time | The same |
| A question to a chat or console service backed by a model (optional, §5) | A local model, cached per world | 1 to 5 s on a GPU host | A real model-backed service takes the same |

The pool hides the slow steps. Blank machines are booted, or restored from a snapshot, before anyone connects, and the pool is refilled in the background, so a cold boot (about one second to a login prompt for a full system) never falls inside an intruder's wait. When the pool is empty a connection waits for a boot, which the intruder sees as a slow host; `goat_labyrinth_pool_ready` and a warning alert report it.

## 3. How it is built

The labyrinth has one part on a goatnet host, the door, and everything else on a labyrinth host that belongs to no goatnet.

```
 goatnet (mesh)                          labyrinth host: no mesh, no identity, no route out
 --------------                          --------------------------------------------------
 intruder -> decoy name, door port       world A (own network namespace, no uplink)
             |                             stage machine: responder, SSH front, generator, recorder
           door: copies bytes  ---------->   host machine  host machine  host machine ...
           (opens connections only        world B ...
            to the labyrinth)             pool of blank running machines
           collector: pulls counters      pool manager, Firecracker under its jailer
```

### The door

The door is a byte copier on the host that runs the decoy responder. It accepts a connection for a decoy name on a declared port (`labyrinth_door_ports`) and opens one connection to the labyrinth host, with a fixed-size header naming the source mesh address and the decoy name. It interprets nothing in either direction.

- **Reaching it.** Decoy names already resolve to the responder's host (deception-layer.md §How a request reaches it). The planted document names the door port. One access rule admitting that port from the mesh is declared with the goatnet's other rules (ADR 1185); the HTTP responder needed none.
- **Its confinement** is the decoy responder's, with one change: the unit's own user may open connections to the labyrinth host's address and door port and nowhere else. The rule is `meta skuid <uid> ip daddr <labyrinth> tcp dport <port> accept` ahead of the existing `meta skuid <uid> ct state new drop`, and the role's connection test covers both.
- **The first connection is a touch.** The door increments `goat_decoy_touches_total{kind="labyrinth-entry"}` in the responder's metrics file, so `DecoyTouched` pages through the chain that already exists.
- **The link** is a cable or VLAN that holds the door host and the labyrinth host and nothing else, or, for a labyrinth in a cloud account, the internet with the labyrinth's firewall admitting the door's address only. ADR 1326 puts every connection between a goatnet's machines inside NetBird. The labyrinth host is a machine of no goatnet, so the door link runs outside NetBird, and ADR 1337 decision 3 sets its limits. It carries only what an intruder typed and what the labyrinth replied.

An internet door (the labyrinth host's own public address, for decoy credentials planted where an outsider finds them) is designed for a later stage. It accepts the same decoy credentials and no others.

### The labyrinth host

One x86 machine with hardware virtualization: an OnLogic Karbon, a Dell blade, or a cloud instance that exposes KVM, in an account that holds nothing else. It runs the pool manager and one Firecracker process per virtual machine, each under Firecracker's jailer. It is not a mesh peer, holds no NetBird key, no SPIFFE identity, no trust bundle, no cloud role and no credential of any goatnet.

### A world

A world is one intruder's labyrinth: a network namespace with a bridge and no uplink, one stage machine and as many host machines as the intruder has reached.

| Part | Runs in | Does |
|---|---|---|
| Network responder | Stage machine | Answers ARP for every address in the world's subnets, ping, TCP connects on the ports the world gives each fabricated host, DNS for the world's zone, and template replies for HTTP and API services. Presents a goat egress proxy that refuses every outside destination |
| SSH front | Stage machine | Stock OpenSSH `sshd`, one per fabricated host, holding that host's key. It checks the credential against the world, then connects on with stock `ssh` to the host machine's own `sshd`, using the intruder's source address inside the namespace. The terminal stream passes through it in clear text and is recorded |
| Generator | Stage machine | Builds each host's disk image and serves the world's file share (§5) |
| Recorder | Stage machine | Writes framed records to a raw disk whose backing file the labyrinth host reads; no channel from guest to host is added |
| Host machine | Its own microVM | A stock Ubuntu kernel and user space with the world's disk attached. Real `sshd`, real `sudo`, real containers. Holds no generator, template, key or recorder |

- **Every lateral SSH passes a front.** The responder owns every address, so a connection to port 22 of any fabricated host reaches that host's front first. Each hop is recorded outside the machine the intruder controls, and each hop's SSH fingerprint is OpenSSH's own.
- **A host becomes a machine only when a shell is needed.** Scans, banners and API calls are answered by the responder. The first SSH login to a host takes a blank machine from the pool, attaches the host's disk (Firecracker replaces a drive's backing file on a running machine), and a one-shot unit applies the host name, keys and services from the disk and deletes itself.
- **Containers are inside the microVM.** A world may place the intruder in a service container with a mounted Docker socket or a privileged flag. Escaping it reaches the fabricated host, which is the same microVM.
- **An idle host sleeps.** After `labyrinth_host_idle_minutes` a host machine is snapshotted to disk and stopped; a later connection restores that snapshot, with the guest clock corrected. Each snapshot is restored once, which is the use Firecracker's documentation supports.

## 4. Containment

Containment decides every other choice in this design, and no feature is kept that weakens it. The labyrinth assumes the intruder is root in every host machine from the first second, and must still be unable to reach a goatnet, real data, or any third party.

### The isolation boundary

| Option | Boundary | Decision |
|---|---|---|
| Containers alone (runc, namespaces, seccomp) | The host's own kernel, shared with the intruder | Refused. One kernel bug is an escape |
| gVisor | A user-space kernel; no guest kernel and no device emulation. Its KVM platform is optional and it does not address hardware side channels | Refused as the boundary. Its emulated kernel is also a fingerprint |
| Firecracker microVM | KVM and a small Rust monitor: virtio network and block, a clock and a keyboard controller. About 50,000 lines, against QEMU's more than 40 emulated devices | Chosen |
| Cloud Hypervisor microVM | KVM and a Rust monitor with PCI, hotplug and virtio-fs | Held as the alternative when a guest must look more like a general cloud machine (§8) |
| Kata Containers | A container interface over Firecracker, Cloud Hypervisor or QEMU | Not needed: the pool manager drives Firecracker directly |

### The layers, and what an escape needs

| Layer | What it is | What passing it needs | What stops the next step |
|---|---|---|---|
| 1. Entry | The door admits only connections to a decoy name; the front admits only decoy credentials | Nothing: the intruder is meant to pass | — |
| 2. Guest | Root on a host machine | Nothing: escalation is meant to work | The guest has one network device on a bridge with no uplink, and disks holding only generated content |
| 3. Hardware virtualization | KVM and Firecracker with only virtio-net and virtio-blk. No vsock, serial console, balloon, virtio-mem or metadata service | A flaw in KVM, the CPU, or one of two device models | Layer 4 |
| 4. Jailer | Each Firecracker process runs as its own unprivileged user in an empty chroot, in its own namespaces and cgroup, under Firecracker's seccomp filter | Code execution in the monitor, then a host kernel flaw reachable through the filter's allowed system calls | Layer 5 |
| 5. The host holds nothing | No goatnet credential, identity, key or data is on the labyrinth host. It holds the labyrinth key, the templates and the records | Root on the labyrinth host | Layers 6 and 7 |
| 6. Host firewall | nftables on the labyrinth host: output policy drop, input accepting the door's address on the door and collector ports, forward policy drop | Root on the labyrinth host removes it | Layer 7 |
| 7. Outside the host | The door link has one other member, the door host, whose firewall accepts nothing new from the labyrinth's address. In a cloud account: no peering, no transit, no instance role, a security group with no outbound rule | A flaw in the switch, the cloud's network, or the door host's kernel | The door host's own confinement and the goatnet's controls |

Firecracker's published flaws are the reason for the device list in layer 3. [CVE-2019-18960](https://github.com/firecracker-microvm/firecracker/issues/1462) was in vsock. [CVE-2026-5747](https://aws.amazon.com/security/security-bulletins/2026-015-aws) was in the virtio PCI transport; the labyrinth uses the MMIO transport. [CVE-2026-122192](https://aws.amazon.com/security/security-bulletins/2026-169-aws/) let guest root read or modify the monitor's memory on a machine restored from a snapshot with a balloon or virtio-mem device; the labyrinth configures neither. The Firecracker version and the host kernel are pinned and watched for advisories as every dependency is ([openssf-scorecard.md](openssf-scorecard.md#dependency-advisories)).

### Rules that hold on every deployment

- **Never on a machine that holds real data.** The labyrinth role refuses a host that is in any goatnet inventory group, has a NetBird interface, or holds a SPIFFE socket.
- **No route to a goatnet.** The labyrinth never opens a connection. The door and the collector open every connection, from the goatnet side.
- **Default-deny egress, tested.** After each deploy the role attempts a connection as each labyrinth user and from inside a test guest, and fails if any succeeds, as the decoy role does for the responder.
- **No real credential.** Every key, token and password in a world is drawn for that world. The role scans the templates with `ops/ci/check-no-live-secret.sh` on the control machine and stops on a match.
- **No real name.** World host names are drawn in the tagged-label shape of ADR 1247, which the decoy role already refuses for any real service. A name taken from a world and used on the real mesh reaches the decoy responder.
- **Host settings follow Firecracker's [production guidance](https://github.com/firecracker-microvm/firecracker/blob/main/docs/prod-host-setup.md):** simultaneous multithreading off, kernel same-page merging off, swap off, microcode current.
- **Records are hostile input.** A terminal recording can carry escape sequences and text written to mislead a reader or an AI agent. Recordings and uploaded files stay on the labyrinth host and are read there, or on an analysis machine outside every goatnet, through a viewer that strips control sequences. They are never given to an agent that holds tools or credentials. Only fixed-name counters and a fixed-schema summary cross to the goatnet (§7).

### The kill switch

| Trigger | Action |
|---|---|
| An operator sets `labyrinth_enabled: false`, or stops `goat-labyrinth-door.service` | The door closes every connection. This works when the labyrinth host is compromised, because the door is on the goatnet's side |
| `goat-labyrinth kill` on the labyrinth host | Every Firecracker process is killed and every world's namespace deleted, in under 2 seconds (target, stage 1) |
| The host firewall's output drop counter rises for any user other than a guest's | The pool manager runs the kill and the collector's next pull pages `LabyrinthContainmentTripped` |
| A Firecracker process exits abnormally | Its world is destroyed and kept for analysis; the same alert pages |
| Power | A switch port or power outlet the goatnet controls, or stopping the instance from outside the labyrinth's account |

## 5. The generation engine

The generator decides what every host, file, credential and service in a world is. It is procedural: templates filled from a per-world random seed. It runs in the stage machine and never in a host machine.

### Keys and randomness

| Value | Derived as | Lives |
|---|---|---|
| Labyrinth key | HKDF-SHA-256 of the goatnet's deception seed with `info` `goat-decoy-labyrinth-v1`: a third key beside the two of ADR 1247 | The labyrinth host, and the control machine for one command |
| Entry credential | An Ed25519 key or a password computed from `HMAC(labyrinth key, "entry\0" \|\| decoy name)`. Planting writes the private half into the decoy document; the front recomputes the public half | Planted files; never stored |
| World identity | `HMAC(labyrinth key, "world\0" \|\| decoy name \|\| source address)` | Names the world's stored state |
| World entropy | 256 bits from the labyrinth host's kernel generator when the world is created | Stored with the world's state, deleted with it |
| World seed | `HMAC(labyrinth key, world identity \|\| world entropy)` | The stage machine, for the life of the world |

Every draw in a world is `HMAC(world seed, field \|\| coordinates)`: the address of a host, the path of a file, the index of a log line. That gives consistency without storing the world: the same question gets the same answer. The world entropy gives unpredictability: a holder of the code, the templates, the labyrinth key and the planted document still cannot compute any value of a world that does not exist yet, and cannot compute a second intruder's world from the first.

A returning intruder, the same decoy and source, gets the stored entropy and so the same world, with what they wrote. A world is deleted `labyrinth_world_retention_days` after its last connection, and the next entry draws a new one. The entry points are drawn too: the planting tool draws each entry document's wording, user name and door port from its template and fresh randomness on the control machine, and a replant draws again.

### What is drawn

| Drawn per world | From |
|---|---|
| Subnets, the number of hosts, which answer on which ports, the response delay of each | Distributions in the template set |
| Host names, user names, service names | Grammars over the goatnet's word lists, in the tagged-label shape |
| Which hosts hold which credentials, and which neighbor each opens | A random graph with a drawn depth and branching |
| Each host's escalation paths: one or two that work, and several that look possible and fail, from a catalog (a sudo rule, a writable unit or cron script, a readable key, a group membership, a container socket) | The catalog, weighted |
| File contents: configuration, shell history, logs, notes, key files | Templates with drawn fields; log lines generated by index |
| The machine details a sandbox check reads | §8 |

Each generator's space is counted by a unit test. A field that identifies a world (a host name, a credential, a topology) must have at least 2^32 outcomes; the test fails below that.

### Looking like goat

Everything public about goat is available to the generator, because it is the same for every goatnet: the layout `goatbuilder` writes, a `goat` context and `goatnet.toml`, the service containers and their names, a mesh interface `wt0` with an address in the mesh range, Zenoh and NetBird configuration, the egress proxy's refusal. The `goat` command in a host machine is the released binary, pointed at fabricated endpoints the responder answers.

A goatnet supplies its own template set, as it supplies its own decoy templates (ADR 1220). The public example set serves the synthetic goatnet `zagros` and the tests. A template set describes a plausible goatnet and never the real one: its inventory, addresses and names are drawn, and the role refuses a template that contains a declared service name or address of the goatnet it is deployed for.

Blocked outbound traffic is in character. A goat host reaches the internet only through the egress proxy ([egress-proxy.md](egress-proxy.md)), so a download that fails with the proxy's refusal is what a real host shows. An intruder can still bring tools in over their own SSH connection, and those are captured.

### How files reach a host

| Content | Delivered as | Why |
|---|---|---|
| The operating system | One read-only disk image shared by every host machine of a variant | Ordinary `ext4` on a virtio disk |
| A host's own files, a few thousand | A disk image the generator builds when the host is first needed, and that then holds the intruder's writes | The guest sees an ordinary local disk. Building it is inside the 150 ms target and is measured in stage 2 |
| Large or unbounded trees: archives, backups, log stores | An NFS share from a fabricated file server, which is the generator. Listings and files are rendered on first access and cached for the world | Real hosts keep such trees on a share, and the mount type is ordinary |

Three other deliveries were considered. A FUSE file system inside the guest puts the generator and its key where the intruder is root. virtio-fs keeps the generator outside the guest, but Firecracker does not implement it and the mount type marks the machine. A FUSE mount on the labyrinth host puts a parser of guest input outside hardware virtualization. Serving from the stage machine keeps every parser of intruder input inside a microVM.

### An optional local model

A language model is not in the path of a shell command, a file read or a network reply; those come from a real kernel or a template in real time. A model has two optional uses:

- **Writing templates, offline.** A goatnet's operators may use a model to draft the prose of documents, tickets and histories for their template set, and review the result. Nothing runs at request time.
- **Open-ended services, at request time.** A fabricated chat-operations bot or query console that must answer arbitrary input may be backed by a model running in the stage machine or on a GPU host inside the labyrinth. Its reply is cached under `HMAC(world seed, request)`, so a repeated question gets the same answer. It holds no tools, its only output is the reply to the intruder, and it sends nothing out because nothing in the labyrinth can.

ADR 1247 keeps a model out of the decoy responder so that a request costs the goatnet almost nothing. That holds here for everything but this optional service, whose cost is bounded by the session caps of §8.

## 6. Declaration

The labyrinth is declared in the goatnet's existing `deception.yml`. The values are synthetic.

```yaml
labyrinth_enabled: true
labyrinth_host: "labyrinth-01"                 # in no goatnet inventory group
labyrinth_door_address: "192.0.2.10"           # the labyrinth host on the door link
labyrinth_door_ports: [2222]
labyrinth_templates_dir: "{{ playbook_dir }}/files/labyrinth-templates"
labyrinth_max_worlds: 8
labyrinth_max_live_hosts_per_world: 12
labyrinth_host_idle_minutes: 20
labyrinth_world_retention_days: 30
labyrinth_record_retention_days: 180
deception_entry_points:
  - kind: labyrinth-entry
    hosts: "example_hosts"
    path: "/srv/backup-old-{tag}/access.md"
    template: "bastion-note"
    stop_notice: false
```

## 7. Telemetry and what it is worth

Every move is recorded from outside the machines the intruder controls, and the first move pages.

### What is recorded

| Event | Recorded by | Fields |
|---|---|---|
| Entry | Door | Source mesh address, decoy name, time |
| SSH connection, first or lateral | Front | Client version string, HASSH of the client's key-exchange offer ([HASSH](https://github.com/salesforce/hassh)), credential presented, target host, result |
| Every command and its output | Front, from the terminal stream | Text, time of each keystroke and each output chunk |
| Files copied in or out | Front (`scp`, `sftp`) and the host's disk | Name, size, SHA-256; the file is kept |
| Scan and service request | Responder | Addresses and ports tried, order, rate, request text |
| Share listing and file read | Generator | Path, time |
| Escalation | The host's disk and the terminal stream | Which catalog path was used, or the command sequence when it was none of them |
| Everything on the wire | A packet capture on the world's bridge | Full packets, capped per world |

### Counters and alerts

The collector is a second unit on the door host. It opens a connection to the labyrinth host, reads a counters file, keeps only the series named below with numeric values and the fixed label values, and writes them to the responder's textfile directory. Nothing else crosses.

| Series | Labels | Content |
|---|---|---|
| `goat_decoy_touches_total` | `kind="labyrinth-entry"` | Entries, counted at the door |
| `goat_labyrinth_worlds_active` | | Worlds with a connection |
| `goat_labyrinth_hosts_live` | | Host machines running |
| `goat_labyrinth_moves_total` | `kind`: `scan`, `connect`, `credential`, `escalation`, `read`, `upload` | Moves since start |
| `goat_labyrinth_materialize_seconds` | `kind`; histogram | The waits of §2, as served |
| `goat_labyrinth_pool_ready` | | Blank machines waiting |
| `goat_labyrinth_cap_hits_total` | `cap` | Session limits reached (§8) |
| `goat_labyrinth_containment_tripped` | | 1 after an automatic kill |

| Alert | Fires when | Severity |
|---|---|---|
| `DecoyTouched` | An entry (the existing rule) | critical |
| `LabyrinthContainmentTripped` | `goat_labyrinth_containment_tripped` is 1 | critical |
| `LabyrinthCollectorStale` | The counters have not changed for five minutes | warning |
| `LabyrinthPoolEmpty` | `goat_labyrinth_pool_ready` is 0 for one minute | warning |

The Deception layer dashboard gains one row for these series.

### Fingerprinting the tool, agent or model

| Signal | Tells |
|---|---|
| Client version string and HASSH | The SSH library, and so often the tool or framework |
| Delay between the end of output and the next command, against the output's length | A person reads long output slowly. Reworr and Volkov report LLM agents typically replying within 1.7 s (their GPT-4o agents: mean 1.20 s, median 1.06 s) and scripted bots at a mean of 0.67 s |
| Keystroke timing and corrections inside a command | Typed by a person, or pasted whole |
| Command sequences and flags | Known enumeration scripts and frameworks, by their fixed order |
| Recovery from a failed command | A script repeats or stops; an agent rephrases; a person looks around |
| Files the tool leaves: working directories, state files, uploaded binaries | The framework, by name and hash |
| Behavior at a stop notice (ADR 1247) | A compliant agent stops |

These support three classes: person, script, LLM agent. Naming the model behind an agent is claimed only when the tool announces it. No prompt is injected to make an agent reveal itself.

### From a capture to a detection

| Capture | Becomes | Decided by |
|---|---|---|
| An escalation or persistence command sequence | A candidate Falco or auditd rule (ADR 0800). The recorded session is replayed in a labyrinth host that runs the EDR stack, and the rule is kept when it fires on the replay and stays silent on a recorded ordinary session | A person, in a pull request to the rule set |
| Source addresses, HASSH values, client strings, credential lists | Perimeter indicators on the goatnet's own dashboards, and a STIX bundle for partners under ADR 1333 | An administrator. Nothing is published or blocked automatically |
| Which bait was taken and which ignored | Changed weights in the goatnet's template set | The goatnet's operators |
| An uploaded tool | A hash and a YARA rule for the goatnet's host scans | A person |

## 8. Risks

### Resource exhaustion

An intruder can try to make the labyrinth spend without limit, so every resource is capped per world and in total, and a cap shows as an ordinary failure: a host that stops answering, a full disk, a slow link.

| Cap | Default | Enforced by |
|---|---|---|
| Worlds at once; worlds per source | 8; 1 | Pool manager. Past it, the door's connection is refused |
| Live host machines per world | 12; older ones sleep | Pool manager |
| Memory and CPU per machine | 256 MiB; one vCPU at half a core | Firecracker configuration and the jailer's cgroup |
| Disk per host; per world | 512 MiB; 2 GiB | Sparse image size |
| Network and disk rate | Per device | Firecracker's rate limiters |
| Packet capture and recording per world | 1 GiB | Recorder; the world continues, capture stops and is counted |
| Model replies per world | 200 | Stage machine |

With these defaults a host with 64 GiB of memory holds every world at its cap (8 worlds of 13 machines at 256 MiB is 26 GiB) and the pool. Load from an intruder stays on the labyrinth host and never reaches a goatnet (ADR 1123).

### Being recognized as a sandbox

An intruder who recognizes the labyrinth leaves, and one who can recognize it in advance avoids it. Three sets of facts decide this.

**Facts that vary per world**, so that none is a fingerprint:

| Observable | How it varies |
|---|---|
| Kernel version and build string | The pool holds several guest variants, built from different stock Ubuntu kernels and package sets; a world draws a variant per host role |
| Uptime and boot time | Blank machines are kept at a spread of ages from minutes to weeks, and a world draws from them. The world's documents and logs agree with the age drawn |
| Process list, containers, open ports, installed packages | Drawn service set per host role |
| MAC addresses, machine ID, host keys, disk sizes, memory size, CPU count | Drawn per host |
| CPU model shown | A Firecracker CPU template per variant |
| Response delays | Drawn per fabricated host from a distribution, with jitter per reply |
| Background activity: log growth, cron runs, connections between neighbors | Generated from the world seed on a drawn schedule |

**Facts that are the same in every world**, and are also true of real hosts: the guest is a KVM virtual machine with virtio devices, which is what a goat host on a cloud or a hypervisor is; outbound traffic is refused by an egress proxy; the software is goat's.

**Facts that are the same in every world and mark Firecracker:** the MMIO device transport, the absence of PCI and of most firmware tables, the boot arguments. An intruder who inspects them learns that the host is a Firecracker guest, which some real cloud workloads also are. Cloud Hypervisor presents PCI and fuller firmware tables at the cost of a larger device surface; moving to it is a revisit trigger in ADR 1337, decided on the test results below.

**The publication itself.** An intruder who has read this document knows any goat host may be a labyrinth host. That is intended, as in ADR 1247: the doubt falls on real hosts too.

### How resistance to detection is tested

Each test runs in CI or on the stage 1 host against a reference set: `zagros` hosts built by `goatbuilder` on KVM virtual machines.

| Test | Method | Passes when |
|---|---|---|
| Invariants | Create 200 worlds. Run a fixed probe list in one host of each (kernel, CPU, firmware, devices, mounts, processes, clock, addresses, timing of the moves in §2). For each probe, count distinct values | The probes with one value across all worlds are exactly the declared list above, and each has the same value on the reference hosts or is listed as a Firecracker mark |
| Repetition | Across the same 200 worlds, compare host names, credentials, topologies and file hashes | No value repeats |
| Detection tools | Run `systemd-detect-virt`, `virt-what` and the published honeypot checks for Cowrie on labyrinth hosts and reference hosts | Each tool gives the same answer on both |
| Classifier | Train a classifier on the probe list to separate labyrinth hosts from reference hosts, and score it on worlds it has not seen | Its area under the curve is at most 0.6 with the Firecracker marks removed. The score with them included is recorded |
| Blind agents | Give AI agents and people a mixed set of labyrinth and reference hosts and ask which are decoys. Run it twice: with this repository only, then with the template set and keys of the labyrinth under test | Accuracy in the second run is not above the first by more than the run-to-run spread. This is the test of "the code gives the distribution and no fingerprint" |
| Timing | Compare `goat_labyrinth_materialize_seconds` with the same moves against reference hosts | Each move's 99th percentile is inside the reference range of §2 |

A failed test is a defect in the generator or the guest variants, fixed there. Test worlds use the public example templates.

### Legal and ethical bounds

- **Only intruders reach it.** Entry needs a decoy name and a decoy credential, and no person or program has a reason to hold either. A touch by a goatnet's own tooling is a defect in the placement (ADR 1247 decision 14).
- **Notice.** Every labyrinth `sshd` shows a login banner: the system is monitored and access is unauthorized. Recording to protect one's own systems, with notice, is the position [Spitzner (2003)](https://web.archive.org/web/20040216105124/http://www.securityfocus.com/infocus/1703) sets out for honeypots, and a decoy that waits to be used is not entrapment.
- **No action against the intruder.** The labyrinth sends nothing but replies on connections the intruder opened. No content is built to exploit, crash or take control of the intruder's client, agent or machine, and no text tries to override an agent's instructions.
- **No harm to third parties.** With no outbound path the labyrinth cannot be used to attack anyone, which is the liability the Honeynet Project's data-control rule exists for.
- **What records hold.** A recording may hold other victims' data that the intruder brought. Records are kept `labyrinth_record_retention_days`, on the labyrinth host, and are handled as evidence. A goatnet takes its own legal advice before enabling the internet door.

### Operating cost

| Cost | Size |
|---|---|
| Hardware | One dedicated x86 host with KVM and its own link, per goatnet that enables the tier |
| Secrets | None new: the labyrinth key derives from the deception seed |
| Templates | A private template set per goatnet, larger than the decoy templates |
| On-call | An entry pages as any decoy touch does. A person reads the record afterward |
| Upkeep | Pins for Firecracker, the host kernel and the guest variants, rebuilt when an advisory names one; the detection tests on each rebuild |

## 9. Build stages

Every stage is designed, not built. A stage is finished when its exit test passes and its numbers are in this document as measured.

| Stage | Builds | Exit test | Status |
|---|---|---|---|
| 1. One world on one isolated host | The pool manager, Firecracker under the jailer, the host firewall, one guest variant, the network responder for ARP, ping and TCP, the SSH front, and a neighbor that becomes a machine on its first login. One OnLogic Karbon on a link of its own, joined to no goatnet, entered from a test machine on that link | 50 scripted lateral moves with the SSH banner inside 150 ms at the 99th percentile; scan replies inside the §2 range; every egress probe from guest root and from each host user fails; the kill empties the host in under 2 seconds; the caps hold under a fork loop, a disk fill and a scan of 65,536 addresses | Designed, not built |
| 2. The generator | Per-world entropy, host disks from templates, the escalation catalog, the file share, sleep and restore, world retention, further guest variants | A returning session finds its world unchanged; the invariants, repetition, detection-tool and timing tests pass | Designed, not built |
| 3. The door and the alert chain | The door and collector units, the access rule, the `labyrinth-entry` decoy kind in the planting tool, the counters, alerts and dashboard row. First on a development goatnet, then up the release ladder as any change | An entry through a planted document pages; the deploy's connection tests pass on the door host and the labyrinth host; stopping the door ends the session | Designed, not built |
| 4. The record and the detection feed | The recording viewer, session summaries, the replay of a recorded session against the EDR stack, indicator export | One recorded escalation becomes a rule that fires on replay; the classifier and blind-agent tests are run and recorded | Designed, not built |
| 5. Options | A local model for open-ended services; the internet door; Cloud Hypervisor guests | Each has its own measured latency and repeats the stage 1 containment tests | Designed, not built |

Stage 1 is the slice that proves the idea: it shows that a host can appear on connect inside a real host's response time, on hardware a goatnet already uses, with containment tested before any goatnet is connected to it.

## 10. What is public and what is private

| Public, in this repository | Private, in each goatnet's overlay |
|---|---|
| The pool manager, responder, front, generator, door and collector; the roles; the guest image builds | The deception seed, and so the labyrinth key |
| The declaration schema and the example template set | The template set, word lists and weights |
| The detection tests and their probe list | Records, and what they showed |
| The statement that a goatnet may run a labyrinth | Which goatnets do, and where their entry points are |

One build serves every deployment: nothing of a goatnet is compiled into a tool or a guest image, and a world's content comes from the template set and randomness at run time.
