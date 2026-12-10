# CI economy — each check once: affected-only on pull requests, the full set in the merge queue, publishing on main

| Field | Value |
|---|---|
| Status | **Designed.** Measured on the 20 pull requests merged before 9 December 2026; no workflow changed yet |
| Related | [ci-discipline.md](ci-discipline.md) (merge queue, required checks) · [ci-results-follow-inputs.md](ci-results-follow-inputs.md) · [ci-expected-workflows.md](ci-expected-workflows.md) |
| Audience | whoever writes or changes a CI workflow, and whoever weighs CI cost against what a check catches |

## The rule

| Where | What runs |
|---|---|
| Pull request | Only the checks whose inputs the change touches, job by job. A heavy suite (`partition-harness.yml`, `goatbuilder-pr.yml`, `vm-types.yml`, `deploy-e2e.yml`, `ansible-syntax-check.yml`) runs on a pull request when its own inputs change, as its `paths` filter already says. |
| Merge queue | The full set of `ci.yml`, not filtered by inputs: the queue is the last gate before `main`. |
| Push to `main` | Only what `main` alone can do: publish an image, a release or a page, attest a run for a record, analyze the default branch (the push rule in [ci-discipline.md](ci-discipline.md)). |

Heavy suites stay on pull requests rather than moving into the queue: a failure found in the queue ejects the entry and rebuilds every entry behind it, and a failure found on the pull request does not.

## Measured

`ci-minutes.py` (pull request #2608) over the 20 pull requests merged last before 9 December 2026 (#3019 to #3060), runner-minutes per merged pull request:

| Trigger | Median | Mean |
|---|---:|---:|
| `pull_request`, every head | 158 | 357 |
| `merge_group` | 71 | 74 |
| `push` to `main` | 19 | 55 |
| Total | 263 | 486 |

Ten of the twenty change only documents and cost 20 to 60 minutes each; the ten that change code cost 150 to 1,825. A pull request had 1.95 heads on average, and 136 of its 357 pull-request minutes ran on heads that were later replaced.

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
2. **Inside a job, the affected part.** `rust` on a pull request tests the changed crates and the crates that depend on them (`cargo test -p`), not `--workspace`; the queue keeps `--workspace`. Not measured yet: the next `ci-minutes.py` run after change 1 gives the base for it.
3. **Push to `main`.** `ci.yml`'s push run (7 minutes: `go-vuln`, `ops-ci-guards`, the badge) and `contract-gates.yml`'s (3) test a commit the queue already tested. `partition-harness.yml`'s push run (25) attests the delay runs `island-g3-record` reads, and `codeql.yml`'s (11) analyzes the default branch: both are push work by the rule above and stay.

## Projection

On the sample: 486 minutes per merged pull request, less 20.5 (change 1) and up to 10 (change 3), gives about 455. Change 2 is not measured. Halving the minutes per merged pull request is not reached by these changes; the rule above, not the target, decides what runs where.

## Order

`ci.yml` and `ansible-syntax-check.yml` are also changed by open pull requests #2552, #2569 and #2618; changes 1 and 2 follow them. Each change is measured with `ci-minutes.py` on the next 20 merged pull requests.
