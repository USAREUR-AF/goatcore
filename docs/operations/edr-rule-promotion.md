# Promoting goat's endpoint rules to paging

Every goat Falco rule and every osquery query runs `detect-only` today: it is recorded and nothing pages. This plan says, per rule, what it becomes when promoted, what will make it fire falsely, and the quiet baseline it must show on the development goatnet before the change that promotes it. Nothing here changes a host: the promotion flag is empty, and a rule is promoted only by its own reviewed change once its baseline holds ([endpoint-detection.md](../design/endpoint-detection.md), stage 3).

## What promotion does

A promoted rule pages through the alert that exists: `EdrFindingPage` (`ops/compose/goat-obs/prometheus/rules/endpoint-detection.yml`) pages an increase of `goat_edr_findings_total{mode="active"}` at severity `high` or `critical`, on Alertmanager's `severity = "critical"` route to the on-call pager ([ADR 1168](../adr/1168-self-hosted-paging-and-automatic-oncall-enrolment.md)). A rule promoted at `medium` or `low`, and every rule left `detect-only`, is counted and shown and never pages. The two routes below are therefore **page** (promoted, high or critical) and **record** (counted, never pages).

For Falco, promotion is the role variable `goat_falco_promote` (`ops/ansible/roles/goat-falco/defaults/main.yml`), a list of rule names, empty: built. A rule named there is rendered with the tag `active` in place of `detect-only` and at the priority `goat_falco_rule_plan` gives it, so its events carry the new mode and severity; a rule not named renders exactly as before. The role refuses a name `goat_falco_rule_plan` does not hold. A goatnet promotes a rule by naming it in that goatnet's group variables in its overlay repository, so the change climbs the release ladder from the development goatnet like any other.

osquery reports host state, not events with a severity, so an osquery query pages only through a goat rule (contract 2) over its results: the rule engine runs it, and the mode is the rule's own. Its promotion therefore has no flag in the `goat-osquery` role; the rules below are designed, not built, with the rule engine.

## Before any rule pages

| Prerequisite | Status |
|---|---|
| `goat-edr` counts each goat rule's events as `goat_edr_findings_total{rule,severity,mode,peer}`, `mode` from the event's Falco tag, every series written at 0 from the first poll and kept across restarts in the state directory | Designed, not built (with the rule engine). Until it is built `EdrFindingPage` has no series to read, and a promoted rule pages nothing |
| The rule's baseline holds on the development goatnet (below) | Not measured: waits on the EDR re-run on the development goatnet |
| One reviewed change per rule, naming it in `goat_falco_promote` for one goatnet | None made |

## The baseline

A rule may be promoted when it produced **no event on any host of the development goatnet for 14 consecutive days**, with the rule as it will be promoted. Fourteen days spans two of Falco's seven-day file retentions and, on the development goatnet, the deploys and package updates that are the expected false-positive sources below. A change to a rule's condition (a narrowing, an exception list) restarts its 14 days. For an osquery row, so does any change to the query's entry in `goat_osquery_queries` (including its removal and return) and any change of the pack a host runs: the deployment's configuration history shows the first, and `count_over_time(goat_osquery_pack{set="full"}[14d:5m])` at the full step count below (4032, or 4033) on every listed host shows the host ran the full pack throughout, which `crontab` and `suid_bin` need. The role writes the series only for the pack the host runs, so a reduced-pack stretch is missing steps, not a 0. The role writes it before its restart handler loads the new pack into osqueryd, so after a pack change the 14 days start at the end of the first deploy run that completes, which has run that handler.

The 14 days count only while the rule's sensor ran. Each sensor role writes `goat_edr_sensor_unit_active` (1 when the sensor's unit is active, written by the role's health timer), and on every host it must be 1 for the whole window, with no gap. Three queries per sensor (`<sensor>` is `falco` or `osquery`), each per host:

```
min_over_time(goat_edr_sensor_unit_active{sensor="<sensor>"}[14d])
count_over_time(goat_edr_sensor_unit_active{sensor="<sensor>"}[14d:5m])
max_over_time((time() - node_textfile_mtime_seconds{file=~".*goat_edr_sensor_<sensor>\\.prom"})[14d:1m])
```

