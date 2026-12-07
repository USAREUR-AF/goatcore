# NetBird load test, December 2026

Runs of `ops/netbird-loadtest/` for ADR 1303. Run 1 is step 2; run 2 is step 3.

## Run 1: Rosenpass at 50 peers on the pinned version (2026-12-07)

**Question.** Step 2 of ADR 1303: at 50 peers, does NetBird 0.71.4 with
Rosenpass on reproduce the Signal saturation that ADR 0602 and ADR 1134
describe (Signal traffic dominated by Rosenpass's 524,160-byte public key,
peer uplinks full, connections not forming, offers repeating)? A run with
Rosenpass off on the same hosts is the baseline.

**Method.** `ops/netbird-loadtest/` as committed with this record, on two cloud hosts. The run used these scripts; only `report.py` changed after it, to take uplink rates over each peer's own sample span.
- **Stack host:** goat's management (patched netbird-mgmt), signal-server, NetBird relay
  0.82.0 and postgres-spock at the pins of record. Signal and management run under the
  fleet limits of 1 CPU / 512 MiB.
- **Peer host:** 50 NetBird 0.71.4 clients, each in its own network namespace with its
  uplink shaped to 2 Mbit/s (`tc tbf`).
- **Runs:** `baseline` (Rosenpass off), then `rosenpass` (`--enable-rosenpass`). Each
  run lasted about 30 minutes:
  - warm: 50 peers brought up one after another (about 580 s);
  - churn: 900 s, one event every 10 s with seed 1 (31 down-up, 34 roams to a new
    address, 20 or 21 daemon restarts);
  - quiet: 300 s.
- **Samples:** the stack every 5 s. Every peer's `netbird status --json` and uplink
  counters every 30 s plus the time a sweep takes. Ten random overlay pings per sweep.
- **Message counts:** offers and answers come from the clients' own log lines, since the
  signal-server counts delivered messages but not attempts.

Data for each run is in `data/run1-<run>/`. The overlay address column is dropped
from `peers.tsv`. Rebuild the table with:

    ops/netbird-loadtest/report.py \
      baseline=docs/measurements/netbird-load-test-2026-12/data/run1-baseline,docs/measurements/netbird-load-test-2026-12/data/run1-baseline \
      rosenpass=docs/measurements/netbird-load-test-2026-12/data/run1-rosenpass,docs/measurements/netbird-load-test-2026-12/data/run1-rosenpass

**Results.**

| Metric | baseline (off) | rosenpass (on) |
|---|---|---|
| warm: peers reaching the full mesh | 50 of 50 (median 138 s) | 0 of 50 |
| warm / churn / quiet: peer pairs connected, % | 100.0 / 97.7 / 100.0 | 0.6 / 0.1 / 0.0 |
| warm / churn: overlay ping loss, % | 0.0 / 2.4 | 100.0 / 100.0 |
| warm / churn / quiet: Signal in, Mbit/s | 0.1 / 0.2 / 0.0 | 72.5 / 94.4 / 96.3 |
| Signal in, peak Mbit/s | 0.7 | 113.7 |
| warm / churn: uplink sent per peer, Mbit/s (cap 2) | 0.1 / 0.1 | 1.9 / 2.0 |
| warm / churn / quiet: offers and answers sent per s | 7.3 / 38.3 / 1.0 | 39.1 / 57.1 / 54.2 |
| Signal bytes in per offer or answer sent | 0.7–1.9 KB | 206–230 KB |
| Offers / answers sent, whole run | 27,618 / 11,724 | 91,346 / 24 |
| Client log lines `failed to send` / `context deadline exceeded` | 0 / 28 | 90,846 / 83,757 |
| Messages the signal-server delivered, whole run | 39,590 | 1,199 |
| Signal CPU, peak % of its 1 CPU / memory peak, MiB of 512 | 6 / 12.4 | 13 / 201.4 |
| Management CPU peak % / memory peak, MiB | 4 / 40.0 | 5 / 39.7 |
| Connected pairs quantum-resistant, % | 0 | 100 |

The full per-phase table is printed by `report.py`.

**What it shows.**
- **The saturation reproduces at 50 peers.** With Rosenpass on:
  - every peer's uplink runs at its 2 Mbit/s cap;
  - Signal takes in about 95 Mbit/s, the 50 uplinks combined;
  - 0 of 50 peers reach the full mesh, and overlay pings fail throughout;
  - offers repeat at about 55 a second through the quiet phase, with no churn left to
    cause them.
- **Almost no message completes.** Nearly every offer fails client-side with
  `DeadlineExceeded` before the upload of its 524,160-byte key finishes. The client
  then sends it again, so most of the Signal bytes belong to messages that never
  arrive. That is why bytes per offer sent (about 210 KB) are below one full key. The
  signal-server delivered 1,199 messages in the whole run, against 39,590 with
  Rosenpass off. Answers almost never go out (24), because few offers ever arrive.
