#!/usr/bin/env bash
# goat-login-claim-test.sh: run the goat_login claim gate's Go tests
# (patches/goat-login-claim.patch) without building the image.
#
# Clones upstream NetBird at the Dockerfile's NETBIRD_REF, applies the patches
# in the order the Dockerfile's `git apply` lines list them, then runs go vet
# and the auth package's tests in the Dockerfile's Go image. Exit 0 only
# when every patch applies and every test passes.
#
# Usage: ops/netbird/tests/goat-login-claim-test.sh [work dir]
#   The work dir (default: a new temporary directory) is removed at the end.
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
dockerfile="$here/Dockerfile"

ref=$(sed -n 's/^ARG NETBIRD_REF=\([0-9a-f]\{40\}\).*/\1/p' "$dockerfile")
go_image=$(sed -n 's/^FROM \(golang:[^ ]*\) AS [a-z-]*$/\1/p' "$dockerfile" | head -n 1)
patches=()
while IFS= read -r p; do patches+=("$p"); done < <(sed -n 's#.*git apply --verbose /build/patches/\([A-Za-z0-9._-]*\.patch\).*#\1#p' "$dockerfile")
[ -n "$ref" ] || { echo "goat-login-claim-test: no NETBIRD_REF in $dockerfile" >&2; exit 1; }
[ -n "$go_image" ] || { echo "goat-login-claim-test: no golang FROM line in $dockerfile" >&2; exit 1; }
printf '%s\n' "${patches[@]}" | grep -qx goat-login-claim.patch \
  || { echo "goat-login-claim-test: the Dockerfile does not apply goat-login-claim.patch" >&2; exit 1; }

work=${1:-$(mktemp -d)}
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/nb"
git -C "$work/nb" init -q
git -C "$work/nb" fetch -q --depth 1 https://github.com/netbirdio/netbird.git "$ref"
git -C "$work/nb" checkout -q FETCH_HEAD
for p in "${patches[@]}"; do
  git -C "$work/nb" apply "$here/patches/$p" \
    || { echo "goat-login-claim-test: $p does not apply at $ref" >&2; exit 1; }
done
echo "goat-login-claim-test: ${#patches[@]} patches applied at $ref"

docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -e GOCACHE=/tmp/gocache -e GOMODCACHE=/tmp/gomod \
  -v "$work/nb:/src" -w /src "$go_image" bash -ec '
    go vet ./management/server/auth/ ./management/internals/server/config/
    go test -count=1 -v -run "^(TestRequireGoatLoginClaim|TestHasGoatLoginClaim|TestAuthManager_ValidateAndParseToken)$" ./management/server/auth/'
echo "goat-login-claim-test: PASS"