The first must be 1: the unit never reported inactive. The second must be the full step count: 4032 (14 days of 5-minute steps), or 4033 when the query is evaluated at a multiple of five minutes, where Prometheus 2.x includes both ends of the range; one fewer is a missing step: `min_over_time` reads only the samples present, so this count is what shows a gap in the series. The third, checked at one-minute steps (the health timer's interval), must be at most 300: node-exporter serves the last file written, so a health timer that stopped leaves the series at its old value, and a file older than five minutes is the state `EdrSensorCheckStalled` treats as unknown. A host that fails any of the three restarts the 14 days. A host with no sensor series returns no row, so the queries cannot fail for it: run them against the list of hosts that run the sensor (the development goatnet's inventory for `goat-falco` or `goat-osquery`), and a listed host without a row from each query blocks the promotion until its sensor reports for a full window. A quiet count from a sensor that was stopped is not a baseline.

Measured once the counter is built, per rule, on the development goatnet's Prometheus:

```
sum by (rule) (increase(goat_edr_findings_total{mode="detect-only", rule="<rule>"}[14d]))
```

The rule qualifies when this is 0, the rule's series has existed on every Falco host of the development goatnet for the whole 14 days (the series is written at 0 from the first poll, so a missing series means a host that did not report), and Falco ran throughout on each of those hosts, as above.

Until then, measured from each host's files. Falco rotates its file daily, and sooner at 100 MB (`goat_falco_rotate_maxsize`), and keeps seven rotated copies (`goat_falco_rotate_count`), so a 14-day count is two or more collections, summed, each covering the span since the one before. The log directories are `0750` and owned by root, so root's shell expands the file glob (`failglob` refuses a glob that matches nothing), and `pipefail` makes a read error exit non-zero instead of printing an empty count. On each Falco host:

```
set -o pipefail
sudo bash -O failglob -c 'zcat -f /var/log/falco/events.json*' | jq -r 'select(.tags | index("goat")) | select((.time[0:19] + "Z") >= "<start>") | .rule' | sort | uniq -c
```

`<start>` is the collection's start in UTC with whole seconds, `YYYY-MM-DDTHH:MM:SSZ`. Falco writes `time` in UTC with nine fractional digits, so its first 19 characters plus `Z` have the same fixed width, and comparing them as text matches time order.

For an osquery row, on each host. osquery keeps seven 50 MB files (`goat_osquery_rotate_max_files`), so a busy host's files can cover less than 14 days, and the count is two or more collections, as for Falco. Each added row in the window is printed with its columns, counted:

```
set -o pipefail
sudo bash -O failglob -c 'zstdcat -f /var/log/osquery/osqueryd.results.log*' | jq -c 'select(.action == "added" and (.unixTime | tonumber) >= <start, Unix seconds>) | {name, columns}' | sort | uniq -c
```

A row counts toward a query's baseline only when its columns match that query's proposed rule (the table below): a `users` row for a user with no login shell and uid other than 0 does not.

A collection's zero counts only if its files reach back to its start. They do when the oldest record they hold is at or before the start, or, for Falco, when no copy has been rotated away yet (`events.json.7.gz` absent, with `goat_falco_rotate_count` at 7). osquery's first run of each query logs every row as added, so its oldest record dates from that run or from the oldest file still kept:

```
set -o pipefail
sudo bash -O failglob -c 'zcat -f /var/log/falco/events.json*' | jq -r '.time[0:19] + "Z"' | sort | sed -n 1p
sudo bash -O failglob -c 'zstdcat -f /var/log/osquery/osqueryd.results.log*' | jq -r '.unixTime | tonumber' | sort -n | sed -n 1p
```

Where neither holds, the files lost part of the span: collect again sooner, within the span the files hold.

## Falco rules

All six rules are `detect-only` today, in `ops/ansible/roles/goat-falco/templates/goat-rules.yaml.j2`. Each is proposed for the page route; the false-positive sources say which need a narrower condition before their baseline can hold.