- **The bottleneck is the peer uplink, not the signal-server.** Signal stays at 13 % of
  its CPU and 201 of 512 MiB, with no saturation rejections or rate limiting
  (`signal-metrics-final.txt`). Management is idle in both runs.
- **The few pairs that connect are quantum-resistant:** 5 peers had a handshake in warm.
- **The shaper dropped no packets.** The traffic is TCP to Signal, which slows to the
  uplink rate instead of overflowing the queue.

**Sampling.** With Rosenpass on, a status call takes about 4 s on a loaded daemon, so
a sweep of 50 peers took about 220 s instead of 30 s. That gave 2 sweeps in warm, 4
in churn and 1 in quiet. The connectivity percentages use every sweep: 5 of about
340 status calls failed and count as unconnected. Uplink rate needs two sweeps of a
peer in the phase, so quiet has none.

## Run 2: NetBird 0.85.0 with post-quantum off (2026-12-07)

**Question.** Step 3 of ADR 1303: at 50 peers with post-quantum off, does NetBird
0.85.0 form and hold the mesh as 0.71.4 did in run 1's baseline, with no more Signal,
management or signal-server load?

**Method.** As run 1's baseline (same hosts, phases, 2 Mbit/s uplinks and fleet limits;
churn seed 1 gives the same 31 down-up, 34 roam and 21 restart events), with these changes:
- **Peers:** 50 NetBird 0.85.0 clients (`--client-version 0.85.0`, tarball checked
  against `client-sha256.txt`), Rosenpass and ML-KEM off.
- **Stack:** management built from `ops/netbird/` at NetBird v0.85.0 with goat's
  patches (the `netbird-mgmt` build of goatcore #2721), NetBird relay 0.85.0, the same
  signal-server and postgres-spock. Image digests are in `stack-versions.tsv`.
- **Sampler:** `peers/sample.sh` queries the 50 daemons in parallel (committed with this
  record), so a sweep takes as long as the slowest status call.
- **Message counts:** 0.85.0 clients log `sending offer` / `sending answer` at debug,
  so their journals give no send count. The signal-server's own counter of delivered
  messages is the count for this run; `report.py` now prints it for every run.

Data is in `data/run2-v085-off/`. Rebuild the table, with run 1 beside it, with:

    ops/netbird-loadtest/report.py \
      baseline=docs/measurements/netbird-load-test-2026-12/data/run1-baseline,docs/measurements/netbird-load-test-2026-12/data/run1-baseline \
      v085-off=docs/measurements/netbird-load-test-2026-12/data/run2-v085-off,docs/measurements/netbird-load-test-2026-12/data/run2-v085-off

**Results.**

| Metric | run 1 baseline (0.71.4) | run 2 (0.85.0) |
|---|---|---|
| warm: peers reaching the full mesh | 50 of 50 (median 138 s, p90 247 s) | 50 of 50 (median 137 s, p90 257 s) |
| warm / churn / quiet: peer pairs connected, % | 100.0 / 97.7 / 100.0 | 100.0 / 97.4 / 100.0 |
| warm / churn / quiet: connected pairs past a missed rekey, % | 0 / 0 / 0 | 0 / 0 / 0 |
| warm / churn / quiet: overlay ping loss, % | 0.0 / 2.4 / 0.0 | 0.0 / 6.3 / 0.0 |
| warm / churn / quiet: Signal in, Mbit/s | 0.1 / 0.2 / 0.0 | 0.1 / 0.2 / 0.0 |
| Messages the signal-server delivered, whole run | 39,590 | 39,487 |
| Signal bytes in per delivered message, whole run | 783 | 801 |
| Signal CPU, peak % of its 1 CPU / memory peak, MiB of 512 | 6 / 12.4 | 5 / 12.4 |
| Management CPU peak % / memory peak, MiB | 4 / 40.0 | 5 / 45.5 |
| Client log lines `failed to send` / `context deadline exceeded` | 0 / 28 | 7 / 30 |
| Uplink sent per peer, Mbit/s (cap 2); shaper drops | 0.1; 0 | 0.1; 0 |

**What it shows.**
- **0.85.0 with post-quantum off behaves as 0.71.4 does.** Every peer reaches the full
  mesh in the same time, connected pairs match in every phase, and no pair misses a
  rekey.
- **The 0.85.0 stack carries no more load.** Signal traffic and the signal-server's
  delivered messages are within 1 % of run 1, and 18 bytes more per message. Management
  peaks 5 MiB higher (45.5 against 40.0 MiB of 512); its CPU and the signal-server's stay
  under 6 %.
- **Churn ping loss is 45 of 711 pings, against 15 of 621.** 27 of the 45 were to or
  from a peer within 120 s of its down-up event, while it reconnects; connected pairs
  in churn match run 1. The pinged pairs are random and unseeded, so one run each does
  not separate the version from the pairs drawn.
- **goat's signal-server and the 0.85.0 management work with 0.85.0 clients
  unchanged.** The NetBird relay 0.85.0 (`relay.log`) accepted 132 client connections
  and refused none; 8 closed on a health-check timeout, 7 in churn and 1 22 s into quiet.
