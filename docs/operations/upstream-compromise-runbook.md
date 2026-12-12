# Runbook: an upstream goat uses is reported compromised

Use this when a project, image, package, action or vendor that goat builds from or runs is reported to
have shipped malicious code, or when a goat account or CI credential may have been used by someone else.
It covers the first hours: stop new intake, find what ran where, contain, rotate, pin back, hunt, and
record.

**Decision:** [ADR 1324](../adr/1324-supply-chain-compromise-is-met-in-layers-and-base-images-are-bought-with-an-exit.md)
decision 18. **Design:** [`upstream-supply-chain-defense.md`](../design/upstream-supply-chain-defense.md).
**Status:** built; the drill on the dev rung is designed, not built.

The examples use the example goatnet `zagros`. Commands run from a goatcore checkout at `main`, with
`export GH_TOKEN=$(gh auth token)` for an account in `goat-owners`.

## Roles

| Role | Who | What they decide |
|---|---|---|
| Incident lead | the first member of `goat-owners` who reads the report and declares the incident | the scope, the order of steps 3 to 5, when the incident is closed |
| Freeze override | a second member of `goat-owners`, not the incident lead | any change that adopts, deploys or promotes software while the freeze holds |
| Record keeper | the incident lead, unless they hand it on in the record | the incident record |

The incident record is one issue in the deployment's private overlay repository, labelled `incident`,
opened at step 1. Every action below gets a line there with its time (UTC), who ran it and its output or
a link to it. Nothing about the incident goes into a public repository until the record says it may.

## 1. Freeze (minutes)

Stop anything that could take in more of the affected software or move what runs.

1. Open the incident record. Write the report's source, the affected name and versions, and the time.
2. Tell the other sessions and people working the tree that the freeze is on (the team channel, and the
   session bus for agents).
3. Upstream intake: no `ops/upstream/upstream.py bump` runs. Close open pull requests that bump the
   affected dependency:
   ```bash
   gh pr list -R USAREUR-AF/goatcore --state open --search "<name> in:title" --json number,title,author
   ```
4. Dependabot: close its open pull requests for the affected package, and stop new ones with a pull
   request that adds the package to the `ignore` list of its ecosystem in `.github/dependabot.yml`.
5. The release ladder: no `ops/release/graduate.py graduate`, `graduate-set` or `hotfix` and no
   `goatbuilder deploy` of the affected component. Graduation is never automated (ADR 1177), so the
   freeze is a written instruction in the record and the team channel. Read what is in flight:
   ```bash
   python3 ops/release/graduate.py review
   ```
6. A vendor's own automatic updates of its software (a bought image catalogue, a managed service): turn
   them off in the vendor's console, and record that you did.

## 2. Scope

List every place the affected thing ran, with dates.

| Question | Where the answer is | Command |
|---|---|---|
| Which goat images contain the package or version? | the SBOM attestations of each image digest, one per platform (ADR 1318) | `gh attestation download oci://ghcr.io/usareur-af/<image>@sha256:<digest> -R USAREUR-AF/goatcore --predicate-type https://spdx.dev/Document/v2.3` writes a JSON-lines file of Sigstore bundles; each bundle's `dsseEnvelope.payload` is base64, and decoded it is the in-toto statement whose `predicate` is the SPDX document to search. Check the SBOM of every platform the hosts run |
| Which digest does each rung run? | `ops/pins/fleet-pins.yaml` and the promotion records | `python3 ops/release/graduate.py status` |
| Which hosts run which ref now, and since when? | the on-host deploy ledger (ADR 1060) | `goatbuilder rollback <component> --status`, and `goatbuilder rollback <component> --list` for the history |
| Which third-party digest is pinned where? | role defaults and the pin files | `git grep -n '<image>@sha256' -- ops/` |
| Which CI runs used an affected action or tool? | workflow files and the Actions run list | `git grep -n '<owner>/<action>@' -- .github/`, then `gh run list -R USAREUR-AF/goatcore --workflow <file> --created '>=<YYYY-MM-DD>' --limit 200` |
| Which dependency versions did a build resolve? | the committed lock files at the commit the build ran | `git log --since=<date> -p -- ':(glob)**/Cargo.lock' ':(glob)**/go.sum' ':(glob)**/package-lock.json'` |

Write the list into the record: component, digest or version, rungs, hosts, first and last date it ran,
and every CI run that used it. A host or runner on the list is "affected" for the steps below.

