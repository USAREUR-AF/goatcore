#!/usr/bin/env bash
# upgrade-candidate.sh: gate rows E1 to E4 against a published goatbuilder
# release candidate, as one command (docs/design/goatbuilder-v1-gate.md,
# "Upgrading is tested").
#
#   ops/goatbuilder/upgrade-candidate.sh <version> --out <dir> [--candidate-dir <dir>]
#
# <version> is the candidate's semver, e.g. 1.0.0-rc.1 (its tag is
# goatbuilder/v<version>). Run from the root of a checkout at that tag.
#
#   1. Downloads the candidate's published goatbuilder-<os>-<arch>, SHA256SUMS
#      and SHA256SUMS.cosign-bundle into <dir>/candidate (or reads them from
#      --candidate-dir), and checks the binary against SHA256SUMS.
#   2. Verifies the candidate's signature with the newest pinned 0.x release's
#      own verifier (`goatbuilder update verify-release`), the check an
#      installed 0.x makes before it installs the candidate.
#   3. Fetches the pinned 0.x releases (crates/goatbuilder/tests/upgrade/fetch.sh).
#   4. Runs the upgrade tests (tests/upgrade.rs, upgrade_federation.rs and
#      upgrade_update.rs, rows E1 to E3) and the goat-get deploy's test
#      (goat_get_verifies_release.rs, row E4, which needs ansible-playbook on
#      PATH) with GOATBUILDER_CANDIDATE=<the candidate>,
#      GOATBUILDER_UPGRADE_REQUIRED=1 and GOAT_GET_RELEASE_TEST_REQUIRED=1, so
#      the build under test is the published candidate, not cargo's build, and
#      a missing release or tool fails.
#
# The last line is the verdict:
#   upgrade <version>: PASS; E1 E2 E3 E4; <os>-<arch>; checkout <commit> at goatbuilder/v<version>
# Exit 0 PASS; 3 FAIL (a check or a test failed); 2 NOT A MEASUREMENT (the
# checkout is not the candidate's tag, or a usage error). Every step's output
# is kept in <dir>/upgrade-candidate.log.
#
# The tests read the fixtures and scripts of this checkout, so a run from a
# checkout that is not the candidate's tag tests the candidate's binary
# against other files: it runs, and says NOT A MEASUREMENT. That form is the
# rehearsal, e.g. on a published 0.x release.
#
# Bash 3.2 portable. Needs curl, git, cargo and ansible-playbook.
set -euo pipefail

usage() {
  echo "usage: upgrade-candidate.sh <version> --out <dir> [--candidate-dir <dir>]" >&2
  exit 2
}

version="${1:-}"
[ -n "$version" ] || usage
case "$version" in -*) usage ;; esac
shift
out=""
from=""
while [ $# -gt 0 ]; do
  case "$1" in
    --out) [ $# -ge 2 ] || usage; out="$2"; shift 2 ;;
    --candidate-dir) [ $# -ge 2 ] || usage; from="$2"; shift 2 ;;
    *) usage ;;
  esac
done
[ -n "$out" ] || usage
case "$version" in
  [0-9]*.[0-9]*.[0-9]*) ;;
  *) echo "upgrade-candidate.sh: $version is not a semver version (e.g. 1.0.0-rc.1)" >&2; exit 2 ;;
esac

root="$(git rev-parse --show-toplevel)"
cd "$root"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
log="$out/upgrade-candidate.log"
: > "$log"
os="$(uname -s | tr '[:upper:]' '[:lower:]')"
arch="$(uname -m | sed 's/x86_64/amd64/; s/aarch64/arm64/')"
asset="goatbuilder-$os-$arch"
tag="goatbuilder/v$version"
base="${GOATBUILDER_RELEASES_URL:-https://github.com/usareur-af/goatcore/releases/download}"
signer="${GOATBUILDER_RELEASE_SIGNER:-USAREUR-AF/goatcore}"

say() { echo "$*" | tee -a "$log"; }
fail() { say "upgrade $version: FAIL; $*"; exit 3; }

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
  else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

