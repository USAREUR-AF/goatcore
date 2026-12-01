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

Built: hosted analysis starts when a PR is opened and when commits are pushed
to that PR. A push to a feature branch without a PR does not trigger this
workflow. Pushes to `main` refresh the baseline; the schedule refreshes it for
query updates. Contributors can commit and push normally, open a
PR, read its checks, fix new findings and push again. No local CodeQL setup,
Git hook or readiness-command integration is required.

Designed: [hosted-code-quality.json](../../.github/rulesets/hosted-code-quality.json)
is an additive branch ruleset targeting `main`, with no bypass actors. It
requires CodeQL code-scanning results at all alert and security severities,
and managed Code Quality results at all severities. GitHub blocks merging
while required analysis is pending or unavailable, or when PR findings exceed
those thresholds. Requiring only successful `Analyze` jobs would not enforce
finding results. Existing signature, contributor and leak protections remain
in their existing rulesets.

This is a PR finding gate, not a condition that the default branch have zero
open alerts. Findings already in the default-branch backlog do not all need
to be resolved before an unrelated clean PR can merge. No finding is cleared
or dismissed by enabling the rule. Findings attributed to a PR still require
resolution, including reintroduced problems. The dashboard total is not
frozen: open PR scans can report findings, and updated queries or restored
coverage can discover pre-existing problems.

Measured on 2026-12-01: the effective `main` rulesets contained neither a
code-scanning rule nor a Code Quality rule. Not built: live activation of
this ruleset and hosted evidence that it blocks a synthetic finding. A JSON
file in the repository does not activate GitHub settings.

### Activation and verification

An administrator or organization owner performs these steps after review:

1. Reconcile and merge [#1160](https://github.com/USAREUR-AF/goatcore/pull/1160)
   (Actions coverage) and [#1248](https://github.com/USAREUR-AF/goatcore/pull/1248)
   (Rust coverage). This change preserves those proposals and the current
   matrix. Confirm successful baseline analysis on `main` for every category.
   Review extraction warnings separately: an analysis can omit Go modules
   that do not build. These finding gates do not establish complete coverage
   or fix existing build failures. Keep that repair separate from this ruleset.
2. Confirm managed Code Quality is enabled and reports results on a recent PR.
   Requiring an unavailable service can block all merges. Keep its existing
   backlog separate from new PR findings.
3. Import `.github/rulesets/hosted-code-quality.json` under repository
   Settings, Rules, Rulesets, or create it once from the repository checkout:

   ```bash
   gh api --method POST 'repos/{owner}/{repo}/rulesets' \
     -H 'X-GitHub-Api-Version: 2026-03-10' \
     --input .github/rulesets/hosted-code-quality.json
   ```

   The payload activates enforcement immediately. If this named ruleset
   already exists, inspect and update that rule instead of creating duplicates.
   Preserve the other rulesets; do not replace `main-protection` with this file.
4. Read `repos/{owner}/{repo}/rules/branches/main` through `gh api` and confirm
   the active `code_scanning` and `code_quality` rules match the reviewed file.
5. On a synthetic test PR, confirm an unrelated clean contribution passes
   while existing default-branch backlog findings remain open,
   a new finding blocks merge, a corrective push clears the block, and
   pending or failed analysis prevents merge. Record the PR head and check
   results separately from code merged and rule activated. Remove the fixture
   before merging; keep security evidence private under [SECURITY.md](../../SECURITY.md).

GitHub documents the [Code Quality thresholds](https://docs.github.com/en/code-security/how-tos/maintain-quality-code/set-pr-thresholds)
and [code-scanning merge protection](https://docs.github.com/en/code-security/concepts/code-scanning/merge-protection).
These are PR finding gates, not a rescan of the entire backlog. Code Quality
AI findings are not eligible for this threshold. Code-scanning protection
has diff-location and merge-queue limitations; verify a different merge
process before adopting it. The current workflow uses advanced setup.
