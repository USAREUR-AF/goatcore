#!/bin/sh
# ox-patch.sh <dir>: run in the Kratos source tree by ops/ory-fips/Dockerfile.
# Copies the github.com/ory/x module the tree requires to <dir>, makes
# httpx's newDefaultTransport call goatUpstreamMTLS on the transport it
# builds, adds upstream_mtls.go as httpx/goat_upstream_mtls.go, and points the
# tree at the copy (go mod edit -replace). The binary's build information
# names the replacement. Stops when newDefaultTransport no longer has the one
# `return &http.Transport{` and the one `}, &dialer` this patches, so a
# changed ory/x fails the build.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
out="$1"
go mod download github.com/ory/x
ver="$(go list -m -f '{{.Version}}' github.com/ory/x)"
dir="$(go list -m -f '{{.Dir}}' github.com/ory/x)"
rm -rf "$out"
cp -R "$dir" "$out"
chmod -R u+w "$out"
src="$out/httpx/ssrf.go"
grep -q '^func newDefaultTransport() (\*http.Transport, \*net.Dialer) {$' "$src" \
  || { echo "ox-patch: ory/x $ver httpx/ssrf.go has no newDefaultTransport() (*http.Transport, *net.Dialer)" >&2; exit 1; }
[ "$(grep -c '^	return &http.Transport{$' "$src")" = 1 ] && [ "$(grep -c '^	}, &dialer$' "$src")" = 1 ] \
  || { echo "ox-patch: ory/x $ver httpx/ssrf.go does not have exactly one 'return &http.Transport{' and one '}, &dialer'" >&2; exit 1; }
awk '
  /^\treturn &http.Transport{$/ { print "\tt := &http.Transport{"; next }
  /^\t}, &dialer$/ { print "\t}"; print "\tgoatUpstreamMTLS(t)"; print "\treturn t, &dialer"; next }
  { print }
' "$dir/httpx/ssrf.go" > "$src"
cp "$here/upstream_mtls.go" "$out/httpx/goat_upstream_mtls.go"
go mod edit -replace "github.com/ory/x=$out"
echo "ox-patch: github.com/ory/x $ver patched in $out"