# The checkout: the candidate's tag, or a rehearsal.
head="$(git rev-parse HEAD)"
at_tag=""
if tagged="$(git rev-parse -q --verify "refs/tags/$tag^{commit}" 2>/dev/null)" && [ "$tagged" = "$head" ]; then
  at_tag=1
fi

# 1. The candidate's published files.
cand="$out/candidate"
mkdir -p "$cand"
for f in "$asset" SHA256SUMS SHA256SUMS.cosign-bundle; do
  if [ -n "$from" ]; then
    [ -f "$from/$f" ] || fail "--candidate-dir holds no $f"
    cp "$from/$f" "$cand/$f"
  else
    curl -fsSL -o "$cand/$f" "$base/$tag/$f" >>"$log" 2>&1 || fail "could not download $tag/$f"
  fi
done
chmod +x "$cand/$asset"
got="$(sha256 "$cand/$asset")"
want="$(awk -v a="$asset" '$2 == a { print $1 }' "$cand/SHA256SUMS")"
[ -n "$want" ] || fail "the candidate's SHA256SUMS lists no $asset"
[ "$got" = "$want" ] || fail "$asset has SHA-256 $got; its SHA256SUMS lists $want"
say "candidate: $tag $asset $got (listed in its SHA256SUMS)"

# 3 before 2: the verifier is the newest pinned release, fetched and checked.
released="$out/released"
crates/goatbuilder/tests/upgrade/fetch.sh "$released" >>"$log" 2>&1 || fail "fetch.sh could not fetch the pinned releases (see $log)"
newest="$(awk '{ split($2, p, "/"); print p[1] }' crates/goatbuilder/tests/upgrade/releases.sha256 \
  | sed 's/^v//' | sort -t. -k1,1n -k2,2n -k3,3n | uniq | awk -F. '$1 == 0' | tail -1)"
[ -n "$newest" ] || fail "releases.sha256 pins no 0.x release"
verifier="$released/v$newest/$asset"

# 2. The signature, as an installed 0.x checks it.
GOAT_NO_FUN=1 "$verifier" update verify-release --signer "$signer" --version "$version" "$cand" >>"$log" 2>&1 \
  || fail "goatbuilder $newest's verify-release refused the candidate's signature (see $log)"
say "signature: verified by goatbuilder $newest's verify-release, signer $signer, tag $tag"

# 4. The upgrade tests, against the candidate.
say "tests: upgrade, upgrade_federation, upgrade_update, goat_get_verifies_release with GOATBUILDER_CANDIDATE=$cand"
# UPGRADE_CANDIDATE_CARGO names another cargo command line, e.g. a wrapper
# that queues builds on a shared machine; it is split on spaces.
cargo_cmd=(cargo)
if [ -n "${UPGRADE_CANDIDATE_CARGO:-}" ]; then
  read -r -a cargo_cmd <<< "$UPGRADE_CANDIDATE_CARGO"
fi
if ! (cd crates && GOATBUILDER_CANDIDATE="$cand" GOATBUILDER_UPGRADE_DIR="$released" \
      GOATBUILDER_UPGRADE_REQUIRED=1 GOAT_GET_RELEASE_TEST_REQUIRED=1 "${cargo_cmd[@]}" test --locked -p goatbuilder \
      --test upgrade --test upgrade_federation --test upgrade_update --test goat_get_verifies_release) >>"$log" 2>&1; then
  grep -E '^test .* FAILED$|panicked at' "$log" | head -20 || true
  fail "an upgrade test failed (see $log)"
fi
grep -E '^test result:' "$log" | tee -a "$out/test-results.txt" >/dev/null || true

if [ -n "$at_tag" ]; then
  say "upgrade $version: PASS; E1 E2 E3 E4; $os-$arch; checkout $head at $tag"
  exit 0
fi
say "upgrade $version: NOT A MEASUREMENT: the tests passed, but checkout $head is not $tag, so the candidate ran against another tree's fixtures"
exit 2
