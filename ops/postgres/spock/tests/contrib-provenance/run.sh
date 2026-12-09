#!/usr/bin/env bash
# The contrib cache's provenance check (build/rpm-header-sig.py) passes on the
# cache image's contrib header with pgEdge's pinned key, and refuses another
# key, another primary fingerprint and an absent package. Reads the cache image,
# the key's fingerprint and the package version from the Dockerfile.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
spock=$(cd "$here/../.." && pwd)
df="$spock/Dockerfile"
arg() { sed -n "s/^ARG $1=//p" "$df" | head -1; }
image=$(arg CONTRIB_CACHE_IMAGE)
fpr=$(arg PGEDGE_RPM_KEY_FPR)
pkg="pgedge-postgresql16-contrib-$(arg POSTGRES_CONTRIB_VERSION)-$(arg PGEDGE_CONTRIB_RELEASE)"
[ -n "$image" ] && [ -n "$fpr" ] || { echo "contrib-provenance: Dockerfile lacks CONTRIB_CACHE_IMAGE or PGEDGE_RPM_KEY_FPR"; exit 1; }
docker run --rm -u 0 -v "$spock/build:/b:ro" --entrypoint bash "$image" -c '
set -u
pkg=$1; fpr=$2; fails=0
check() { # <want: pass|refuse> <label> <args...>
  want=$1; label=$2; shift 2
  if python3 /b/rpm-header-sig.py "$@" >/tmp/out 2>&1; then got=pass; else got=refuse; fi
  if [ "$got" = "$want" ]; then echo "ok   $label: $got"; else echo "FAIL $label: $got, want $want"; sed "s/^/     /" /tmp/out; fails=$((fails+1)); fi
}
check pass   "pinned key"              "$pkg" /b/pgedge-rpm-packages.asc "$fpr"
check refuse "another key"             "$pkg" /etc/pki/rpm-gpg/RPM-GPG-KEY-Rocky-9 "$fpr"
check refuse "another primary"         "$pkg" /b/pgedge-rpm-packages.asc 0000000000000000000000000000000000000000
check refuse "a package not installed" not-installed-package /b/pgedge-rpm-packages.asc "$fpr"
exit $fails' _ "$pkg" "$fpr"
