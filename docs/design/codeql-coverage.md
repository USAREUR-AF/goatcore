# CodeQL coverage

Built: `.github/workflows/codeql.yml` uses the same Go, Python and
JavaScript/TypeScript analysis categories for every triggered pull-request,
main, scheduled and manual run. Go traces builds of all tracked modules on
both branches. Python and JavaScript/TypeScript use source extraction.

Selecting only changed languages on a pull request leaves configurations
present on main without matching results. GitHub then reports incomplete
coverage, even when the selected language analysis succeeds. Language
selection within a run must preserve the baseline categories.

The workflow has no path filter. It runs for every pull request and every
push to `main`, whatever files changed, so that every merged commit
carries a code-scanning result. A run that does not start leaves its commit
with no result, and a reader of the commit cannot tell that case from a
commit that was never analyzed. A whole run takes about three minutes, most
of it the Go builds; the workflow is not a required check and runs beside the
others. `ops/ci/unfiltered-pr-workflows.txt` lists it with this reason.

A Go module that fails to build still emits a warning and is excluded from
extraction, as before. This change does not strengthen that existing behavior
or turn off the separately managed Code Quality scan.

The seed-retry fixture intentionally renders SQL and shell with HTML escaping
disabled. It produces no browser content. Its Jinja XSS alert is a false
positive; enabling HTML escaping would alter SQL literals and shell quoting.

## Merge protection

Hosted PR analysis is **built**. It runs when a PR opens and when contributors
push to it. Pushes to `main` and scheduled runs refresh the baseline.
Contributors review hosted findings on the PR and push any fixes through the
usual workflow.

### Evaluate the thresholds

GitHub has two CodeQL rulesets in Evaluate mode on `main`. The
[high-and-errors policy](../../.github/rulesets/codeql-gate-high.json)
evaluates CodeQL errors and high and critical security alerts. The existing
[all-severity evaluation](https://github.com/USAREUR-AF/goatcore/rules/28678785)
provides a comparison. The restored Actions and Rust analysis
([#1160](https://github.com/USAREUR-AF/goatcore/pull/1160) and
[#1248](https://github.com/USAREUR-AF/goatcore/pull/1248)) ran successfully
alongside Go, Python and JavaScript/TypeScript in a
[measured baseline run on main](https://github.com/USAREUR-AF/goatcore/actions/runs/47316151558).
Go modules that fail to build can still be omitted from extraction.

The separate [managed Code Quality policy](../../.github/rulesets/hosted-code-quality.json)
is **designed** to evaluate errors. That threshold applies to rule-based Code
Quality results. Before starting its evaluation, a repository administrator
confirms the service is producing results on PRs. In repository Settings,
under Rulesets, import the JSON with enforcement set to Evaluate if the
named ruleset is absent. If it already exists, review the existing settings
and update that ruleset.

In Rule Insights, compare the number of distinct PRs each CodeQL threshold
would have blocked. Review what triggered those results, including findings
that needed a fix and unavailable analysis. Collect results for managed Code
Quality independently. Keep the existing default-branch backlog as a
separate cleanup effort.

### Activate and verify

Active finding enforcement is **not built**. After owner review of the
evaluation, a repository administrator changes the
[existing high-and-errors CodeQL ruleset](https://github.com/USAREUR-AF/goatcore/rules/28678786)
to Active in GitHub Settings. Review managed Code Quality for activation
using its own evaluation results. The checked-in files describe the
evaluation settings. GitHub Settings control live enforcement.

For a scanner outage, grant one designated maintainer the **For pull
requests only** bypass on the scanning ruleset during activation. Use it
after normal owner approval and record the outage reason in the PR. Keep
the required PR, signature, contributor and leak protections in their
existing rulesets.

Check the effective rules for `main` through
`gh api 'repos/{owner}/{repo}/rules/branches/main'`. Verify through the
repository's normal merge queue that a PR with a qualifying finding is
blocked and a corrective push clears the block. Verify that pending,
unavailable or failed required analysis prevents merging and that a clean
PR can proceed while unrelated backlog findings remain open. Record the PR head and
results in [#1689](https://github.com/USAREUR-AF/goatcore/issues/1689).
Handle security evidence under [SECURITY.md](../../SECURITY.md).

GitHub's [code-scanning merge protection](https://docs.github.com/en/code-security/concepts/code-scanning/merge-protection)
applies to findings located in the PR diff and excludes merge queue groups.
Verify the block on the PR before it enters the queue. The
[Code Quality thresholds](https://docs.github.com/en/code-security/how-tos/maintain-quality-code/set-pr-thresholds)
cover rule-based findings.
