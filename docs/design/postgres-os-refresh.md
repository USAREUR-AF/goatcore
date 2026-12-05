# PostgreSQL OS package refresh

Status: built.

The PostgreSQL image keeps its pinned base, PostgreSQL 16.15, Spock, contrib and
pgBackRest versions. A separate build layer installs exact same-release fixes for
affected OS packages. The transaction excludes database, extension, backup and
OpenSSL provider packages and disables weak dependencies. A required dependency
that conflicts with those exclusions fails the build. An exact installed-package
query also fails the build if any requested version is missing.

Curl fixes require a newer OpenSSL provider package, so curl and libcurl remain
unchanged in this refresh. Their findings remain deferred with the provider update.

The layer uses the existing package install-time normalization so reproducible
build checks still apply. Package inventories and database/extension binary hashes
must remain unchanged outside the selected OS packages and their required
dependencies. Initialization, replication, seed/revocation, backup/restore and
reproducibility checks precede publication. This change does not upgrade a running
database or advance a deployment pin.

## Packages that age off upstream

Status: built. Measured on one local amd64 build; arm64 not measured.

Both upstream sources drop packages the image pins, so a fresh build of an unchanged
Dockerfile can fail at `dnf install`:

- PGDG publishes pgBackRest under the RHEL minor it was built for and removes older
  builds. pgBackRest 2.58.0 under `rhel9.8` is gone; the image now pins 2.60.1 under
  `rhel9.9`. From 2.60, PGDG links pgBackRest against its own libssh2, so
  `pgdg-libssh2` 1.11.1 is installed from the same directory in the same transaction.
  Both RPMs are fetched first and checked before `dnf` reads them; a failed check
  fails the build. Each file must match its sha256 digest, pinned per architecture
  in the Dockerfile. Each must also pass `rpm --checksig` against PGDG's signing key
  for that architecture. The key is fetched, checked against its own pinned digest,
  and imported into a throwaway rpm database, so the image's keyring does not change.
- Once Rocky Linux ships a newer point release, its live mirror serves only that
  release's packages. The same-release fixes therefore come from Rocky's archive of
  the base's own release (`ROCKY_RELEASE`, 9.8), with signature checks against the
  Rocky key the base already holds. The pinned versions are unchanged.

Before a pgBackRest bump, read the release notes of every version in between for the
commands the roles run. From 2.58.0 to 2.60.1 two changes touch this deployment, and
neither changes its behaviour:

- 2.59.0: only `restore` may run as root unless `allow-root` is set. Every
  `docker exec` of `pgbackrest` runs as the image's `USER postgres`, or with
  `-u postgres`.
- 2.60.0: `restore` errors, and `expire` refuses, on an invalid page checksum. These
  clusters are created without data checksums (`data_checksums` is `off`), so no
  page checksum is read.

