# CI economy — each check once: affected-only on pull requests, the full set in the merge queue, publishing on main

| Field | Value |
|---|---|
| Status | **Designed.** Measured on 20 pull requests merged on 9 December 2026; no workflow changed yet |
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

`ci-minutes.py` (pull request #2608) over the last 20 pull requests merged on 9 December 2026 by 09:44Z (#3019 to #3060), runner-minutes per merged pull request:

| Trigger | Median | Mean |
|---|---:|---:|
| `pull_request`, every head | 158 | 357 |
| `merge_group` | 71 | 74 |
| `push` to `main` | 19 | 55 |
| Total | 263 | 486 |

Ten of the twenty are documentation pull requests and cost 31 to 151 minutes each; the ten that change code cost 375 to 1,825. A pull request had 1.95 heads on average, and 136 of its 357 pull-request minutes ran on heads that were later replaced.

Mean minutes per pull request, largest workflows:

| Workflow | Pull request | Queue | Push |
|---|---:|---:|---:|
| `ci.yml` | 80 | 71 | 7 |
| `partition-harness.yml` | 55 | 0 | 25 |
| `goatbuilder-pr.yml` | 53 | 0 | 0 |
| `vm-types.yml` | 44 | 0 | 0 |
| `ansible-syntax-check.yml` | 31 | 0 | 0 |
| `deploy-e2e.yml` | 29 | 0 | 0 |
| `codeql.yml` | 25 | 0 | 11 |

## Changes

1. **`ci.yml` on pull requests, job by job.** Today the `changes` job sets `rust=full`, `bats` and the `python-tests` condition from one question, whether any path is not a document. On a pull request each job gets its own input class: `rust` when `crates/`, a toolchain file, `docs/tutorials/` or `ops/tutorials/` changed; `python-tests` when Python, a test file or a file those tests read changed; `bats-bash32` when a shell script, a Bats file or `ops/ci/` changed. `ci.yml` itself sets every class. In `merge_group` nothing changes: every job runs. On the sample this saves 20.5 minutes per pull request (`rust` 13.2, `python-tests` 4.0, `bats-bash32` 3.4).
2. **Inside `rust`, the affected crates.** On a pull request `rust` tests the changed crates of `crates/` and the crates that depend on them (`cargo test -p`), not `--workspace`; a change to `crates/Cargo.toml`, `Cargo.lock`, a toolchain file or `ci.yml` tests the workspace; the queue keeps `--workspace`. Measured on merge-queue run 48280361153: the `rust` job took 22.7 minutes, 16.4 of them running the tests of `crates/`, and 14.5 of those were `goatbuilder`'s. `goatbuilder` depends on `goat-errors`, `goat-federation`, `goat-fun` and `goat-selfupdate`, so a change to any of them still runs its tests; only `goat-cli` and `panoscope-core` changes skip them. On the sample this saves 2.0 minutes per pull request beyond change 1.
3. **`goatbuilder`'s tests once per pull request.** `goatbuilder-pr.yml` runs `cargo test -p goatbuilder` on its binaries and on the `--test` targets its `check + clippy + test` job names (41 at the merge base) on every pull request its `paths` filter matches (`crates/goatbuilder/`, `crates/Cargo.toml` and more); `ci.yml`'s `rust` runs them again in `--workspace`. On a pull request `rust` skips the targets `goatbuilder-pr.yml` runs (the list is read from that workflow, so the two cannot drift); the queue keeps the whole workspace. On the sample this saves up to 6.9 minutes per pull request (the upper bound: the per-target split of the 14.5 minutes is not measured).
4. **Push to `main`.** The push jobs that only test a commit the queue already tested stop: in `ci.yml`, `no-identifiers` (1.5 minutes per pull request), `go-vuln` (3.7, its 17 matrix jobs) and `ops-ci-guards` (0.7); `contract-gates.yml`'s gates (3.2). What stays: `ci.yml`'s `rust` and `bats-bash32` on a push whose cache key changed, which save the caches pull requests restore ([ci-discipline.md](ci-discipline.md), "Merge queue"); `partition-harness.yml`'s push run (25), which attests the delay runs `island-g3-record` reads; and `codeql.yml`'s (11), which analyzes the default branch.

## Projection

On the sample, runner-minutes per merged pull request:

| Change | Saves | Total |
|---|---:|---:|
| Today | | 486 |
| 1. `ci.yml` jobs by their own inputs | 20.5 | 466 |
| 2. `cargo test -p` on the affected crates | 2.0 | 464 |
| 3. `goatbuilder`'s tests once | up to 6.9 | 457 |
| 4. Push jobs that only test | 9.1 | 448 |

That is 8% fewer minutes per merged pull request. Halving them is not reachable under the rule above: the rest of the minutes are the full set in the merge queue and the heavy suites on pull requests whose inputs they read, both kept on purpose.

## Order

`ci.yml` and `ansible-syntax-check.yml` are also changed by open pull requests #2552, #2569 and #2618; changes 1 to 3 follow them. Each change is measured with `ci-minutes.py` on the next 20 merged pull requests.
