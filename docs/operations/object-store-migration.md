# Move a site's object store from MinIO to RustFS

This page is for the operator who moves one site's audit store from MinIO to RustFS (ADR 1222). Both are S3 object stores. The audit writer stores audit events in one of them, and the portal and the evictor read from it.

The move is four rounds. A round is one reviewed change to the site's `group_vars`, followed by one run of one playbook, `ops/ansible/object-store.yml`. The change declares the next state of the site. The run moves the site to that state when the evidence on the host says the move is safe, and refuses with the reason and the way back when it does not. [The declarative move: four rounds](#the-declarative-move-four-rounds) is the path to follow.

Underneath, the rounds run the same three steps that every site has always run:

1. Deploy RustFS beside MinIO, at its pinned image.
2. The cutover stages. They move the site's consumers to RustFS one at a time.
3. After the soak, the retirement. It stops MinIO.

The plays of those steps stay callable on their own. Running the cutover play one stage at a time with `--tags` is the tag flow. Use it to read the status of a site, to recover, and when you want to control the move one stage at a time. [Step 2](#step-2-the-cutover-stages) describes every stage, and each round names the stages it runs.

No step and no round deletes data. The MinIO data directory stays on the disk until a person decides to delete it.

A site that does not take part is not changed. `rustfs_enabled` is false by default, and RustFS is an opt-in component. A site that declares nothing new is converged by `object-store.yml` exactly as it is today.

## Terms

| Term | Meaning |
|---|---|
| Audit writer | The service that stores audit events in the object store. It stores one object, called a batch, per 10,000 events or 60 seconds |
| First writer | The audit writer that stores to MinIO. It is the writer the site runs today |
| Second writer | A second audit writer that stores to RustFS during the move. It runs beside the first writer. Its container is `audit-subscriber-rustfs`, and it publishes its metrics on port 9304 of the host |
| Mirror writer | The second writer when a declaration starts it: round 1 declares `audit_subscriber_mirror_store: rustfs`, and the writer role starts it. Same container, same port |
| Overlap | The time during which both writers run. Every event is then stored in both stores |
| Reader | A service that reads audit objects. The portal is the reader in this repository |
| Evictor | The service that deletes the oldest audit data when the bucket is nearly full |
| Default retention | The bucket setting that locks each new object for 30 days. The writer sends no lock of its own, so this setting is the only lock |
| Selector | A variable that says which store one consumer uses: `minio` or `rustfs` |
| Record | The file `/var/lib/goat/rustfs-cutover/cutover.json` on the host. The cutover play writes its progress and its measurements there |
| Journal | The file `journal.tsv` beside the record. It holds one line for each start, end and stop of a stage |
| Drill | One run of every stage, every rollback and the return to MinIO on a development goatnet, with each recovery timed |
| Drill record | A JSON file in the deployment overlay that holds the result of the drill. The plays refuse to start without it |
| Point of no return | Stage 5. Before it, a rollback is a change of configuration. After it, the way back is the return to MinIO |
| Return | The entry point `--tags return`. It moves the writer and the readers back to MinIO after stage 5, and copies the events that only RustFS holds first |
| Ledger | The file `deploy-history.jsonl` under `/var/lib/goat/<component>/` on the host (ADR 1060) |
| Rung | One level of the release ladder (ADR 1120): dev first, then each level above it |
| Soak | Seven days of normal operation on RustFS, with one check each day |
| Round | One reviewed change to the site's `group_vars` and one run of `object-store.yml` after it is merged. The move has four. For example, round 2 is the commit that sets the two reader selectors to `rustfs`, and the run that moves the readers |
| Declaration | What the site's `group_vars` say the site should be: the selectors, the mirror line and `minio_enabled`. The record says what happened; the declaration says what should happen next |
| Tag flow | Running `rustfs-cutover.yml` one stage at a time with `--tags`, as this page described before the rounds |
| Comparison timer | The systemd timer `object-store-compare` on the site host. Once a day it compares the two stores by event, or after the handover makes the soak check |
| Comparison ledger | The file `/var/lib/goat/object-store-compare/days.jsonl` on the host. The comparison timer appends one row per compared day. Round 2 reads it |
| Typed confirmation | A value given with `-e` on the command line for one run, and never committed. It names the site id, so a command pasted from another site fails. Three acts need one |
| `moved_by` | A key in the record that names who moved each consumer: `play` (the tag flow) or `declaration` (a round). A record written before the key existed reads as `play` |

## The declarative move: four rounds

Each round is a small change to the site's `group_vars`, merged through the normal review route. The review is the approval of the change. After the merge you run one command from `ops/ansible`:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini object-store.yml -e target=<site>_hosts
```

`<site>_hosts` is the site's inventory group. The same command converges every round. Only the commit before it changes, and for three acts a typed confirmation on the end of it.

Every role in the run compares the declaration with the host's record (`cutover.json`) and does one of three things: nothing, when the host is already where the site declares it; the one move the declaration asks for, when the evidence holds; or a refusal that changes nothing and prints the reason and the way back. A declaration that is more than one round ahead of the record is refused, the same as a selector changed by hand.

### What one run does, in order

`object-store.yml` runs these plays against the same target, in this order, on every round:

1. `rustfs-bootstrap.yml` and `minio-bootstrap.yml`. RustFS does nothing without `rustfs_enabled: true`. MinIO is skipped on a site that declares `minio_enabled: false`. It is not stopped by this play.
2. `object-store-probe.yml`, which measures whichever stores the site runs.
3. The comparison timer (role `object-store-compare`). It is installed while the site is in a move: the mirror is declared, or a record exists on the host.
4. `obs.yml`, the monitoring play.
5. `audit-subscriber-deploy.yml`, the audit writer. Round 1, round 3 and the return happen here.
6. `portal-deploy.yml` and `audit-fifo-evict.yml`, the two readers. Round 2 and its revert happen here.
7. A short play that stops the mirror writer when round 1 was reverted together with round 2. It does nothing on any other run.
8. `minio-retire.yml`, round 4. It runs last, because it is the one move with no way back.

**Monitoring runs before the writer.** The scrape target of the mirror writer is rendered from the round 1 declaration (see [The scrape of the second writer](#the-scrape-of-the-second-writer)). Stage 2 refuses to start a writer that Prometheus is not set to scrape, so the target must exist first. Because `obs.yml` runs earlier in the same run, round 1 needs one run, not a monitoring run followed by a second run. The same order means that the targets and their `store` labels change in the same run as the services on every later round. On a site with a separate monitoring host this does not hold; see the same section.

### The rounds

| Round | The commit declares | What one run does | The evidence the run requires | The way back |
|---|---|---|---|---|
| 1 | `audit_subscriber_mirror_store: rustfs`, with `rustfs_enabled: true` | Starts the mirror writer beside the first writer: stages 1 and 2. Installs the comparison timer | Stage 1 and stage 2 checks: TLS, secrets, disk, quotas, pins, and the scrape of the mirror before it starts | Revert the commit. The mirror stops once the readers are on MinIO and MinIO is shown complete |
| 2 | `portal_audit_object_store: rustfs`, and `audit_fifo_evict_object_store: rustfs` where the evictor runs | Moves the portal, then the evictor, through their own roles: stage 4 | Stage 3's checks, read from the comparison ledger: the declared clean days, the lock on the newest mirror object, both writers clean | Revert the commit. Each reader that a declaration moved moves back once MinIO is shown complete |
| 3 | `audit_subscriber_object_store: rustfs`, and the mirror line removed | The handover: stages 5, 6 and 7. Only with the typed confirmation | Stage 5's checks: the readers moved, MinIO holds no event that RustFS lacks, the mirror writer fresh and clean | The return: revert rounds 3 and 2 in one commit, and type the acceptance |
| 4 | `minio_enabled: false` | Retires MinIO through the retirement gates: step 3 | The retirement gates: the soak clean for the declared days, the locks, no container or scrape job that names MinIO | None. A restore from the MinIO data directory |

The days are settings of the site. `rustfs_cutover_overlap_days` (7 by default) is the number of clean compared days that round 2 requires. `minio_retire_soak_days` (7 by default) is the number of clean soak days that round 4 requires.

### Three acts need a typed confirmation

A routine deploy that meets a declaration would carry out its move. For most moves that is the point. Three acts are hard to undo, so each needs two things, and neither is enough alone:

1. **The reviewed commit declares what may happen.**
2. **A typed confirmation decides when it happens.** You type it with `-e` on the command line for the one run, with the site id as its value. You never commit it.

| Act | The typed confirmation |
|---|---|
| The handover (round 3): the first writer stops, the point of no return | `-e audit_subscriber_confirm_store_move=<site id>` |
| The return (round 3 reverted): you accept the count of events only RustFS holds | `-e audit_subscriber_return_accept_rustfs_only_events=<site id>` |
| The retirement (round 4), when MinIO still holds locked objects | `-e minio_retire_ack_locked_data=<site id>` |

Without the confirmation the role refuses before the act, changes nothing of its own, and names the confirmation it needs in the refusal. Between the merge and the run you plan, a routine deploy cannot carry out the act by accident. It can only stop and say why.

The CI check `ops/ci/check-typed-confirmations.py` (workflow `typed-confirmations`) refuses a commit that gives a value, in `group_vars`, `host_vars` or any inventory file, to any of five names: the three above, and the tag flow's own `rustfs_cutover_confirm_stop_first_writer` and `rustfs_cutover_return_accept_rustfs_only_events`. It also refuses a non-empty role default for any of the five. A role may declare one with an empty default, and a page may name it.

### Round 1: the mirror writer

Before round 1, set the variables of [Before you start](#before-you-start) and deploy RustFS with [Step 1](#step-1-deploy-rustfs-beside-minio). `object-store.yml` runs `rustfs-bootstrap.yml` too, but that play does not apply the rung order. `deploy-component.sh` does.

The round 1 commit adds one line to the site's `group_vars`:

```yaml
audit_subscriber_mirror_store: rustfs
```

Then run the converge command. The run installs the comparison timer, renders the mirror writer's scrape target (on a site that runs monitoring on the site host), deploys the main writer as before, and then runs stage 1 and stage 2 (the [preflight](#stage-1-preflight) and the [second writer](#stage-2-second-writer)) to start the mirror writer. Every check of those two stages applies. The record shows the second-writer stage with `started_by: declaration`.

Every later run while the line stays runs stage 2 again. A second run changes nothing and keeps the first baseline.

The overlap starts at the next full hour after the first object the mirror stores on RustFS. From then on the comparison timer compares one full day each run. See [The comparison timer](#the-comparison-timer).

### Round 2: the readers

Wait until the comparison ledger shows the declared number of clean days. The round 2 commit sets the two reader selectors and their RustFS secret names:

```yaml
portal_audit_object_store: rustfs
audit_fifo_evict_object_store: rustfs
portal_audit_s3_secret_key_envvar: <SITE>_RUSTFS_PORTAL_AUDIT_S3_SECRET_KEY
audit_fifo_evict_secret_envvar: <SITE>_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY
```

On a site with no evictor, leave out the two evictor lines. Remove in the same commit any `audit_fifo_evict_endpoint` or `audit_fifo_evict_quota_gib` that the site sets to a MinIO value: the evictor role refuses a quota that is not the quota of the store it selects.

Then run the converge command. The portal play judges the evidence once for the run (the stage 3 checks):

- The comparison ledger holds at least `rustfs_cutover_overlap_days` clean days in a row, from the overlap start in the record, with no day left out. The newest day ended no more than 26 hours ago (`rustfs_cutover_compare_max_age_seconds`).
- The newest object the mirror stored is locked in GOVERNANCE mode for the retention period.
- Neither writer has failed a write, dropped an event or restarted since the mirror's baseline.

When the evidence holds, the record gets the overlap stage as stage 3 writes it. The portal is then recorded on RustFS, restarted and checked as [stage 4](#stage-4-readers-move) checks it. The evictor play follows: it requires that no eviction pass is pending, records the evictor on RustFS, checks every reader in `rustfs_cutover_extra_readers`, and enables eviction where the site declares `audit_fifo_evict_enabled: true`. The readers stage is complete when the last reader has moved and been checked. Each move is recorded with `moved_by: declaration`.

When the evidence does not hold, the portal play refuses and nothing moves. The reason starts with `This reader may not move to RustFS yet. Unmet evidence:` and names every unmet item. A ledger that is short fills with time: keep the commit, and run the converge again after the next compared day.

The timer runs hourly and catches up on every closed day in one run, so the newest row stays inside the age rule on its own. A failed day, a wrong lock or a writer that failed does not heal. Revert rounds 2 and 1, fix the cause, and declare round 1 again. That starts a new overlap.

Move every other reader of the audit bucket before round 2, as for stage 4. See [Stage 4](#stage-4-readers-move).

### Round 3: the handover

**Round 3 is the point of no return.** It runs stage 5, and after stage 5 a revert of the settings alone is no longer enough. See [What the method guarantees](#what-the-method-guarantees-and-what-it-does-not).

Before the run, confirm that each RustFS storage alert has fired in a test. The play cannot check this.

The round 3 commit declares the writer on RustFS and its RustFS secret names, and removes the mirror line:

```yaml
audit_subscriber_object_store: rustfs
audit_subscriber_s3_access_key_envvar: <SITE>_RUSTFS_AUDIT_SUBSCRIBER_S3_ACCESS_KEY
audit_subscriber_s3_secret_key_envvar: <SITE>_RUSTFS_AUDIT_SUBSCRIBER_S3_SECRET_KEY
audit_subscriber_apply_lifecycle: false
```

Remove in the same commit the line `audit_subscriber_mirror_store: rustfs`, a literal `audit_subscriber_s3_endpoint`, and an `audit_subscriber_second_writer_target` that the site set by hand. The writer role refuses the handover, before any change, while the writer's endpoint or its two secret names are not the RustFS ones. A mirror line left in place is ignored once the writer is declared on RustFS, and the run says so.

Then run the converge command with the typed confirmation, at the time you and the platform admin on duty chose:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini object-store.yml -e target=<site>_hosts -e audit_subscriber_confirm_store_move=<site id>
```

The writer role runs stages 1, 5, 6 and 7 ([preflight](#stage-1-preflight), [stop the first writer](#stage-5-stop-the-first-writer), [consolidate](#stage-6-consolidate), [record](#stage-7-record)) before it renders anything else. Every check of stage 5 runs on the host at that moment, so a stale or wrong declaration refuses there. When the handover is done, the role deploys the main writer from the site's settings and checks it, and the later plays converge the readers, which are already on RustFS.

Without the confirmation, the run stops at the writer play. The first line starts `STOPPED at the handover for site <site id>, before any change.` and the line names the command with the confirmation. The first writer keeps running on MinIO.

Plays before the writer still converge in that refused run, and the monitoring play follows the host's record as well as the declaration: until the record shows the handover done, the main writer keeps `store="minio"` and the mirror keeps its scrape target. A refused round 3 therefore changes no monitoring, exactly as its message says.

If a run stopped after the first writer stopped and before stage 7 completed, run the converge command again. The point of no return is behind, so this run needs no confirmation. It finishes stages 6 and 7. If the run was interrupted during the stop itself, the next run is a handover again and needs the confirmation; stage 5 then finishes the handover and does not signal the writer again. If the handover fails, see [If the handover fails](#if-the-handover-fails).

Stage 7 then lists any line the site has not yet declared for RustFS. With complete round 2 and round 3 commits it lists none: those commits are the lines that the tag flow prints at stage 7.

From here the comparison timer writes one soak row a day. See [The soak](#the-soak).

### Round 4: retire MinIO

Wait until the soak rows show the declared number of clean days. The round 4 commit is one line:

```yaml
minio_enabled: false
```

Then run the converge command. In the same run, the MinIO bootstrap is skipped, the probe stops measuring MinIO, and on a site that runs monitoring on the site host the monitoring play stops rendering the MinIO scrape jobs. On a site with a separate monitoring host, remove the MinIO entries from that host's `obs_scrape_targets` and deploy it first. The retirement play then runs every gate of [Step 3](#step-3-retire-minio).

When MinIO still holds locked objects, which is the usual case within 30 days of the handover, the gate refuses until you name the site:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini object-store.yml -e target=<site>_hosts -e minio_retire_ack_locked_data=<site id>
```

**The retirement play runs on every run of `object-store.yml`, on every site, so it decides first whether it has anything to do.** It reads three facts: whether the site declares `minio_enabled: false`, whether the record on the host shows a finished cutover for this site, and whether a MinIO container exists on the host. The three cases:

| The host | What the play does |
|---|---|
| `minio_enabled` is true or unset | A quiet no-op. One line, starting `minio-retire: round 4 is a no-op on`. No gate runs, nothing changes |
| `minio_enabled: false`, and no finished cutover in the record or no MinIO container | A quiet skip. One line, starting `minio-retire: round 4 is a quiet skip on`, that names which of the two. No gate runs, nothing changes. This is a site built without MinIO, a site whose cutover has not finished, or a site already retired |
| `minio_enabled: false`, a finished cutover, and a MinIO container | Every gate and the retirement, as in [Step 3](#step-3-retire-minio) |

Declaring `minio_enabled: false` early does not skip the rounds. While a MinIO container runs on the host and the host has no cutover record, the selector guard refuses every consumer that also declares RustFS, naming the rounds that come first; the retirement play itself still skips quietly, so the premature commit retires nothing. Remove the premature line and run the rounds in order.

A direct run of `minio-retire.yml` reads the same three facts and behaves the same way. **This is a change.** A direct run used to stop with a refusal on a site whose cutover had not finished, or that did not declare `minio_enabled: false`. It now ends with one line and succeeds, and it writes no journal line and no ledger row. A successful run is therefore not proof of a retirement. Read the line it prints, or `/var/lib/goat/minio-retire/retire.json`.

### Going back by a revert

Going back is a revert of the last round's commit, then the same converge command.

**Revert round 2.** Each reader that a declaration moved moves back to MinIO, when the first writer never stopped and MinIO is shown to be the complete copy: MinIO running, and the first writer unbroken since the mirror began. The portal is restarted and checked on MinIO. The readers stage leaves the record, and is kept under `readers_returned`. While the readers stage is not complete, an evictor on RustFS measures only and deletes nothing.

A reader that the tag flow moved (`rustfs-cutover.yml --tags readers`, recorded as `moved_by: play`) does not move back on a revert. In the tag flow the site's selectors stay on `minio` until stage 7, so a routine deploy of the portal or the evictor must not undo stage 4. That deploy refuses, and its reason says the reader was moved by the cutover play, `so a deploy of this role does not move it back`. The ways forward are the tag flow's own: finish the cutover, `--tags rollback` while the first writer has not stopped, or `--tags return` after it stopped. A record written before `moved_by` existed reads as `play`.

**Revert round 1.** The mirror writer stops, with no confirmation, because MinIO holds every event. The run first checks that MinIO is the complete copy with the same checks the rollback makes, then stops the mirror writer and removes its container. The stages that depended on the mirror (second writer, overlap and readers) leave the record and are kept under `mirrors_stopped`. RustFS keeps running with the objects the mirror stored. Declaring round 1 again starts a new mirror with a new baseline and a new overlap.

The mirror stops only when the record places every reader on MinIO. If you revert round 1 alone while a reader is on RustFS, the mirror keeps running, because that reader reads what the mirror stores. The run says so and ends with `Revert round 2 as well; the run that moves the readers back stops it.` Its scrape target goes with the declaration, so the mirror then runs unscraped. Do not leave a site in that state.

**Revert rounds 1 and 2 in one commit.** One run does both. The writer play finds a reader still on RustFS and keeps the mirror, the reader plays move the readers back, and the short play after them stops the mirror.

A mirror that the tag flow started (`--tags second-writer`) is not stopped by a revert. Stop it with `--tags rollback`.

**Revert round 3: the return.** A commit that sets `audit_subscriber_object_store` back to `minio` while the record shows the handover is the [return to MinIO](#return-to-minio). The return moves the writer and both readers back, so it needs rounds 3 and 2 reverted together. A commit that reverts only round 3 refuses before any change, with `A return reverts rounds 3 AND 2 together`, and names the reader lines still on RustFS.

With both reverted, the run refuses until you accept the count of events that only RustFS holds. First see the count. Run the tag flow's return with no acceptance: it counts, refuses while there are any, and names the count. When there are none, it completes the return itself and loses nothing:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags return
```

Then, with the count on the screen, run the converge command with the acceptance:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini object-store.yml -e target=<site>_hosts -e audit_subscriber_return_accept_rustfs_only_events=<site id>
```

The writer role then runs the return as the tag flow does, before it renders anything else. Reverting round 3 restores the mirror line too. After the return the record no longer shows the mirror, so the next run starts a new round 1. To stay on MinIO without a new mirror, revert round 1 as well.

A failed handover also has a declarative way back: the record keeps the gap (the time MinIO had no writer), so with the writer selector back on `minio` the writer role classifies the run as a return and asks for the typed acceptance. `--tags return` remains equivalent. See [If the handover fails](#if-the-handover-fails).

**Round 4 has no revert.** Bringing MinIO back after the retirement is a restore from its data directory.

### When a declared round stops

A stop inside a round prints the same four lines as a stop in the tag flow (see [Every stop prints the rollback](#every-stop-prints-the-rollback)), because the round runs the same stage files. The `ROLLBACK` line of a stop inside a writer stage names the tag-flow command. That command works, but the declaration still stands, and the next converge asks for the same move again. Fix the cause and run the converge again, or revert the round's commit.

A reader that stops part way through its move prints a `ROLLBACK` line that names the revert. Run the converge again to repeat the move and its checks, or revert round 2.

Under `--check`, the writer role names the move it would make and makes none.

Do not pass a selector or the mirror line with `-e`. An extra variable overrides the declaration, and the run would then converge a state that no commit shows.

### The comparison timer

The comparison timer is the systemd timer `object-store-compare` on the site host. It runs hourly (`object_store_compare_oncalendar`) and reads the record:

- **Before the handover**, once the record shows the overlap start, it compares the next full 24 hour window that is not yet compared, by event, with the engine the return and stage 5 use. It appends one row to the comparison ledger, `/var/lib/goat/object-store-compare/days.jsonl`. A row holds `since`, `until`, `status`, `missing_in_target`, `source_events` and `target_events`. Round 2 reads this ledger.
- **After the handover**, once the record shows stage 6 complete, it makes the soak check of `--tags soak` and appends one row to `/var/lib/goat/rustfs-cutover/soak.jsonl`, in the same shape. Round 4 reads that file.
- Before the overlap starts, and between the stop of the first writer and the end of stage 6, it has nothing to compare. It says so and exits 0.

Each run compares every closed day that has no row yet, so a host that was down catches up in one run. After the handover it writes at most one soak row per day.

The timer replaces the daily reports that the tag flow asks you to make by hand. It reads the stores through each store's own `mc-init` service, carries no credential, and writes nothing to either store.

A day that is not clean is a row with `status` `FAIL`, or a soak row with `clean: false`. The run then exits 1 and the systemd unit fails, so the host shows a failed service until a clean day; the row in the ledger carries the detail.

## The order of sites

1. **The lab.** The lab is not a rung. It holds only throwaway stores and synthetic data. Run the whole move there first.
2. **The lowest rung (dev).** Run the whole move, including the soak.
3. **Each rung above, one at a time.** A rung starts only after the rung below it has finished its cutover and its soak is clean.
4. **Partner sites.** Each partner site decides its own date. It runs the same move from the release it has installed.

Step 1 obeys this order without any action from you: `deploy-component.sh` refuses a rung whose RustFS image is not yet pinned and running on the rung below (error GB-373). The rounds, and steps 2 and 3 under them, are not image pins, so the same script cannot check them. Read [Rungs](#rungs) before you run any round on a rung above the lowest.

## What the method guarantees, and what it does not

The cutover never stops a writer before another writer is shown to store events. The audit writer cannot ask for an event again, so a gap between writers loses every event of the gap.

- Before stage 5, MinIO holds every event. A rollback is a change of configuration, and it loses nothing. Under the rounds that is a revert of round 1 or round 2.
- **Stage 5 is the point of no return. After it, RustFS holds events that MinIO lacks, and a rollback by configuration is no longer possible.** Round 3 runs stage 5. The way back is then the [return to MinIO](#return-to-minio), with the count of those events accepted by a typed confirmation. It copies those events to MinIO before it moves anything.
- After step 3 (retirement, round 4) there is no way back by any play. Bringing MinIO back is then a restore from its data directory.
- The cutover does not copy history. After the move, RustFS holds the events written since the second writer started. MinIO holds the older events until they pass their 30 days. This is the reason step 3 waits.

## Recovery rules

These plays follow the rules for a live data migration in `docs/design/staged-delivery-pattern.md`. The admin-stores move (ADR 1296) is the model.

| Rule | How these plays meet it |
|---|---|
| Backup before each step | No step deletes or overwrites data, so the copy that a step could lose always exists: MinIO is complete until stage 5, and RustFS holds the newer events after it. The one step that writes data, the return, reads each copied object back and compares its checksum before it moves anything. See [Limits](#limits-of-the-return) |
| Rollback per phase | Every stop prints the rollback command for the state the run reached. Stages 2 to 4 have `--tags rollback`, and under the rounds a revert of round 1 or 2. After the point of no return the command is `--tags return`, and under the rounds a revert of rounds 3 and 2. The point of no return needs an explicit confirmation |
| Detection | Each gate that fails stops the run, writes a `stopped` line to the journal, and prints the rollback command |
| A drilled restore | The preflight of both plays refuses unless the run is the drill itself or a complete drill record exists. The rounds run the same preflight and the same retirement gates |

### Every stop prints the rollback

When a gate refuses or a task fails, the play ends with four lines:

```text
STOPPED at <stage> for site <site id>, in the task "<task>". The reason is in the failed task above.
ROLLBACK: <the exact command, or the words that none is needed>
STATE: <the status command>
DECISION: the goatnet's platform admin on duty, then the operator. Do not run a later stage until one of them decides.
```

The rollback line depends on the state the site is in, not on the task that stopped:

| State of the site | The rollback line |
|---|---|
| No consumer has moved and no second writer runs | `none needed` |
| Stages 2 to 4 have begun | The cutover command with `--tags rollback` |
| Stage 5 has begun, or a handover failed, or stage 5 is complete | The cutover command with `--tags return` |
| MinIO is retired | `none`, with the path of the MinIO data directory |

The command in the line is `rustfs_cutover_command` plus the tag. Set that variable in the site's `group_vars` if the site runs the play with other inventory files. The refusals of the rounds name the converge command from `audit_subscriber_store_move_command`, and the status command from `audit_subscriber_cutover_command`. Set those two where the site's inventory differs.

A stop inside a round has the same four lines. See [When a declared round stops](#when-a-declared-round-stops).

### Status and the journal

The status entry of the tag flow is the view of the record for both paths. Print the journal and the state of the cutover on a host. This changes nothing:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags status
```

The journal is `/var/lib/goat/rustfs-cutover/journal.tsv`. Each line has four fields: the UTC time, the stage, the result (`start`, `ok` or `stopped`) and a detail. The retirement play writes to the same journal.

A round writes the same lines under the same stage names: `preflight` and `second-writer` for round 1, `stop-first-writer`, `consolidate` and `record` for round 3, `return` for the return, and `unmirror` when the mirror stops. The readers write `readers` when they move and `readers-back` when they move back. The `start` line of each reader step carries the step and `declared in the site's settings` in its detail. A quiet no-op or skip of round 4 writes no line.

Each run of `object-store.yml` also prints which move it asks of the writer, in a line that starts `Object store round for`. The move is one of `none`, `mirror`, `handover`, `finish`, `return` or `unmirror`.

The record keeps three more things for the rounds. The status entry does not print them yet, so read `cutover.json` for them:

- `moved_by`: who moved each consumer, `play` or `declaration`. A revert moves a reader back only when it shows `declaration`.
- `started_by` in the second-writer stage: `play` or `declaration`. A revert of round 1 stops only a mirror that a declaration started.
- `mirrors_stopped` and `readers_returned`: one entry per revert of round 1 or of a reader, with the stages that the revert took out of the record.

The status entry also prints:

- which stages are complete, and which have begun and are not complete;
- whether the point of no return is passed;
- each stage that started and wrote no end. Such a run was interrupted;
- the last stop;
- the recovery time of each rollback and each return, in seconds. It is the time between the `start` line and the `ok` line of that entry;
- the state of each container, and the store each consumer names;
- the rollback command from the present state.

### A stage that was interrupted

A run can end with no stop message: the controller lost its connection, or the process was killed. The journal then shows a `start` with no end.

Run the same stage again. Each stage reads the record and the host first and continues from what it finds. Or run the rollback that the status entry prints.

Two cases were built for this:

- The record of a reader's store is written before the reader moves, and after it moves back. A killed run can leave the record ahead of the host, never behind it. The rollback then moves a reader that the record names, which is safe to repeat.
- A stage 5 that was killed after it signalled the first writer leaves that writer stopped. The next run of stage 5 finishes the handover. It does not signal the writer again.

## Before any site: the drill

Run the drill once, on a development goatnet, before any other goatnet. The drill is:

1. Step 1 and every stage of step 2.
2. A rollback from stages 2 to 4.
3. A stage 5 handover that fails, then a second attempt, and then the return.
4. The return to MinIO after stage 5, and after stage 6, with the time of each from the journal.
5. A count of events in both stores before and after each return.

The deployment overlay keeps one file, `ops/drills/object-store-migration/record.json`. An assembled tree copies the overlay's `ops/` over the checkout, so both plays find the file at that path. Give another path with `-e rustfs_cutover_drill_record=<file>`.

Before the drill, the file names only the goatnet that may run the drill:

```json
{"drill_goatnet": "<development goatnet>"}
```

Run every command of the drill with the drill flag:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags preflight -e rustfs_cutover_drill=true
```

The flag is accepted only on the goatnet that the file names as `drill_goatnet`. When the drill runs through the rounds, add the same flag to the `object-store.yml` command.

After the drill, write the result into the same file. Read the recovery time from `--tags status`.

| Field | Meaning |
|---|---|
| `drill_goatnet` | The goatnet that ran the drill |
| `goatnet` | The same goatnet. The play refuses a record whose two names differ |
| `date` | The date of the drill, `YYYY-MM-DD` |
| `recovery_time_seconds` | The measured time of the return to MinIO, in seconds. It must be above 0 |
| `audit_events_lost` | The number of events that neither store held after the return |
| `verdict` | `pass` |

The preflight of the cutover and the gates of the retirement refuse when the file is missing, when a field is missing or has the wrong type, and when the verdict is not `pass`.

The rollback, the return, the soak check and the status entry are never held by this rule.

**The drill gate and the rung gate are two rules.** The rung gate orders the sites: the lowest rung first (see [Rungs](#rungs)). The drill gate requires proof that the procedure and each way back were run and timed once. A reason for passing over a rung does not replace the drill record, and the drill record does not replace that reason. On a rung above the lowest, a run needs both.

## Before you start

### Variables the site sets

Set these in the site's `group_vars`. A consumer role in another play reads them from there.

| Variable | Value | Why |
|---|---|---|
| `rustfs_enabled` | `true` | The RustFS role does nothing without it |
| `rustfs_tls_enabled` | `true` | The audit writer and the portal refuse a store that serves plain HTTP |
| `rustfs_service_host` | The one name in the RustFS certificate | Every client uses this name |
| `rustfs_s3_endpoint` | `https://<rustfs_service_host>:9010` | The endpoint of every RustFS consumer |
| `rustfs_tls_cert_src`, `rustfs_tls_key_src` | Paths on the controller | A certificate and key from the same storage CA as MinIO |
| `rustfs_tls_ca_src` | Path on the controller | Unset, it is `minio_tls_ca_src` |
| `rustfs_root_user_envvar`, `rustfs_root_password_envvar` | Names of two new secrets | New values. Do not reuse the MinIO values. RustFS 1.0.7 does not start when the root user name is under 3 bytes or the root password is under 8 bytes. The role refuses such values before it starts the container |
| `rustfs_audit_bucket_quota_gib` | A number | See [Disk space](#disk-space) |
| `rustfs_telemetry_bucket_quota_gib`, `rustfs_runtime_detection_bucket_quota_gib` | Numbers | A bucket with no quota has no bound, and the preflight refuses it |
| `rustfs_extra_users` | The writer, reader and evictor users | The same entries as `minio_extra_users`, each with a new secret |
| The scrape target of the second writer | See [The scrape of the second writer](#the-scrape-of-the-second-writer) | The second writer must be scraped before it starts. On a site that runs monitoring on the site host, round 1 derives it |
| `rustfs_cutover_prometheus_url` or `rustfs_cutover_obs_group` | A URL, or an inventory group | Stage 2 (round 1) uses one of them to prove the scrape. Step 3 (round 4) uses the URL to check that no MinIO job is still scraped |
| `rustfs_cutover_overlap_days`, `minio_retire_soak_days` | Numbers, 7 by default | The clean compared days before round 2, and the clean soak days before round 4 |

The goatnet must also list `rustfs` under `opt_in:` in `ops/pins/fleet-pins.yaml`.

Each selector (`audit_subscriber_object_store`, `portal_audit_object_store`, `audit_fifo_evict_object_store`) changes in its own round: the two reader selectors in round 2, the writer selector in round 3. Do not set one ahead of its round. A consumer role refuses a selector that is more than one round ahead of the host's record, and the refusal names the round that comes first. In the tag flow, set no selector until stage 7 tells you which lines to commit.

Do not pass a consumer variable with `-e` on a cutover command or on the converge command. An extra variable overrides the value the play gives a consumer for a stage, and the declaration of the site.

### The scrape of the second writer

Stage 2 refuses to start the second writer until Prometheus is set to scrape it. The setting depends on the kind of site and on the path.

| Kind of site | Setting | Value | Then |
|---|---|---|---|
| Monitoring runs on the site host, the rounds | Nothing to set. `ops/ansible/group_vars/all.yml` derives `audit_subscriber_second_writer_target` from the round 1 declaration | `audit-subscriber-rustfs:9303` while the mirror is declared (round 1), and kept while the host's record shows the mirror running and the handover not finished, so a refused round 3 or an interrupted run never drops a live mirror's target; empty otherwise | Nothing. The monitoring play runs inside `object-store.yml` before the writer |
| Monitoring runs on the site host, the tag flow | `audit_subscriber_second_writer_target` in the site's `group_vars` | `audit-subscriber-rustfs:9303` | Run the monitoring play. It restarts Prometheus |
| A separate monitoring host, either path | One more `obs_scrape_targets` entry of job `audit-subscriber`, in that host's `group_vars` | `audit-subscriber-rustfs:9303` on the `mgmt` network, or `<site host>:9304` | Deploy the monitoring host before round 1 or stage 2. `object-store.yml` runs the monitoring play against the site's group only |

Under the rounds, the derived target appears with the mirror line and goes away once the record shows the handover consolidated, or on a round 1 revert once the mirror is stopped. A value that the site set in its own `group_vars` for the tag flow is kept, and on a site with a separate monitoring host the derived value does not satisfy stage 2's check: there the obs host's declared `obs_scrape_targets` entry remains required, and you remove it yourself in the round 3 change.

Port 9303 is the port inside the writer's container. Prometheus uses it when it reaches the writer by container name on a shared network. Port 9304 is the port the second writer publishes on the site host. Use it only with the host's address.

Then give stage 2 a way to check:

- `rustfs_cutover_prometheus_url`. The play asks Prometheus. Before the second writer starts, the target must be in the list of targets. After it starts, the target must be up. On a site that runs monitoring on the site host, Prometheus listens on the loopback address at port 9192, so the value is `http://127.0.0.1:9192`.
- Or `rustfs_cutover_obs_group`. The play reads the `obs_scrape_targets` that the group declares. It also reads `audit_subscriber_second_writer_target`. This is a check of what is declared, not of what Prometheus does.

If the target is up before the start and goes down after it, stage 2 fails with the second writer running and not scraped. The stop message says so and prints the rollback, which stops the second writer.

### Sites with no evictor

A site that has no evictor needs no evictor secret on RustFS. The play treats a site as having an evictor when `/opt/audit-fifo-evict/config.json` exists on the host, or when the site declares `audit_fifo_evict_enabled: true`. On a site with neither, the preflight does not ask for `<SITE>_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY`, stage 4 moves no evictor, and stage 7 lists no evictor secret name. The preflight prints which case applies. The round 2 commit of such a site has no evictor lines.

### Secrets

Each consumer has its own secret on RustFS. The names are the MinIO names with `RUSTFS_` after the site prefix.

| Secret name | For |
|---|---|
| `<SITE>_RUSTFS_ROOT_USER`, `<SITE>_RUSTFS_ROOT_PASSWORD` | The RustFS administrator. Used only by the role's init step |
| `<SITE>_RUSTFS_AUDIT_SUBSCRIBER_S3_ACCESS_KEY`, `<SITE>_RUSTFS_AUDIT_SUBSCRIBER_S3_SECRET_KEY` | The audit writer |
| `<SITE>_RUSTFS_PORTAL_AUDIT_S3_SECRET_KEY` | The portal audit reader |
| `<SITE>_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY` | The evictor, on a site that has one |

The preflight refuses a RustFS secret that is not set, and one that equals the MinIO secret of the same consumer. It shows names only.

Under the rounds, each secret name changes in the commit that moves its consumer: the portal and evictor names in round 2, the two writer names in round 3. In the tag flow, the cutover gives each consumer its RustFS secret name for the cutover's own runs, and after stage 7 you commit the same names to the site's `group_vars`. A consumer role refuses to deploy a consumer that selects `rustfs` with a secret name that lacks `_RUSTFS_`.

### Disk space

Both stores use one disk during the overlap. The preflight measures the disk and both stores on the host. It then assumes that every bucket of both stores grows to its quota, and it requires that 15% of the disk stays available. Below 15% the host's low-disk alert already fires.

If the preflight refuses, lower `rustfs_audit_bucket_quota_gib` for the overlap and deploy step 1 again. Do not lower the 15% line. You can raise the quota again after step 3 (round 4).

## Step 1: deploy RustFS beside MinIO

The pinned release is RustFS 1.0.7 (`ops/pins/fleet-pins.yaml`, row `rustfs`). A later release is a pin change that goes to the lowest rung first.

### Mirror a new RustFS release

Sites pull RustFS from this organisation's registry, `ghcr.io/usareur-af/rustfs`, by digest. The image is copied there by the workflow `mirror-image`, with the repository's own short-lived token. Do not copy it from a laptop.

1. Find the digest of the multi-platform index of the new release at the maker's registry. It must hold `linux/arm64` and `linux/amd64`.
2. Start the workflow `mirror-image` by hand. Give the source `docker.io/rustfs/rustfs` and the digest. The workflow refuses a tag, a source that is not on its list, and a digest of the wrong shape.
3. Read the job summary. The workflow copies every platform with the digest preserved, reads the copy back, and fails unless the digest of the copy equals the digest you gave and both platforms are present. It then scans the copy and writes the source, the digest, the platforms, the scan counts and your account name to the summary.
4. The first run creates the package. **A new package starts private.** Open the package's settings page in the web interface, set it public, and connect it to the repository. The workflow cannot do this. A site cannot pull a private package without a login.
5. Move the pin only after the summary shows the digest. The pin is the copy's reference with the same digest, `ghcr.io/usareur-af/rustfs@sha256:<digest>`, in the `rustfs` row of `ops/pins/fleet-pins.yaml` and in `rustfs_image` of the role defaults. The pin change then goes to the lowest rung first.

Until the first mirror run, the pin names the maker's registry.

All commands on this page run from the repository checkout.

Show what the deploy would do, with no change to any host:

```zsh
ops/scripts/deploy-component.sh rustfs --goatnet <goatnet> --dry-run
```

Deploy RustFS:

```zsh
ops/scripts/deploy-component.sh rustfs --goatnet <goatnet>
```

Read the ledger back from every host:

```zsh
ops/scripts/deploy-component.sh rustfs --goatnet <goatnet> --verify-only
```

What step 1 asserts:

- The RustFS certificate verifies against the storage CA for `rustfs_service_host`, and the key matches it. This runs on the controller before anything reaches the host.
- A site whose MinIO serves TLS also serves TLS on RustFS.
- The storage CA file on the host is not replaced. If the file exists and differs, the role stops.
- The three buckets exist with their locks and lifecycle rules.
- The script reads the `rustfs` ledger row on each host and compares it with the pin.

MinIO is not changed by step 1.

Every run of `object-store.yml` runs `rustfs-bootstrap.yml` again. On a site where step 1 has run, that changes nothing. It does not replace step 1 on a rung above the lowest, because only `deploy-component.sh` applies the rung order.

**Rollback of step 1.** Nothing depends on RustFS yet. Stop its compose project on the host if you do not continue. An older RustFS image is not a rollback: no test shows that an older release reads data that a newer release wrote.

## Step 2: the cutover stages

The cutover has seven stages. The rounds run them for you:

| Stage | Run by |
|---|---|
| 1, preflight | Rounds 1 and 3, and the round 2 evidence |
| 2, second writer | Round 1 |
| 3, overlap check | Round 2, from the comparison ledger |
| 4, readers move | Round 2, through the portal and evictor roles |
| 5, 6 and 7 | Round 3 |

Each stage also stays a tag of the cutover play, `rustfs-cutover.yml`. Use the tags for `--tags status`, for the rollback and the return, for recovery when a round stopped, and when you want to run the move one stage at a time. A stage behaves the same whichever path runs it, and every check below applies to both.

Run the cutover play from `ops/ansible`, through the preflight wrapper. `<site>_hosts` is the site's inventory group.

Each stage checks its conditions before it changes anything, and each stage reads the record first. You can run a stage twice. A second run changes nothing and keeps the first measurements.

Do not mix the two paths for one consumer. A reader that the tag flow moved does not move back on a revert, and a mirror that the tag flow started does not stop on a revert. See [Going back by a revert](#going-back-by-a-revert).

### Stage 1: preflight

The preflight changes nothing on the host except its two lines in the journal.

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags preflight
```

It asserts:

- On a rung above the lowest, the reason and the operator are given (see [Rungs](#rungs)).
- The run is the drill, or a complete drill record exists (see [the drill](#before-any-site-the-drill)).
- RustFS answers its health path over TLS, verified with the site CA, and runs its pinned image.
- The RustFS endpoint variables are set and name an `https://` endpoint.
- Each RustFS secret is set and is not the MinIO secret.
- Both stores fit on the disk with every bucket at its quota (see [Disk space](#disk-space)).
- The RustFS audit bucket is protected as the MinIO audit bucket is: versioning on, default retention GOVERNANCE for 30 days, the same lifecycle rules. Each store enforces the quota that the site declares, and the RustFS quota is not larger than the MinIO quota.
- The audit writer and the portal run the images that the pin table names.
- On a portal that keeps its registry in Postgres and installs its schema with the portal image (`portal_store_install_sql`, true by default), the portal image prints a schema version for `install-sql --schema-version`. An image built before the installer stops stage 4 and the rollback halfway (GB-586), so this check also runs before stage 4, the rollback and the return, and each of them refuses before it changes anything.

Every later stage runs the same checks first.

### Stage 2: second writer

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags second-writer
```

The stage starts a second audit writer named `audit-subscriber-rustfs`. It has its own state directory (the play seeds it), its own metrics port (9304), and its own local tail. The first writer is not touched.

It asserts:

- The second writer shares no directory, port or name with the first writer.
- Before the second writer starts: Prometheus is set to scrape it (see [The scrape of the second writer](#the-scrape-of-the-second-writer)).
- The second writer is running, has stored at least one batch, and has 0 write errors and 0 drops. A metrics port that does not answer fails the stage.
- The **first** writer was not restarted, and its error and drop counters did not rise.
- After the start: Prometheus scrapes the second writer, and the target is up.

The stage records the first writer's counters before the second writer starts. Later stages compare with these values. It also records the start of the overlap: the next full hour after the first RustFS object.

**Rollback of stage 2.** Run the [rollback](#rollback-of-stages-2-to-4). Every stop of this stage prints that command.

### Stage 3: overlap check

Under the rounds, round 2 makes this check from the comparison ledger, and you make no report. The rest of this section is the tag flow.

Wait until the overlap has lasted seven days. Compare the two stores by event for each full day, and keep one report file per day on the controller. Where the comparison timer runs on the host, each row of `/var/lib/goat/object-store-compare/days.jsonl` holds the same fields as a report. The play needs the reports as a list:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags overlap -e '{"rustfs_cutover_compare_reports": ["<path to day 1 report>", "<path to day 2 report>"]}'
```

Each report is a JSON object with `since`, `until`, `status`, `missing_in_target`, `source_events` and `target_events`.

It asserts:

- **Retention gate.** The newest object that the second writer stored on RustFS is locked in GOVERNANCE mode, and its lock ends 30 days after it was written, within 60 seconds.
- **Event comparison.** The reports cover at least seven days in a row. The first report starts at the start of the overlap, so no hour goes uncompared. Create each report for a 24 hour window that starts at the overlap start plus a whole number of days. The newest report ended no more than 26 hours ago (`rustfs_cutover_compare_max_age_seconds`). Each report says PASS, misses nothing in RustFS, compared a source that is not empty, and counts at least as many events in RustFS as in MinIO. A PASS with fewer events in RustFS is a failure. The play refuses a report for a day that has not ended.
- **Writers.** Since stage 2, neither writer has failed a write, dropped an event, or restarted. A restart resets the counters, so it counts as unknown.

The stage changes nothing except the record.

**If stage 3 refuses.** No reader has moved. Find the cause. If a writer lost events, run the [rollback](#rollback-of-stages-2-to-4) and start the overlap again from stage 2.

### Stage 4: readers move

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags readers
```

The stage works in this order:

1. It requires that no eviction pass on MinIO is pending.
2. It points the evictor at RustFS in measure-only mode.
3. It moves the portal audit reader to RustFS and checks it.
4. It checks every reader named in `rustfs_cutover_extra_readers`.
5. It enables eviction on RustFS, if the site declares `audit_fifo_evict_enabled: true`.

It asserts, for the portal: the running container's environment names the RustFS endpoint, the portal answers its health path, and its log shows no failed audit read over three read intervals. The portal restarts once in this stage.

Under the rounds, the same pieces run inside the portal role and the evictor role, in the order of `object-store.yml`: the portal first, then the evictor. The evictor that moves second requires that no eviction pass is pending, checks the other readers, and enables eviction as declared. On a site with no evictor the portal is the last reader and does those steps itself. See [Round 2](#round-2-the-readers).

**Move every other reader of the audit bucket before this stage, not at retirement.** From stage 5 MinIO receives no new events, so a service that still reads MinIO shows a view that stops at the handover and stays stale for the whole soak. On the sites of this fleet `microscope`, `stethoscope` and `panoscope` read the bucket directly (`microscope_audit_endpoint`, `stethoscope_audit_endpoint`, and panoscope's MinIO endpoint). For each one: give it a read identity on RustFS in `rustfs_extra_users`, point its endpoint at RustFS, deploy it through its own role, and list it in `rustfs_cutover_extra_readers` so that this stage checks it. To find them on a host, list the containers whose environment names the MinIO endpoint or an audit bucket.

Both writers keep running. At the move, the portal can count up to one batch of events twice.

**Rollback of stage 4.** Run the [rollback](#rollback-of-stages-2-to-4).

### Stage 5: stop the first writer

**Stage 5 is the point of no return.** After this stage a rollback by configuration is no longer possible. RustFS then holds events that MinIO lacks. The way back is the [return to MinIO](#return-to-minio).

Before you run it, confirm that each RustFS storage alert has fired in a test. The play cannot check this.

The stage refuses unless you name the site:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags stop-first-writer -e rustfs_cutover_confirm_stop_first_writer=<site id>
```

Under the rounds, round 3 runs this stage, and `audit_subscriber_confirm_store_move` is the confirmation. The writer role hands its value to this stage. See [Round 3](#round-3-the-handover).

It asserts, before the stop:

- Stages 2, 3 and 4 are complete in the record, and the portal reads RustFS.
- MinIO holds no event that RustFS lacks, from the end of the newest comparison report until a few minutes ago. The play compares the two stores by event itself, because days can pass between stage 3 and stage 5.
- The second writer is running, has not restarted, has 0 write errors and 0 drops, and stored an object in the last two batch intervals.

Then it records the first writer's counters and stops the first writer with an interrupt signal and a limit of 70 seconds. The writer needs up to 60 seconds to store its last batch.

After the stop it asserts that the second writer stores a new object on RustFS. **If it does not, the play starts the first writer again at once and fails.** See [If the handover fails](#if-the-handover-fails).

The time of the stop is the handover boundary. The play writes it to the record. Write it in the deployment log too.

The play then reports whether the first writer stored its last batch on MinIO. If it did not, the run fails with that message after it has recorded the handover. RustFS still holds those events, because the second writer ran through the stop. Record the fact, and continue with stage 6. The return to MinIO compares the stores from before the stop, so it counts those events too.

#### If the handover fails

The first writer is running again. The point of no return is not passed. The record now holds:

- the attempt, under `failed_handovers`, with the time the first writer was down;
- that time again under `minio_gaps`. MinIO lacks the events of that time, unless the second writer stored them on RustFS;
- a new baseline for the first writer: its state after the restart.

Stage 5 is not in the record as begun. You do not edit the record. There are two ways on.

**Try stage 5 again.** Read both writers' logs and counters first. Then run the stage 5 command again. Before it stops the first writer, the play compares the two stores by event since the failed attempt, or since the end of the newest comparison report if that is earlier. It refuses if MinIO holds an event that RustFS lacks. A second writer that hung can miss events and count no error, and this check finds that. If it refuses, RustFS is not a complete copy. Go back with the return, find the cause, and start the overlap again from stage 2.

**Go back.** Run the [return to MinIO](#return-to-minio). `--tags rollback` refuses while a gap is recorded, because MinIO is then not the complete copy.

Under the rounds, try again by running the round 3 command again, with the confirmation. To go back, run `--tags return` of the cutover play: the record shows the first writer on MinIO and no stop begun, so a revert of round 3 does not start the return here, and a revert of round 2 refuses while the gap is recorded. When the return has finished, revert rounds 3 and 2 so that the declaration matches the host.

#### If stage 5 is interrupted

Run the stage 5 command again. If the first writer never stopped, the stage runs as usual, and `--tags rollback` also still works. If the first writer has stopped, the stage finishes the handover and does not signal the writer again.

If you run the stage again within 70 seconds, the first writer may still be draining its last batch and still shows as running. The stage then signals it again.

Either way, the handover boundary stays at the time the interrupted run began. From that moment the first writer may take no new events. A later boundary would leave the RustFS objects stored in between out of a return's count.

### Stage 6: consolidate

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags consolidate
```

The stage returns the site to one writer under the standard names. It starts the main writer (`audit-subscriber`) again, now storing to RustFS. It asserts that the main writer stores a batch with 0 write errors and 0 drops. Only then does it stop the second writer, again with an interrupt signal and 70 seconds, and remove its container.

For about one batch interval both writers store to RustFS. Those events are in RustFS twice. No event is missing.

If a run is killed after it removed the second writer and before it recorded the stage, run the stage again. It finds the main writer storing to RustFS and no second writer. It checks that the main writer stores a new, clean object, then records the stage. It stops nothing.

Without this stage, the scrape job, the alert rules, the log shipper and the pinned deploy path would all point at a writer that is stopped.

The second writer's state directory and local tail stay on the host as evidence.

### Stage 7: record

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags record
```

The stage promotes the `rustfs-cutover` ledger row to `deploy`, and writes every measured value to the record. It then compares the site's settings with the end state and prints each line the site has not yet declared.

**Under the rounds, those lines are the round 2 and round 3 commits themselves.** Stage 7 runs in the round 3 run, after both commits are merged, so it finds them declared and prints that the site declares every selector, credential name and lifecycle switch for RustFS. Any line it still prints is one the commits left out. Add it in a follow-up commit.

**In the tag flow,** the site has declared none of them yet. The stage prints the lines that the site must now commit. They are three selectors, four secret names, and the switch that stops the MinIO lifecycle tasks of the audit writer:

```yaml
audit_subscriber_object_store: rustfs
portal_audit_object_store: rustfs
audit_fifo_evict_object_store: rustfs
audit_subscriber_s3_access_key_envvar: <SITE>_RUSTFS_AUDIT_SUBSCRIBER_S3_ACCESS_KEY
audit_subscriber_s3_secret_key_envvar: <SITE>_RUSTFS_AUDIT_SUBSCRIBER_S3_SECRET_KEY
portal_audit_s3_secret_key_envvar: <SITE>_RUSTFS_PORTAL_AUDIT_S3_SECRET_KEY
audit_fifo_evict_secret_envvar: <SITE>_RUSTFS_AUDIT_EVICTOR_S3_SECRET_KEY
audit_subscriber_apply_lifecycle: false
```

Commit them through the normal review route. Until you do, a routine deploy of one of these consumers refuses. It does not move the consumer back.

The stage also lists every endpoint or quota that the site's `group_vars` set to a MinIO value, for example `audit_subscriber_s3_endpoint`. Remove each one, or set it to the RustFS value, in the same commit. The role defaults follow the selector.

One of them stops a deploy if you leave it. A site that sets `audit_fifo_evict_quota_gib` from the MinIO quota, with a RustFS quota that differs, is refused by the evictor role after the move: the evictor would measure RustFS against the MinIO quota. The preflight prints a note about this value from stage 1 on, and stage 7 lists it. Remove the line, and the role then takes the quota of the selected store.

On a site with no evictor the list has seven lines: it leaves out `audit_fifo_evict_secret_envvar`.

On a site that set `audit_subscriber_second_writer_target` for stage 2, the stage also lists it. Remove it in the same commit and run the monitoring play: the second writer is gone, so its target would page as down, and until Prometheus is rendered again the main writer's target still carries `store="minio"`.

### All stages in one command

This is the tag flow's own single command. Under the rounds you do not need it. With no `--tags`, the play runs every stage in order. It stops at the first stage that is not ready: at stage 3 until the reports cover the overlap, and at stage 5 until you name the site.

A run with no `--tags` writes a `pending` row to the `rustfs-cutover` ledger when it starts, as every deploy does. The row stays `pending` until stage 7. A run with `--tags preflight` writes nothing.

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts
```

### Rollback of stages 2 to 4

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags rollback
```

Under the rounds, a revert of round 2, or of rounds 1 and 2, makes the same move with the same checks. See [Going back by a revert](#going-back-by-a-revert). The rollback stays the way back for a site that moved by the tag flow.

The rollback returns the portal and the evictor to MinIO, stops the second writer, and clears the stages in the record. It first asserts that MinIO is running and that the first writer has run without a restart and without a new error since before stage 2. If that does not hold, MinIO may be the incomplete copy, and the rollback refuses.

RustFS stays running with the objects the second writer stored. Nothing depends on it.

**The rollback does not cover the time after the first writer has stopped.** It refuses when stage 5 is complete, when a failed handover left a gap in the record, and when a return has begun. It then names the return.

The rollback also refuses while the site's settings declare `minio_enabled: false`, because the portal would then be given no audit store on MinIO.

A stage 5 that began and was interrupted before it stopped the first writer does not block the rollback. The rollback reads the first writer itself: it must be running, with the start time, the restart count and the error counters of the baseline.

### Return to MinIO

The return is the way back once the first writer has stopped. It works after a failed handover, after stage 5, and after stages 6 and 7. It does not work after step 3.

First decide whether to return at all. If RustFS is healthy, staying on RustFS and repairing the fault there loses nothing and hides nothing.

Under the rounds, the return is a revert of rounds 3 and 2 in one commit, and a run with the typed acceptance. See [Going back by a revert](#going-back-by-a-revert). The writer role runs the same return described here, with every check and every refusal. The commands below are the tag flow's.

Run the return:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags return
```

It compares the two stores by event, from the time MinIO last had a writer. **It refuses while RustFS holds an audit event that MinIO lacks, and it names the count.** A reader on MinIO would not see those events.

To go on, accept the count by naming the site:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags return -e rustfs_cutover_return_accept_rustfs_only_events=<site id>
```

With the acceptance the play works in this order:

1. It copies every RustFS object that holds such an event to MinIO, under the same key. It reads each copy back and compares its SHA-256 with the source. It appends one line per object to `/var/lib/goat/rustfs-cutover/return-copied.tsv`: the key, the size, the SHA-256 and the number of events.
2. It makes a writer store to MinIO again. After stage 6 the main writer is the one on RustFS, so the play starts the second writer first. The second writer stores to RustFS while the main writer moves, and no event is without a writer.
3. It asserts that the main writer stores a new object on MinIO with 0 write errors and 0 drops.
4. It waits one batch interval and 30 seconds, then compares and copies again. This covers the events that reached RustFS while the writer moved.
5. It moves the portal audit reader and the evictor back to MinIO and checks the portal, as stage 4 does.
6. It stops the writer on RustFS and removes its container.
7. It clears the stages in the record and adds one entry under `returns`, with the count, the copies and the time it took.

The site is then as it was before stage 2. A new cutover starts again at stage 2, with a new overlap.

After a return by tag, change the site's `group_vars` back if you committed the lines of stage 7: remove the three selectors, set the four secret names to the MinIO names, and remove `audit_subscriber_apply_lifecycle: false`. Until then a routine deploy of a consumer refuses. A return by revert has made that change already: the reverted commits are the change.

The return gives each consumer its MinIO endpoint and secret name itself. The secret names follow the standard shape, `<SITE>_AUDIT_SUBSCRIBER_S3_ACCESS_KEY` and so on. A site whose MinIO secret names differ sets the four `rustfs_cutover_minio_*_envvar` variables.

What the return never does:

- It deletes nothing and overwrites nothing on either store. A copy is a new object on MinIO.
- It does not stop RustFS. RustFS keeps every object it stored.

What it refuses:

- A run after `minio-retire.yml`, or with MinIO not running.
- A run in which RustFS cannot be read. The play can then not count or copy the events that only RustFS holds. Recover RustFS from its data directory first.
- A copy that does not fit under the quota of the MinIO audit bucket.
- A copy of a key that MinIO already holds with other bytes.
- A run before the first writer has stopped. `--tags rollback` is the entry point then.
- A run while the site's settings declare `minio_enabled: false`. The roles then give the portal no audit store on MinIO. Remove that line, or set it to true, before the return. A site that committed the lines of stage 7 has to do this first.

You can run the return again after any stop. An object that was copied is not copied twice. A return that was interrupted keeps the comparison window it started with.

If no audit writer runs at all (for example, the second writer died after stage 5), every event is lost until one runs. The return therefore starts the main writer on MinIO first, after its quick checks and before the count and the copy, which can take hours. If the return then refuses, that writer keeps running, the readers stay on RustFS, and the record shows the return as begun. Run the return again to finish it. Every RustFS object then counts, including the newest ones, because no writer stored to RustFS beside the MinIO writer.

#### How the comparison works

Both writers store the same event under different object keys, and each event carries the key of its own object in `event_id`. A writer also stamps an event that has no time of its own when it receives it, so the `ts` of one event can differ by a millisecond or two between the writers. In the lab, 7 in 100 events differed. So the play identifies an event by a hash of all its fields except `event_id` and `ts`, and compares the time within 2 seconds. One event on a store pairs with one event on the other store, never with two.

The two writers store at different moments, so an object on one store is compared with the objects that the other store stored up to 190 seconds earlier or later.

While a writer stores to MinIO, the newest RustFS objects, stored in the last 190 seconds, are left out of the count. Their events reach both stores. There is one exception. A RustFS object stored up to 190 seconds after a time MinIO had no writer still holds events from that time, which MinIO never received. So the count always reaches 190 seconds past the newest end of such a time: a gap in the record, or the start of the main writer. When the return begins less than 190 seconds after that end, it first waits until MinIO has stored its copy of every event before it, at most 380 seconds after that end, and says so. In a lab run without this rule, a return started 84 seconds after a failed handover left 573 events on RustFS only and reported 0.

#### Limits of the return

- **The copy shows some events twice on MinIO.** An object is copied whole. If MinIO already holds some of its events in an object of its own, those events are then on MinIO twice. This happens for the events of about one batch interval around each time a writer started or stopped. No event is missing.
- **A copied object starts a new lock.** The MinIO bucket locks each new object for 30 days from the day it is stored. A copied object is therefore locked, and kept by the lifecycle rule, up to 30 days longer than the original. It is never locked for a shorter time.
- **The time grows with the data.** The play reads every RustFS object stored since the handover boundary, and copies most of them. A return some days after stage 5 reads and copies some days of audit data.
- **Events that neither store holds are not recovered.** After a failed handover, the events of the time the first writer was down are on RustFS only if the second writer stored them. If it did not, they may still be in the second writer's local tail (`/opt/audit-subscriber-rustfs/tail`), which the host keeps for 7 days. The play does not read the tail.
- **The comparison can count too many, and in one case too few.** An event that one store holds twice counts as missing on the other store once, unless that store holds it twice too. This makes the count larger, which is the safe side: the return copies more, and a second attempt at stage 5 refuses. Two different events with the same key and payload within 2 seconds can pair with each other's copies, so the loss of one of them can go unseen while the other store holds a second copy of the other.
- **The reader's position is not checked against the copy.** The portal keeps its position in the audit stream by object key when it changes store. The play checks that the portal reads MinIO with no failed read. It does not count what the portal read.
- **No backup of MinIO is taken before the copy.** The copy only adds objects, and MinIO's own objects are never overwritten.

#### Readers must tolerate duplicate events

Some audit events end up stored twice, by design: the overlap at stage 6, the move of the portal at stage 4, and every whole object the return copies. The comparison can also pair two different but identical events (the same key and payload within 2 seconds) with the wrong copies and report one object as holding an event the other store lacks. The return then copies that object, which adds more duplicates but loses nothing.

So every reader of the audit bucket must treat a repeated event as one event. A reader that counts, exports or alerts on audit events must not report a duplicate as a second event. Before the dev drill, check each reader against a store that holds a known duplicate: the portal's audit search, the evictor's accounting, and any count or export built on the bucket. A reader that miscounts blocks the drill. This check is open.

The portal's per-org publish count counts a repeated event once from the registry schema version that adds `audit_counted_events`, within its duplicate window (one hour by default) and for copies whose times differ by at most 100 ms. A portal older than that counts every copy, so its count runs high during and after a move; nothing is lost. In the lab on 6 December, a portal built with that change replayed a RustFS bucket holding 73,131 stored events and counted 72,424, the number of distinct events. See `docs/design/portal-vendor-progress.md`, "Repeated audit events", which arrives with that portal change.

## The soak

After the handover, the comparison timer makes one soak check each day and appends its row (see [The comparison timer](#the-comparison-timer)). You do not need to run the check by hand. On a site where the timer does not run, run one soak check each day for seven days after stage 5:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags soak
```

The timer and the command each append one row to `/var/lib/goat/rustfs-cutover/soak.jsonl`, in the same shape. A day is clean when RustFS is healthy over TLS, the writer has not restarted and has no new write error or drop, a recent object is on RustFS, the disk is above the 15% line, and RustFS memory is under 75% of its limit. A run on a day that is not clean writes the row and fails. The count of clean days then starts again.

MinIO keeps running during the soak. Do not change it.

## Step 3: retire MinIO

Under the rounds, round 4 runs this step inside `object-store.yml`. See [Round 4](#round-4-retire-minio). The gates and the removal below are the same on both paths. This section describes them, and the direct run of the tag flow.

First commit the end state to the site's `group_vars`: `minio_enabled: false`, and, in the tag flow, the lines from stage 7.

Then stop the scrape of MinIO. A scrape of a store that is gone stays down for good.

- On a site that runs monitoring on the site host, run the monitoring play. Its Prometheus configuration renders the `minio` and `minio-bucket` jobs only while the site declares MinIO enabled. Round 4 does this in the same run, before the retirement.
- On a site with a separate monitoring host, remove the MinIO entries from `obs_scrape_targets` and deploy that host.

Then check that no other service still names the MinIO address. Those readers should have moved before stage 4 (see [Stage 4](#stage-4-readers-move)). The retirement refuses while any running container's environment names the MinIO endpoint, and it names each one.

Then run the retirement play:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini minio-retire.yml -e target=<site>_hosts
```

The play first decides whether it has anything to do, from three facts: the site declares `minio_enabled: false`, the record shows a finished cutover for this site (stages 5 and 7 complete, no return in progress), and a MinIO container exists on the host. Unless all three hold, the run ends with one line and succeeds, and nothing is checked or changed. The three cases are in the table under [Round 4](#round-4-retire-minio). **This is a change from earlier releases**, where such a run stopped with a refusal. A successful run is not proof of a retirement.

When all three hold, it refuses unless all of these hold too. A refused run stops and removes nothing. It leaves a `pending` row in the `minio-retire` ledger, which is the ledger's normal record of a run that did not finish.

- The cutover record shows a finished cutover with every consumer on RustFS, and no return to MinIO in progress.
- The run is the drill, or a complete drill record exists (see [the drill](#before-any-site-the-drill)). The retirement reads the same file and the same two variables as the cutover.
- The soak record shows `minio_retire_soak_days` (7 by default) clean days in a row after the handover, and the newest row is no more than one day old.
- The site declares `minio_enabled: false` and all three selectors as `rustfs`.
- On the host, the writer, the portal and every listed reader name the RustFS endpoint, the evictor's credential file names RustFS (where an evictor is installed), and no other running container names the MinIO endpoint. A refusal names each such container and the variables of its environment that hold the address. It prints no value.
- No MinIO scrape job is left: the monitoring host's group declares none (`rustfs_cutover_obs_group`), and Prometheus lists none among its targets (`rustfs_cutover_prometheus_url`). Each check runs when its variable is set. The record says which checks ran.
- The newest object in each locked MinIO bucket is past its lock period. MinIO must be running for this to be read. A MinIO that has stopped or crashed is refused: start it and run the play again. A rerun after an earlier run began the removal is the only case that skips this check, because that run already passed it.

The last condition has one exception. After a parallel run, MinIO holds the audit history from before the overlap. Once MinIO stops, no reader reaches that history, although the data stays on the disk. If you accept that, name the site. This is the third typed confirmation; under the rounds, add it to the `object-store.yml` command instead:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini minio-retire.yml -e target=<site>_hosts -e minio_retire_ack_locked_data=<site id>
```

Then the play stops and removes the MinIO containers, the MinIO alert rules, the console route, the console's sign-in client (at the founding site), and the files on the host that hold a MinIO credential. It writes the `minio-retire` ledger row and the record `/var/lib/goat/minio-retire/retire.json`.

The ledger row names the MinIO image that was retired: `minio-retire/1@<image>`. On a site whose pin table has no MinIO row, the play reads the image from the running container before it removes it.

**The play never deletes the MinIO data directory.** It prints the path and the size. Deleting the data is a separate decision. A person makes it and carries it out.

The play also prints the names of the MinIO secrets to retire in the operator secret store. It does not read their values.

**Rollback of step 3.** None. A refusal by a gate stops and removes nothing, and its rollback line is still the return to MinIO. Once the play has removed the MinIO containers, the return refuses. Bringing MinIO back is then a restore from its data directory, with its own plan.

Step 3 is the second and last point of no return. Stage 5 ends the rollback by configuration. Step 3 ends the scripted return.

## Rungs

Step 1 follows the release ladder with no special case. `ops/release/ladder_gate.py` judges the `rustfs` pin as it judges every pin, and `deploy-component.sh` then reads the ledgers of the rung below.

Steps 2 and 3 are one-time changes of state, and the ladder gate judges image pins. So the two plays apply this rule themselves:

- On the lowest rung, and on a goatnet that is not on the ladder, the play runs.
- On a rung above the lowest, the play refuses (GB-373) unless you give a reason and an operator name. These are the same two values that `--skip-rung` needs for a deploy.

Before you give them, confirm on the rung below that the cutover finished and the soak is clean. Read the rung's `cutover.json` and `soak.jsonl`, and its entry in the deployment log. Then run the stage with both values. For the cutover:

```zsh
OBJC_DISABLE_INITIALIZE_FORK_SAFETY=YES ../scripts/ansible-preflight.sh -i inventory/mgmt-hosts.ini -i inventory/mgmt-hosts-mesh.ini rustfs-cutover.yml -e target=<site>_hosts --tags preflight -e rustfs_cutover_skip_rung_reason="<what you confirmed, with its reference>" -e rustfs_cutover_skip_rung_ack="<operator>"
```

For the retirement, the two variables are `minio_retire_skip_rung_reason` and `minio_retire_skip_rung_ack`.

Under the rounds, rounds 1, 2 and 3 run the same preflight, and round 4 runs the same retirement gates. On a rung above the lowest, give the same values with `-e` on the `object-store.yml` command of each round: the two `rustfs_cutover_skip_rung_*` values for rounds 1 to 3, and the two `minio_retire_skip_rung_*` values for round 4. Link the evidence from the rung below in the round's commit too, so the review sees it.

The play writes both values to the record. The rollback, the return, the status entry and the soak check are never held by this rule.

### Open item: the play does not read the rung below

Today the play knows which rung it is on. It does not read the rung below to confirm that the cutover there finished and that the soak there is clean. You confirm that, and your statement is recorded.

The rows that a check would read already exist on every host that has run the plays:

| File on the host | Row | Meaning |
|---|---|---|
| `/var/lib/goat/rustfs-cutover/deploy-history.jsonl` | `action: pending`, `ref: rustfs-cutover/1@<image>` | A cutover began on this host and has not finished |
| The same file | `action: deploy`, the same `ref` | The cutover finished (stage 7) |
| `/var/lib/goat/rustfs-cutover/soak.jsonl` | One row per day, `clean: true` or `false` | The soak |
| `/var/lib/goat/minio-retire/deploy-history.jsonl` | `action: deploy`, `ref: minio-retire/1@<image>` | MinIO is retired on this host |

The smallest change that closes the gap, in the terms the repository already has:

1. Add `rustfs-cutover` and `minio-retire` to `ops/pins/fleet-pins.yaml` as opt-in components with `artifact_type: forward-only`. The pinned value is the procedure and its version, for example `rustfs-cutover/1`.
2. `ladder_gate.py` then refuses a rung until the rung below pins the same value. `deploy-component.sh <component> --goatnet <rung below> --verify-only` then reads that rung's ledgers and requires the `deploy` row. Neither script changes.
3. The soak check writes the `deploy` row only after the seventh clean day, so "converged" means "cutover finished and soak clean".

This is not done yet, for three reasons. Each needs a decision by the maintainers:

- A pin would then name a state of a site, not an artifact. Today every pin names an image or a release file, and the pin key pattern accepts only `_image` and `_release_tag` variables.
- `deploy-component.sh` runs a component's play with no extra variable, and stage 5 needs the site's name.
- The ledger row would have to move from stage 7 to the end of the soak.

## Records

| What | Where |
|---|---|
| Progress, which store each consumer uses, every measured value, every failed handover, rollback and return, who moved each consumer (`moved_by`), and every revert of round 1 or of a reader (`mirrors_stopped`, `readers_returned`) | `/var/lib/goat/rustfs-cutover/cutover.json` on the host |
| One line per start, end and stop of a stage, of both plays and of every round | `/var/lib/goat/rustfs-cutover/journal.tsv` on the host |
| The compared days of the overlap, one row per day | `/var/lib/goat/object-store-compare/days.jsonl` on the host |
| The objects a return copied to MinIO: key, size, SHA-256, events | `/var/lib/goat/rustfs-cutover/return-copied.tsv` on the host |
| The result of the drill | `ops/drills/object-store-migration/record.json` in the deployment overlay |
| The soak, one row per day | `/var/lib/goat/rustfs-cutover/soak.jsonl` on the host |
| Ledger rows | `/var/lib/goat/rustfs/`, `/var/lib/goat/rustfs-cutover/` and `/var/lib/goat/minio-retire/` on the host |
| What was retired and what was left | `/var/lib/goat/minio-retire/retire.json` on the host |

Copy these files into the deployment log entry for the site. Keep operator approval, the run of each stage, and the verified result as separate lines. Under the rounds, the merged commit of each round is the approval of its change; record the commit, the run and the verified result of each round as separate lines.

## What these plays do not do

- **They do not copy history.** The method is a parallel run. A site that needs its full history in RustFS on the day of the move needs a copy, which is a separate tool and a separate plan.
- **They do not build storage monitoring.** RustFS serves no MinIO metrics, so the MinIO alert rules have no input on RustFS. The replacement probe and rules must be in place before stage 5.
- **The tag flow does not compare events for the overlap.** Stage 3 run by tag judges the comparison reports that you give it. Under the rounds the comparison timer compares each day on the host, and round 2 reads its ledger, so no report is made by hand. The timer is installed only by `object-store.yml`. Beyond the timer, the plays compare the stores in two places: the return to MinIO, and stage 5, from the end of the newest compared day (or the first failed handover, if earlier) until the stop.
- **They do not take a backup before a step.** No step deletes or overwrites data. See [Recovery rules](#recovery-rules).
- **They do not return a site whose RustFS cannot be read.**
- **They do not set up a separate monitoring host.** On a site whose monitoring runs on another host, add and remove that host's scrape entries yourself.
- **They do not move readers that another repository deploys.** Move each one with its own role, then list it in `rustfs_cutover_extra_readers`, and stage 4 (round 2) checks it.
- **They do not delete data.**

## When RustFS becomes the default for new sites

Today a new site is built with MinIO. `goatbuilder join-node` deploys the site storage named in `SITE_STORAGE` in `crates/goatbuilder/src/joinnode.rs`: `minio-bootstrap.yml`, then `audit-subscriber-deploy.yml`. This page does not change that.

The later change, when the maintainers decide it, is one pull request with these parts:

1. In `SITE_STORAGE`, add `("rustfs", "rustfs-bootstrap.yml")` before the audit subscriber. `join-node` deploys each listed service that the site declares present, so a site that declares only RustFS then gets only RustFS.
2. In `ops/goatbuilder/endstate/catalog.yaml`, give `rustfs` the presence default `true` and `minio` the presence default `false`. Set the role defaults `rustfs_enabled` and `minio_enabled` to match.
3. Set the three selector defaults to `rustfs`, and change the four secret name defaults to the `_RUSTFS_` names. `goatbuilder doctor` and `ops/scripts/deploy-secrets-needed.py` read those defaults, so check both with the new names. The selector guard already accepts a `rustfs` selector on a site that declares `minio_enabled: false` and has no cutover record.
4. In `ops/scripts/newsite-secrets.sh`, mint the `<SITE>_RUSTFS_*` secrets in place of the `<SITE>_MINIO_*` secrets. In `ops/scripts/goatlite-render.py`, render a `rustfs.yml` in place of `minio.yml`.
5. In `ops/scripts/standup-required-inputs.py`, read `rustfs_tls_enabled` and `rustfs_s3_endpoint` in the storage TLS check (GB-452) for a site that runs RustFS.
6. Remove `opt_in: true` from the `rustfs` row of `ops/pins/fleet-pins.yaml`, so every goatnet resolves it. Every committed intent is then signed again, as on an image change.
7. Update the tests that hold the standup plan and the join-node plan to the new list.

Existing sites are not affected by that change if they have set `minio_enabled` and the selectors in their own `group_vars` first. A site that still relies on the old defaults must set them before it upgrades.
