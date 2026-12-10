# ADR 1324 — Supply-chain compromise is met in layers, goat's own accounts and CI first, and base images are bought with an exit

| Field | Value |
|---|---|
| Status | Accepted (2026-12-10) — designed; each control is built in its own pull request, and [`upstream-supply-chain-defense.md`](../design/upstream-supply-chain-defense.md) carries the status of each |
| Date | 2026-12-10 |
| Deciders | maintainer |
| Repo scope | goat core (`.github/`, `ops/upstream/`, `ops/base-images/`, `ops/ci/`, Ansible role defaults, goatbuilder `deploy`); the GitHub settings of the organisation and its repositories; each deployment's private overlay (bought images, the held registry copy) |
| Amends | ADR 1262 (adds a minimum age and a tag-reachability check to `upstream.py`), ADR 1220 (a bought base image is held in the deployment's own registry and has a second source proven in CI), ADR 1246 (decides the review question that ADR leaves to the owners, for the paths of decision 2 only), ADR 1318 (decision 12: the image check requires the signer `_image-build.yml` at `main` or a release tag, and is built first), ADR 1303 (decision 1 keeps the NetBird fork synced with goat's departures; decision 11 moves the client's departures to an in-tree patch queue applied to a pinned upstream tag) |
| Supersedes | — |
| Superseded by | — |
| Related | [ADR 0701](0701-iron-bank-not-trust-anchor.md) (Iron Bank is not a trust anchor) · [ADR 0703](0703-pinned-digests-and-pin-regression-ci.md) (digest pins, shrink-only) · [ADR 0706](0706-custom-netbird-image-build-ci.md) (NetBird built from pinned source) · [ADR 1120](1120-release-graduation-ladder.md) (release ladder) · [ADR 1316](1316-every-release-artifact-is-rebuilt-in-a-clean-environment-and-must-match-before-it-is-signed.md) (reproducible builds) · [ADR 1318](1318-every-binary-and-image-carries-a-signed-sbom-and-provenance-checked-before-use.md) (signed SBOM and provenance, checked before use) · [`../design/upstream-supply-chain-defense.md`](../design/upstream-supply-chain-defense.md) |

## TL;DR (for a layperson)

goat runs software written by other projects, and it publishes its own software from GitHub. Either can be
turned against a goatnet: an upstream project can ship a poisoned release, and a stolen password of anyone
who can push to goat's repositories can make goat's own build system publish a poisoned image under goat's
name. goat defends in layers. First it locks down its own accounts and build system, because that is where
the attacks of late 2026 landed. Then it waits a week before adopting a new upstream release, builds with
locked dependency lists, checks the signature of every image before it runs, holds its own copy of every
image it deploys, limits what a running service can reach on the network, and keeps a written, rehearsed
plan for the day an upstream is reported compromised. Ordinary contributions are reviewed and merged
exactly as before; the extra steps apply only to secrets, releases, deploys and the short list of files
that can reach them.

## Context

goat consumes upstream software at every layer: base images, PostgreSQL with the pgEdge Spock extension,
Ory, NetBird, Zenoh, SPIRE, Traefik, Rust crates, Go modules, Python packages and GitHub Actions. Most
high-impact compromises of 2024 to 2026 came through a hijacked maintainer or CI credential that published
a malicious release, and most were found within hours: the Trivy binary and `trivy-action` tags in March
2026 [1], the `arrayref` crates in August 2026 [2], `keyv` in August 2026 [3]. A minimum release age and
pinning by digest or commit keep a consumer out of that class. Slow attacks are different: the `xz-utils`
backdoor sat in release tarballs for about five weeks and was absent from git [4]; only building from the
source commit and reviewing what changed catch it.

From October 2026 the dominant technique moved to the consumer's own build system. Stolen credentials of
accounts with write access were used to push a workflow to a branch; the workflow read every secret the
repository's CI could reach, exchanged OIDC tokens for cloud sessions, planted trust-policy changes that
survive rotation, then reverted itself and deleted its logs [5, 6, 7]. HashiCorp found such workflows
pushed by two bot accounts to twelve repositories in December 2026 and paused releases [8]. In these
attacks a branch protection rule that matches a status check by name, not by the app that posts it, can
be satisfied by a forged status [6]. Valid provenance does not prove clean source: `keyv` and 84 TanStack
versions shipped malware with valid provenance, because the legitimate release workflow built
attacker-controlled source or a poisoned cache [3, 9]. AI coding agents add routes of their own: text an
agent reads steering it into a release [10, 11], committed agent configuration that runs a command when a
repository is opened [3], and agent API keys collected from runners [6].

goat already pins images by digest behind a shrink-only check (ADR 0703), pins every action by commit and
starts workflows read-only (ADR 1246), runs a 7-day Dependabot cooldown, builds the NetBird management
server from a pinned upstream commit plus patches (ADR 0706), and names base images by role so an overlay
can swap any of them (ADR 1220). Those controls address a bad upstream release. This decision adds the
controls for a stolen goat credential, for a compromised vendor, and for the case where something gets
through.

Buying hardened images from a specialist is the right way to obtain base images: a vendor rebuilds and
patches faster than goat can. It does not cover what carries goat's risk, because nobody sells NetBird
with goat's patches, pgEdge Spock or goat's Rust workspace; Chainguard Libraries covers Java, Python,
JavaScript, .NET and Go, not Rust [12, 13]. A vendor rebuild of a compromised upstream release rebuilds
the compromise. A vendor is also a target, and one vendor is one build pipeline and one signing identity
behind every customer [8]. Chainguard's self-serve plans forbid mirroring images into a repository
manager and exclude FIPS images [12, 13].

## Decision

The controls are layered. Each layer assumes the one before it can fail. The order below is the build
order, ranked by protection per unit of effort; the design document tracks each item's status.

### Layer 1: goat's own accounts and CI

1. **Every CI secret and every publish permission sits behind a GitHub environment** restricted to `main`
   and release tags. That covers the leak-gate name list, the contributor-roster token, model API keys,
   image push (`packages: write`) and attestation (`id-token: write`). `_image-build.yml` pushes images
   only from `main` and release tags. A workflow pushed to any other branch runs with no secret and cannot
   publish.
2. **A person reviews only a change that can reach a secret, publishing or signing.** Through
   CODEOWNERS and the ruleset's "require review from code owners", one approving review from a code owner
   who is not the author is required on: `CODEOWNERS`; `.github/dependabot.yml`; the upstream intake tool
   (`ops/upstream/` and the workflow that checks it); the pin files that hold third-party image digests;
   the signing and deploy-verification code; and every workflow that runs a job in an environment, reads
   a secret, asks for a write scope that publishes or signs, runs on `pull_request_target` or
   `workflow_run`, creates a release, attests or signs; and the local actions and scripts that a job of
   such a workflow runs while it holds a secret or a write scope. CODEOWNERS names each such workflow
   and script, and a CI check fails when one is not named. Every other change under
   `.github/`, and agent configuration, is reviewed by the automated reviewer and the workflow scanners
   (zizmor, actionlint), not by a person. Every required status check is pinned to the GitHub Actions
   app, so a token that can post statuses cannot forge one.
3. **Credentials are few, scoped and short-lived.** Each account holds the least role its work needs;
   tokens are fine-grained with an expiry; agent tokens cannot write `.github/workflows/` and cannot
   administer. The organisation requires actions pinned by full commit SHA and allows a listed set of
   actions.
4. **Workflow lock files** (`.github/workflows/actions.lock`, GitHub's lock-file policy) record direct and
   transitive actions, adopted one workflow group at a time. A lock file requires a locked commit to
   exist on a branch of the source repository, which closes the fork-commit bypass of SHA pinning [15].
   GitHub made workflow lock files generally available on 28 October 2026 [14].
5. **Agents follow the same rules as people, and three more.** No agent reads untrusted text (public
   issues, pull request bodies, upstream release notes) in a session that holds a write token or a
   secret. Agents run in sandboxes with an egress allowlist and no long-lived cloud credentials. A new
   dependency name in a pull request carries a line written by a person.

### Layer 2: what enters

6. **A new upstream release waits seven days.** `ops/upstream/upstream.py` refuses a candidate whose
   upstream publish date is under seven days old, and refuses a `source_ref` that is not identical to or
   reachable from an upstream tag. The Dependabot cooldown already covers the six package ecosystems.
7. **The fast path for an urgent security fix is a backport.** For a component goat builds from source,
   the upstream fix commit is applied as a patch to the version already soaked, and climbs the ladder
   through the existing hotfix record. Adopting a whole new release inside the seven days is the
   exception: it takes a named advisory, the bump report of item 9, and the review of item 2, and the
   override is recorded in the manifest with the advisory id. A Dependabot security update, which skips
   the cooldown by design, takes the same review.
8. **Builds are locked.** Every `cargo` build, test and lint passes `--locked`; Go builds run with
   `GOFLAGS=-mod=readonly` and `go mod verify`; npm installs run with install scripts off. Fetching
   dependencies is its own step, and release builds run with the network off after it where the builder
   allows.
9. **A bump of a load-bearing upstream carries a report a person signs.** `upstream.py bump` emits the
   upstream commit range, new `go.mod`, `go.sum` and `Cargo.lock` entries, and changed build scripts and
   workflows. NetBird and Ory get the candidate suites ADR 1262 describes.
10. **Every deployed image is pinned by digest.** The role defaults that still float on a tag are pinned,
    and the floating-pin allow list keeps shrinking (ADR 0703).
11. **The NetBird client is built like the server:** a pinned upstream tag plus a patch queue in the
    tree, applied at build time, in place of a long-lived fork branch. Fork branches that no build uses
    are archived. goat keeps offering its three management-server patches upstream, so the patch queue
    shrinks as upstream takes them.

### Layer 3: what runs

12. **A deploy verifies goat's own images.** goatbuilder refuses an image whose provenance attestation was
    not signed by `_image-build.yml` running at `refs/heads/main` or a release tag of goatcore. This is
    the first part of the check ADR 1318 decides, built first because it turns an image published from an
    attacker's branch into a refused deploy. The rest of ADR 1318's check follows under that ADR: the SBOM
    attestation, and the images built by their own workflows, each verified against its own workflow at
    `main` or a release tag.
13. **A deployment deploys only from its own registry.** After verification, each pinned third-party
    digest and each bought image is copied into the registry the deployment controls, keeping the two
    previous digests of every component. Rollback then needs no upstream registry, and a registry outage,
    an upstream deletion or a vendor freeze does not stop a deploy.
14. **Base images are bought with an exit.** A deployment that buys hardened images buys them under terms
    that allow a mirror and include FIPS variants. `ops/base-images/base-images.py` verifies the signer
    identity of every role digest with `cosign verify`. A second source is kept building: one scheduled
    CI job builds every image on an alternative role set (Docker Hardened Images Community, Apache 2.0
    [16]) and runs the candidate suites. Docker Hub build bases outside the role scheme move into roles.

### Layer 4: containment and detection

15. **Egress is denied by default.** Image-build and release jobs run with an egress allowlist.
    Management-plane containers get default-deny outbound with a per-service allowlist, and a blocked
    attempt raises an alert. On the dev rung a new version's outbound connections are logged and compared
    during its soak.
16. **SBOMs are an inventory.** SBOMs are stored by digest, and "which hosts run package X at version Y"
    is answered from the fleet pins and the deploy ledger.
17. **Known-vulnerability signals are kept, and ranked last.** Trivy blocks on a critical finding that has
    a fix in a deployed digest; Scorecard and maintainer-change alerts are notices. No advisory exists in
    the first hours of a malicious release, and Scorecard does not see a stolen token.

### Layer 5: response

18. **A runbook for an upstream reported compromised**, `docs/operations/upstream-compromise-runbook.md`,
    drilled once on the dev rung, in seven steps:
    1. **Freeze.** Pause Dependabot and `upstream.py` bumps, hold the release ladder, and stop automated
       upgrades of the affected software.
    2. **Scope.** From the fleet pins, the deploy ledger and the SBOMs, list every host and CI run that
       used the affected digest, version or action, with dates.
    3. **Contain before rotating.** Isolate affected hosts and runners first. Recent payloads watched for
       token revocation, and planted cloud trust-policy changes and federated credentials that survive
       rotation [3, 6]; check for that persistence before rotating and again after.
    4. **Rotate, in order:** cloud roles and trust policies, then GitHub tokens and SSH keys, then registry
       tokens, then service secrets. Every secret a compromised runner could read counts as taken.
    5. **Pin back** to the previous digest from the deployment's own registry (item 13). NetBird's schema
       migrations are forward-only, so its rollback is a database restore; every NetBird promotion
       verifies the pre-upgrade backup.
    6. **Hunt** with the indicators published for the campaign: branch names, pull request titles,
       unexpected `.claude/settings.json` or `.vscode/tasks.json`, unexpected federated credentials [3, 6].
    7. **Decide and record:** the runbook names who declares the incident, who may override the freeze,
       and where the incident record is kept.
19. **Independently rebuilt artifacts** (ADR 1316) are the answer to a compromised build platform. They are
    built for `goat` and `goatbuilder` on Linux and extend artifact by artifact under that ADR.

### Rules that apply across the layers

- **Developer impact.** An ordinary pull request (code, tests, docs, and workflows that reach no secret and publish or sign nothing) is
  reviewed and merged exactly as before. Gates are added only where a secret, a release, a deploy, or a path
  listed in decision 2 is involved. A gated change needs one approval, and every gate has at least two people
  able to give it, so no one person's absence stops a merge or a release. The design document records
  the measured approval load of the decision 2 list.
- **The functional-equivalence gate for public and private sibling artifacts.** When the public tree and
  a deployment's overlay build the same image from different bases (ADR 1220), the two builds share one
  Dockerfile and one source commit, and only the base layer differs. The functional-equivalence gate is
  defined as two checks in CI on that difference: a diff of the package names and versions in the two
  builds' SBOMs, and the component's candidate suite run on the overlay build. It does not claim identical
  behaviour beyond what those two checks show.
- **Provenance means origin, not cleanliness.** A verified attestation of a third-party artifact proves
  where it was built. It stops a registry or tag swap and nothing else, and goat documents it that way.

## Alternatives considered

- **Buy everything from one vendor and stop there.** Rejected: no vendor covers NetBird with goat's
  patches, Spock or the Rust workspace; a rebuild of a compromised release is compromised; one vendor is
  one pipeline to reach. Buying base images is kept, with a held copy and a second source.
- **A longer waiting period (14 days or more) in place of a backport path.** Rejected: it would not have
  stopped `xz-utils` [4], and it delays urgent fixes. Seven days covers the fast class; the bump report
  and building from the commit cover the slow one.
- **An approving review on every pull request.** Rejected: it slows ordinary work for no gain against the
  threat, which needs a secret, a publish permission or a signing identity to do harm. Review is required
  where those are.
- **Scanning every upstream committer.** Rejected as expensive and low-yield; the effort goes into goat's
  own accounts and into reading the diff of the few load-bearing upstreams.
- **Relying on vulnerability scanning and Scorecard.** Rejected as the primary control: both see a
  malicious release only after it is reported.

## Consequences

**Positive.** A stolen write credential no longer reaches goat's secrets or its publish identity. A
poisoned upstream release has a week to be found before goat adopts it, and a poisoned image cannot be
deployed under goat's name. A vendor can be replaced or lost without stopping a deploy. When something gets
through, its outbound connections are blocked and logged, and the response is written down.

**Negative.** Releases and deploys gain a step: an environment approval, a signature check. A change that
can reach a secret, publishing or signing needs one approval from someone other than its author; over the
30 days to 10 December 2026 that would have been about six approvals a day (191 merges). A security fix that cannot be backported waits for the bump report
and review. Each deployment runs a registry and keeps its copies current. The second-source build costs
scheduled CI time. Egress allowlists must be maintained as services change.

## Assessor view (SCA-R)

The decision maps to SR-3 (supply chain controls and processes), SR-4 (provenance), SR-11 (component
authenticity), SA-10 (developer configuration management), CM-14 (signed components), AC-6 (least
privilege, applied to CI tokens and agent credentials), SC-7 (boundary protection, as egress control) and
IR-4 with IR-8 (incident handling and the runbook). It is consistent with NIST SP 800-218 practices PO.3,
PS.1 to PS.3 and PW.4, and with the consumer practices of OpenSSF S2C2F (ingest through a location the
organisation controls, inventory, enforce). Residual risk: a slow, patient upstream compromise that
survives the waiting period and the bump report; the compensating controls are egress denial, the soak on
the dev rung, and the runbook.

## Trigger conditions for revisit

- A vendor offers hardened builds of NetBird, Spock or Rust crates under terms that allow a mirror.
- GitHub ships per-path workflow permissions or environment protection for `id-token` that replaces an
  environment per job.
- cargo stabilises a minimum publish age for dependencies, which moves the waiting period into the toolchain.
- An incident shows a malicious release surviving more than seven days in the wild in an ecosystem goat
  consumes.

## Sources

1. Aqua Security, "Trivy supply chain attack: what you need to know", 22 Mar 2026. https://www.aquasec.com/blog/trivy-supply-chain-attack-what-you-need-to-know/
2. JFrog Security Research, "Compromised Rust crates on crates.io silently execute malware at build time", 20 Aug 2026. https://research.jfrog.com/post/arrayref-proc-macro1-crates-io/
3. Snyk, "Inside the keyv npm Supply Chain Compromise", Aug 2026. https://snyk.io/blog/inside-keyv-npm-compromise-preinstall-malware-trusted-provenance-ide-hooks/
4. "XZ Utils backdoor", Wikipedia. https://en.wikipedia.org/wiki/XZ_Utils_backdoor
5. The Hacker News, "4,837 hijacked GitHub accounts ran CI…", 12 Nov 2026. https://thehackernews.com/2026/11/4837-hijacked-github-accounts-ran-ci.html
6. Aikido Security, "Compromised GitHub accounts push CI secret stealer to tens of thousands of repositories", 12 Nov 2026, updated 24 Nov 2026. https://www.aikido.dev/blog/compromised-github-accounts-push-ci-secret-stealer-to-tens-of-thousands-of-repositories
7. GitGuardian, "GhostAction: GitHub Actions supply chain attack returns", Oct 2026. https://blog.gitguardian.com/ghostaction-github-actions-supply-chain-attack-returns/
8. HashiCorp, security bulletin HCSEC-2026-64, 7 Dec 2026, updated 9 Dec 2026. https://discuss.hashicorp.com/t/hcsec-2026-64-security-update-regarding-hashicorp-ci-systems-updated-december-9-2026/78844 ; Aikido Security, "HashiCorp suspends HCP Terraform after finding unauthorized access", 9 Dec 2026. https://www.aikido.dev/blog/hcp-terraform-unauthorized-access
9. Wiz, "Mini Shai-Hulud Strikes Again: TanStack + more npm Packages Compromised", May 2026. https://www.wiz.io/blog/mini-shai-hulud-strikes-again-tanstack-more-npm-packages-compromised
10. Cline, "Post-mortem: unauthorized cline CLI npm publish", Feb 2026. https://cline.bot/blog/post-mortem-unauthorized-cline-cli-npm
11. SecurityWeek, "Claude Code, Gemini CLI, GitHub Copilot Agents Vulnerable to Prompt Injection via Comments", Apr 2026. https://www.securityweek.com/claude-code-gemini-cli-github-copilot-agents-vulnerable-to-prompt-injection-via-comments/
12. Chainguard, "Chainguard is now self-serve and free to start", 17 Nov 2026. https://www.chainguard.dev/unchained/chainguard-is-now-self-serve-and-free-to-start
13. Chainguard Docs, "Chainguard plans". https://www.chainguard.dev/docs/get-started/self-serve/plans
14. GitHub Changelog, "GitHub Actions workflow lockfiles are generally available", 28 Oct 2026. https://github.blog/changelog/2026-10-28-github-actions-workflow-lockfiles-are-generally-available
15. The Hacker News, "Hackers found a way around GitHub SHA pinning", 24 Nov 2026. https://thehackernews.com/2026/11/hackers-found-way-around-github-sha.html
16. Docker, "A Safer Container Ecosystem with Docker: Free Docker Hardened Images", 17 Dec 2025. https://www.docker.com/blog/docker-hardened-images-for-every-developer/