| Rule | Now | Promoted | Expected false positives | Before the baseline starts |
|---|---|---|---|---|
| `goat shell in a container` | detect-only, NOTICE (low) | ERROR (high), page | Every Compose healthcheck written as `CMD-SHELL` runs `sh -c` in its container on each interval (12 files under `ops/compose` and `ops/ansible/roles`); 12 roles run `docker exec … sh` during a deploy; an operator's interactive `docker exec` | Narrow to an interactive shell (`proc.tty != 0`) or exclude the container runtime's healthcheck and exec parents; as written it fires every healthcheck interval |
| `goat program run from a temporary directory` | detect-only, WARNING (medium) | ERROR (high), page | An installer or vendor script that unpacks a binary to `/tmp` and runs it; a build or test run on the host. Ansible runs its modules with `python3` from its own temporary directory, so the program is `/usr/bin/python3` and does not match | None known |
| `goat kernel module loaded` | detect-only, WARNING (medium) | ERROR (high), page | Modules loaded by goat's roles at deploy and boot: `goat-relay`, `wireguard-kmod`, `wg-cp0-client`, `egress-shaping`, `network-tap-machine`, `goat-auditd`; Docker's `overlay` and `br_netfilter`; netfilter modules loaded on first use | An exception list of the modules those roles load (a deployment list, as contract 2's `"@name"` lists) |
| `goat ptrace` | detect-only, NOTICE (low) | CRITICAL (critical), page | An operator's `strace` or `gdb` on a host | None known |
| `goat shadow file read` | detect-only, WARNING (medium) | ERROR (high), page | Ansible's `user` module runs as `python3`, which the rule's reader list lacks; where it reads `/etc/shadow` to compare a password, a deploy of the roles that use it (`deadman-watch`, `decoy`, `docker-engine`, `goat-logship`, `ntp-hygiene`) fires the rule | Exclude reads during a deploy, as the first pack's "outside a deploy" condition does (designed, not built), if the baseline shows these reads |
| `goat login or privilege configuration written` | detect-only, WARNING (medium) | ERROR (high), page | A package's maintainer script that edits PAM or sshd configuration under a name the rule's package-manager list lacks (`pam-auth-update`, `ucf`); an operator's `visudo`. No goat role writes these files | Add the maintainer-script helpers to `goat_package_managers` |

## osquery queries

All nine queries run in goat's full pack (`goat_osquery_queries`, `ops/ansible/roles/goat-osquery/defaults/main.yml`), which a host runs when its kernel has readable BTF (`goat_host_detection_tier: ebpf`). Any other host runs the reduced pack, which leaves out `crontab` and `suid_bin` (their `reduced_interval` is `null`): on such a host those two produce no rows, so their baseline and their page cover full-pack hosts only. A source of setuid and cron data on reduced-pack hosts is not built. The queries are `detect-only` in effect: their results are read and recorded, and no rule runs over them. A paging row below is a goat rule over the query's `added` rows, designed, not built.

| Query | Proposed rule | Route | Expected false positives |
|---|---|---|---|
| `users` | A user added with uid 0, or with a login shell | page, high | A role creating a service user with a login shell; system users (no login shell) do not match |
| `authorized_keys` | A key added to any user's `authorized_keys` | page, high | goat's own provisioning or an operator adding a key |
| `sudoers` | A sudoers rule added or changed | page, high | A package that installs a file under `/etc/sudoers.d` |
| `suid_bin` | A setuid binary added | page, high | A package install or upgrade that ships a setuid binary |
| `crontab` | A cron entry added | record, medium | Packages that install `/etc/cron.d` files |
| `kernel_modules` | none: the Falco rule is the live detection | record | Every module load |
| `listening_ports` | none | record | Every service restart and ephemeral listener |
| `systemd_units` | none | record | Every deploy |
| `deb_packages` | none | record | Every package update |

The baseline for a paging row is the same 14 days, counted as the query's `added` rows that the proposed rule would match.