## 3. Contain before rotating

Isolate first, rotate second. Recent payloads watched for token revocation and acted when they saw it,
and recent campaigns planted cloud trust-policy changes and federated credentials so their access
survived rotation. Look for that persistence before rotating, and again after.

1. **Hosts.** Take each affected host off the mesh from the NetBird management dashboard, not from the
   host, whose own tools may be compromised. First record the peer's ID, mesh address, groups and
   last-seen time in the incident record, then delete the peer; the host is rebuilt and enrolled again
   before it returns. Keep it powered and its disks intact for the hunt.
2. **CI runners.** GitHub-hosted runners do not persist. If any self-hosted runner pool ran an affected
   job, take it offline and keep its disk.
3. **Look for persistence, and write down what you find:**
   - cloud roles whose trust policy names an identity provider or account goat does not use:
     `aws iam get-role --role-name <role> --query Role.AssumeRolePolicyDocument` for each role an affected
     run could assume;
   - OIDC identity providers and federated credentials created since the first affected date:
     `aws iam list-open-id-connect-providers`; on Azure, the federated credentials of each app
     registration;
   - GitHub: deploy keys, webhooks, environments and secrets changed since that date, and new branches:
     `gh api repos/USAREUR-AF/goatcore/keys`, `gh api repos/USAREUR-AF/goatcore/hooks`,
     `gh api repos/USAREUR-AF/goatcore/actions/secrets --jq '.secrets[] | [.name,.updated_at]'`,
     `gh api repos/USAREUR-AF/goatcore/branches --paginate --jq '.[].name'`.

## 4. Rotate, in this order

Every secret that a compromised host or runner could read counts as taken, whether or not you see it
used.

1. Cloud roles and trust policies: remove what step 3 found, then rotate the keys and sessions of each
   role an affected run could assume.
2. GitHub: personal and fine-grained tokens of every account whose credentials could have been on an
   affected machine, SSH keys, deploy keys, and GitHub App private keys.
3. Registry tokens: GHCR package tokens and any vendor registry credentials.
4. Service secrets: the secrets of every service on an affected host, through the deployment's secret
   store, as its own rotation procedure says.

Run step 3's persistence checks again after rotating, and record both results.

## 5. Pin back

Run the last digest from before the affected one. Deploying only from the deployment's own registry is
designed, not built (ADR 1324 decision 13): today `goatbuilder rollback` pulls the earlier digest from the
registry the pin names, so confirm first that the registry still serves it (`crane digest <image>@<digest>`).

- An image or release component: `goatbuilder rollback <component> 1 --site zagros --dry-run`, read the
  plan, then run it without `--dry-run`. Then move the pin back in a pull request, so the next deploy does
  not reinstall the affected digest.
- A dependency inside a goat image: revert the lock-file or manifest change, rebuild from `main`, and
  deploy the new digest through the ladder, using `graduate.py hotfix` with the incident record as its
  reason.
- **NetBird management.** Its schema migrations are forward-only, so a rollback across a release is a
  database restore from the backup taken before the upgrade, followed by the earlier image. A check that
  every NetBird promotion verifies that backup before it moves is designed, not built: until it is, restore
  the backup to a scratch database by hand and check it opens before relying on it. If no usable backup
  exists, stop and record it.

## 6. Hunt

Search for the indicators published for the campaign, and for these, which recent campaigns used:

- branches or pull requests you did not open, especially ones that add or edit a workflow, and runs on
  them: `gh run list -R USAREUR-AF/goatcore --branch <branch>`;
- pull request titles that read as routine housekeeping from an unexpected author;
- a committed `.claude/settings.json`, `.vscode/tasks.json` or other editor or agent configuration that
  runs a command when the repository is opened:
  `git log --since=<date> --name-only -- ':(glob)**/.claude/settings*.json' ':(glob)**/.vscode/tasks.json'`;
- federated credentials or OIDC providers with unfamiliar names (step 3);
- outbound connections from affected hosts to addresses outside each service's allowlist, in the hosts'
  firewall and proxy logs.

## 7. Decide and record

The incident lead closes the incident in the record when every affected host is rebuilt or rolled back,
every secret on the list is rotated, and the second persistence check is clean. The record then holds:

- the scope list from step 2;
- each action and its result;
- what was found in steps 3 and 6;
- the controls that would have caught it earlier, each as a tracked issue.

The freeze lifts when the record says so, signed by the incident lead and the freeze-override holder.
