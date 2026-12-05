#!/usr/bin/env bash
# test.sh: build/mirror-install.sh installs one step's files for the build's
# architecture from the mirror, each checked against build/rpms.lock first,
# with every repository disabled; a lock row with no sha256, or a mirror file
# that does not match, fails naming it and runs no dnf. A stand-in dnf first
# on PATH; no network, no daemon.
set -euo pipefail
SRC="$(cd "$(dirname "$0")/../.." && pwd)/build/mirror-install.sh"
T="$(mktemp -d "${TMPDIR:-/tmp}/rpm-mirror-test.XXXXXX")"
trap 'rm -rf "$T"' EXIT
fails=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1" >&2; fails=$((fails + 1)); fi; }
sum() { sha256sum "$1" | cut -d' ' -f1; }

mkdir -p "$T/bin" "$T/mirror"
cat > "$T/bin/dnf" <<'STAND_IN'
#!/bin/sh
echo "$*" > "$DNF_LOG"
STAND_IN
chmod +x "$T/bin/dnf"
for f in a-1.x86_64.rpm b-1.noarch.rpm c-1.aarch64.rpm d-1.x86_64.rpm; do echo "$f" > "$T/mirror/$f"; done
tab="$(printf '\t')"
row() { echo "$1$tab$2$tab$3$tab$4${tab}h${tab}p${tab}https://example.org/$3"; }
{
  echo "# comment"
  row pgbackrest x86_64 a-1.x86_64.rpm "$(sum "$T/mirror/a-1.x86_64.rpm")"
  row pgbackrest x86_64 b-1.noarch.rpm "$(sum "$T/mirror/b-1.noarch.rpm")"
  row pgbackrest aarch64 c-1.aarch64.rpm "$(sum "$T/mirror/c-1.aarch64.rpm")"
  row contrib x86_64 d-1.x86_64.rpm "$(sum "$T/mirror/d-1.x86_64.rpm")"
  row os-fixes x86_64 a-1.x86_64.rpm ""
} > "$T/lock"
export PATH="$T/bin:$PATH" DNF_LOG="$T/dnf.log" RPM_LOCK="$T/lock" RPM_MIRROR_DIR="$T/mirror"

: > "$T/dnf.log"
check "amd64: the step's x86_64 and noarch files, every repository disabled, the caller's options kept" \
  "TARGETARCH=amd64 sh '$SRC' pgbackrest install --setopt=x=1 2>/dev/null && [ \"\$(cat '$T/dnf.log')\" = \"install -y --disablerepo=* --setopt=x=1 $T/mirror/a-1.x86_64.rpm $T/mirror/b-1.noarch.rpm\" ]"
: > "$T/dnf.log"
check "arm64: the step's aarch64 files only" \
  "TARGETARCH=arm64 sh '$SRC' pgbackrest install 2>/dev/null && [ \"\$(cat '$T/dnf.log')\" = \"install -y --disablerepo=* $T/mirror/c-1.aarch64.rpm\" ]"
: > "$T/dnf.log"
check "upgrade passes the verb through, and takes only that step's rows" \
  "TARGETARCH=amd64 sh '$SRC' contrib upgrade 2>/dev/null && [ \"\$(cat '$T/dnf.log')\" = \"upgrade -y --disablerepo=* $T/mirror/d-1.x86_64.rpm\" ]"
: > "$T/dnf.log"
check "a row with no sha256 fails naming the file, and runs no dnf" \
  "! TARGETARCH=amd64 sh '$SRC' os-fixes upgrade 2>'$T/err' && grep -q 'no sha256 for: a-1.x86_64.rpm' '$T/err' && [ ! -s '$T/dnf.log' ]"
check "a step with no rows for the architecture fails" \
  "! TARGETARCH=arm64 sh '$SRC' contrib install 2>'$T/err' && grep -q 'no contrib rows for aarch64' '$T/err' && [ ! -s '$T/dnf.log' ]"
echo changed >> "$T/mirror/b-1.noarch.rpm"
check "a mirror file that does not match the lock fails, and runs no dnf" \
  "! TARGETARCH=amd64 sh '$SRC' pgbackrest install 2>'$T/err' && grep -q 'do not match build/rpms.lock' '$T/err' && [ ! -s '$T/dnf.log' ]"
rm "$T/mirror/a-1.x86_64.rpm"
check "a file missing from the mirror fails, and runs no dnf" \
  "! TARGETARCH=amd64 sh '$SRC' pgbackrest install 2>/dev/null && [ ! -s '$T/dnf.log' ]"

if [ "$fails" -gt 0 ]; then echo "$fails failed" >&2; exit 1; fi
echo "all passed"
