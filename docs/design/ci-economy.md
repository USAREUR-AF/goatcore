# CI economy — each check once: affected-only on pull requests, the full set in the merge queue, publishing on main

| Field | Value |
|---|---|
| Status | **Designed.** Measured on 20 pull requests merged on 11 and 12 December 2026, on `ci.yml`'s jobs as they are on `main`; no workflow changed yet |
| Related | [ci-discipline.md](ci-discipline.md) (merge queue, required checks) · [ci-results-follow-inputs.md](ci-results-follow-inputs.md) · [ci-expected-workflows.md](ci-expected-workflows.md) |
| Audience | whoever writes or changes a CI workflow, and whoever weighs CI cost against what a check catches |

## The rule

| Where | What runs |
|---|---|
| Pull request | Only the checks whose inputs the change touches, job by job. A heavy suite (`partition-harness.yml`, `goatbuilder-pr.yml`, `vm-types.yml`, `deploy-e2e.yml`, `ansible-syntax-check.yml`) runs on a pull request when its own inputs change, as its `paths` filter already says. |
| Merge queue | The full set of `ci.yml`, not filtered by inputs: the queue is the last gate before `main`. |
| Push to `main` | Only what `main` alone can do: publish an image, a release or a page, save a cache that pull requests restore, attest a run for a record, analyze the default branch (the push rule in [ci-discipline.md](ci-discipline.md)). |

Heavy suites stay on pull requests rather than moving into the queue: a failure found in the queue ejects the entry and rebuilds every entry behind it, and a failure found on the pull request does not.

## Measured

`ci-minutes.py` (pull request #2608) over 20 of the 93 pull requests merged on 11 and 12 December 2026, sampled evenly by merge time (#3088 to #3463), runner-minutes per merged pull request. `ci-result` took `rust-build`, `rust-test` and `python-tests-shards` for all of them (#3135, #3139, #3288).

| Trigger | Median | Mean |
|---|---:|---:|
| `pull_request`, every head | 558 | 907 |
| `merge_group` | 242 | 239 |
| `push` to `main` | 6 | 136 |
| `schedule`, shared over the window's merged pull requests | 88 | 88 |
| Total | 1,049 | 1,370 |

All twenty change code and cost 355 to 4,765 minutes each. A pull request had 1.85 heads on average.

Mean minutes per pull request, largest workflows:

| Workflow | Pull request | Queue | Push |
|---|---:|---:|---:|
| `ci.yml` | 322 | 195 | 61 |
| `partition-harness.yml` | 198 | 0 | 52 |
| `ansible-syntax-check.yml` | 94 | 0 | 0 |
| `vm-types.yml` | 90 | 0 | 0 |
| `deploy-e2e.yml` | 55 | 25 | 0 |
| `goatbuilder-pr.yml` | 53 | 7 | 0 |
| `codeql.yml` | 31 | 0 | 10 |

## Changes

1. **`ci.yml` on pull requests, job by job.** Today the `changes` job sets `rust=full`, `bats` and the `code` condition from one question, whether any path is not a document. `rust=full` starts `rust`, `rust-build` and `rust-test`; `code` starts `python-tests` and `python-tests-shards`. On a pull request each job gets its own input class: the `rust` class (`rust`, `rust-build`, `rust-test`) when `crates/`, a toolchain file, `docs/tutorials/` or `ops/tutorials/` changed; the `python-tests` class (`python-tests`, `python-tests-shards`) when Python, a test file or a file those tests read changed; `bats-bash32` when a shell script, a Bats file or `ops/ci/` changed. `ci.yml` itself sets every class. In `merge_group` nothing changes: every job runs. On the sample this saves 118.6 minutes per pull request (the `rust` class 102.1, the `python-tests` class 8.5, `bats-bash32` 8.0).
2. **Inside `rust-build` and `rust-test`, the affected crates.** `ci-result` takes `rust-build`, which builds both workspaces once and archives their tests with `cargo nextest archive`, and `rust-test`, which runs the archive in three shards ([ci-discipline.md](ci-discipline.md), "The rust job in shards"). On a pull request `rust-build` archives the tests of the changed crates of `crates/` and the crates that depend on them (`-p`), not `--workspace`; a change to `crates/Cargo.toml`, `Cargo.lock`, a toolchain file or `ci.yml` archives the workspace; the queue keeps `--workspace`. `rust`, which still runs in full beside them outside `ci-result` and is designed down to its cache mode on `main`, is not changed here. Measured on merge-queue run 48280361153, when the single `rust` job built and ran every test: it took 22.7 minutes, 16.4 of them running the tests of `crates/`, and 14.5 of those were `goatbuilder`'s. `goatbuilder` depends on `goat-errors`, `goat-federation`, `goat-fun` and `goat-selfupdate`, so a change to any of them still runs its tests; only `goat-cli` and `panoscope-core` changes skip them. On the sample this saves 1.6 minutes per pull request beyond change 1, counting `rust-test`'s minutes only (what `-p` saves in `rust-build`'s compile is not measured).
3. **`goatbuilder`'s tests once per pull request.** `goatbuilder-pr.yml` runs `cargo test -p goatbuilder` on its binaries and on the `--test` targets its `check + clippy + test` job names (41 at the merge base) on every pull request its `paths` filter matches (`crates/goatbuilder/`, `crates/Cargo.toml` and more); `ci.yml`'s `rust-test` runs them again from the `--workspace` archive. On a pull request `rust-test` skips, by a `cargo nextest` filter, the targets `goatbuilder-pr.yml` runs (the list is read from that workflow, so the two cannot drift); the queue keeps the whole workspace. On the sample this saves up to 4.0 minutes per pull request of `rust-test` (the upper bound: the per-target split of the 14.5 minutes is not measured).
4. **Push to `main`.** The push jobs that only test a commit the queue already tested stop: in `ci.yml`, `no-identifiers` (1.1 minutes per pull request), `go-vuln` (3.3, its 18 matrix jobs) and `ops-ci-guards` (0.6); `contract-gates.yml`'s gates (3.1). What stays: `ci.yml`'s `rust` (whose cache `rust-build` restores) and `bats-bash32` on a push whose cache key changed, which save the caches pull requests restore ([ci-discipline.md](ci-discipline.md), "Merge queue"); `partition-harness.yml`'s push run (52), which attests the delay runs `island-g3-record` reads; and `codeql.yml`'s (10), which analyzes the default branch.

## Projection

On the sample, runner-minutes per merged pull request:

| Change | Saves | Total |
|---|---:|---:|
| 11 and 12 December | | 1,370 |
| 1. `ci.yml` jobs by their own inputs | 118.6 | 1,251 |
| 2. `-p` on the affected crates | 1.6 | 1,250 |
| 3. `goatbuilder`'s tests once | up to 4.0 | 1,246 |
| 4. Push jobs that only test | 8.0 | 1,238 |

That is 10% fewer minutes per merged pull request, nearly all of it change 1: the `rust` class's three jobs run on every pull request that changes code, and on 102 of their 117 pull-request minutes the change touched no Rust input. Halving them is not reachable under the rule above: the rest of the minutes are the full set in the merge queue and the heavy suites on pull requests whose inputs they read, both kept on purpose.

## Order

`ci.yml` and `ansible-syntax-check.yml` are also changed by open pull request #2569, and `ci.yml` by #3311; changes 1 to 3 follow them. Each change is measured with `ci-minutes.py` on the next 20 merged pull requests.