The `pgbackrest-runner` sidecar, which carried its own image and version (2.53.1), is
removed by the pgbackrest role (`tasks/retire-runner.yml`, #1103). Nothing ran it: the role's scheduled backups and every task `docker exec` into the PostgreSQL
container, whose 2.60.1 binary runs as `postgres`. Measured locally against one
repository with the role's settings (cipher, zst, asynchronous archive):

- 2.53.1 reads a repository 2.60.1 wrote (`info`, `verify`). In the compose layout,
  with no database socket, its `check` and `backup` cannot reach the database.
- With the socket shared and run as root, which is what `docker exec` into that image
  does, 2.53.1's `check`, `backup` and `expire` succeed. The files they write are owned
  by root, so afterwards 2.60.1 as `postgres` can no longer open `backup.info`, and
  backups and restore fail. This follows from running as root, not from the version:
  2.58.0 is the same.
- Run as the repository owner, 2.53.1 in that image crashes in `backup` and `expire`.
  It does the same on a repository only 2.53.1 wrote, so the crash is not caused by
  2.60.1's files.

So the sidecar must not be used to write to the repository.

A rebuilt image has a new digest. Deployment pins move to it in a separate change.

## The RPM mirror

Status: built. The mirror image is not built: the four pgEdge files are not yet
fetched (below), so `build/rpms.lock` is incomplete and `RPM_MIRROR` is `scratch`.

Every package the image's RUN steps install comes from one of four outside sources:
the pgEdge repository the base enables (`dnf.pgedge.com`), PGDG, Rocky's archive of
9.8 and Rocky's live 9.9 mirror. When any of them does not answer, the build fails:
every `dnf` call reads every enabled repository, so a pgEdge outage alone stops the
pgBackRest step as well as the contrib step. The mirror keeps a copy of each file in
GHCR, next to the image, so a build installs the same files when an upstream is down.

The pgBackRest step depends on pgEdge too: pgBackRest requires `postgresql-libs`, and
`pgedge-libpq5` provides it ahead of Rocky's `libpq` because the pgEdge repository
has priority 1. So the mirror covers that step's `pgedge-libpq5` as well.

| Part | What it is |
|---|---|
| `ops/postgres/spock/build/rpms.lock` | one row per file and architecture: Dockerfile step, file, sha256, RPM header SHA-256, payload digest, upstream URL |
| `ghcr.io/usareur-af/postgres-spock:rpm-mirror-<first 12 of the lock's sha256>` | the mirror: a `FROM scratch` image, one variant per architecture holding that architecture's files and the noarch ones |
| `ARG RPM_MIRROR` in the Dockerfile | the mirror by digest, mounted read-only into each package step at `/mirror` |
| `build/mirror-install.sh` | the fallback a step runs when its upstream install does not finish |
| `rpm-mirror.py` | `inventory`, `locate`, `fetch`, `image`, `pin` and `check`: makes and checks the lock and the mirror |
| `rpm-mirror` job in `postgres-spock.yml` | publishes the mirror for the lock on a push to main |

The lock holds 156 rows, 78 packages for each architecture:

| Step | Packages | Source |
|---|---|---|
| `pgbackrest` | `pgbackrest` 2.60.1, `pgdg-libssh2` 1.11.1 | PGDG |
| `pgbackrest` | `pgedge-libpq5` 19.0-1.el9, which provides the `postgresql-libs` pgBackRest requires | pgEdge |
| `contrib` | `pgedge-postgresql16-contrib` 16.15-1.el9 | pgEdge |
| `contrib` | 61 dependencies: Perl and its modules, `libxslt`, `ncurses`, `groff-base` | Rocky 9.8 archive, Rocky 9.9 |
| `os-fixes` | the 13 same-release fixes the Dockerfile names | Rocky 9.8 archive |

`rpm-mirror.py inventory` takes the list from the published image itself: the
packages in its rpm database that the base image does not have at the same build,
with each package's header SHA-256 and payload digest. `fetch` downloads each file
from its URL and checks it three ways before the lock records it: its sha256, and
its header SHA-256 and payload digest against the published image's rpm database.
So a mirrored file is the exact package the published image has installed. The
PGDG files' sha256 values in the lock are the ones the Dockerfile already pins.

### How a build uses it

Each package step installs from its upstream first, as before. When that install
does not finish, the step runs `mirror-install.sh <step>`. It checks every one of
the step's files for the build's architecture against its sha256 in the lock, then
installs them with every repository disabled (`dnf --disablerepo='*'`), so no
outside source is read. A lock row with no sha256, a missing file or a file that
does not match fails the build and names the file. `pgbackrest` and `contrib`
install; `os-fixes` upgrades, and the step's `rpm -q` of the exact versions still
runs after either path.

Measured on one amd64 build host, with the RUN steps given no network
(`docker buildx build --network=none`) and the mirror as a local build context:

- the `pgbackrest` step (with Rocky's `libpq` in place of `pgedge-libpq5`, whose
  file is not yet fetched) and the `os-fixes` step install from the mirror, and
  `rpm -q` finds every pinned version;
- one changed mirror file fails the `os-fixes` step, naming the file.

The `contrib` step from the mirror is not measured: its pgEdge files are not
fetched. arm64 is not measured.

`rpm-mirror.py image` built the mirror image twice from the same files with the
same digest, so a lock gives one digest.

### Keeping it current

A change that moves a pinned version (a pgBackRest, contrib or Rocky bump) changes
the lock in the same change: `rpm-mirror.py inventory` on the image that change
builds, then `locate`, `fetch --write` and `pin`. `rpm-mirror.py check`, run on every
pull request, fails when the lock has a row with no sha256 or URL, or no row for a
version the Dockerfile pins, for either architecture.

On a push to main, the `rpm-mirror` job looks for the mirror image for the current
lock. If it is published, nothing is fetched. If it is not (the lock changed), the
job fetches every file from upstream, checks each against the lock, and pushes the
image. The job then fails unless `ARG RPM_MIRROR` is that image's digest; its error
gives the `rpm-mirror.py pin` command. When the upstream is down while the lock
changes, the job fails, and the previous mirror stays in place.

### Not yet fetched

The four pgEdge files, `pgedge-libpq5-19.0-1.el9` and
`pgedge-postgresql16-contrib-16.15-1.el9` for `x86_64` and `aarch64`, are not in
any build or package cache on the build hosts: every package step deletes its
`dnf` cache in the same layer. Their lock rows carry the header SHA-256 and payload
digest from the published image, so the files can be checked once
`dnf.pgedge.com` answers. Then: `rpm-mirror.py locate`, `rpm-mirror.py fetch <dir>
--write`, `rpm-mirror.py image <dir> <ref>` and `rpm-mirror.py pin`.
