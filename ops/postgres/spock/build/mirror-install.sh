#!/bin/sh
# mirror-install.sh <step> <install|upgrade> [dnf option...]
#
# Run by a Dockerfile RUN whose upstream package source did not answer:
# installs that step's RPM files (build/rpms.lock, mounted at /tmp/rpms.lock)
# from the mirror image (mounted at /mirror), after checking every file's
# sha256 against the lock. dnf reads no repository: every file the step needs
# is in the lock, and the rest is in the base image. A row with no sha256, a
# file missing from the mirror or one that does not match fails, naming it.
set -eu
step="${1:?usage: mirror-install.sh <step> <install|upgrade> [dnf option...]}"
verb="${2:?usage: mirror-install.sh <step> <install|upgrade> [dnf option...]}"
shift 2
lock="${RPM_LOCK:-/tmp/rpms.lock}"
mirror="${RPM_MIRROR_DIR:-/mirror}"
case "${TARGETARCH:-amd64}" in
  amd64) arch=x86_64 ;;
  arm64) arch=aarch64 ;;
  *) echo "mirror-install: no mirror for TARGETARCH ${TARGETARCH}" >&2; exit 1 ;;
esac
rows="$(awk -F'\t' -v s="$step" -v a="$arch" '!/^#/ && $1 == s && $2 == a' "$lock")"
if [ -z "$rows" ]; then
  echo "mirror-install: build/rpms.lock has no $step rows for $arch" >&2
  exit 1
fi
unpinned="$(printf '%s\n' "$rows" | awk -F'\t' '$4 == "" { printf "%s ", $3 }')"
if [ -n "$unpinned" ]; then
  echo "mirror-install: build/rpms.lock pins no sha256 for: ${unpinned% } (rpm-mirror.py fetch --write)" >&2
  exit 1
fi
sums="$(mktemp)"
printf '%s\n' "$rows" | awk -F'\t' -v m="$mirror" '{ print $4 "  " m "/" $3 }' > "$sums"
if ! sha256sum -c --quiet "$sums" >&2; then
  echo "mirror-install: the mirror's $step files for $arch do not match build/rpms.lock" >&2
  exit 1
fi
# shellcheck disable=SC2046 # file names from the lock, no spaces
set -- "$@" $(awk '{ print $2 }' "$sums")
rm -f "$sums"
echo "mirror-install: $step from the mirror, $(printf '%s\n' "$rows" | wc -l) files for $arch, each matching build/rpms.lock" >&2
dnf "$verb" -y --disablerepo='*' "$@"
