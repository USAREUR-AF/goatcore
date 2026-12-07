# Monitor the object store on any server

This page describes how a site watches its S3 object store, MinIO or RustFS, with one probe and one rule file. It is the runbook that the `ObjectStore*` and `AuditWriter*` alerts cite. To move a site from MinIO to RustFS, see [Move a site's object store from MinIO to RustFS](object-store-migration.md). The decision to move is ADR 1222.

## Why the store is measured from outside

The earlier storage alerts read `minio_*` series, which MinIO serves about itself. RustFS has no scrape route: on RustFS 1.0.6 and 1.0.7 every MinIO metrics path answers 403, 400, 404 or 501. After a move, those alert rules have no input. A rule with no input reports no problem, so a full bucket would drop audit batches with no alert.

The probe asks the store over the S3 API and writes its own series. The rules read only those series and the audit writers' own counters. The same probe and the same rules work on MinIO, on RustFS, and on a later server.

## Terms

| Term | Meaning |
|---|---|
| Probe | A script on the store host that asks the store over S3 and writes metrics to a file |
| Textfile | A metrics file that node_exporter reads from a directory and serves to Prometheus |
| Guard | A rule that fires when another rule's input series is missing or old |
| Audit writer | The `audit-subscriber` container that stores audit batches in the `audit-integrity` bucket |
| Second writer | The writer that stores to RustFS during a move. Its container is `audit-subscriber-rustfs` and its metrics port is 9304. Under the declarative rounds it is the mirror writer: round 1 declares `audit_subscriber_mirror_store: rustfs`, and `audit_subscriber_second_writer_target` is derived from that declaration on the shared stack. In the tag flow the site sets the target by hand |
| Native metrics | Metrics that RustFS produces about itself and pushes over OTLP |
| OTLP | The OpenTelemetry Protocol. RustFS uses it to push metrics over HTTP |

## What runs where

| Part | Where | File |
|---|---|---|
| Probe engine | Store host, `/opt/object-store-probe/probe.py` | `ops/ansible/roles/object-store-probe/files/probe.py` |
| One timer per store, every minute | Store host, `goat-s3-probe@minio.timer`, `goat-s3-probe@rustfs.timer` | `ops/ansible/roles/object-store-probe` |
| Output, one file per store | node_exporter textfile directory, `goat_s3_probe_<store>.prom` | Written by the probe |
| Rules | Prometheus | `ops/compose/goat-obs/prometheus/rules/object-store.yml` |
| Rules for native RustFS metrics | Prometheus | `ops/compose/goat-obs/prometheus/rules/object-store-native.yml` |

The probe has the same form as the evictor (`audit-fifo-evict`): a systemd timer, a Python script, the pinned `mc` client in a container, and a textfile. It adds no image.

## What the probe does

Every minute, for each store:

1. It sends one signed listing request over TLS. The client trusts the site CA alone.
2. It reads the quota, the default retention and the lifecycle rules of each bucket.
3. When a usage listing is due, it lists each bucket and counts bytes, versions, delete markers and current objects. The default interval is one hour (`object_store_probe_usage_interval_seconds`).

The probe is read-only. It writes nothing to the store, and its identity cannot read an object.

**Whether the store accepts an audit write is not a probe question.** The audit writers answer it with their own counters: `AuditSubscriberPutsFailing` and `AuditSubscriberStalled` in `rules/audit-subscriber.yml`. This is why every writer must be scraped, and why `AuditWriterDown` and `AuditWriterNotScraped` exist.

A write test with its own bucket was considered and not adopted. Its bucket is not the audit bucket, so it succeeds while the audit bucket refuses writes. The lab measured this: with the audit bucket at its quota, RustFS refused 3 of 4 audit PUTs and the test write to the other bucket succeeded.

### Identity and policy

The probe uses one user, `goat-s3-probe`, on each store. The user may list the monitored buckets and read their quota, retention and lifecycle settings. It cannot read, write or delete an object.

The two stores name two of the read actions differently, so each store has its own policy file.

| Read | MinIO action | RustFS 1.0.6 action |
|---|---|---|
| Lifecycle rules | `s3:GetLifecycleConfiguration` | `s3:GetBucketLifecycle` |
| Bucket quota | `admin:GetBucketQuota` | `s3:GetBucketQuota` |

Each store refuses a policy that contains the other store's name for the action. The files are `ops/minio/policies/s3-probe-minio.json` and `ops/minio/policies/s3-probe-rustfs.json`.

### Series

Every series has the label `store`. Bucket series also have `bucket`.

| Series | Meaning |
|---|---|
| `goat_s3_up` | 1 when the signed request succeeded over verified TLS |
| `goat_s3_probe_failure{reason}` | 1 for the reason of a failed request: `tls`, `auth`, `network` or `other` |
| `goat_s3_probe_last_run_timestamp_seconds` | When the probe last ran, pass or fail |
| `goat_s3_probe_last_success_timestamp_seconds` | When every check last passed |
| `goat_s3_probe_duration_seconds`, `goat_s3_probe_commands` | Cost of the last pass |
| `goat_s3_probe_check_success{check}` | 1 when the probe could read the setting: `quota`, `retention`, `lifecycle` |
| `goat_s3_bucket_quota_configured`, `goat_s3_bucket_quota_bytes` | The hard quota that the store holds |
| `goat_s3_bucket_default_retention_days`, `goat_s3_bucket_default_retention_mode{mode}` | The default retention that the store holds |
| `goat_s3_bucket_lifecycle_rules` | Enabled lifecycle rules |
| `goat_s3_bucket_quota_expected`, `goat_s3_bucket_default_retention_expected_days`, `goat_s3_bucket_default_retention_expected_mode{mode}`, `goat_s3_bucket_lifecycle_expected` | What the site's `group_vars` declare |
| `goat_s3_bucket_bytes`, `goat_s3_bucket_versions`, `goat_s3_bucket_delete_markers`, `goat_s3_bucket_objects` | Usage, from the listing |
| `goat_s3_bucket_usage_timestamp_seconds`, `goat_s3_bucket_usage_scan_seconds`, `goat_s3_bucket_usage_success`, `goat_s3_bucket_usage_interval_seconds` | Age, cost and result of the listing |
| `goat_s3_bucket_oldest_hour_timestamp_seconds`, `goat_s3_bucket_newest_hour_timestamp_seconds` | The oldest and newest hour prefix that holds a version. Present when keys have the writer's `<site>/YYYY/MM/DD/HH/` form |

The probe writes a value only when it read the value. When a read fails, the value series is absent and `goat_s3_probe_check_success` is 0. The probe never writes a 0 that a rule would read as "no quota".

The rules compare what the store holds with what the site declares. The rule file therefore contains no site number.

## Set it up

Do the steps in this order. The rules page when a writer is up and no probe measures its store.

1. Declare the probe user for each store the site runs. Add an entry to `minio_extra_users` or `rustfs_extra_users` with the name `goat-s3-probe`, the policy file for that store, and a secret variable.

1. Set the secret in the operator environment. The variable is `<SITE>_S3_PROBE_SECRET_KEY` for MinIO and `<SITE>_RUSTFS_S3_PROBE_SECRET_KEY` for RustFS.

1. Apply the store role, so that the user and the policy exist.

1. Apply the probe on the store host:

   ```sh
   ansible-playbook ops/ansible/object-store-probe.yml -e target=<site>_hosts
   ```

   The role runs one pass and stops if a check fails. It starts the timer only after a clean pass.

1. Give every audit writer target a `store` label. On the shared stack the first writer gets it from `audit_subscriber_object_store`, on a site that sets `rustfs_enabled: true` (or a selector other than `minio`); a site that never opted in renders no `store` label, so `ObjectStoreProbeMissing` stays quiet there. For the second writer, set `audit_subscriber_second_writer_target`, for example `audit-subscriber-rustfs:9303` (9303 is the port inside the container; 9304 is the port published on the host). On an obs host, add `store: minio` or `store: rustfs` to each `obs_scrape_targets` entry of job `audit-subscriber`.

1. Deploy the obs stack. It loads `object-store.yml`.

## Alerts

The severity rule is the one in `audit-subscriber.yml`: critical pages now, warning needs a person within a working day.

| Alert | Severity | Fires when | Hold |
|---|---|---|---|
| `ObjectStoreDown` | Critical | The signed request fails | 5 min |
| `ObjectStoreProbeStale` | Critical | No probe pass for 3 minutes | 5 min |
| `ObjectStoreProbeAbsent` | Critical | The probe series were present within 24 hours and are gone | 10 min |
| `ObjectStoreProbeMissing` | Critical | A writer with a `store` label is up and no probe measures that store | 15 min |
| `ObjectStoreCheckFailing` | Warning | The store answers and the probe cannot read one setting | 15 min |
| `ObjectStoreBucketQuotaHigh` | Warning | Bucket over 85% of its quota | 30 min |
| `ObjectStoreBucketQuotaCritical` | Critical | Bucket over 95% of its quota | 15 min |
| `ObjectStoreBucketQuotaMissing` | Warning | The site declares a quota and the store has none | 15 min |
| `ObjectStoreRetentionDrift` | Warning | Default retention is missing, or its days or mode differ from the declaration | 15 min |
| `ObjectStoreLifecycleMissing` | Warning | The site declares lifecycle rules and the bucket has none enabled | 15 min |
| `ObjectStoreUsageStale` | Warning | The last usage listing is older than 2.5 intervals | 15 min |
| `ObjectStoreUsageAbsent` | Warning | The probe runs and no usage series exists | 30 min |
| `ObjectStoreAuditBucketNoWrites` | Warning | `audit-integrity` did not change in 24 hours | 1 h |
| `ObjectStoreDeleteMarkersNeverReclaimed` | Warning | Delete markers stayed above a fifth of the versions for 48 hours | 1 h |
| `ObjectStoreTelemetryBucketGrowingFast` | Warning | `telemetry-otlp` grows faster than 5 GB an hour | 30 min |
| `AuditWriterDown` | Critical | A writer target is down | 5 min |
| `AuditWriterNotScraped` | Warning | A store is probed and no writer target names it | 15 min |

### ObjectStoreDown

The store does not answer a signed request. Read `goat_s3_probe_failure{store="<store>"} == 1` first.

| Reason | Meaning | Check |
|---|---|---|
| `network` | No answer, or the name does not resolve | `docker ps --filter name=<store>`, then `docker logs --tail 30 <store>` |
| `tls` | The certificate does not verify against the site CA | The certificate dates and names, and the CA file at `/etc/goat/storage-ca/ca.crt` |
| `auth` | The store refuses the probe identity | The user `goat-s3-probe` and its policy on that store |
| `other` | The store answered with an error | `journalctl -u goat-s3-probe@<store> -n 20` |

While the store is down, the audit writer for that store drops batches. It has no spool on disk.

### ObjectStoreProbeStale

The timer did not complete a pass. No storage alert for that store can fire while the probe is stopped.

List the timer:

```sh
systemctl status goat-s3-probe@<store>.timer
```

Read the last passes:

```sh
journalctl -u goat-s3-probe@<store> -n 20
```

A pass that ends with `another pass for this store is still running` means that a usage listing takes longer than a minute. That is normal for a large bucket. It becomes a fault only when a listing takes longer than 7 minutes.

### ObjectStoreProbeAbsent

The probe file for one store is gone, or node_exporter no longer reads the directory. Check the file `goat_s3_probe_<store>.prom` in the textfile directory, the timer, and the node-exporter target.

The alert clears by itself 24 hours after the series disappear. If you retired the store on purpose, the alert was expected. See [Silences for a store move](#silences-for-a-store-move).

### ObjectStoreProbeMissing

A writer is up for a store that has no probe. Apply the probe role on the store host. See [Set it up](#set-it-up).

### ObjectStoreCheckFailing

The probe cannot read one setting, so the alert on that setting has no input. The usual cause is a policy that lacks the read action. The two stores use different action names. See [Identity and policy](#identity-and-policy).

### ObjectStoreBucketQuotaHigh

The bucket approaches its quota. Check, in this order: the evictor (`systemctl status goat-audit-fifo-evict.timer` and the `AuditEvict*` alerts), the lifecycle rules (`mc ilm rule list <alias>/<bucket>`), and the producer rate.

### ObjectStoreBucketQuotaCritical

The bucket will refuse writes within hours. Raise the quota:

```sh
mc quota set <alias>/<bucket> --size <N>GiB
```

Set the same value in the site's `group_vars`. The alert clears within 2 minutes, because the probe reads the quota every minute.

Two store facts from the lab:

- RustFS 1.0.6 refuses a PUT that would pass the quota. MinIO accepted 4 PUTs of 16 MiB that took a bucket from 97% to 103% of its quota. MinIO enforces the quota from a usage count that trails the writes.
- On RustFS 1.0.6 the first PUT after a quota change can be answered 503 once. Check the writer after you change a quota.

### ObjectStoreBucketQuotaMissing

The store has no quota for a bucket that should have one. Re-run the store role. The quota alerts have no input for this bucket until the quota is back.

### ObjectStoreRetentionDrift

The default retention of a bucket differs from the declaration. Read it:

```sh
mc retention info --default <alias>/<bucket>
```

A lower or missing retention is an audit-integrity finding (ADR 0811). Record who changed it before you set it back.

### ObjectStoreLifecycleMissing

The bucket has no enabled lifecycle rule. On RustFS, re-run the `rustfs` role. On MinIO, re-run the `audit-subscriber` role with `--tags lifecycle` and read the task output, not the recap (F-372).

### ObjectStoreUsageStale

The listing fails or does not finish. Read `goat_s3_bucket_usage_success` and the probe journal (lines with `check=usage`). If the listing reaches its timeout, raise `object_store_probe_usage_timeout`. Keep the listings of all buckets together under 7 minutes, or raise the threshold of `ObjectStoreProbeStale` with it.

### ObjectStoreUsageAbsent

No listing has ever completed for this store. Run one by hand and read the result:

```sh
/opt/object-store-probe/goat-s3-probe.sh <store> --usage-now
```

### ObjectStoreAuditBucketNoWrites

No new version in 24 hours. Check `up{job="audit-subscriber",store="<store>"}` and `goat_audit_batches_uploaded_total`. During a move, this alert is expected on the old store after its writer stops.

### ObjectStoreDeleteMarkersNeverReclaimed

Delete markers accumulate. Check that a lifecycle rule expires delete markers (`ExpiredObjectDeleteMarker`). The 0.2 threshold comes from MinIO measurements (F-171, F-372). It is not yet validated on RustFS, because the lab has not observed RustFS removing delete markers (test T-D1).

### ObjectStoreTelemetryBucketGrowingFast

A producer sends more telemetry than the budget. Check the OTel Collector's `otelcol_processor_batch_batch_send_size`.

### AuditWriterDown

A writer is down. It stores nothing, and its own alerts cannot fire while it is down.

```sh
docker ps -a --filter name=audit-subscriber
```

### AuditWriterNotScraped

A store is probed and no writer target names it. Add the writer to the scrape targets with its `store` label. See step 5 of [Set it up](#set-it-up).

## Silences for a store move

Under the declarative rounds of the [move runbook](object-store-migration.md), `object-store.yml` runs the monitoring play before the writer on every round, so the scrape targets and their `store` labels change in the same converge as the services. The silences for a target left behind (the stage 5 `AuditWriterDown` with `store="minio"`, and the stage 6 `AuditWriterDown` for the second writer) do not arise on that path. The round 3 run still leaves the main writer's target down for a moment: from the stop of the first writer until the main writer starts on RustFS in stage 6. Stage 5 waits up to 70 seconds for the stop and then for one new object from the second writer, so the window is normally a few minutes, under the 5 minute hold of `AuditWriterDown`. A slow handover can still page. The rows about MinIO with no writer (`ObjectStoreAuditBucketNoWrites`, `MinIOAuditBucketNoWrites`, and `AuditWriterNotScraped` with `store="minio"`) still apply from round 3 until round 4, because MinIO is probed until the site declares `minio_enabled: false`. On a site with a separate monitoring host, the monitoring play of `object-store.yml` does not reach that host, and the whole table applies.

The table is for the tag flow. A planned step must not page. Create each silence when its stage starts, with the matcher and the end shown. Stage names are those of the [move runbook](object-store-migration.md).

| Stage | Alert | Matcher | Why it fires | Silence |
|---|---|---|---|---|
| Step 1, RustFS deployed | `ObjectStoreProbeMissing`, `AuditWriterNotScraped` | None | Should not fire. Apply the probe for RustFS in step 1 | Do not silence |
| Stage 2, second writer | `AuditWriterNotScraped` | `store="rustfs"` | Fires 15 minutes after RustFS is probed if the second writer has no scrape target | Do not silence. Add the target |
| Stage 5, first writer stops | `AuditWriterDown` | `store="minio"` | Fires 5 minutes after the first writer stops, while its target remains | From the stop until stage 6 ends. At most 2 hours |
| Stage 5 onward | `ObjectStoreAuditBucketNoWrites`, `MinIOAuditBucketNoWrites` | `store="minio"`, and `service="minio"` for the MinIO role's rule | Fires about 25 hours after the first writer stops. MinIO is kept as the rollback copy | From stage 5 until MinIO is retired |
| Stage 6, consolidate | `AuditWriterNotScraped` | `store="minio"` | MinIO is still probed and has no writer | From stage 6 until MinIO is retired |
| Stage 6, consolidate | `AuditWriterDown` | `instance=~"audit-subscriber-rustfs.*"` | Fires if the second writer's target stays in the scrape configuration after its container is removed | 1 hour. Remove the target in the same change |
| The soak | All `ObjectStore*` with `store="rustfs"`, all `AuditSubscriber*` | None | A real fault | Never silence |
| Step 3, MinIO retired | `ObjectStoreProbeAbsent` | `store="minio"` | Fires 10 minutes after the MinIO probe file is removed, and clears by itself after 24 hours | 25 hours from the removal |
| Step 3, MinIO retired | `MinIODown` | `service="minio"` | Fires 5 minutes after MinIO stops if its scrape job is still rendered | Remove the scrape job first. Otherwise 24 hours |
| Step 3, MinIO retired | `ScrapeTargetDownProlonged` | `job=~"minio|minio-bucket"` | Fires 24 hours after MinIO stops if its scrape jobs remain | Do not silence. Remove the jobs |
| Any stage | `ObjectStoreDown`, `ObjectStoreBucketQuota*` with `store="minio"` before stage 5 | None | MinIO still holds the only complete copy | Never silence |

Alerts on MinIO that go quiet after the move, with no silence needed: `AuditBucketQuotaHigh`, `AuditBucketQuotaCritical` and `AuditBucketDeleteMarkersNeverReclaimed` in `audit-subscriber.yml`, and the seven rules of the MinIO role. They read `minio_*` series. Their replacements are in the table under [Alerts](#alerts). Remove them when the last site has retired MinIO.

During the overlap, a MinIO fault raises both the old alert and the new one. That is expected.

## Native RustFS metrics

RustFS 1.0.6 and 1.0.7 have no scrape route. They can push more than 500 metrics over OTLP, and Prometheus can receive them without another container. Both settings are opt-in and off by default.

| Setting | Where | Effect |
|---|---|---|
| `obs_otlp_receiver_enabled: true` | Obs stack | Prometheus accepts OTLP at `/api/v1/otlp/v1/metrics` and accepts late samples within 30 minutes |
| `obs_otlp_receiver_network: <rustfs network name>` | Obs stack | Prometheus joins the store's Docker network, so RustFS reaches it by container name |
| `rustfs_obs_metrics_endpoint: http://<prometheus container>:9090/api/v1/otlp/v1/metrics` | `rustfs` role | RustFS pushes metrics. Traces and logs export stay off |

Apply the `rustfs` role first, so that its network exists. Then deploy the obs stack. Then apply the `rustfs` role again with the endpoint.

**The log setting matters.** With any `RUSTFS_OBS_*` endpoint, RustFS stops writing its log to standard output. The role therefore also sets `RUSTFS_OBS_LOG_STDOUT_ENABLED=true`. Without it, `docker logs` and the log shipper lose the store's log.

**The native metrics are a second source.** No rule pages on a native series. The rules in `object-store-native.yml` do two things:

| Alert | Severity | Fires when |
|---|---|---|
| `ObjectStoreNativeMetricsStale` | Warning | Native metrics arrived within 24 hours and none arrived in the last 3 minutes, for 5 minutes |
| `ObjectStoreNativeUsageDisagrees` | Warning | RustFS and the probe differ on a bucket's bytes by more than 10% plus 64 MiB, for 3 hours |
| `ObjectStoreNativeQuotaDisagrees` | Warning | RustFS and the probe differ on a bucket's quota, for 30 minutes |

A pushed series has no `up`, and Prometheus writes no stale marker when a push stops. The stale rule therefore compares "arrived within 24 hours" with "arrived within 3 minutes".

### The receiver is a write endpoint with no authentication

Read this before you turn the receiver on.

- Prometheus serves the receiver on the same port as its query API. It cannot restrict the receiver to one sender or one path.
- **Shared stack on the store host.** Prometheus publishes its port on the host's loopback address only. Every container on the `mgmt` network can already read it. With the receiver on, each of those containers, and the RustFS container, can also write series.
- **Obs host.** The role publishes the port on loopback and on the mesh address, and the expose guard admits it only from the mesh interface. With the receiver on, every mesh peer that can reach the obs host can write series.
- **Store and Prometheus on different hosts.** No safe path exists today. The push would cross the mesh in plain HTTP to an endpoint that any mesh peer can write to, and the expose guard on the obs host has no rule for a single sender. Do not configure this. Use the probe alone.

A written series cannot replace a scraped one, because its `job` and `instance` labels differ. It can add a series. This is why no paging rule reads a pushed series, and why the guards in `object-store.yml` read only scraped series.

The guard that the repository uses for a similar port is the one in the `goat-logship` role: publish on the Docker bridge gateway address, and load an nftables table that admits the port only from one named bridge. The same guard for the receiver would admit only the store's bridge. It is not built.

### ObjectStoreNativeMetricsStale

Check `goat_s3_up{store="rustfs"}` first. If the store is down, `ObjectStoreDown` covers it. Otherwise check that the RustFS container still has `RUSTFS_OBS_METRIC_ENDPOINT`, that Prometheus is on the store's network, and that Prometheus runs with the receiver flag.

RustFS keeps serving S3 while Prometheus is down. It does not send the missed samples later, so the native series have a gap for the outage.

### ObjectStoreNativeUsageDisagrees

One of the two numbers is wrong. Count by hand:

```sh
mc du --versions <alias>/<bucket>
```

If the count agrees with the probe, the store's scanner is behind: read `rustfs_cluster_usage_objects_since_last_update_seconds`. If it agrees with RustFS, the probe's listing is incomplete: read `goat_s3_bucket_usage_success` and the probe journal.

### ObjectStoreNativeQuotaDisagrees

Read the quota by hand with `mc quota info <alias>/<bucket>`. The quota alerts use the probe's value.

## Tests

| Test | Command |
|---|---|
| Rules parse | `promtool check rules ops/compose/goat-obs/prometheus/rules/object-store.yml ops/compose/goat-obs/prometheus/rules/object-store-native.yml` |
| Rules fire, clear, and guard an absent series | `cd ops/compose/goat-obs/prometheus && promtool test rules tests/object-store.test.yml tests/object-store-slow.test.yml tests/object-store-native.test.yml` |
| Probe engine | `python3 tests/test_object_store_probe.py` |
| Role parses and renders | `ops/ansible/roles/object-store-probe/tests/syntax-check.sh` |
| The probe's client trusts the site CA alone | `python3 ops/ci/check-mc-trust.py` |

The workflow `.github/workflows/object-store-probe.yml` runs all five.
